// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! TMC2209 configuration over the device's driver register bus.
//!
//! The device only frames register reads and writes (`kiseki/driver/reg`);
//! which registers and values is decided here, from physical settings.
//! Every register, field, formula and figure is from the TMC2209 datasheet
//! Rev. 1.08 (2022-05-25); see `docs/tmc2209.md` for the list with pages.
//!
//! * [`current_setting`]: RMS current -> current scale `CS` and `vsense`
//!   (section 9, p. 53; VFS from VSRTL/VSRTH, p. 78).
//! * [`registers`]: [`Settings`] -> GCONF, CHOPCONF, IHOLD_IRUN, TPOWERDOWN
//!   values (pure).
//! * [`apply`]: writes them and verifies: `IFCNT` counted every write
//!   (section 4.1.1, p. 18: the master checks the datagram counter), the
//!   readable registers read back equal, `GSTAT` and `DRV_STATUS` clean.
//! * [`status`]: `GSTAT` + `DRV_STATUS` decoded, [`Status::check`].
//!
//! `IHOLD_IRUN` and `TPOWERDOWN` are write-only (p. 28), so they are
//! verified only through `IFCNT`.

use crate::{Client, HostError};
use kiseki_link::BlockingLink;
use std::time::Duration;

/// Register addresses (section 5, pp. 23-37).
pub mod reg {
    /// GCONF, global configuration (RW, p. 23).
    pub const GCONF: u8 = 0x00;
    /// GSTAT, global status, write 1 to clear (R+WC, p. 24).
    pub const GSTAT: u8 = 0x01;
    /// IFCNT, write datagram counter (R, p. 24).
    pub const IFCNT: u8 = 0x02;
    /// SLAVECONF, SENDDELAY (W, p. 24).
    pub const SLAVECONF: u8 = 0x03;
    /// IOIN, input pins and VERSION (R, pp. 24-25).
    pub const IOIN: u8 = 0x06;
    /// IHOLD_IRUN, currents (W, p. 28).
    pub const IHOLD_IRUN: u8 = 0x10;
    /// TPOWERDOWN, standstill to power-down delay (W, p. 28).
    pub const TPOWERDOWN: u8 = 0x11;
    /// OTP_READ, the OTP memory holding power-up defaults (R, Rev. 1.09
    /// p. 26).
    pub const OTP_READ: u8 = 0x05;
    /// TSTEP, measured time between 1/256 microsteps in 1/fCLK, (2^20)-1
    /// at standstill (R, Rev. 1.09 p. 28).
    pub const TSTEP: u8 = 0x12;
    /// TPWMTHRS, upper StealthChop velocity: StealthChop while TSTEP >=
    /// TPWMTHRS (W, Rev. 1.09 p. 28; 0 = always StealthChop).
    pub const TPWMTHRS: u8 = 0x13;
    /// TCOOLTHRS, lower velocity for CoolStep and StallGuard to DIAG: DIAG
    /// enabled while TCOOLTHRS >= TSTEP > TPWMTHRS (W, Rev. 1.09 p. 29).
    pub const TCOOLTHRS: u8 = 0x14;
    /// SGTHRS, stall threshold: stall when SG_RESULT <= 2 x SGTHRS (W,
    /// Rev. 1.09 p. 29).
    pub const SGTHRS: u8 = 0x40;
    /// SG_RESULT, StallGuard4 load value 0..510, updated every full step
    /// (R, Rev. 1.09 p. 29).
    pub const SG_RESULT: u8 = 0x41;
    /// CHOPCONF, chopper configuration (RW, pp. 32-34).
    pub const CHOPCONF: u8 = 0x6C;
    /// DRV_STATUS, driver status (R, p. 37).
    pub const DRV_STATUS: u8 = 0x6F;
}

/// `IOIN.VERSION` of the TMC2209 (bits 31..24): 0x21 (p. 25).
pub const VERSION: u8 = 0x21;
/// Full-scale sense voltage with `vsense = 0` (VSRTL, typ., p. 78).
pub const VFS_VSENSE0: f64 = 0.325;
/// Full-scale sense voltage with `vsense = 1` (VSRTH, typ., p. 78).
pub const VFS_VSENSE1: f64 = 0.180;
/// Internal resistance added to the sense resistor in the current
/// formula (section 9, p. 53).
pub const R_INTERNAL: f64 = 0.020;
/// `SLAVECONF.SENDDELAY` written first: 2 = 3 x 8 bit times, the minimum
/// for several drivers on one bus (pp. 19, 24).
pub const SENDDELAY: u32 = 2;

