// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Simulated TMC2209 drivers on one single-wire UART bus.
//!
//! A register file per chip with the reset defaults and access rules of the
//! TMC2209 datasheet Rev. 1.08 chapter 5 (pp. 22-37), driven by the real
//! datagram codec (`kiseki_fw_core::tmc_uart`), so the host's register code
//! is exercised end to end. It models what host code can observe over the
//! bus; it does not model the motor.
//!
//! Modelled: write-only registers read back 0 (the datasheet does not say
//! what such a read returns; host code must not rely on it), `IFCNT` counts
//! accepted writes (wraps at 256), `GSTAT` is write-1-to-clear with `reset`
//! set after power-up, `IOIN` reports VERSION 0x21 and ENN, `DRV_STATUS`
//! reports standstill and `CS_ACTUAL` (IRUN when enabled, 0 when not).
//! Faults are injected per chip ([`TmcFault`]).
//!
//! StallGuard4 to DIAG ([`SimTmc2209::diag`]) is modelled at the level the
//! host can rely on (datasheet Rev. 1.09 section 11.2, p. 59; section 5.3,
//! p. 29): DIAG signals a stall only with the driver enabled, in
//! StealthChop (`GCONF.en_SpreadCycle` = 0), with `SGTHRS` > 0 and
//! `TCOOLTHRS >= TSTEP > TPWMTHRS`; the caller says whether the motor is
//! blocked (at an axis end) and gives its TSTEP ([`tstep_of`], computed
//! here from the step rate, independent of the host's code). [`StallFault`]
//! injects "never stalls" and "stalls at once".
//!
//! `SG_RESULT` (0x41, Rev. 1.09 p. 29) is a minimal model for the tuning
//! helper, not a motor: updated on every [`SimTmc2209::diag`] call while
//! the motor moves enabled in StealthChop (the chip updates it every full
//! step, p. 59) and held otherwise. Running free it is
//! [`sg_free`] of the full-step rate and IRUN (rises with speed, falls with
//! current, at most 510); blocked (or with `StallsImmediately`) 0, which is
//! below every `2 x SGTHRS`, as the DIAG model stalls. It does not drive
//! DIAG, which keeps following `blocked` alone. A driver error ([`DriverFlag`], injected to fire once the
//! motor moves) sets its GSTAT/DRV_STATUS bits and drives DIAG high, as
//! DIAG shows errors too (Rev. 1.09 fig. 15.1, p. 69).
//!
//! `MSCNT` follows the STEP pulses ([`mscnt_after`]), enabled or not, from
//! 0 at power-up; [`SimTmcBus::set_mscnt`] puts it where a chip that kept
//! its supply would be. With `intpol` it is behind by all but one 1/256 step of
//! the last pulse until `DRV_STATUS.stst` is set, 2^20 clocks after it: the
//! worst that MicroPlyer's spreading of a pulse over the next step interval
//! can do ([`Pulses`]). Not modelled: the MS1/MS2
//! pins as the resolution (`GCONF.mstep_reg_select` 0), `GCONF.shaft`, and
//! `MSCURACT` (reads 0).

use kiseki_fw_core::tmc_uart::{self, Request};
use kiseki_proto::{DriverError, DriverKind};
use std::time::{Duration, Instant};

/// Register addresses (datasheet section 5, p. 22 onwards).
pub mod reg {
    /// GCONF.
    pub const GCONF: u8 = 0x00;
    /// GSTAT.
    pub const GSTAT: u8 = 0x01;
    /// IFCNT.
    pub const IFCNT: u8 = 0x02;
    /// SLAVECONF.
    pub const SLAVECONF: u8 = 0x03;
    /// OTP_READ.
    pub const OTP_READ: u8 = 0x05;
    /// IOIN.
    pub const IOIN: u8 = 0x06;
    /// IHOLD_IRUN.
    pub const IHOLD_IRUN: u8 = 0x10;
    /// TPOWERDOWN.
    pub const TPOWERDOWN: u8 = 0x11;
    /// TSTEP.
    pub const TSTEP: u8 = 0x12;
    /// TPWMTHRS.
    pub const TPWMTHRS: u8 = 0x13;
    /// TCOOLTHRS.
    pub const TCOOLTHRS: u8 = 0x14;
    /// SGTHRS.
    pub const SGTHRS: u8 = 0x40;
    /// SG_RESULT.
    pub const SG_RESULT: u8 = 0x41;
    /// MSCNT.
    pub const MSCNT: u8 = 0x6A;
    /// MSCURACT.
    pub const MSCURACT: u8 = 0x6B;
    /// CHOPCONF.
    pub const CHOPCONF: u8 = 0x6C;
    /// DRV_STATUS.
    pub const DRV_STATUS: u8 = 0x6F;
    /// PWMCONF.
    pub const PWMCONF: u8 = 0x70;
}

