// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One register of a stepper's driver, read or written from outside
//! (`docs/host-architecture.md`, "Driver registers").
//!
//! What may be written is a list of what is allowed, not of what is
//! forbidden: a register is on it only when Kiseki never writes it, relies
//! on no value in it, and no value in it changes the current scale, the
//! chopper, the resolution, the enable, a protection or the chip's fuses,
//! or turns the motor. That leaves the microstep table of the TMC5160, and
//! nothing on the TMC2209 (its COOLCONF scales the current and must be 0
//! for StallGuard homing; its PWMCONF is the StealthChop chopper).
//!
//! The device takes a write to such a register only while the motor is
//! released, and then holds the driver unconfigured, as after any write. The
//! table is no part of the setup, so the write is followed by "configured"
//! again. So that a driver without its setup is never marked as having it,
//! the device must hold it configured before the write, and `GSTAT.reset`
//! must be clear before and after it.
//!
//! What a table does to the coil currents is the caller's business: they
//! stay within the run current at the peak, but the heat does not
//! (`docs/host-architecture.md`).
//!
//! An emergency stop waits for one request to the device at most: a pending
//! halt is looked for before each ([`Inner::register_halt`]).

use crate::machine::{Inner, lock};
use crate::{Machine, MachineError, State};
use kiseki_config::ModuleKind;
use kiseki_host::{tmc2209, tmc5160};
use std::time::Duration;

/// A register's value, with where the motor stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverRegister {
    /// The value read, or written.
    pub value: u32,
    /// The whole microsteps the motor stands at.
    pub usteps: i64,
    /// [`crate::MotorPosition::reference_epoch`], from the same moment.
    pub reference_epoch: u64,
}

/// Bits of MSLUTSTART that exist (TMC5160 datasheet Rev. 1.17 p. 47).
const MSLUTSTART_BITS: u32 = 0x00FF_00FF;

/// `DRV_STATUS.stst`, on both chips: 2^20 clocks without a STEP pulse
/// (TMC2209 Rev. 1.09 p. 37, TMC5160 Rev. 1.17 p. 56).
const STST: u32 = 1 << 31;

/// How long a read of the microstep position waits for [`STST`]: 2^20 clocks
/// are 87 ms at the chips' 12 MHz.
const STANDSTILL_WAIT: Duration = Duration::from_millis(300);
const STANDSTILL_POLL: Duration = Duration::from_millis(20);

impl Machine {
    /// Read register `reg` of stepper `stepper`'s TMC2209 or TMC5160, with
    /// nothing moving and nothing queued, in Configured or Ready. Changes
    /// nothing. Refused: a register that cannot be read.
    ///
    /// An interpolating driver spreads the last STEP pulse over the time to
    /// a next one, so its microstep position (MSCNT, MSCURACT) may still be
    /// on its way when the motion has ended: these two wait, without the
    /// machine lock, until the chip reports standstill, for at most
    /// [`STANDSTILL_WAIT`]; refused if it does not.
    pub fn read_driver_register(
        &self,
        stepper: &str,
        reg: u8,
    ) -> Result<DriverRegister, MachineError> {
        const OP: &str = "read a driver register";
        let clock = self.clock();
        let t0 = clock.now();
        loop {
            if let Some(r) = self.try_read_register(OP, stepper, reg)? {
                return Ok(r);
            }
            if clock.elapsed(t0) >= STANDSTILL_WAIT {
                return Err(refuse(
                    OP,
                    format!(
                        "the driver of `{stepper}` does not report standstill (DRV_STATUS.stst) \
                         {} ms after the motion: its microstep position may still change",
                        STANDSTILL_WAIT.as_millis()
                    ),
                ));
            }
            clock.sleep(STANDSTILL_POLL);
        }
    }