/// Host-side wait from `EnableAck::since` to the first step. PROPOSED,
/// TO BE MEASURED (docs/hardware-test-queue.md): the datasheet states no
/// ENN-to-STEP time. The figure is the StealthChop standstill tuning step
/// AT#1, "<= 130 ms" with the motor at standstill and run current (section
/// 6.1, p. 38), which needs the motor to stand after enabling.
pub const ENABLE_SETTLE: Duration = Duration::from_millis(130);

/// Chopper mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chopper {
    /// StealthChop2 voltage PWM (quiet; `GCONF.en_SpreadCycle = 0`).
    StealthChop,
    /// SpreadCycle current chopper (`GCONF.en_SpreadCycle = 1`).
    SpreadCycle,
}

/// Physical driver settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Sense resistor in ohms (board file `sense-ohm`; SKR Mini E3 V3.0: 0.11).
    pub sense_ohm: f64,
    /// RMS run current in amperes; never exceeded (rounded down).
    pub run_current: f64,
    /// Hold current as a fraction of the run current (0..=1).
    pub hold_fraction: f64,
    /// Microsteps per full step: 1, 2, 4, ..., 256.
    pub microsteps: u16,
    /// Interpolate to 256 microsteps (`CHOPCONF.intpol`).
    pub interpolate: bool,
    /// Chopper mode.
    pub chopper: Chopper,
    /// `IHOLD_IRUN.IHOLDDELAY` (0..=15).
    pub hold_delay: u8,
    /// `TPOWERDOWN` (0..=255, x 2^18 clocks; at least 2 for StealthChop
    /// tuning, p. 28).
    pub power_down: u8,
    /// StallGuard4 to DIAG for sensorless homing (`None`: SGTHRS and
    /// TCOOLTHRS stay at their reset value 0, DIAG never signals a stall).
    pub stall: Option<Stall>,
    /// What to write to the write-only `TPWMTHRS` (`None`: nothing, the
    /// register keeps its value, the OTP reset default after power-up).
    pub tpwmthrs: Option<Tpwmthrs>,
}

/// A `TPWMTHRS` write ([`Settings::tpwmthrs`]). With `en_SpreadCycle` = 1
/// the chip runs SpreadCycle at every speed and TPWMTHRS has no effect
/// (GCONF, Rev. 1.09 p. 23); with 0 it switches StealthChop to SpreadCycle
/// above the TPWMTHRS velocity (p. 28).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tpwmthrs {
    /// 0: StealthChop at every speed, which StallGuard4 to DIAG needs
    /// (`TCOOLTHRS >= TSTEP > TPWMTHRS`, p. 29).
    Zero,
    /// The chip's power-up default, decoded from `OTP_READ` ([`otp_tpwmthrs`]),
    /// to undo a [`Tpwmthrs::Zero`] written for homing.
    OtpDefault,
}

/// Reset default of `TPWMTHRS` from an `OTP_READ` value (Rev. 1.09 p. 26):
/// 0 when `otp_en_SpreadCycle` (bit 23) is set (OTP 1.x then holds
/// SpreadCycle settings, "TPWM_THRS=0"), otherwise `OTP_TPWMTHRS` (bits
/// 15..13): 0, 200, 300, 400, 500, 800, 1200, 4000.
pub fn otp_tpwmthrs(otp_read: u32) -> u32 {
    const T: [u32; 8] = [0, 200, 300, 400, 500, 800, 1200, 4000];
    if otp_read & (1 << 23) != 0 {
        0
    } else {
        T[((otp_read >> 13) & 7) as usize]
    }
}

/// StallGuard4 settings (datasheet Rev. 1.09 chapter 11, pp. 58-60).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stall {
    /// SGTHRS (stall when SG_RESULT <= 2 x SGTHRS, p. 29).
    pub sgthrs: u8,
    /// TCOOLTHRS: DIAG is enabled only while TSTEP <= TCOOLTHRS, i.e. above
    /// the velocity whose TSTEP this is ([`tstep`]).
    pub tcoolthrs: u32,
}

/// Nominal TMC2209 clock: internal oscillator 12.0 MHz typ. (11.5..12.5
/// MHz at 25 °C, factory calibrated; Rev. 1.09 p. 77).
pub const FCLK_NOMINAL: f64 = 12.0e6;

/// Largest TSTEP / TCOOLTHRS value (20 bits; TSTEP reads (2^20)-1 at
/// standstill, Rev. 1.09 p. 28).
pub const TSTEP_MAX: u32 = (1 << 20) - 1;

/// TSTEP of a motor turning at `rps` revolutions per second with
/// `full_steps` full steps per revolution: TSTEP = fCLK / f256STEP, the
/// time between 1/256 microsteps in clock cycles, independent of MRES
/// (Rev. 1.09 pp. 28, 67), at the nominal clock. Saturates at
/// [`TSTEP_MAX`]; at least 1.
pub fn tstep(rps: f64, full_steps: u32) -> u32 {
    let f256 = rps.abs() * f64::from(full_steps) * 256.0;
    if !(f256.is_finite() && f256 > 0.0) {
        return TSTEP_MAX;
    }
    (FCLK_NOMINAL / f256)
        .round()
        .clamp(1.0, f64::from(TSTEP_MAX)) as u32
}