/// Injectable bus faults of one simulated chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TmcFault {
    /// Behaves.
    #[default]
    None,
    /// No motor supply: the chip's logic is off (it runs from the internal
    /// regulator fed by VS, datasheet p. 10), so it never answers or counts.
    Unpowered,
    /// Accepts writes but never sends a read reply.
    NoReply,
    /// Read replies carry a wrong CRC.
    BadCrc,
    /// Read replies carry a wrong master address byte (valid CRC).
    WrongAddress,
    /// The bytes read back by the master differ from those sent
    /// (collision) on every transaction to this chip.
    BadEcho,
    /// Write datagrams are lost on the wire (the chip neither applies nor
    /// counts them); reads work. What `IFCNT` checking is for.
    DropWrites,
}

/// Injected StallGuard behaviour of one simulated chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StallFault {
    /// DIAG follows the blocked motor (when the register conditions hold).
    #[default]
    None,
    /// DIAG never signals a stall (threshold far too low, jumper missing).
    NeverStalls,
    /// DIAG signals a stall whenever the register conditions hold, blocked
    /// or not (threshold far too high).
    StallsImmediately,
}

/// Largest TSTEP (standstill reading, Rev. 1.09 p. 28).
pub const TSTEP_STANDSTILL: u32 = (1 << 20) - 1;

/// Simulated chip clock: the internal oscillator's typical 12.0 MHz (Rev.
/// 1.09 p. 77).
pub const FCLK_HZ: f64 = 12.0e6;

/// TSTEP of a motor stepping `microsteps_per_s` microsteps per second at
/// `mres` microsteps per full step: the time between 1/256 microsteps in
/// clock cycles (Rev. 1.09 p. 28): one microstep is 256 / `mres` 1/256
/// steps, so TSTEP = fCLK x `mres` / (256 x rate). Standstill for a zero
/// rate; at least 1.
pub fn tstep_of(microsteps_per_s: f64, mres: u32) -> u32 {
    let r = microsteps_per_s.abs();
    if !(r.is_finite() && r > 0.0) || mres == 0 {
        return TSTEP_STANDSTILL;
    }
    let t = FCLK_HZ * f64::from(mres) / (256.0 * r);
    t.round().clamp(1.0, f64::from(TSTEP_STANDSTILL)) as u32
}

/// A driver error the chip can latch (Rev. 1.09 pp. 24, 37).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverFlag {
    /// Overtemperature shutdown: DRV_STATUS.ot, GSTAT.drv_err.
    Overtemperature,
    /// Short to ground on phase A: DRV_STATUS.s2ga, GSTAT.drv_err.
    ShortToGround,
    /// Charge pump undervoltage: GSTAT.uv_cp.
    ChargePump,
    /// A reset (supply dip): registers at defaults, GSTAT.reset.
    Reset,
}

/// One simulated chip.
#[derive(Debug, Clone)]
pub struct SimTmc2209 {
    /// Bus address (MS1/MS2).
    pub address: u8,
    /// Which driver bus of the board the chip is on (0 for the first).
    pub bus: u8,
    /// Injected fault.
    pub fault: TmcFault,
    /// ENN driven active (from the device's enable).
    pub enabled: bool,
    regs: [u32; 128],
    ifcnt: u8,
    /// Every accepted write, in order (register, value).
    pub writes: Vec<(u8, u32)>,
    /// Injected StallGuard behaviour.
    pub stall_fault: StallFault,
    /// TSTEP the chip reports (set by whoever models the motor;
    /// standstill by default).
    pub tstep: u32,
    /// Driver error to raise the first time [`SimTmc2209::diag`] sees the
    /// motor enabled and moving (mid-approach); taken when it fires.
    pub error_when_moving: Option<DriverFlag>,
    /// Bus fault to switch to the first time DIAG reports a stall (to fail
    /// the register traffic that follows the homing approach).
    pub fault_after_stall: Option<TmcFault>,
    /// Lose (neither apply nor count) the next write datagram that arrives
    /// once [`Self::writes`] holds this many writes; one-shot.
    pub lose_write_at: Option<usize>,
    /// A latched driver error: DIAG high while enabled.
    error_latched: bool,
    /// DRV_STATUS error bits of the latched error.
    drv_error_bits: u32,
    /// SG_RESULT as last updated.
    sg_result: u32,
    pulses: Pulses,
}

