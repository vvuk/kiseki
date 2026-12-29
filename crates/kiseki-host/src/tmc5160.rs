// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! TMC5160 configuration over SPI (ksk-fu66): the host decides registers
//! and values from the same physical settings as the TMC2209
//! ([`tmc2209::Settings`]) and verifies them; the device runs each
//! register job as two 40-bit datagrams and checks that a write was
//! mirrored back (`kiseki_fw_core::tmc_spi`).
//!
//! Source: TMC5160/TMC5160A datasheet Rev. 1.17 (2022-05-25); page
//! numbers below are the printed ones. docs/tmc5160.md has the account.
//!
//! * No write counter on SPI: "IFCNT ... Disabled in SPI operation"
//!   (p. 33). Every write is checked by the device (the next datagram must
//!   mirror it, section 4.1.1 p. 23); GCONF and CHOPCONF are read back;
//!   GLOBALSCALER and IHOLD_IRUN are write-only (pp. 36, 38) and rely on
//!   the mirror check alone.
//! * Current (section 9, p. 74): `I_RMS = GLOBALSCALER/256 x (CS+1)/32 x
//!   V_FS / R_SENSE / sqrt 2`, V_FS = VSRT = 325 mV typ. (p. 123),
//!   GLOBALSCALER 0 or 256 = full scale, 1..31 not allowed (p. 36); full
//!   scale is written as 256 so that no setup write is 0 (the mirror
//!   check cannot see a MISO held low behind a written 0).

use crate::HostError;
use crate::tmc2209::{Chopper, MotorBus, RegBus, Settings, hold_cs, mres};
use kiseki_link::BlockingLink;

/// Registers used (pp. 32-38, 51-56).
pub mod reg {
    /// GCONF (RW).
    pub const GCONF: u8 = 0x00;
    /// GSTAT (R + write 1 to clear).
    pub const GSTAT: u8 = 0x01;
    /// IOIN (R): VERSION in bits 31..24.
    pub const IOIN: u8 = 0x04;
    /// GLOBALSCALER (W).
    pub const GLOBALSCALER: u8 = 0x0B;
    /// IHOLD_IRUN (W).
    pub const IHOLD_IRUN: u8 = 0x10;
    /// TPOWERDOWN (W).
    pub const TPOWERDOWN: u8 = 0x11;
    /// TSTEP (R).
    pub const TSTEP: u8 = 0x12;
    /// TPWMTHRS (W).
    pub const TPWMTHRS: u8 = 0x13;
    /// MSLUT[0], the first of the eight registers (0x60..=0x67) of the
    /// microstep table: one bit per entry, the first quarter of the
    /// current wave (W, p. 47).
    pub const MSLUT0: u8 = 0x60;
    /// MSLUT[7], the last of them.
    pub const MSLUT7: u8 = 0x67;
    /// MSLUTSEL, the table's four segments and their slopes (W, pp. 47,
    /// 50).
    pub const MSLUTSEL: u8 = 0x68;
    /// MSLUTSTART, START_SIN in bits 7..0 and START_SIN90 in bits 23..16
    /// (W, p. 47).
    pub const MSLUTSTART: u8 = 0x69;
    /// MSCNT, microstep counter 0..=1023: the position in the microstep
    /// table for coil B, 256 per full step (R, p. 47). A step changes it by
    /// 256 / microsteps: up with DIR low, down with DIR high (section 15.2,
    /// p. 95).
    pub const MSCNT: u8 = 0x6A;
    /// MSCURACT, the two coils' entries of the table now: coil B in bits
    /// 8..0, coil A in bits 24..16, signed (R, p. 47).
    pub const MSCURACT: u8 = 0x6B;
    /// CHOPCONF (RW).
    pub const CHOPCONF: u8 = 0x6C;
    /// DRV_STATUS (R).
    pub const DRV_STATUS: u8 = 0x6F;