impl Settings {
    /// Defaults for `sense_ohm` and `run_current`: 50 % hold, 16
    /// microsteps interpolated, StealthChop, IHOLDDELAY 8, TPOWERDOWN 20
    /// (its reset value, p. 28).
    pub fn new(sense_ohm: f64, run_current: f64) -> Self {
        Self {
            sense_ohm,
            run_current,
            hold_fraction: 0.5,
            microsteps: 16,
            interpolate: true,
            chopper: Chopper::StealthChop,
            hold_delay: 8,
            power_down: 20,
            stall: None,
            tpwmthrs: None,
        }
    }
}

/// A current scale with its sense sensitivity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentSetting {
    /// `CHOPCONF.vsense`.
    pub vsense: bool,
    /// Current scale `CS` (IRUN or IHOLD, 0..=31).
    pub cs: u8,
}

impl CurrentSetting {
    /// Full-scale sense voltage for this `vsense`.
    pub fn vfs(&self) -> f64 {
        if self.vsense {
            VFS_VSENSE1
        } else {
            VFS_VSENSE0
        }
    }

    /// RMS current: (CS + 1) / 32 * VFS / (R_SENSE + 20 mOhm) / sqrt(2)
    /// (section 9, p. 53).
    pub fn irms(&self, sense_ohm: f64) -> f64 {
        (f64::from(self.cs) + 1.0) / 32.0 * self.vfs()
            / (sense_ohm + R_INTERNAL)
            / std::f64::consts::SQRT_2
    }
}

/// Largest `CS` whose current does not exceed `irms`, or `None` if even
/// CS = 0 is too much.
fn cs_for(irms: f64, sense_ohm: f64, vfs: f64) -> Option<u8> {
    let x = 32.0 * irms * (sense_ohm + R_INTERNAL) * std::f64::consts::SQRT_2 / vfs - 1.0;
    // Tolerate rounding of exactly representable settings.
    let cs = (x + 1e-9).floor();
    (cs >= 0.0).then_some(cs.min(31.0) as u8)
}

/// The run current setting for `irms` with `sense_ohm`: of the two
/// sensitivities, the one that comes closest to `irms` without exceeding it;
/// on a tie `vsense = 1` (high sensitivity, half the sense resistor
/// dissipation, p. 53). Rounded down, so never above `irms`.
pub fn current_setting(irms: f64, sense_ohm: f64) -> Result<CurrentSetting, HostError> {
    if !(irms.is_finite() && irms > 0.0 && sense_ohm.is_finite() && sense_ohm > 0.0) {
        return Err(HostError::Invalid(format!(
            "current {irms} A / sense resistor {sense_ohm} ohm"
        )));
    }
    let max = CurrentSetting {
        vsense: false,
        cs: 31,
    }
    .irms(sense_ohm);
    if irms > max * (1.0 + 1e-9) {
        return Err(HostError::Invalid(format!(
            "current {irms} A above the driver maximum {max:.3} A with {sense_ohm} ohm"
        )));
    }
    let pick = |vsense: bool, vfs: f64| {
        cs_for(irms, sense_ohm, vfs).map(|cs| CurrentSetting { vsense, cs })
    };
    match (pick(true, VFS_VSENSE1), pick(false, VFS_VSENSE0)) {
        (Some(a), Some(b)) if b.irms(sense_ohm) > a.irms(sense_ohm) => Ok(b),
        (Some(a), _) => Ok(a),
        (None, Some(b)) => Ok(b),
        (None, None) => Err(HostError::Invalid(format!(
            "current {irms} A below the smallest step {:.3} A",
            CurrentSetting {
                vsense: true,
                cs: 0
            }
            .irms(sense_ohm)
        ))),
    }
}

/// Hold current scale: the largest CS with (CS + 1) <= (IRUN + 1) x
/// `fraction` (at least 0).
pub fn hold_cs(run_cs: u8, fraction: f64) -> u8 {
    let f = fraction.clamp(0.0, 1.0);
    let x = ((f64::from(run_cs.min(31)) + 1.0) * f + 1e-9).floor() - 1.0;
    x.clamp(0.0, 31.0) as u8
}