/// Simulated free-running SG_RESULT at `full_steps_per_s` and current
/// scale `irun`: `full_steps_per_s x 16 / (irun + 1)`, rounded, at most
/// 510 (the register's range, Rev. 1.09 p. 58). 200 full steps/s (1 rev/s)
/// at IRUN 15 reads 200.
pub fn sg_free(full_steps_per_s: f64, irun: u32) -> u32 {
    let v = full_steps_per_s.abs() * 16.0 / f64::from(irun.min(31) + 1);
    if !v.is_finite() {
        return 0;
    }
    v.round().clamp(0.0, 510.0) as u32
}

/// The microstep counter `mscnt` after `up` STEP pulses with DIR low (less
/// than 0: with DIR high) at the resolution of `chopconf` (MRES, bits
/// 27..24): each is 256 / microsteps, modulo 1024. A counter between two
/// positions of the resolution goes to the nearest one first. Full, half and
/// quarter steps have their positions half a step off zero: 128 + 256 n,
/// 64 + 128 n, 32 + 64 n (TMC2209 Rev. 1.09 section 13.2, p. 64; TMC5160
/// Rev. 1.17 section 15.2, p. 95).
pub(crate) fn mscnt_after(mscnt: u32, chopconf: u32, up: i64) -> u32 {
    // MRES 0 = 256 microsteps ... 8 = full step.
    let width = 1i64 << ((chopconf >> 24) & 0xF).min(8);
    let first = if width >= 64 { width / 2 } else { 0 };
    let at = (i64::from(mscnt) - first + width / 2).div_euclid(width) * width + first;
    (at + up * width).rem_euclid(1024) as u32
}

/// The STEP pulses a chip has seen, as far as time matters: its standstill
/// flag, and how far MicroPlyer's interpolation may be behind (TMC2209 Rev.
/// 1.09 p. 65, TMC5160 Rev. 1.17 p. 96).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Pulses {
    /// The last pulse, and the 1/256 steps still to come right after it.
    last: Option<(Instant, i64)>,
    /// When the register read under way takes place.
    pub now: Option<Instant>,
    /// [`SimTmcBus::never_stands`].
    pub never_stands: bool,
}

impl Pulses {
    /// `up` pulses at `at` with the resolution and `intpol` of `chopconf`.
    pub fn stepped(&mut self, chopconf: u32, up: i64, at: Instant) {
        let width = 1i64 << ((chopconf >> 24) & 0xF).min(8);
        let behind = if chopconf & (1 << 28) != 0 {
            up.signum() * (width - 1)
        } else {
            0
        };
        self.last = Some((at, behind));
    }

    fn behind(&self) -> Option<i64> {
        let (at, behind) = self.last?;
        let stands = Duration::from_secs_f64(f64::from(1 << 20) / FCLK_HZ);
        (self.never_stands || self.now?.saturating_duration_since(at) < stands).then_some(behind)
    }

    /// `DRV_STATUS.stst` (bit 31).
    pub fn stst(&self) -> u32 {
        u32::from(self.behind().is_none()) << 31
    }

    /// What a read of MSCNT gives when the pulses add up to `mscnt`.
    pub fn mscnt(&self, mscnt: u32) -> u32 {
        (i64::from(mscnt) - self.behind().unwrap_or(0)).rem_euclid(1024) as u32
    }
}

/// Is `reg` readable? (R, RW and R+WC registers in the register map.)
fn readable(r: u8) -> bool {
    matches!(
        r,
        0x00..=0x02 | 0x05..=0x07 | 0x12 | 0x41 | 0x6A..=0x6C | 0x6F..=0x72
    )
}

impl SimTmc2209 {
    /// A chip at `address`, just powered up.
    pub fn new(address: u8) -> Self {
        let mut regs = [0u32; 128];
        // GCONF: I_scale_analog = 1, multistep_filt = 1 (p. 23); OTP bits 0.
        regs[usize::from(reg::GCONF)] = 0x0000_0101;
        // GSTAT.reset after power-up (p. 24).
        regs[usize::from(reg::GSTAT)] = 0x1;
        // IHOLD_IRUN: IRUN 31, IHOLD 16 / IHOLDDELAY 1 (OTP 0, p. 26/28).
        regs[usize::from(reg::IHOLD_IRUN)] = (1 << 16) | (31 << 8) | 16;
        regs[usize::from(reg::TPOWERDOWN)] = 20;
        regs[usize::from(reg::CHOPCONF)] = 0x1000_0053;
        regs[usize::from(reg::PWMCONF)] = 0xC10D_0024;
        Self {
            address,
            bus: 0,
            fault: TmcFault::None,
            enabled: false,
            regs,
            ifcnt: 0,
            writes: Vec::new(),
            stall_fault: StallFault::None,
            tstep: TSTEP_STANDSTILL,
            error_when_moving: None,
            fault_after_stall: None,
            lose_write_at: None,
            error_latched: false,
            drv_error_bits: 0,
            sg_result: 0,
            pulses: Pulses::default(),
        }
    }