    /// Registers that can be read, of those a STEP/DIR driver has (the
    /// motion controller and the encoder, 0x20..=0x3D, are left out): R, RW
    /// and R+WC in the register map (pp. 32-57). A read of a write-only one
    /// returns nothing of use.
    pub fn readable(reg: u8) -> bool {
        // IFCNT 0x02, OTP_READ 0x07, FACTORY_CONF 0x08, OFFSET_READ 0x0C;
        // PWM_SCALE, PWM_AUTO, LOST_STEPS 0x71..=0x73.
        matches!(
            reg,
            GCONF
                | GSTAT
                | 0x02
                | IOIN
                | 0x07
                | 0x08
                | 0x0C
                | TSTEP
                | MSCNT
                | MSCURACT
                | CHOPCONF
                | DRV_STATUS
                | 0x71..=0x73
        )
    }

    /// The microstep table: MSLUT[0..7], MSLUTSEL and MSLUTSTART.
    pub fn microstep_table(reg: u8) -> bool {
        (MSLUT0..=MSLUTSTART).contains(&reg)
    }
}

/// GCONF bits (p. 32).
pub mod gconf {
    /// StealthChop voltage PWM mode enabled (b2).
    pub const EN_PWM_MODE: u32 = 1 << 2;
    /// Step input filtering for StealthChop (b3, reset 1).
    pub const MULTISTEP_FILT: u32 = 1 << 3;
}

/// IOIN VERSION of the TMC5160 (p. 34: "0x30=first version of the IC").
pub const VERSION: u8 = 0x30;
/// Full-scale sense voltage V_FS = VSRT, V (p. 123, typ.).
pub const VFS: f64 = 0.325;
/// Lowest GLOBALSCALER allowed for operation (p. 36).
pub const GLOBALSCALER_MIN: u16 = 32;

/// A current as (GLOBALSCALER 32..=256, CS 0..=31).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentSetting {
    /// Global scaler, 32..=256 (written as is, 256 included).
    pub globalscaler: u16,
    /// Current scale (IRUN or IHOLD).
    pub cs: u8,
}

impl CurrentSetting {
    /// RMS current with sense resistor `sense_ohm` (p. 74).
    pub fn irms(&self, sense_ohm: f64) -> f64 {
        f64::from(self.globalscaler) / 256.0 * f64::from(self.cs + 1) / 32.0 * VFS
            / sense_ohm
            / std::f64::consts::SQRT_2
    }

    /// The value written to GLOBALSCALER: 32..=256. Full scale is
    /// written as 256, not 0: the datasheet allows both ("0: Full Scale
    /// (or write 256)", p. 36; the chip keeps the low 8 bits), and only a
    /// non-zero value lets the device's mirror check tell a chip from a
    /// MISO line held low (a write of 0 mirrors as 0 either way).
    pub fn globalscaler_reg(&self) -> u32 {
        u32::from(self.globalscaler)
    }
}

/// Full-scale RMS current (GLOBALSCALER 256, CS 31) with `sense_ohm`.
pub fn full_scale(sense_ohm: f64) -> f64 {
    VFS / sense_ohm / std::f64::consts::SQRT_2
}

