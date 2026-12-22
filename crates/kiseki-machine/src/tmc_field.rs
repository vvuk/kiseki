// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `SET_TMC_FIELD`: one field of a stepper's TMC driver changed on the
//! running machine (docs/tmc2209.md "Changing one field").
//!
//! The only field is `CHOPCONF.TOFF`. TOFF 0 switches every bridge of the
//! driver off: the motor is unpowered while the machine keeps it enabled
//! and streams its steps as usual (a step generation test at speeds the
//! motor cannot follow). The value is kept per stepper ([`Inner::toff`])
//! and carried into every later write of the driver's settings (the
//! sensorless homing switch and restore); bring-up writes the config's
//! values and drops it. A recover writes no driver register, so it stays
//! there too, and the recover says so.
//!
//! Position: setting 0 keeps the homed axes homed (the steps still count;
//! the test must run). Going from 0 back to a value that powers the motor
//! unhomes every axis the stepper's position enters (both X and Y for a
//! CoreXY belt motor): the motor did not follow while it was off.
//!
//! A low-level debugging command (user decision): nothing else guards
//! the operations that rely on the motor moving (homing, probing, Z tilt,
//! `STALLGUARD_TUNE`), nor the other motors of an axis that stay powered;
//! the user guide says what not to run meanwhile.

use crate::kinematics::KinematicsModel;
use crate::machine::{Inner, Lost, driver_settings};
use crate::{Machine, MachineError, State};
use kiseki_config::{Axis, ModuleKind};
use kiseki_host::{tmc2209, tmc5160};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// A driver field `SET_TMC_FIELD` can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmcField {
    /// `CHOPCONF.TOFF`, 0..=15: the chopper off time; 0 switches every
    /// bridge off.
    Toff,
}

impl TmcField {
    /// Every field, in the order an error lists them.
    pub const ALL: &'static [TmcField] = &[TmcField::Toff];

    /// Its name as `FIELD=` takes it (lower case).
    pub fn name(self) -> &'static str {
        match self {
            TmcField::Toff => "toff",
        }
    }

    /// The field named `s` (any case).
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|f| f.name().eq_ignore_ascii_case(s))
    }

    /// The largest value.
    pub fn max(self) -> u32 {
        match self {
            TmcField::Toff => 15,
        }
    }

    /// The field names, comma-separated, for a message.
    pub fn names() -> String {
        Self::ALL
            .iter()
            .map(|f| f.name())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// What a [`Machine::set_tmc_field`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct TmcFieldSet {
    /// The stepper.
    pub stepper: String,
    /// The field.
    pub field: TmcField,
    /// The value now in the driver.
    pub value: u32,
    /// The value before.
    pub previous: u32,
    /// The axes the stepper's position enters (for a CoreXY belt motor X
    /// and Y).
    pub drives: Vec<Axis>,
    /// The axes this change unhomed (TOFF from 0 to a value that powers
    /// the motor), in X, Y, Z order.
    pub unhomed: Vec<Axis>,
}

impl TmcFieldSet {
    /// The motor is now unpowered (TOFF 0).
    pub fn unpowered(&self) -> bool {
        self.field == TmcField::Toff && self.value == 0
    }
}

impl Machine {
    /// Set `field` of stepper `stepper`'s TMC driver to `value`, after
    /// the queued moves have run (a flush point). In Ready or Configured,
    /// not while a resonance measurement or an accelerometer recording
    /// runs;
    /// the motor is not released and its axes stay homed, except that TOFF
    /// going from 0 to a non-zero value unhomes every axis the stepper
    /// drives ([`TmcFieldSet::unhomed`]). Refused, with nothing changed:
    /// an unknown stepper, one without a TMC2209 or TMC5160 Kiseki sets up,
    /// a value out of range or one the chip does not allow, a driver not in
    /// the state Kiseki left it in (reset since its setup). A failure after
    /// the register write releases the motor and faults the machine.
    pub fn set_tmc_field(
        &self,
        stepper: &str,
        field: TmcField,
        value: u32,
    ) -> Result<TmcFieldSet, MachineError> {
        let _busy = self.hold_busy();
        if value > field.max() {
            return Err(MachineError::Refused(format!(
                "SET_TMC_FIELD: {} is 0..={}, got {value}",
                field.name(),
                field.max()
            )));
        }
        self.wait_idle()?;
        let mut g = self.inner.lock();
        if g.state != State::Configured {
            g.require_ready("SET_TMC_FIELD")?;
        } else if g.recording || g.streaming.is_some() {
            // A recording runs at rest with the motors released too: as
            // in Ready, nothing changes under it.
            return Err(MachineError::Refused(
                "SET_TMC_FIELD: an accelerometer recording is running (it runs at rest; machine.abort ends it)".into(),
            ));
        }
        g.begin_op()?;
        match field {
            TmcField::Toff => g.set_toff(stepper, value),
        }
    }
}