    /// Program the OTP memory (`OTP_READ`, Rev. 1.09 p. 26); only the
    /// read-back is modelled, not the reset defaults it implies.
    pub fn set_otp(&mut self, otp_read: u32) {
        self.regs[usize::from(reg::OTP_READ)] = otp_read & 0x00FF_FFFF;
    }

    /// Latch driver error `f` now.
    pub fn raise(&mut self, f: DriverFlag) {
        if f == DriverFlag::Reset {
            self.power_cycle();
        }
        let (gstat, drv) = match f {
            DriverFlag::Overtemperature => (0b010, 1 << 1),
            DriverFlag::ShortToGround => (0b010, 1 << 2),
            DriverFlag::ChargePump => (0b100, 0),
            DriverFlag::Reset => (0b001, 0),
        };
        self.regs[usize::from(reg::GSTAT)] |= gstat;
        self.drv_error_bits |= drv;
        self.error_latched = true;
    }

    /// Raw register content (whatever was last written, or the default).
    pub fn raw(&self, r: u8) -> u32 {
        self.regs.get(usize::from(r)).copied().unwrap_or(0)
    }

    /// Set register `r` behind the host's back (no IFCNT count, no write
    /// record): models a register the host did not restore.
    pub fn set_raw(&mut self, r: u8, v: u32) {
        if let Some(x) = self.regs.get_mut(usize::from(r)) {
            *x = v;
        }
    }

    /// `up` STEP pulses at `at` with DIR low, less than 0: with DIR high.
    pub fn stepped(&mut self, up: i64, at: Instant) {
        if self.fault != TmcFault::Unpowered {
            self.pulses.stepped(self.raw(reg::CHOPCONF), up, at);
            self.regs[usize::from(reg::MSCNT)] =
                mscnt_after(self.raw(reg::MSCNT), self.raw(reg::CHOPCONF), up);
        }
    }

    /// IFCNT.
    pub fn ifcnt(&self) -> u8 {
        self.ifcnt
    }

    /// Power cycle: registers back to defaults (as after VM returns).
    pub fn power_cycle(&mut self) {
        let keep = (self.address, self.fault, self.enabled, self.bus);
        let otp = self.raw(reg::OTP_READ);
        let sf = (
            self.stall_fault,
            self.error_when_moving,
            self.fault_after_stall,
        );
        *self = Self::new(keep.0);
        (
            self.stall_fault,
            self.error_when_moving,
            self.fault_after_stall,
        ) = sf;
        self.set_otp(otp);
        self.bus = keep.3;
        self.fault = keep.1;
        self.enabled = keep.2;
    }

    /// Whether StallGuard is armed to DIAG now: enabled, powered,
    /// StealthChop, SGTHRS > 0 and TCOOLTHRS >= `tstep` > TPWMTHRS
    /// (Rev. 1.09 pp. 29, 59).
    pub fn stall_armed(&self, tstep: u32) -> bool {
        self.enabled
            && self.fault != TmcFault::Unpowered
            && self.raw(reg::GCONF) & (1 << 2) == 0
            && self.raw(reg::SGTHRS) & 0xFF != 0
            && tstep <= self.raw(reg::TCOOLTHRS)
            && tstep > self.raw(reg::TPWMTHRS)
    }

    /// DIAG level: a latched driver error while enabled, else StallGuard
    /// (`blocked` = the motor is held at an axis end, `tstep` = its step
    /// interval in TSTEP units). Fires the injected
    /// [`SimTmc2209::error_when_moving`] and
    /// [`SimTmc2209::fault_after_stall`].
    pub fn diag(&mut self, blocked: bool, tstep: u32) -> bool {
        if self.enabled
            && self.fault != TmcFault::Unpowered
            && tstep < TSTEP_STANDSTILL
            && let Some(f) = self.error_when_moving.take()
        {
            self.raise(f);
        }
        self.update_sg(blocked, tstep);
        if self.error_latched && self.enabled {
            return true;
        }
        if !self.stall_armed(tstep) {
            return false;
        }
        let stall = match self.stall_fault {
            StallFault::None => blocked,
            StallFault::NeverStalls => false,
            StallFault::StallsImmediately => true,
        };
        if stall && let Some(f) = self.fault_after_stall.take() {
            self.fault = f;
        }
        stall
    }