/// Kiseki's rule for a run current: IRUN 31 and GLOBALSCALER rounded down,
/// so the current never exceeds the request and IRUN/IHOLD keep their
/// full 32-step range for the hold current (the datasheet fine-tunes a
/// drive with GLOBALSCALER and adapts it with IRUN/IHOLD, p. 74; "normal
/// IRUN is 16 to 31", p. 38). Only when GLOBALSCALER would fall below 32
/// (a current under 1/8 of full scale) does IRUN come down: the highest
/// IRUN whose GLOBALSCALER is at least 32 wins. Above full scale: an
/// error.
pub fn current_setting(irms: f64, sense_ohm: f64) -> Result<CurrentSetting, HostError> {
    if !(irms.is_finite() && irms > 0.0 && sense_ohm.is_finite() && sense_ohm > 0.0) {
        return Err(HostError::Invalid(format!(
            "TMC5160 current {irms} A with sense resistor {sense_ohm} Ohm"
        )));
    }
    let full = full_scale(sense_ohm);
    if irms > full * (1.0 + 1e-9) {
        return Err(HostError::Invalid(format!(
            "{irms} A is above the TMC5160's {full:.3} A with a {sense_ohm} Ohm sense resistor"
        )));
    }
    for cs in (0..=31u8).rev() {
        // Smallest error from float rounding must not round up.
        let gs = (irms / full * 256.0 * 32.0 / f64::from(cs + 1) + 1e-9).floor();
        let gs = gs.min(256.0) as u16;
        if gs >= GLOBALSCALER_MIN {
            return Ok(CurrentSetting {
                globalscaler: gs,
                cs,
            });
        }
    }
    Err(HostError::Invalid(format!(
        "{irms} A is below the TMC5160's smallest current with a {sense_ohm} Ohm sense resistor ({:.4} A)",
        CurrentSetting {
            globalscaler: GLOBALSCALER_MIN,
            cs: 0
        }
        .irms(sense_ohm)
    )))
}

/// Register values for `s` (no bus traffic). Sensorless homing and
/// TPWMTHRS are TMC2209-only so far: refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Registers {
    /// GCONF.
    pub gconf: u32,
    /// CHOPCONF.
    pub chopconf: u32,
    /// GLOBALSCALER (register value).
    pub globalscaler: u32,
    /// IHOLD_IRUN.
    pub ihold_irun: u32,
    /// TPOWERDOWN.
    pub tpowerdown: u32,
    /// Run current, A (as set).
    pub run_current: f64,
    /// Hold current, A (as set).
    pub hold_current: f64,
}

/// Chopper starting values: TOFF 3, HSTRT 4, HEND 1, TBL 2 (the
/// datasheet's initialisation example, CHOPCONF 0x000100C3, p. 116), for
/// both modes (StealthChop also uses SpreadCycle above TPWMTHRS). TOFF is
/// [`TOFF`] or [`Settings::toff`].
const CHOP_BASE: u32 = (4 << 4) | (1 << 7) | (2 << 15);

/// Kiseki's `CHOPCONF.TOFF` on the TMC5160 ([`registers`]).
pub const TOFF: u8 = 3;

/// Compute [`Registers`]. CHOPCONF.dedge is 0: [`apply`] and [`retune`] add
/// [`RegBus::dedge`].
pub fn registers(s: &Settings) -> Result<Registers, HostError> {
    if s.stall.is_some() || s.tpwmthrs.is_some() {
        return Err(HostError::Invalid(
            "TMC5160: sensorless homing (StallGuard) and TPWMTHRS are not built yet".into(),
        ));
    }
    if s.hold_delay > 15 || !(0.0..=1.0).contains(&s.hold_fraction) {
        return Err(HostError::Invalid(format!(
            "TMC5160: hold delay {} (0..=15) or hold fraction {} (0..=1)",
            s.hold_delay, s.hold_fraction
        )));
    }
    let run = current_setting(s.run_current, s.sense_ohm)?;
    let hold = CurrentSetting {
        globalscaler: run.globalscaler,
        cs: hold_cs(run.cs, s.hold_fraction),
    };
    let mut gconf = gconf::MULTISTEP_FILT;
    if s.chopper == Chopper::StealthChop {
        gconf |= gconf::EN_PWM_MODE;
    }
    let toff = s.toff.unwrap_or(TOFF);
    crate::tmc2209::check_toff(toff, 2)?;
    let chopconf = CHOP_BASE
        | u32::from(toff)
        | (mres(s.microsteps)? << 24)
        | (u32::from(s.interpolate) << 28);
    Ok(Registers {
        gconf,
        chopconf,
        globalscaler: run.globalscaler_reg(),
        ihold_irun: u32::from(hold.cs) | (u32::from(run.cs) << 8) | (u32::from(s.hold_delay) << 16),
        tpowerdown: u32::from(s.power_down),
        run_current: run.irms(s.sense_ohm),
        hold_current: hold.irms(s.sense_ohm),
    })
}