/// `CHOPCONF.MRES` for a microstep count (p. 33: %0000 = 256 ... %1000 =
/// full step).
pub fn mres(microsteps: u16) -> Result<u32, HostError> {
    if microsteps == 0 || !microsteps.is_power_of_two() || microsteps > 256 {
        return Err(HostError::Invalid(format!(
            "microsteps {microsteps}: need 1, 2, 4, ..., 256"
        )));
    }
    Ok(8 - microsteps.trailing_zeros())
}

/// Register values for [`Settings`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Registers {
    /// GCONF.
    pub gconf: u32,
    /// CHOPCONF.
    pub chopconf: u32,
    /// IHOLD_IRUN.
    pub ihold_irun: u32,
    /// TPOWERDOWN.
    pub tpowerdown: u32,
    /// Run current actually set (A RMS).
    pub run_current: f64,
    /// Hold current actually set (A RMS).
    pub hold_current: f64,
}

/// GCONF bits (p. 23).
pub mod gconf {
    /// Use VREF as current reference (reset default 1). Cleared: the SKR
    /// Mini E3 V3.0 leaves VREF unconnected.
    pub const I_SCALE_ANALOG: u32 = 1 << 0;
    /// Internal sense resistors.
    pub const INTERNAL_RSENSE: u32 = 1 << 1;
    /// SpreadCycle instead of StealthChop.
    pub const EN_SPREADCYCLE: u32 = 1 << 2;
    /// PDN_UART input function off; "set this bit when using the UART".
    pub const PDN_DISABLE: u32 = 1 << 6;
    /// Microstep resolution from MRES instead of the MS1/MS2 pins (which
    /// are the UART address here).
    pub const MSTEP_REG_SELECT: u32 = 1 << 7;
    /// STEP pulse filtering (reset default 1).
    pub const MULTISTEP_FILT: u32 = 1 << 8;
}

/// CHOPCONF fields (pp. 33-34).
pub mod chopconf {
    /// TOFF, bits 3..0 (0 = driver off).
    pub const TOFF_SHIFT: u32 = 0;
    /// HSTRT, bits 6..4.
    pub const HSTRT_SHIFT: u32 = 4;
    /// HEND, bits 10..7.
    pub const HEND_SHIFT: u32 = 7;
    /// TBL, bits 16..15.
    pub const TBL_SHIFT: u32 = 15;
    /// vsense, bit 17.
    pub const VSENSE: u32 = 1 << 17;
    /// MRES, bits 27..24.
    pub const MRES_SHIFT: u32 = 24;
    /// intpol, bit 28.
    pub const INTPOL: u32 = 1 << 28;
    /// dedge, diss2g, diss2vs: bits 31..29, kept as read.
    pub const KEEP_MASK: u32 = 0xE000_0000;
}

/// Compute the register values. `chopconf_now` supplies the bits kept as
/// they are (dedge, diss2g, diss2vs). Chopper timing is the datasheet's
/// starting configuration (quick configuration guide, section 16, pp.
/// 70-71): TOFF = 5, TBL = 2 and HSTRT = 4, HEND = 0 for StealthChop,
/// HSTRT = 0, HEND = 0 for SpreadCycle; tune per motor from there.
pub fn registers(s: &Settings, chopconf_now: u32) -> Result<Registers, HostError> {
    let run = current_setting(s.run_current, s.sense_ohm)?;
    let hold = CurrentSetting {
        vsense: run.vsense,
        cs: hold_cs(run.cs, s.hold_fraction),
    };
    let mres = mres(s.microsteps)?;
    if !(s.hold_fraction.is_finite() && (0.0..=1.0).contains(&s.hold_fraction)) {
        return Err(HostError::Invalid(format!(
            "hold fraction {} outside 0..=1",
            s.hold_fraction
        )));
    }
    if s.hold_delay > 15 {
        return Err(HostError::Invalid(format!(
            "hold delay {} above 15",
            s.hold_delay
        )));
    }
    let spread = s.chopper == Chopper::SpreadCycle;
    let gconf = gconf::PDN_DISABLE
        | gconf::MSTEP_REG_SELECT
        | gconf::MULTISTEP_FILT
        | if spread { gconf::EN_SPREADCYCLE } else { 0 };
    let (hstrt, hend) = if spread { (0, 0) } else { (4, 0) };
    let chop = (chopconf_now & chopconf::KEEP_MASK)
        | (5 << chopconf::TOFF_SHIFT)
        | (hstrt << chopconf::HSTRT_SHIFT)
        | (hend << chopconf::HEND_SHIFT)
        | (2 << chopconf::TBL_SHIFT)
        | if run.vsense { chopconf::VSENSE } else { 0 }
        | (mres << chopconf::MRES_SHIFT)
        | if s.interpolate { chopconf::INTPOL } else { 0 };
    let ihold_irun =
        (u32::from(s.hold_delay) << 16) | (u32::from(run.cs) << 8) | u32::from(hold.cs);
    Ok(Registers {
        gconf,
        chopconf: chop,
        ihold_irun,
        tpowerdown: u32::from(s.power_down),
        run_current: run.irms(s.sense_ohm),
        hold_current: hold.irms(s.sense_ohm),
    })
}