    /// SG_RESULT update: only while moving enabled in StealthChop
    /// (StallGuard4 is StealthChop only, Rev. 1.09 p. 58), else held.
    fn update_sg(&mut self, blocked: bool, tstep: u32) {
        if !self.enabled
            || self.fault == TmcFault::Unpowered
            || self.raw(reg::GCONF) & (1 << 2) != 0
            || tstep >= TSTEP_STANDSTILL
            || tstep == 0
        {
            return;
        }
        let stall = match self.stall_fault {
            StallFault::None => blocked,
            StallFault::NeverStalls => false,
            StallFault::StallsImmediately => true,
        };
        self.sg_result = if stall {
            0
        } else {
            // TSTEP = fCLK / f256STEP (p. 28): full steps/s = fCLK / (256 TSTEP).
            let fs = FCLK_HZ / (256.0 * f64::from(tstep));
            sg_free(fs, (self.raw(reg::IHOLD_IRUN) >> 8) & 0x1F)
        };
    }

    /// `DRV_STATUS.CS_ACTUAL` as a read would report it: IRUN while the
    /// driver is enabled, 0 when not. A current scale, not a current: the
    /// current also depends on `CHOPCONF.vsense` and the sense resistor.
    pub fn cs_actual(&self) -> u8 {
        ((self.read(reg::DRV_STATUS) >> 16) & 0x1F) as u8
    }

    fn read(&self, r: u8) -> u32 {
        if !readable(r) {
            return 0;
        }
        match r {
            reg::IFCNT => u32::from(self.ifcnt),
            reg::TSTEP => self.tstep,
            reg::SG_RESULT => self.sg_result,
            reg::MSCNT => self.pulses.mscnt(self.raw(r)),
            // VERSION 0x21 (p. 25), ENN (bit 0: 1 = disabled), others 0.
            reg::IOIN => (0x21 << 24) | u32::from(!self.enabled),
            reg::DRV_STATUS => {
                let irun = (self.raw(reg::IHOLD_IRUN) >> 8) & 0x1F;
                let cs = if self.enabled { irun } else { 0 };
                let stealth = self.raw(reg::GCONF) & (1 << 2) == 0;
                self.pulses.stst() | (u32::from(stealth) << 30) | (cs << 16) | self.drv_error_bits
            }
            _ => self.raw(r),
        }
    }

    fn write(&mut self, r: u8, v: u32) {
        self.ifcnt = self.ifcnt.wrapping_add(1);
        self.writes.push((r, v));
        match r {
            reg::GSTAT => {
                let g = self.raw(reg::GSTAT) & !(v & 0x7);
                self.regs[usize::from(reg::GSTAT)] = g;
            }
            reg::IFCNT
            | reg::OTP_READ
            | reg::IOIN
            | reg::MSCNT
            | reg::MSCURACT
            | reg::DRV_STATUS => {}
            _ => {
                if let Some(x) = self.regs.get_mut(usize::from(r)) {
                    *x = v;
                }
            }
        }
    }

    /// Handle one master datagram seen on the bus; the read reply, if this
    /// chip sends one.
    fn on_datagram(&mut self, bytes: &[u8]) -> Option<[u8; tmc_uart::REPLY_LEN]> {
        if self.fault == TmcFault::Unpowered {
            return None;
        }
        match tmc_uart::parse_request(bytes)? {
            Request::Write {
                address,
                reg,
                value,
            } if address == self.address => {
                if self.lose_write_at == Some(self.writes.len()) {
                    self.lose_write_at = None;
                } else if self.fault != TmcFault::DropWrites {
                    self.write(reg, value);
                }
                None
            }
            Request::Read { address, reg } if address == self.address => {
                let mut r = tmc_uart::build_reply(reg, self.read(reg));
                match self.fault {
                    TmcFault::NoReply => return None,
                    TmcFault::BadCrc => r[7] ^= 0x01,
                    TmcFault::WrongAddress => {
                        r[1] = self.address;
                        r[7] = tmc_uart::crc8(&r[..7]);
                    }
                    _ => {}
                }
                Some(r)
            }
            _ => None,
        }
    }
}

/// All simulated chips on the bus.
#[derive(Debug, Clone)]
pub struct SimTmcBus {
    /// Chips; chip `i` drives motor `i` at address `i`.
    pub chips: Vec<SimTmc2209>,
    /// Transactions run.
    pub transactions: u64,
    /// Simulated TMC5160 per motor (`None`: no SPI driver there), on the
    /// device's SPI bus ([`crate::SimTmc5160`]).
    pub spi: Vec<Option<crate::SimTmc5160>>,
    /// No chip ever reports standstill (`DRV_STATUS.stst`).
    pub never_stands: bool,
}