/// Decoded GSTAT (p. 33) and DRV_STATUS (p. 56).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// GSTAT raw.
    pub gstat: u32,
    /// DRV_STATUS raw.
    pub drv_status: u32,
}

impl Status {
    /// GSTAT.reset.
    pub fn reset(&self) -> bool {
        self.gstat & 1 != 0
    }
    /// DRV_STATUS.CS_ACTUAL (bits 20..16).
    pub fn cs_actual(&self) -> u8 {
        ((self.drv_status >> 16) & 0x1F) as u8
    }
    /// DRV_STATUS.stealth (b14).
    pub fn stealth(&self) -> bool {
        self.drv_status & (1 << 14) != 0
    }
    /// DRV_STATUS.stst (b31).
    pub fn standstill(&self) -> bool {
        self.drv_status & (1 << 31) != 0
    }
    /// Error unless the driver is fit to run: GSTAT drv_err, uv_cp;
    /// DRV_STATUS ot (b25), s2ga/s2gb (b27, b28), s2vsa/s2vsb (b12, b13).
    /// Warnings (otpw b26, open load b29/b30, the reset flag) do not fail.
    pub fn check(&self) -> Result<(), HostError> {
        let mut bad = Vec::new();
        let d = self.drv_status;
        for (hit, what) in [
            (self.gstat & 2 != 0, "drv_err"),
            (
                self.gstat & 4 != 0,
                "charge pump undervoltage (motor supply?)",
            ),
            (d & (1 << 25) != 0, "overtemperature"),
            (d & (0b11 << 27) != 0, "short to ground"),
            (d & (0b11 << 12) != 0, "short to supply"),
        ] {
            if hit {
                bad.push(what);
            }
        }
        if bad.is_empty() {
            Ok(())
        } else {
            Err(HostError::DriverCheck(format!(
                "TMC5160 status: {} (GSTAT {:#x}, DRV_STATUS {:#010x})",
                bad.join(", "),
                self.gstat,
                self.drv_status
            )))
        }
    }
}

/// Read GSTAT and DRV_STATUS.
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
    /// GSTAT.reset was set before this configuration.
    pub was_reset: bool,
    /// Status after the writes.
    pub status: Status,
}

/// Configure a TMC5160 and verify. Every setting is validated before the
/// first bus transaction. Sequence: IOIN VERSION 0x30, GSTAT (reset
/// flag), writes in this order: GSTAT clear, IHOLD_IRUN, GLOBALSCALER,
/// TPOWERDOWN, CHOPCONF, GCONF (each mirror-checked by the device); GCONF
/// and CHOPCONF read back equal; GSTAT.reset clear and the status check.
///
/// Order: the motor is released (ENN off) for the whole setup (refused
/// otherwise by [`setup`], and the device keeps an unconfigured motor
/// released), so no intermediate current reaches the motor. IHOLD_IRUN
/// goes before GLOBALSCALER all the same: GLOBALSCALER resets to full
/// scale (p. 36), and with the scales written first the pair passes
/// through at most full scale x the new scales, never full scale x the
/// reset scales. CHOPCONF (TOFF > 0 enables the bridges' chopper, p. 52)
/// and GCONF (StealthChop, which wants to start at standstill, p. 32) last.
pub fn apply(bus: &mut impl RegBus, s: &Settings) -> Result<Applied, HostError> {
    let mut r = registers(s)?;
    r.chopconf |= bus.dedge();
    let version = (bus.read(reg::IOIN)? >> 24) as u8;
    if version != VERSION {
        return Err(HostError::DriverCheck(format!(
            "IOIN VERSION {version:#04x}, expected {VERSION:#04x} (TMC5160)"
        )));
    }
    let was_reset = bus.read(reg::GSTAT)? & 1 != 0;
    for (a, v) in [
        (reg::GSTAT, 0b111),
        (reg::IHOLD_IRUN, r.ihold_irun),
        (reg::GLOBALSCALER, r.globalscaler),
        (reg::TPOWERDOWN, r.tpowerdown),
        (reg::CHOPCONF, r.chopconf),
        (reg::GCONF, r.gconf),
    ] {
        bus.write(a, v)?;
    }
    for (a, v) in [(reg::GCONF, r.gconf), (reg::CHOPCONF, r.chopconf)] {
        let got = bus.read(a)?;
        if got != v {
            return Err(HostError::DriverCheck(format!(
                "TMC5160 register {a:#04x} reads {got:#010x}, wrote {v:#010x}"
            )));
        }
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
        status: st,
    })
}