/// Register access to one driver.
pub trait RegBus {
    /// Read a register.
    fn read(&mut self, reg: u8) -> Result<u32, HostError>;
    /// Write a register.
    fn write(&mut self, reg: u8, value: u32) -> Result<(), HostError>;
}

/// [`RegBus`] for one motor of a device.
pub struct MotorBus<'a, L> {
    client: &'a mut Client<L>,
    motor: u8,
}

impl<'a, L: BlockingLink> MotorBus<'a, L>
where
    L::Error: std::fmt::Debug,
{
    /// The driver of `motor`; fails unless it is a TMC2209 on a bus.
    pub fn new(client: &'a mut Client<L>, motor: u8) -> Result<Self, HostError> {
        match client.driver_info(motor)? {
            Some(i) if i.kind == kiseki_proto::DriverKind::Tmc2209 => Ok(Self { client, motor }),
            Some(i) => Err(HostError::DriverCheck(format!(
                "motor {motor}: driver {:?} is not a TMC2209",
                i.kind
            ))),
            None => Err(HostError::DriverCheck(format!(
                "motor {motor} has no driver register bus"
            ))),
        }
    }
}

impl<L: BlockingLink> RegBus for MotorBus<'_, L>
where
    L::Error: std::fmt::Debug,
{
    fn read(&mut self, reg: u8) -> Result<u32, HostError> {
        self.client.read_driver_reg(self.motor, reg)
    }
    fn write(&mut self, reg: u8, value: u32) -> Result<(), HostError> {
        self.client.write_driver_reg(self.motor, reg, value)
    }
}

/// Write one register and confirm by `IFCNT` that the chip accepted it
/// (p. 18). Returns the counter after the write.
pub fn write_checked(bus: &mut impl RegBus, reg: u8, value: u32) -> Result<u8, HostError> {
    let before = bus.read(reg::IFCNT)? as u8;
    bus.write(reg, value)?;
    let after = bus.read(reg::IFCNT)? as u8;
    if after != before.wrapping_add(1) {
        return Err(HostError::DriverCheck(format!(
            "write of register {reg:#04x} not counted: IFCNT {before} -> {after}"
        )));
    }
    Ok(after)
}

/// Decoded `GSTAT` (p. 24) and `DRV_STATUS` (p. 37).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// GSTAT raw.
    pub gstat: u32,
    /// DRV_STATUS raw.
    pub drv_status: u32,
}

impl Status {
    /// GSTAT.reset: the chip was reset (registers at defaults) since GSTAT
    /// was last cleared.
    pub fn reset(&self) -> bool {
        self.gstat & 1 != 0
    }
    /// GSTAT.drv_err: shut down by overtemperature or short since cleared.
    pub fn drv_err(&self) -> bool {
        self.gstat & 2 != 0
    }
    /// GSTAT.uv_cp: charge pump undervoltage (driver disabled).
    pub fn uv_cp(&self) -> bool {
        self.gstat & 4 != 0
    }
    /// DRV_STATUS.stst: standstill.
    pub fn standstill(&self) -> bool {
        self.drv_status & (1 << 31) != 0
    }
    /// DRV_STATUS.stealth: StealthChop active.
    pub fn stealth(&self) -> bool {
        self.drv_status & (1 << 30) != 0
    }
    /// DRV_STATUS.CS_ACTUAL (bits 20..16).
    pub fn cs_actual(&self) -> u8 {
        ((self.drv_status >> 16) & 0x1F) as u8
    }
    /// Overtemperature shutdown (ot, bit 1).
    pub fn overtemperature(&self) -> bool {
        self.drv_status & 2 != 0
    }
    /// Overtemperature pre-warning (otpw, bit 0).
    pub fn overtemperature_warning(&self) -> bool {
        self.drv_status & 1 != 0
    }
    /// Short to ground on phase A or B (s2ga, s2gb: bits 2, 3).
    pub fn short_to_ground(&self) -> bool {
        self.drv_status & 0b1100 != 0
    }
    /// Low-side short on phase A or B (s2vsa, s2vsb: bits 4, 5).
    pub fn low_side_short(&self) -> bool {
        self.drv_status & 0b11_0000 != 0
    }
    /// Open load on phase A or B (ola, olb: bits 6, 7). Informative only;
    /// false detection at standstill and fast motion (p. 37).
    pub fn open_load(&self) -> bool {
        self.drv_status & 0b1100_0000 != 0
    }