impl Inner {
    fn set_toff(&mut self, stepper: &str, value: u32) -> Result<TmcFieldSet, MachineError> {
        let refuse = |m: String| MachineError::Refused(format!("SET_TMC_FIELD: {m}"));
        let cfg = self.cfg.clone();
        let Some(si) = cfg.steppers.iter().position(|s| s.name == stepper) else {
            let names: Vec<&str> = cfg.steppers.iter().map(|s| s.name.as_str()).collect();
            return Err(refuse(format!(
                "no stepper `{stepper}` (steppers: {})",
                names.join(", ")
            )));
        };
        let s = &cfg.steppers[si];
        let no_driver = || {
            refuse(format!(
                "stepper `{stepper}` has no TMC2209 or TMC5160 that Kiseki sets up over its register interface"
            ))
        };
        let kind = match s.driver.as_ref().map(|d| d.kind) {
            Some(k @ (ModuleKind::Tmc2209 | ModuleKind::Tmc5160)) => k,
            _ => return Err(no_driver()),
        };
        let Some(base) = driver_settings(&cfg, &self.kin, si, None, None) else {
            return Err(no_driver());
        };
        let default = match kind {
            ModuleKind::Tmc5160 => tmc5160::TOFF,
            _ => tmc2209::TOFF,
        };
        let value = u8::try_from(value).unwrap_or(u8::MAX);
        let from = tmc2209::Settings {
            toff: self.toff.get(si).copied().flatten(),
            ..base
        };
        let to = tmc2209::Settings {
            toff: Some(value),
            ..base
        };
        let old = from.toff.unwrap_or(default);
        // The TOFF/TBL rule, before any bus traffic.
        let check = match kind {
            ModuleKind::Tmc5160 => tmc5160::registers(&to).map(|_| ()),
            _ => tmc2209::registers(&to, 0).map(|_| ()),
        };
        check.map_err(|e| refuse(format!("stepper `{stepper}`: {e}")))?;
        if let Err(l) = self.service(&[]) {
            return Err(self.fault_lost(l));
        }
        let (d, m) = (s.motor.device, s.motor.index);
        let c = &mut self.devs[d].client;
        let r = match kind {
            ModuleKind::Tmc5160 => tmc5160::retune_motor(c, m, &from, &to).map(|_| ()),
            _ => tmc2209::retune_motor(c, m, &from, &to).map(|_| ()),
        };
        if let Err(e) = r {
            let msg = format!(
                "SET_TMC_FIELD: stepper `{stepper}`: TOFF {old} -> {value}: {}",
                e.error
            );
            if !e.written {
                return Err(MachineError::Refused(msg));
            }
            // The driver may be anywhere between the two values: its
            // position is lost, and its TOFF unknown until the next
            // bring-up writes the config's. `retune_motor` marked it
            // unconfigured on the device, but that mark can fail too, so
            // the drivers count as stale here: the recover releases every
            // motor and lands in Connected whatever the device says (as
            // after a failed homing switch). No value is kept for it.
            if let Some(t) = self.toff.get_mut(si) {
                *t = None;
            }
            self.drivers_stale = true;
            self.fault(msg.clone());
            return Err(MachineError::Faulted(msg));
        }
        if let Some(t) = self.toff.get_mut(si) {
            *t = (value != default).then_some(value);
        }
        let axes = self.kin.motor_axes(si);
        let drives: Vec<Axis> = Axis::ALL.into_iter().filter(|a| axes[a.index()]).collect();
        let mut unhomed = Vec::new();
        if old == 0 && value != 0 {
            self.reference_changed(
                crate::references::Which::One(si),
                crate::MotorChange::DriverSetup,
            );
            for &a in &drives {
                if self.homed[a.index()] {
                    self.homed[a.index()] = false;
                    unhomed.push(a);
                }
            }
        }
        // Powered again in StealthChop: the motor stands the settle time
        // (its standstill tuning) before anything moves it, as after an
        // enable.
        if value != 0 && value != old && base.chopper == tmc2209::Chopper::StealthChop {
            let settle = self.opts.settle;
            let clk = self.clock();
            let t0 = clk.now();
            while clk.elapsed(t0) < settle {
                clk.sleep(Duration::from_millis(20));
                // An abort (and so a halt) ends the wait, as in `enable`:
                // an emergency stop does not sit out the settle time.
                if self.abort.load(Ordering::SeqCst) {
                    let reason = self.abort_reason("aborted");
                    return Err(self.fault_lost(Lost {
                        device: None,
                        reason,
                    }));
                }
                if let Err(l) = self.service(&[]) {
                    return Err(self.fault_lost(l));
                }
            }
        }
        Ok(TmcFieldSet {
            stepper: stepper.to_string(),
            field: TmcField::Toff,
            value: u32::from(value),
            previous: u32::from(old),
            drives,
            unhomed,
        })
    }

    /// One line per stepper whose TOFF `SET_TMC_FIELD` set, for the
    /// warnings of a recover (which writes no driver register) that ends
    /// in Configured or Ready, where `SET_TMC_FIELD` can change it. A
    /// recover that ends in Connected says nothing: bring-up writes the
    /// config's values.
    pub(crate) fn toff_overrides_note(&self) -> Vec<String> {
        self.toff
            .iter()
            .zip(&self.cfg.steppers)
            .filter_map(|(t, s)| {
                let t = (*t)?;
                Some(format!(
                    "stepper `{}`: TOFF {t} set by SET_TMC_FIELD is still in its driver{}",
                    s.name,
                    if t == 0 {
                        ": its motor is unpowered (SET_TMC_FIELD ... VALUE=<1..15> powers it)"
                    } else {
                        ""
                    }
                ))
            })
            .collect()
    }
}