/// Configure `motor`'s TMC5160 and mark it configured on the device:
/// refused before any bus traffic when the motor is enabled or moving;
/// marked unconfigured; [`apply`]; then "configuration done". On any
/// failure the motor stays unconfigured, whatever an earlier session left:
/// the device keeps it released and refuses to enable it.
pub fn setup<L: BlockingLink>(
    client: &mut crate::Client<L>,
    motor: u8,
    s: &Settings,
) -> Result<Applied, HostError>
where
    L::Error: std::fmt::Debug,
{
    registers(s)?;
    crate::tmc2209::ensure_idle(client, motor)?;
    // `for_setup` marks a motor configured by an earlier session
    // unconfigured before the first register access (a read here, which
    // never clears the flag on the device).
    let a = apply(
        &mut MotorBus::for_setup(client, motor, kiseki_proto::DriverKind::Tmc5160)?,
        s,
    )?;
    client.set_driver_configured(motor, true)?;
    Ok(a)
}

/// Change the chopper register of a TMC5160 set up with `from` to `to`'s
/// value. Only CHOPCONF's TOFF may differ between the two; any other
/// difference (current, chopper mode, microsteps) is refused before any
/// bus traffic: the TMC5160 has no current or chopper retune yet.
/// Sequence: status (GSTAT.reset clear, else "set it up again";
/// [`Status::check`]); CHOPCONF must read `from`'s value (else "not in
/// the expected state", nothing written); the write (mirror-checked by the
/// device); CHOPCONF read back equal; status again. Returns `to`'s
/// registers. A failure after the write is `written`: the caller must not
/// keep the motor energised on it ([`retune_motor`] releases it).
pub fn retune(
    bus: &mut impl RegBus,
    from: &Settings,
    to: &Settings,
) -> Result<Registers, crate::tmc2209::RetuneError> {
    use crate::tmc2209::RetuneError;
    let e = RetuneError::early;
    let mut fr = registers(from).map_err(e)?;
    let mut tr = registers(to).map_err(e)?;
    fr.chopconf |= bus.dedge();
    tr.chopconf |= bus.dedge();
    const TOFF_MASK: u32 = 0xF;
    if (fr.chopconf ^ tr.chopconf) & !TOFF_MASK != 0
        || (fr.gconf, fr.globalscaler, fr.ihold_irun, fr.tpowerdown)
            != (tr.gconf, tr.globalscaler, tr.ihold_irun, tr.tpowerdown)
    {
        return Err(e(HostError::Invalid(
            "TMC5160: only CHOPCONF.TOFF can be changed on a set-up driver (no current or chopper retune yet)".into(),
        )));
    }
    let st = status(bus).map_err(e)?;
    if st.reset() {
        return Err(e(HostError::DriverCheck(format!(
            "driver reset since configuration (GSTAT {:#x}): set it up again",
            st.gstat
        ))));
    }
    st.check().map_err(e)?;
    let now = bus.read(reg::CHOPCONF).map_err(e)?;
    if now != fr.chopconf {
        return Err(e(HostError::DriverCheck(format!(
            "driver not in the expected state: CHOPCONF {now:#010x} (expected {:#010x})",
            fr.chopconf
        ))));
    }
    let l = RetuneError::late;
    bus.write(reg::CHOPCONF, tr.chopconf).map_err(l)?;
    let got = bus.read(reg::CHOPCONF).map_err(l)?;
    if got != tr.chopconf {
        return Err(l(HostError::DriverCheck(format!(
            "TMC5160 CHOPCONF reads {got:#010x}, wrote {:#010x}",
            tr.chopconf
        ))));
    }
    let st = status(bus).map_err(l)?;
    if st.reset() {
        return Err(l(HostError::DriverCheck(
            "GSTAT.reset set after the CHOPCONF write: the driver reset".into(),
        )));
    }
    st.check().map_err(l)?;
    Ok(tr)
}