    /// Error unless the driver is fit to run: no drv_err, no charge pump
    /// undervoltage, no overtemperature, no short. Warnings (otpw, open
    /// load, reset flag) do not fail.
    pub fn check(&self) -> Result<(), HostError> {
        let mut bad = Vec::new();
        if self.drv_err() {
            bad.push("drv_err");
        }
        if self.uv_cp() {
            bad.push("charge pump undervoltage (motor supply?)");
        }
        if self.overtemperature() {
            bad.push("overtemperature");
        }
        if self.short_to_ground() {
            bad.push("short to ground");
        }
        if self.low_side_short() {
            bad.push("low-side short");
        }
        if bad.is_empty() {
            Ok(())
        } else {
            Err(HostError::DriverCheck(format!(
                "driver status: {} (GSTAT {:#x}, DRV_STATUS {:#010x})",
                bad.join(", "),
                self.gstat,
                self.drv_status
            )))
        }
    }
}

/// Read `GSTAT` and `DRV_STATUS`.
pub fn status(bus: &mut impl RegBus) -> Result<Status, HostError> {
    Ok(Status {
        gstat: bus.read(reg::GSTAT)?,
        drv_status: bus.read(reg::DRV_STATUS)?,
    })
}

/// Result of [`apply`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Applied {
    /// Values written.
    pub registers: Registers,
    /// The chip reported a reset (GSTAT.reset) before this configuration:
    /// it had been power cycled, e.g. motor supply off and on.
    pub was_reset: bool,
    /// IFCNT after the writes.
    pub ifcnt: u8,
    /// Status after the writes.
    pub status: Status,
}

/// Configure a driver and verify. Sequence: SLAVECONF (SENDDELAY 2), IOIN
/// VERSION check, IFCNT, GSTAT + CHOPCONF read, five writes (GSTAT clear,
/// GCONF, CHOPCONF, IHOLD_IRUN, TPOWERDOWN; with [`Settings::stall`] also
/// TCOOLTHRS, SGTHRS; TPWMTHRS per [`Settings::tpwmthrs`]), IFCNT =
/// before + writes, GCONF and
/// CHOPCONF read back equal, status check. Safe with the driver enabled
/// or not; call it before enabling.
pub fn apply(bus: &mut impl RegBus, s: &Settings) -> Result<Applied, HostError> {
    // Validate every setting before the first bus transaction.
    registers(s, 0)?;
    bus.write(reg::SLAVECONF, SENDDELAY << 8)?;
    let ioin = bus.read(reg::IOIN)?;
    let version = (ioin >> 24) as u8;
    if version != VERSION {
        return Err(HostError::DriverCheck(format!(
            "IOIN VERSION {version:#04x}, expected {VERSION:#04x} (TMC2209)"
        )));
    }
    let before = bus.read(reg::IFCNT)? as u8;
    let was_reset = bus.read(reg::GSTAT)? & 1 != 0;
    let chop_now = bus.read(reg::CHOPCONF)?;
    let r = registers(s, chop_now)?;
    let mut writes = vec![
        (reg::GSTAT, 0b111),
        (reg::GCONF, r.gconf),
        (reg::CHOPCONF, r.chopconf),
        (reg::IHOLD_IRUN, r.ihold_irun),
        (reg::TPOWERDOWN, r.tpowerdown),
    ];
    match s.tpwmthrs {
        None => {}
        Some(Tpwmthrs::Zero) => writes.push((reg::TPWMTHRS, 0)),
        Some(Tpwmthrs::OtpDefault) => {
            let otp = bus.read(reg::OTP_READ)?;
            writes.push((reg::TPWMTHRS, otp_tpwmthrs(otp)));
        }
    }
    if let Some(st) = s.stall {
        // DIAG signals a stall only in StealthChop and while TCOOLTHRS >=
        // TSTEP > TPWMTHRS (Rev. 1.09 p. 59): TCOOLTHRS gates DIAG below
        // the homing speed (the acceleration), SGTHRS sets the sensitivity
        // (TPWMTHRS: [`Settings::tpwmthrs`]). COOLCONF stays at its reset
        // value 0 (SEMIN 0: CoolStep off, p. 30).
        writes.extend([
            (reg::TCOOLTHRS, st.tcoolthrs.min(TSTEP_MAX)),
            (reg::SGTHRS, u32::from(st.sgthrs)),
        ]);
    }
    for &(a, v) in &writes {
        bus.write(a, v)?;
    }
    let after = bus.read(reg::IFCNT)? as u8;
    let want = before.wrapping_add(writes.len() as u8);
    if after != want {
        return Err(HostError::DriverCheck(format!(
            "IFCNT {before} -> {after}, expected {want}: {} write(s) lost",
            want.wrapping_sub(after)
        )));
    }
    for (a, v) in [(reg::GCONF, r.gconf), (reg::CHOPCONF, r.chopconf)] {
        let got = bus.read(a)?;
        if got != v {
            return Err(HostError::DriverCheck(format!(
                "register {a:#04x} reads {got:#010x}, wrote {v:#010x}"
            )));
        }
    }
    // The bits the UART setup depends on (p. 23), checked explicitly.
    let g = bus.read(reg::GCONF)?;
    if g & gconf::PDN_DISABLE == 0
        || g & gconf::I_SCALE_ANALOG != 0
        || g & gconf::MSTEP_REG_SELECT == 0
    {
        return Err(HostError::DriverCheck(format!(
            "GCONF {g:#x}: need pdn_disable = 1, I_scale_analog = 0, mstep_reg_select = 1"
        )));
    }
    let st = status(bus)?;
    if st.reset() {
        return Err(HostError::DriverCheck(
            "GSTAT.reset still set after clearing: the driver reset during configuration".into(),
        ));
    }
    st.check()?;
    Ok(Applied {
        registers: r,
        was_reset,
        ifcnt: after,
        status: st,
    })
}