impl SimTmcBus {
    /// `n` chips at addresses 0..n.
    pub fn new(n: usize) -> Self {
        Self {
            chips: (0..n).map(|i| SimTmc2209::new(i as u8)).collect(),
            transactions: 0,
            spi: Vec::new(),
            never_stands: false,
        }
    }

    /// Chip `i` drives motor `i`: `(bus, address)` per motor; `None` is a
    /// motor without a driver bus (a placeholder chip nobody addresses).
    pub fn for_motors(motors: &[Option<(u8, u8)>]) -> Self {
        Self {
            chips: motors
                .iter()
                .map(|m| {
                    let (bus, address) = m.unwrap_or((u8::MAX, u8::MAX));
                    let mut c = SimTmc2209::new(address);
                    c.bus = bus;
                    c
                })
                .collect(),
            transactions: 0,
            spi: Vec::new(),
            never_stands: false,
        }
    }

    /// STEP pulses of `motor`, as [`SimTmc2209::stepped`] counts them, on
    /// whichever chip it has.
    pub fn stepped(&mut self, motor: usize, up: i64, at: Instant) {
        if let Some(Some(c)) = self.spi.get_mut(motor) {
            c.stepped(up, at);
        }
        if let Some(c) = self.chips.get_mut(motor) {
            c.stepped(up, at);
        }
    }

    /// Put `motor`'s microstep counter at `counts`, on whichever chip it
    /// has: pulses it saw before the simulation. A power cycle ends it.
    pub fn set_mscnt(&mut self, motor: usize, counts: u16) {
        let counts = u32::from(counts % 1024);
        if let Some(Some(c)) = self.spi.get_mut(motor) {
            c.set_mscnt(counts);
        }
        if let Some(c) = self.chips.get_mut(motor) {
            c.set_raw(reg::MSCNT, counts);
        }
    }

    /// `motor`'s microstep counter as the pulses add up to it (no
    /// interpolation behind them) and what a pulse adds, both in 1/1024 of
    /// an electrical cycle, of its chip of `kind`.
    pub(crate) fn counter(&self, motor: usize, kind: DriverKind) -> Option<(f64, f64)> {
        let (mscnt, chopconf) = match kind {
            DriverKind::Tmc5160 => {
                let c = self.spi.get(motor)?.as_ref()?;
                (c.raw(reg::MSCNT), c.raw(reg::CHOPCONF))
            }
            DriverKind::Tmc2209 => {
                let c = self.chips.get(motor)?;
                (c.raw(reg::MSCNT), c.raw(reg::CHOPCONF))
            }
        };
        let width = 1u32 << ((chopconf >> 24) & 0xF).min(8);
        Some((f64::from(mscnt), f64::from(width)))
    }

    /// The register traffic from here on takes place at `now` (never told:
    /// every motor stands still).
    pub fn at(&mut self, now: Instant) {
        for c in &mut self.chips {
            c.pulses.now = Some(now);
            c.pulses.never_stands = self.never_stands;
        }
        for c in self.spi.iter_mut().flatten() {
            c.pulses.now = Some(now);
            c.pulses.never_stands = self.never_stands;
        }
    }

    /// [`SimTmcBus::transact_on`] bus 0.
    pub fn transact(&mut self, address: u8, op: tmc_uart::Op) -> Result<u32, DriverError> {
        self.transact_on(0, address, op)
    }