/// [`retune`] `motor`'s TMC5160 without releasing it (the device takes a
/// CHOPCONF write on an enabled motor at standstill): refused before
/// touching the bus while the motor moves; "configured" sent again if the
/// device no longer reports it afterwards (a released motor: the write
/// counted as a new configuration). A failure after the write marks the
/// motor unconfigured (the device releases it), as
/// [`crate::tmc2209::retune_motor`] does.
pub fn retune_motor<L: BlockingLink>(
    client: &mut crate::Client<L>,
    motor: u8,
    from: &Settings,
    to: &Settings,
) -> Result<Registers, crate::tmc2209::RetuneError>
where
    L::Error: std::fmt::Debug,
{
    use crate::tmc2209::RetuneError;
    let e = RetuneError::early;
    let p = client
        .motor_position(motor)
        .map_err(e)?
        .map_err(|x| e(HostError::Invalid(format!("motor {motor}: {x:?}"))))?;
    if p.moving {
        return Err(e(HostError::DriverCheck(format!(
            "motor {motor} is moving"
        ))));
    }
    let r = MotorBus::of_kind(client, motor, kiseki_proto::DriverKind::Tmc5160)
        .map_err(e)
        .and_then(|mut bus| retune(&mut bus, from, to))
        .and_then(|r| {
            let l = RetuneError::late;
            let configured = client
                .driver_info(motor)
                .map_err(l)?
                .is_some_and(|i| i.configured);
            if !configured {
                client.set_driver_configured(motor, true).map_err(l)?;
            }
            Ok(r)
        });
    match r {
        Err(err) if err.written => Err(crate::tmc2209::release_after(client, motor, err)),
        r => r,
    }
}