    /// [`Machine::read_driver_register`] once: `None` while the driver may
    /// still be on its way to the microstep asked for.
    fn try_read_register(
        &self,
        op: &'static str,
        stepper: &str,
        reg: u8,
    ) -> Result<Option<DriverRegister>, MachineError> {
        let mut g = lock(&self.inner);
        let (i, kind) = g.register_driver(op, stepper)?;
        let known = match kind {
            ModuleKind::Tmc5160 => tmc5160::reg::readable(reg),
            _ => tmc2209::reg::readable(reg),
        };
        if !known {
            return Err(refuse(
                op,
                format!("register {reg:#04x} of a {} cannot be read", chip(kind)),
            ));
        }
        self.registers_free(&g, op)?;
        if kind == ModuleKind::Tmc5160 {
            g.spi_chip_answers(op, i)?;
        }
        // The same addresses on both chips.
        if matches!(reg, tmc5160::reg::MSCNT | tmc5160::reg::MSCURACT)
            && g.register(op, i, tmc5160::reg::DRV_STATUS)? & STST == 0
        {
            return Ok(None);
        }
        let value = g.register(op, i, reg)?;
        Ok(Some(g.register_value(i, value)))
    }

    /// Write `value` to register `reg` of stepper `stepper`'s driver: only
    /// the microstep table of a TMC5160 (MSLUT, MSLUTSEL, MSLUTSTART), and
    /// only with the motors released (Configured). It stays in the chip
    /// until the chip loses its supply. A write that fails after it was
    /// sent faults the machine: the driver is set up again after a recover,
    /// but only the loss of its supply restores the table.
    pub fn write_driver_register(
        &self,
        stepper: &str,
        reg: u8,
        value: u32,
    ) -> Result<DriverRegister, MachineError> {
        const OP: &str = "write a driver register";
        let _busy = self.hold_busy();
        let mut g = lock(&self.inner);
        let (i, kind) = g.register_driver(OP, stepper)?;
        if kind != ModuleKind::Tmc5160 || !tmc5160::reg::microstep_table(reg) {
            return Err(refuse(
                OP,
                format!(
                    "register {reg:#04x} of a {} is not open to writes (only the microstep table \
                     of a TMC5160 is, {:#04x} to {:#04x}: the others are Kiseki's own or unsafe)",
                    chip(kind),
                    tmc5160::reg::MSLUT0,
                    tmc5160::reg::MSLUTSTART
                ),
            ));
        }
        if reg == tmc5160::reg::MSLUTSTART && value & !MSLUTSTART_BITS != 0 {
            return Err(refuse(
                OP,
                format!("MSLUTSTART {value:#010x}: only bits 7..0 and 23..16 exist"),
            ));
        }
        self.registers_free(&g, OP)?;
        if g.state == State::Ready {
            return Err(refuse(
                OP,
                "the motors are enabled; release them first (M84)".into(),
            ));
        }
        g.spi_chip_answers(OP, i)?;
        g.register_halt(OP)?;
        let (d, m) = (g.motors[i].device, g.motors[i].index);
        let info = g.devs[d].client.driver_info(m);
        let info = info.map_err(|source| MachineError::Device {
            device: g.dname(d),
            source,
        })?;
        if !info.is_some_and(|i| i.configured) {
            return Err(refuse(
                OP,
                format!("the driver of `{stepper}` is not set up; bring the machine up again"),
            ));
        }
        let gstat = g.register(OP, i, tmc5160::reg::GSTAT)?;
        if gstat & 1 != 0 {
            return Err(refuse(
                OP,
                format!("the driver of `{stepper}` was reset since its setup (GSTAT {gstat:#x})"),
            ));
        }
        g.register_halt(OP)?;
        if let Err(e) = g.write_table(OP, i, reg, value) {
            // Anything may be in the chip, and the device may hold the
            // driver configured: the recover counts it as not set up.
            g.drivers_stale = true;
            let msg = format!(
                "write of register {reg:#04x} of stepper `{stepper}`: {e}; its microstep table may \
                 be damaged, and a driver setup does not restore it: switch the motor supply off \
                 and on before the motors are enabled"
            );
            g.fault(msg.clone());
            return Err(MachineError::Faulted(msg));
        }
        Ok(g.register_value(i, value))
    }

    /// Nothing moves, and the machine is in a state that has its drivers.
    fn registers_free(&self, g: &Inner, op: &'static str) -> Result<(), MachineError> {
        if g.state != State::Configured {
            g.require_ready(op)?;
        } else if g.recording || g.streaming.is_some() {
            return Err(refuse(op, "an accelerometer recording is running".into()));
        }
        if let Some(why) = g.halt_gate.pending() {
            return Err(refuse(op, why));
        }
        self.refuse_if_moving(op)?;
        if g.engine.active() {
            return Err(refuse(op, "motion is running".into()));
        }
        Ok(())
    }
}