    /// Run one master transaction on driver bus `bus`, as the firmware
    /// does: send the datagram, compare the echo, collect the reply for a
    /// read, validate it. Only chips on that bus see it.
    pub fn transact_on(
        &mut self,
        bus: u8,
        address: u8,
        op: tmc_uart::Op,
    ) -> Result<u32, DriverError> {
        self.transactions += 1;
        let d = tmc_uart::build(address, op)?;
        let bad_echo = self
            .chips
            .iter()
            .any(|c| c.bus == bus && c.address == address && c.fault == TmcFault::BadEcho);
        let mut echo = d.bytes().to_vec();
        if bad_echo && let Some(b) = echo.first_mut() {
            *b ^= 0xFF;
        }
        tmc_uart::check_echo(d.bytes(), &echo)?;
        // Every chip sees the datagram; at most the addressed one answers.
        let mut reply = None;
        for c in self.chips.iter_mut().filter(|c| c.bus == bus) {
            if let Some(r) = c.on_datagram(d.bytes()) {
                reply = Some(r);
            }
        }
        match op {
            tmc_uart::Op::Write { value, .. } => Ok(value),
            tmc_uart::Op::Read { reg } => match reply {
                Some(r) => tmc_uart::parse_reply(reg, &r),
                None => Err(DriverError::NoReply),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmc_uart::Op;

    #[test]
    fn mscnt_follows_the_steps() {
        let chop = |microsteps: u32| (8 - microsteps.trailing_zeros()) << 24;
        assert_eq!(mscnt_after(0, chop(16), 5), 80, "16 units a step");
        assert_eq!(mscnt_after(80, chop(16), -6), 1008, "down through 0");
        assert_eq!(mscnt_after(1016, chop(32), 2), 8, "up through 1023");
        assert_eq!(mscnt_after(3, chop(256), 1), 4);
        assert_eq!(mscnt_after(128, chop(1), 5), 384, "full steps");
        assert_eq!(mscnt_after(384, chop(1), -2), 896);
        assert_eq!(mscnt_after(64, chop(2), 1), 192, "half steps");
        assert_eq!(mscnt_after(32, chop(4), -1), 992, "quarter steps");
        assert_eq!(mscnt_after(0, chop(16), 64 * 1_000_003), 0);
        // Coarser from between two positions: the nearest first.
        assert_eq!(mscnt_after(70, chop(4), 1), 160);
        assert_eq!(mscnt_after(1000, chop(4), 1), 32);
        assert_eq!(mscnt_after(70, chop(32), 1), 80);
        // Through the bus: read-only, back to 0 with the power, no count
        // without it.
        let mut b = SimTmcBus::new(1);
        let read = |b: &mut SimTmcBus| b.transact(0, Op::Read { reg: reg::MSCNT });
        let t = kiseki_time::World::new(1).now();
        b.stepped(0, 7, t);
        assert_eq!(read(&mut b), Ok(7), "256 microsteps after a reset");
        b.transact(
            0,
            Op::Write {
                reg: reg::MSCNT,
                value: 0,
            },
        )
        .unwrap();
        assert_eq!(read(&mut b), Ok(7));
        b.chips[0].power_cycle();
        b.chips[0].fault = TmcFault::Unpowered;
        b.stepped(0, 7, t);
        b.chips[0].fault = TmcFault::None;
        assert_eq!(read(&mut b), Ok(0));
        // Interpolated: behind until the chip says that it stands still.
        b.chips[0].set_raw(reg::CHOPCONF, chop(16) | 1 << 28);
        b.stepped(0, 3, t);
        for (ms, stst, mscnt) in [(1, 0, 33), (87, 0, 33), (88, 1, 48)] {
            b.at(t + Duration::from_millis(ms));
            let status = b.transact(0, Op::Read { reg: 0x6F }).unwrap();
            assert_eq!((status >> 31, read(&mut b)), (stst, Ok(mscnt)), "{ms}");
        }
    }

    #[test]
    fn defaults_ifcnt_and_faults() {
        let mut b = SimTmcBus::new(2);
        assert_eq!(b.transact(1, Op::Read { reg: reg::IOIN }), Ok(0x2100_0001));
        assert_eq!(
            b.transact(0, Op::Read { reg: reg::CHOPCONF }),
            Ok(0x1000_0053)
        );
        assert_eq!(b.transact(0, Op::Read { reg: reg::GSTAT }), Ok(1));
        b.transact(
            0,
            Op::Write {
                reg: reg::GSTAT,
                value: 7,
            },
        )
        .unwrap();
        assert_eq!(b.transact(0, Op::Read { reg: reg::GSTAT }), Ok(0));
        assert_eq!(b.transact(0, Op::Read { reg: reg::IFCNT }), Ok(1));
        assert_eq!(b.transact(1, Op::Read { reg: reg::IFCNT }), Ok(0));
        // Write-only reads 0.
        assert_eq!(
            b.transact(
                0,
                Op::Read {
                    reg: reg::IHOLD_IRUN
                }
            ),
            Ok(0)
        );
        // StallGuard conditions.
        let mut c = SimTmc2209::new(0);
        c.enabled = true;
        assert!(!c.diag(true, 100), "SGTHRS 0, TCOOLTHRS 0");
        c.write(reg::SGTHRS, 50);
        c.write(reg::TCOOLTHRS, 200);
        assert!(c.diag(true, 100) && !c.diag(false, 100));
        assert!(!c.diag(true, 201), "below the TCOOLTHRS velocity");
        assert!(!c.diag(true, TSTEP_STANDSTILL), "standstill");
        c.write(reg::TPWMTHRS, 100);
        assert!(!c.diag(true, 100), "TSTEP must exceed TPWMTHRS");
        c.write(reg::TPWMTHRS, 0);
        c.write(reg::GCONF, 1 << 2);
        assert!(!c.diag(true, 100), "SpreadCycle: no StallGuard4");
        c.write(reg::GCONF, 0);
        c.stall_fault = StallFault::NeverStalls;
        assert!(!c.diag(true, 100));
        c.stall_fault = StallFault::StallsImmediately;
        assert!(c.diag(false, 100) && !c.diag(false, 300));
        c.enabled = false;
        assert!(!c.diag(true, 100));
        // A driver error mid-move: latched, DIAG high whatever the gate.
        c.stall_fault = StallFault::None;
        c.enabled = true;
        c.error_when_moving = Some(DriverFlag::Overtemperature);
        assert!(!c.diag(false, TSTEP_STANDSTILL), "not before it moves");
        assert!(c.diag(false, 100_000), "fires once moving, below TCOOLTHRS");
        assert!(c.error_when_moving.is_none());
        assert_eq!(c.read(reg::GSTAT) & 0b010, 0b010);
        assert_eq!(c.read(reg::DRV_STATUS) & 0b10, 0b10);
        assert!(c.diag(false, TSTEP_STANDSTILL), "latched");
        let mut c = SimTmc2209::new(0);
        c.enabled = true;
        c.write(reg::SGTHRS, 50);
        c.write(reg::TCOOLTHRS, 200);
        c.fault_after_stall = Some(TmcFault::DropWrites);
        assert!(!c.diag(false, 100));
        assert_eq!(c.fault, TmcFault::None);
        assert!(c.diag(true, 100));
        assert_eq!(c.fault, TmcFault::DropWrites);
        // SG_RESULT: held at 0 until the motor moves in StealthChop; free
        // running from speed and IRUN; 0 when blocked; held at standstill.
        let mut c = SimTmc2209::new(0);
        c.enabled = true;
        c.write(reg::IHOLD_IRUN, 15 << 8);
        assert_eq!(c.read(reg::SG_RESULT), 0);
        // 200 full steps/s: TSTEP 12 MHz / (256 x 200) = 234.375.
        c.diag(false, 234);
        let sg = c.read(reg::SG_RESULT);
        assert!((199..=201).contains(&sg), "{sg}");
        assert_eq!(sg_free(200.0, 15), 200);
        assert_eq!(sg_free(200.0, 31), 100);
        assert_eq!(sg_free(1e6, 0), 510);
        c.diag(false, TSTEP_STANDSTILL);
        assert_eq!(c.read(reg::SG_RESULT), sg, "held at standstill");
        c.diag(true, 234);
        assert_eq!(c.read(reg::SG_RESULT), 0, "blocked");
        c.diag(false, 117);
        assert!(c.read(reg::SG_RESULT) > sg, "faster: higher");
        c.write(reg::GCONF, 1 << 2);
        let held = c.read(reg::SG_RESULT);
        c.diag(true, 234);
        assert_eq!(c.read(reg::SG_RESULT), held, "SpreadCycle: not updated");
        c.write(reg::GCONF, 0);
        c.stall_fault = StallFault::NeverStalls;
        c.diag(true, 234);
        assert_eq!(c.read(reg::SG_RESULT), sg, "never stalls");
        c.stall_fault = StallFault::StallsImmediately;
        c.diag(false, 234);
        assert_eq!(c.read(reg::SG_RESULT), 0, "stalls at once");
        // TSTEP from the step rate: 200 full steps at 1 rev/s, 16
        // microsteps: 3200 microsteps/s -> 12 MHz x 16 / (256 x 3200).
        assert_eq!(tstep_of(3200.0, 16), 234);
        assert_eq!(tstep_of(51_200.0, 256), 234);
        assert_eq!(tstep_of(0.0, 16), TSTEP_STANDSTILL);
        // Nobody at address 3.
        assert_eq!(
            b.transact(3, Op::Read { reg: 0 }),
            Err(DriverError::NoReply)
        );
        for (f, e) in [
            (TmcFault::Unpowered, DriverError::NoReply),
            (TmcFault::NoReply, DriverError::NoReply),
            (TmcFault::BadCrc, DriverError::BadCrc),
            (TmcFault::WrongAddress, DriverError::BadReply),
            (TmcFault::BadEcho, DriverError::BadEcho),
        ] {
            b.chips[1].fault = f;
            assert_eq!(b.transact(1, Op::Read { reg: reg::IOIN }), Err(e), "{f:?}");
        }
        // Unpowered chips do not count writes.
        b.chips[1].fault = TmcFault::Unpowered;
        b.transact(1, Op::Write { reg: 0, value: 0 }).unwrap();
        b.chips[1].fault = TmcFault::None;
        assert_eq!(b.transact(1, Op::Read { reg: reg::IFCNT }), Ok(0));
    }
}