/// Read and check `motor`'s status; a set GSTAT.reset marks the motor
/// unconfigured on the device (which releases it), as for the TMC2209.
pub fn check_status<L: BlockingLink>(
    client: &mut crate::Client<L>,
    motor: u8,
) -> Result<Status, HostError>
where
    L::Error: std::fmt::Debug,
{
    let st = status(&mut MotorBus::of_kind(
        client,
        motor,
        kiseki_proto::DriverKind::Tmc5160,
    )?)?;
    if st.reset() {
        client.set_driver_configured(motor, false)?;
        return Err(HostError::DriverCheck(format!(
            "motor {motor}: the TMC5160 was reset (motor supply cycled?): its configuration is lost; it is released and must be set up again"
        )));
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn current_rule() {
        // p. 74 table: 0.075 Ohm -> 3.1 A RMS at CS 31, full scale.
        let full = full_scale(0.075);
        assert!((full - 3.064).abs() < 0.001, "{full}");
        let c = current_setting(full, 0.075).unwrap();
        // Full scale is written as 256, never 0 (p. 36 allows both).
        assert_eq!((c.globalscaler, c.cs, c.globalscaler_reg()), (256, 31, 256));
        let mut s = Settings::new(0.075, full);
        s.microsteps = 16;
        assert_eq!(registers(&s).unwrap().globalscaler, 256);
        // 1.5 A: IRUN 31, GLOBALSCALER floor(1.5/3.064*256) = 125.
        let c = current_setting(1.5, 0.075).unwrap();
        assert_eq!((c.globalscaler, c.cs), (125, 31));
        assert!(c.irms(0.075) <= 1.5 && c.irms(0.075) > 1.48);
        // Below 1/8 of full scale IRUN comes down.
        let c = current_setting(0.3, 0.075).unwrap();
        assert!(c.cs < 31 && c.globalscaler >= 32, "{c:?}");
        assert!(c.irms(0.075) <= 0.3 && c.irms(0.075) > 0.28);
        // Never above the request, over a sweep.
        for i in 2..=300 {
            let a = f64::from(i) * 0.01;
            let c = current_setting(a, 0.075).unwrap();
            assert!(c.irms(0.075) <= a + 1e-12 && c.globalscaler >= 32, "{a}");
            assert!(c.irms(0.075) > a * 0.95, "{a}: {c:?}");
        }
        assert!(current_setting(3.2, 0.075).is_err());
        assert!(current_setting(0.001, 0.075).is_err());
        assert!(current_setting(f64::NAN, 0.075).is_err());
    }

    fn settings() -> Settings {
        let mut s = Settings::new(0.075, 1.5);
        s.microsteps = 16;
        s
    }

    #[test]
    fn register_values() {
        let r = registers(&settings()).unwrap();
        assert_eq!(r.globalscaler, 125);
        assert_eq!((r.ihold_irun >> 8) & 0x1F, 31);
        // MRES 16 microsteps = 4 (p. 51), intpol, TOFF 3 / HSTRT 4 /
        // HEND 1 / TBL 2 (p. 116 example 0x000100C3).
        assert_eq!(r.chopconf & 0x0001_FFFF, 0x0001_00C3);
        assert_eq!((r.chopconf >> 24) & 0xF, 4);
        let mut s = settings();
        s.chopper = Chopper::SpreadCycle;
        assert_eq!(registers(&s).unwrap().gconf & gconf::EN_PWM_MODE, 0);
        s.chopper = Chopper::StealthChop;
        assert_ne!(registers(&s).unwrap().gconf & gconf::EN_PWM_MODE, 0);
        s.stall = Some(crate::tmc2209::Stall {
            tcoolthrs: 1,
            sgthrs: 1,
        });
        assert!(registers(&s).is_err());
    }

    /// A register file: reads of write-only registers return 0.
    struct Fake {
        regs: HashMap<u8, u32>,
        writes: Vec<(u8, u32)>,
        reset_sticks: bool,
    }
    impl RegBus for Fake {
        fn read(&mut self, reg: u8) -> Result<u32, HostError> {
            Ok(match reg {
                reg::IOIN => u32::from(VERSION) << 24,
                reg::GLOBALSCALER | reg::IHOLD_IRUN | reg::TPOWERDOWN => 0,
                r => self.regs.get(&r).copied().unwrap_or(0),
            })
        }
        fn write(&mut self, reg: u8, value: u32) -> Result<(), HostError> {
            self.writes.push((reg, value));
            if reg == reg::GSTAT {
                let g = self.regs.entry(reg).or_insert(0);
                *g &= !value;
                if self.reset_sticks {
                    *g |= 1;
                }
            } else {
                self.regs.insert(reg, value);
            }
            Ok(())
        }
    }

    #[test]
    fn apply_order_and_checks() {
        let mut f = Fake {
            regs: HashMap::from([(reg::GSTAT, 1)]),
            writes: Vec::new(),
            reset_sticks: false,
        };
        let a = apply(&mut f, &settings()).unwrap();
        assert!(a.was_reset);
        let order: Vec<u8> = f.writes.iter().map(|w| w.0).collect();
        assert_eq!(
            order,
            [
                reg::GSTAT,
                reg::IHOLD_IRUN,
                reg::GLOBALSCALER,
                reg::TPOWERDOWN,
                reg::CHOPCONF,
                reg::GCONF
            ]
        );
        // A reset that does not clear: refused.
        let mut f = Fake {
            regs: HashMap::new(),
            writes: Vec::new(),
            reset_sticks: true,
        };
        assert!(apply(&mut f, &settings()).is_err());
        // Status errors with the TMC5160's bit positions.
        for bit in [25, 27, 28, 12, 13] {
            assert!(
                Status {
                    gstat: 0,
                    drv_status: 1 << bit
                }
                .check()
                .is_err()
            );
        }
        for bit in [26, 29, 30, 31, 14] {
            assert!(
                Status {
                    gstat: 0,
                    drv_status: 1 << bit
                }
                .check()
                .is_ok()
            );
        }
    }

    /// `Settings::toff` replaces TOFF 3 and nothing else; 16 is refused.
    #[test]
    fn toff_override() {
        let base = registers(&settings()).unwrap();
        for t in 0..=15u8 {
            let s = Settings {
                toff: Some(t),
                ..settings()
            };
            let r = registers(&s).unwrap();
            assert_eq!(r.chopconf & 0xF, u32::from(t));
            assert_eq!(r.chopconf & !0xF, base.chopconf & !0xF);
            assert_eq!((r.gconf, r.ihold_irun), (base.gconf, base.ihold_irun));
        }
        let s = Settings {
            toff: Some(16),
            ..settings()
        };
        assert!(registers(&s).is_err());
    }

    /// The TOFF retune: one CHOPCONF write with the other fields kept,
    /// verified; refused before any write when anything else differs, when
    /// the driver was reset, or when CHOPCONF is not what `from` predicts.
    #[test]
    fn retune_writes_only_chopconf_toff() {
        let from = settings();
        let to = Settings {
            toff: Some(0),
            ..settings()
        };
        let fresh = || {
            let mut f = Fake {
                regs: HashMap::new(),
                writes: Vec::new(),
                reset_sticks: false,
            };
            apply(&mut f, &from).unwrap();
            f.writes.clear();
            f
        };
        let mut f = fresh();
        let r = retune(&mut f, &from, &to).unwrap();
        assert_eq!(f.writes, [(reg::CHOPCONF, r.chopconf)]);
        assert_eq!(
            r.chopconf,
            registers(&from).unwrap().chopconf & !0xF,
            "TOFF 0, every other field kept"
        );
        // And back.
        let r = retune(&mut f, &to, &from).unwrap();
        assert_eq!(r.chopconf & 0xF, 3);
        // A driver at its reset value (TOFF 0 by itself) is not `from`.
        let mut f = fresh();
        f.regs.insert(reg::GSTAT, 1);
        let e = retune(&mut f, &from, &to).unwrap_err();
        assert!(!e.written && e.error.to_string().contains("reset"), "{e:?}");
        let mut f = fresh();
        f.regs.insert(reg::CHOPCONF, 0x1041_0150);
        let e = retune(&mut f, &from, &to).unwrap_err();
        assert!(!e.written, "{e:?}");
        assert!(f.writes.is_empty());
        // Anything but TOFF: refused before the bus.
        let mut f = fresh();
        for other in [
            Settings {
                run_current: 1.0,
                ..to
            },
            Settings {
                chopper: Chopper::SpreadCycle,
                ..to
            },
            Settings {
                microsteps: 32,
                ..to
            },
        ] {
            let e = retune(&mut f, &from, &other).unwrap_err();
            assert!(!e.written, "{e:?}");
        }
        assert!(f.writes.is_empty());
    }
}