/// Configure `motor`'s TMC2209 and mark it configured on the device:
/// refuses (before touching the bus) when the motor is enabled or moving,
/// then [`apply`], then "configuration done" (`kiseki/driver/configured`),
/// which the device accepts only after a successful write.
pub fn setup<L: BlockingLink>(
    client: &mut Client<L>,
    motor: u8,
    s: &Settings,
) -> Result<Applied, HostError>
where
    L::Error: std::fmt::Debug,
{
    registers(s, 0)?;
    let p = client
        .request::<kiseki_proto::Position>(&kiseki_proto::GetPosition { motor })?
        .map_err(|e| HostError::Invalid(format!("motor {motor}: {e:?}")))?;
    if p.enabled || p.moving {
        return Err(HostError::DriverCheck(format!(
            "motor {motor} is {}: release it first (`kiseki-device motor disable {motor}`)",
            if p.moving { "moving" } else { "enabled" }
        )));
    }
    let a = apply(&mut MotorBus::new(client, motor)?, s)?;
    client.set_driver_configured(motor, true)?;
    Ok(a)
}

/// [`setup`] every motor of the device that has a TMC2209 register bus
/// with the same settings (plain STEP/DIR motors are skipped). For tests,
/// the simulator and bench bring-up.
pub fn setup_all<L: BlockingLink>(client: &mut Client<L>, s: &Settings) -> Result<(), HostError>
where
    L::Error: std::fmt::Debug,
{
    let caps = client.request::<kiseki_proto::Describe>(&())?.caps;
    for m in 0..caps.motors {
        // An inert slot (KISEKI_UNUSED_MOTORS) refuses every request: skip
        // it so the other drivers still get set up.
        if m < 8 && caps.unavailable_motors & (1 << m) != 0 {
            continue;
        }
        if client.driver_info(m)?.is_some() {
            setup(client, m, s)?;
        }
    }
    Ok(())
}