fn refuse(op: &str, why: String) -> MachineError {
    MachineError::Refused(format!("{op}: {why}"))
}

fn chip(kind: ModuleKind) -> &'static str {
    match kind {
        ModuleKind::Tmc5160 => "TMC5160",
        _ => "TMC2209",
    }
}

impl Inner {
    /// Before each request of a register call: a halt asked for meanwhile
    /// goes first.
    fn register_halt(&self, op: &str) -> Result<(), MachineError> {
        match self.halt_gate.pending() {
            Some(why) => Err(refuse(op, why)),
            None => Ok(()),
        }
    }

    /// Motor `i`'s driver register `reg`.
    fn register(&mut self, op: &str, i: usize, reg: u8) -> Result<u32, MachineError> {
        self.register_halt(op)?;
        let (d, m) = (self.motors[i].device, self.motors[i].index);
        let r = self.devs[d].client.read_driver_reg(m, reg);
        r.map_err(|source| MachineError::Device {
            device: self.dname(d),
            source,
        })
    }

    /// Motor `i`'s driver was not reset since its setup, as far as it can be
    /// asked: a chip that lost its supply has lost its microstep position
    /// with its registers. No answer is a no.
    pub(crate) fn driver_kept(&mut self, i: usize) -> bool {
        const OP: &str = "enable motors";
        match self.cfg.steppers[i].driver.as_ref().map(|d| d.kind) {
            Some(ModuleKind::Tmc5160) if self.spi_chip_answers(OP, i).is_err() => false,
            // The same address on both chips.
            Some(ModuleKind::Tmc2209 | ModuleKind::Tmc5160) => self
                .register(OP, i, tmc5160::reg::GSTAT)
                .is_ok_and(|v| v & 1 == 0),
            _ => true,
        }
    }

    /// Motor `i`'s TMC5160 is there: with the reply line held low every
    /// register reads 0, and a written 0 comes back as sent.
    fn spi_chip_answers(&mut self, op: &str, i: usize) -> Result<(), MachineError> {
        let ioin = self.register(op, i, tmc5160::reg::IOIN)?;
        if ioin >> 24 == u32::from(tmc5160::VERSION) {
            return Ok(());
        }
        Err(refuse(
            op,
            format!(
                "the driver of `{}` does not answer as a TMC5160 (IOIN {ioin:#010x})",
                self.motors[i].stepper
            ),
        ))
    }

    /// The write itself, and the driver marked as set up again.
    fn write_table(&mut self, op: &str, i: usize, reg: u8, value: u32) -> Result<(), String> {
        let (d, m) = (self.motors[i].device, self.motors[i].index);
        let text = |e: kiseki_host::HostError| e.to_string();
        self.devs[d]
            .client
            .write_driver_reg(m, reg, value)
            .map_err(text)?;
        let gstat = self
            .register(op, i, tmc5160::reg::GSTAT)
            .map_err(|e| e.to_string())?;
        if gstat & 1 != 0 {
            return Err(format!("the driver was reset meanwhile (GSTAT {gstat:#x})"));
        }
        self.register_halt(op).map_err(|e| e.to_string())?;
        let c = &mut self.devs[d].client;
        c.set_driver_configured(m, true).map(drop).map_err(text)
    }

    /// Stepper `name`'s motor and chip.
    fn register_driver(&self, op: &str, name: &str) -> Result<(usize, ModuleKind), MachineError> {
        let steppers = &self.cfg.steppers;
        let Some(i) = steppers.iter().position(|s| s.name == name) else {
            let names: Vec<&str> = steppers.iter().map(|s| s.name.as_str()).collect();
            return Err(refuse(
                op,
                format!("no stepper `{name}` (steppers: {})", names.join(", ")),
            ));
        };
        match steppers[i].driver.as_ref().map(|d| d.kind) {
            Some(k @ (ModuleKind::Tmc2209 | ModuleKind::Tmc5160)) => Ok((i, k)),
            _ => Err(refuse(
                op,
                format!("stepper `{name}` has no TMC2209 or TMC5160 with a register interface"),
            )),
        }
    }

    fn register_value(&mut self, motor: usize, value: u32) -> DriverRegister {
        self.note_unhomed();
        DriverRegister {
            value,
            usteps: self.motors[motor].usteps(),
            reference_epoch: self.refs.epoch(motor),
        }
    }
}