/// Read and check `motor`'s driver status. A set GSTAT.reset means the
/// driver lost its configuration (motor supply dip with the MCU running):
/// the motor is marked unconfigured on the device (which also releases it)
/// and an error tells the user to run `driver setup` again.
pub fn check_status<L: BlockingLink>(client: &mut Client<L>, motor: u8) -> Result<Status, HostError>
where
    L::Error: std::fmt::Debug,
{
    let st = status(&mut MotorBus::new(client, motor)?)?;
    if st.reset() {
        client.set_driver_configured(motor, false)?;
        return Err(HostError::DriverCheck(format!(
            "motor {motor}: driver reset since configuration (motor supply dip?); marked \
             unconfigured and released, run `kiseki-device driver setup {motor} ...` again"
        )));
    }
    st.check()?;
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKR: f64 = 0.11;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 5e-4
    }

    #[test]
    fn worked_examples_skr() {
        // 0.8 A on 0.11 ohm: vsense 1, 32 * 0.8 * 0.13 * sqrt2 / 0.18 - 1
        // = 25.15 -> CS 25 -> 26/32 * 0.18 / 0.13 / sqrt2 = 0.7955 A.
        let c = current_setting(0.8, SKR).unwrap();
        assert_eq!(
            c,
            CurrentSetting {
                vsense: true,
                cs: 25
            }
        );
        assert!(close(c.irms(SKR), 0.7955), "{}", c.irms(SKR));
        // 1.2 A: above the vsense 1 maximum (0.9791 A), vsense 0:
        // 32 * 1.2 * 0.13 * sqrt2 / 0.325 - 1 = 20.72 -> CS 20 -> 1.1601 A.
        let c = current_setting(1.2, SKR).unwrap();
        assert_eq!(
            c,
            CurrentSetting {
                vsense: false,
                cs: 20
            }
        );
        assert!(close(c.irms(SKR), 1.1601), "{}", c.irms(SKR));
        // Limits: vsense 1 / CS 31 = 0.9791 A; vsense 0 / CS 31 = 1.7678 A.
        let m1 = CurrentSetting {
            vsense: true,
            cs: 31,
        }
        .irms(SKR);
        let m0 = CurrentSetting {
            vsense: false,
            cs: 31,
        }
        .irms(SKR);
        assert!(close(m1, 0.9790), "{m1}");
        assert!(close(m0, 1.7678), "{m0}");
        assert_eq!(
            current_setting(m1, SKR).unwrap(),
            CurrentSetting {
                vsense: true,
                cs: 31
            }
        );
        assert_eq!(
            current_setting(m0, SKR).unwrap(),
            CurrentSetting {
                vsense: false,
                cs: 31
            }
        );
        assert!(current_setting(1.8, SKR).is_err());
        // Smallest step: vsense 1, CS 0 = 1/32 * 0.18 / 0.13 / sqrt2 = 0.0306 A.
        assert_eq!(
            current_setting(0.031, SKR).unwrap(),
            CurrentSetting {
                vsense: true,
                cs: 0
            }
        );
        assert!(current_setting(0.02, SKR).is_err());
        assert!(current_setting(-1.0, SKR).is_err());
        assert!(current_setting(f64::NAN, SKR).is_err());
        assert!(current_setting(0.5, 0.0).is_err());
    }

    #[test]
    fn never_above_request_and_monotone() {
        let mut last = 0.0;
        for i in 31..=1767 {
            let a = f64::from(i) / 1000.0;
            let c = current_setting(a, SKR).unwrap();
            let got = c.irms(SKR);
            assert!(got <= a + 1e-12, "{a} -> {got}");
            // Within one CS step below.
            let step = c.vfs() / 32.0 / (SKR + R_INTERNAL) / std::f64::consts::SQRT_2;
            assert!(a - got < step + 1e-12, "{a} -> {got}");
            assert!(got + 1e-12 >= last, "monotone");
            last = got;
        }
    }

    #[test]
    fn hold_and_mres() {
        assert_eq!(hold_cs(31, 0.5), 15);
        assert_eq!(hold_cs(25, 0.5), 12);
        assert_eq!(hold_cs(25, 1.0), 25);
        assert_eq!(hold_cs(25, 0.0), 0);
        assert_eq!(hold_cs(31, 2.0), 31);
        assert_eq!(mres(256).unwrap(), 0);
        assert_eq!(mres(16).unwrap(), 4);
        assert_eq!(mres(1).unwrap(), 8);
        assert!(mres(0).is_err() && mres(3).is_err() && mres(512).is_err());
    }

    #[test]
    fn register_values() {
        let s = Settings::new(SKR, 0.8);
        let r = registers(&s, 0x1000_0053).unwrap();
        // pdn_disable | mstep_reg_select | multistep_filt; StealthChop.
        assert_eq!(r.gconf, 0x1C0);
        // intpol | MRES 4 | vsense | TBL 2 | HEND 0 | HSTRT 4 | TOFF 5.
        assert_eq!(r.chopconf, 0x1403_0045);
        // IHOLDDELAY 8, IRUN 25, IHOLD 12.
        assert_eq!(r.ihold_irun, 0x0008_190C);
        assert_eq!(r.tpowerdown, 20);
        let mut s2 = s;
        s2.chopper = Chopper::SpreadCycle;
        s2.microsteps = 256;
        s2.interpolate = false;
        s2.run_current = 1.2;
        let r = registers(&s2, 0xE000_0000).unwrap();
        assert_eq!(r.gconf, 0x1C4);
        // keep bits 31..29 | MRES 0 | vsense 0 | TBL 2 | TOFF 5.
        assert_eq!(r.chopconf, 0xE001_0005);
        assert_eq!(r.ihold_irun, 0x0008_1409);
    }

    #[test]
    fn status_flags() {
        let ok = Status {
            gstat: 0,
            drv_status: 0xC01F_0000,
        };
        assert!(ok.check().is_ok() && ok.standstill() && ok.stealth());
        assert_eq!(ok.cs_actual(), 31);
        for (g, d) in [(2, 0), (4, 0), (0, 2), (0, 4), (0, 8), (0, 16), (0, 32)] {
            assert!(
                Status {
                    gstat: g,
                    drv_status: d
                }
                .check()
                .is_err()
            );
        }
        let warn = Status {
            gstat: 1,
            drv_status: 0b1100_0001,
        };
        assert!(warn.check().is_ok() && warn.open_load() && warn.overtemperature_warning());
    }
}
