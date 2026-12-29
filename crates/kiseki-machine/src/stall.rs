// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sensorless homing: a TMC2209's StallGuard4 DIAG output as the trigger
//! (`endstop stall="<stepper>" threshold=N`; docs/tmc2209.md "Sensorless
//! homing", docs/triggered-stops.md).
//!
//! Sequence (all register traffic while nothing is armed or moving: the
//! host's choice for reads, and the device refuses register writes on a
//! moving motor; no motor is released for any of it, ksk-k5sd):
//!
//! 0. Z with `xy-position` (X and Y homed, checked before any motion):
//!    right after the DIAG check of step 1 (a refusal, nothing moved),
//!    X/Y move there at the current Z, as on the switch path
//!    ([`Inner::move_to_homing_xy`]); steps 2 to 5 run at that point.
//! 1. DIAG must read inactive at standstill (StallGuard is gated off below
//!    the TCOOLTHRS velocity, so an active line is a driver error, wiring
//!    or polarity): otherwise a homing error, nothing moves.
//! 2. Stepper in `driver-mode "spreadcycle"`: switch that one driver to
//!    StealthChop (StallGuard4 works only in StealthChop) with the motor
//!    kept enabled, then let it stand the settle time (StealthChop's
//!    standstill tuning). With `current=A` every motor of the axis
//!    (CoreXY: A and B) gets that run current the same way; the threshold
//!    is tuned at it. Only the registers that differ are written, in an
//!    order that never raises a coil current above the higher of the two
//!    settings ([`kiseki_host::tmc2209::retune`]).
//! 3. One approach at the homing speed toward the end, the stop group
//!    covering every motor of the axis (CoreXY: A and B). DIAG is gated
//!    off by TCOOLTHRS until half the homing speed. A stall reported
//!    before the move reached its speed (still accelerating) is suspect:
//!    back off `2 x retract` and approach once more; again -> error
//!    (threshold too sensitive). No stall within the travel -> error.
//!    After the trigger the stall stepper's GSTAT/DRV_STATUS must be clean:
//!    DIAG also shows driver errors (Rev. 1.09 p. 69); one is a fault.
//! 4. Overshoot past the trigger must stay below two full steps of the
//!    stall motor (beyond that the rotor may have slipped a whole
//!    electrical cycle and the reference is not trustworthy) -> error.
//! 5. Retract to `position - retract` (still at the homing current: the
//!    early-stall back-off and the retract run before the restore), then
//!    step 2 in reverse (SpreadCycle, run current), again without a
//!    release. The restore runs on every exit after step 2, for every
//!    driver changed there. A failure of the change or the restore after
//!    a register write releases that motor (its driver may be left between
//!    two settings: `retune_motor` marks it unconfigured) and faults the
//!    machine, and recovery leaves it Connected (drivers set up again
//!    before any motor is energised); a failure before any write is a
//!    refusal.

use crate::MachineError;
use crate::homing::{Approach, HomingReport, TrigErr};
use crate::kinematics::KinematicsModel;
use crate::machine::{Inner, driver_settings};
use crate::planner;
use crate::references::{MotorChange, Which};
use kiseki_config::{Axis, Chopper, Direction};
use kiseki_host::HostError;
use kiseki_host::trigger::Outcome;
use kiseki_proto::TriggerCondition;

impl Inner {
    pub(crate) fn home_stall_run(
        &mut self,
        axis: Axis,
        moved: &mut bool,
    ) -> Result<HomingReport, MachineError> {
        let cfg = self.cfg.clone();
        let ac = cfg.axis(axis);
        let (Some(st), Some(h)) = (ac.stall.clone(), ac.homing.clone()) else {
            return Err(MachineError::Refused(format!(
                "homing {axis}: no sensorless homing configured"
            )));
        };
        let sname = cfg.steppers[st.stepper].name.clone();
        let (es, _, active) = self
            .endstop_state(axis)?
            .ok_or_else(|| MachineError::Homing {
                axis,
                msg: "no DIAG input".into(),
            })?;
        if active {
            let why = self.driver_status_text(st.stepper);
            return Err(MachineError::Refused(format!(
                "homing {axis}: the DIAG of stepper `{sname}` ({}) reads active at standstill; StallGuard cannot signal a stall there, so it is a driver error (DIAG also shows overtemperature, shorts and charge-pump undervoltage, TMC2209 datasheet Rev. 1.09 p. 69), a wiring or jumper fault{why}",
                es.name
            )));
        }
        // Z with `xy-position`: to the homing point first, as the switch
        // path does, so the drivers are set up (and Z approaches) there.
        self.move_to_homing_xy(axis, &h, moved)?;
        let label = format!("homing {axis}");
        self.with_stall_drive(axis, &st, &label, |me| {
            me.home_stall_inner(axis, &st, &h, es.device, es.index, moved)
        })
    }

    /// Refused unless the last driver setup ([`crate::Machine::configure`])
    /// wrote stall detection on (TCOOLTHRS not 0) for the stall stepper
    /// `si` ([`Inner::stall_detect`]). Without it the approach would run
    /// its whole length with DIAG off. Bring-up writes it off only for a
    /// stall stepper without a constant share along the axis, which config
    /// load refuses; the record, not the kinematics asked again, decides.
    pub(crate) fn stall_detection_on(&self, label: &str, si: usize) -> Result<(), MachineError> {
        if self.stall_detect.get(si).copied().unwrap_or(false) {
            return Ok(());
        }
        Err(MachineError::Refused(format!(
            "{label}: stall detection is off on stepper `{}` (its driver was set up with TCOOLTHRS 0: no constant share of the homing move at bring-up), so a stall could not stop the move",
            self.cfg.steppers.get(si).map_or("?", |s| s.name.as_str())
        )))
    }

    /// Run `run` with the drivers of `axis` set up as for its sensorless
    /// homing, and restore them afterwards on every exit (success, error,
    /// cancel, fault, link loss). `label` starts every message ("homing
    /// X"). Shared by homing and the StallGuard tuning helper, so both set
    /// up and restore the drivers the same way.
    pub(crate) fn with_stall_drive<T>(
        &mut self,
        axis: Axis,
        st: &kiseki_config::StallConfig,
        label: &str,
        run: impl FnOnce(&mut Self) -> Result<T, MachineError>,
    ) -> Result<T, MachineError> {
        // Before any driver is switched: the stall move needs detection on.
        self.stall_detection_on(label, st.stepper)?;
        let cfg = self.cfg.clone();
        // The drivers to set up: the DIAG stepper switched to StealthChop
        // if it prints in SpreadCycle, and with `current=` every motor of
        // the axis (CoreXY: A and B both drive the move and both hit the
        // end) at the homing current.
        let members = self.kin.axis_motors(axis).to_vec();
        let plan: Vec<(usize, bool)> = cfg
            .steppers
            .iter()
            .enumerate()
            .filter(|(si, _)| members.contains(si))
            .map(|(si, s)| {
                let switch = si == st.stepper
                    && s.driver
                        .as_ref()
                        .is_some_and(|d| d.chopper == Chopper::SpreadCycle);
                (si, switch)
            })
            .filter(|&(_, switch)| switch || st.current.is_some())
            .collect();
        let mut applied: Vec<(usize, bool)> = Vec::new();
        let mut setup_err = None;
        for &(si, switch) in &plan {
            let what = homing_what(
                switch.then_some("StealthChop"),
                st.current.map(|i| format!("the homing current {i} A")),
            );
            match self.set_homing_drive(
                si,
                (None, None),
                (switch.then_some(Chopper::StealthChop), st.current),
            ) {
                Ok(()) => applied.push((si, switch)),
                Err(e) => {
                    let msg = format!(
                        "{label}: setting stepper `{}` to {what} for StallGuard: {}",
                        cfg.steppers[si].name, e.msg
                    );
                    setup_err = Some((msg, e.touched));
                    break;
                }
            }
        }
        let r = match setup_err {
            None => run(self),
            Some((msg, false)) if matches!(self.state, crate::State::Faulted(_)) => {
                Err(MachineError::Faulted(msg))
            }
            Some((msg, false)) => Err(MachineError::Refused(msg)),
            Some((msg, true)) => {
                // The driver's registers may be partly rewritten: the
                // machine must not stay Ready with it half set up, the
                // other axis still marked homed.
                self.drivers_stale = true;
                self.fault(msg.clone());
                Err(MachineError::Faulted(msg))
            }
        };
        // Restore every driver set up above, on every exit (success, homing
        // error, cancel, fault, link loss): run current and chopper back.
        let mut failed = Vec::new();
        for &(si, switch) in applied.iter().rev() {
            let s = &cfg.steppers[si];
            let run = s.driver.as_ref().map(|d| d.run_current).unwrap_or(0.0);
            let what = homing_what(
                switch.then_some("SpreadCycle"),
                st.current.map(|_| format!("run current {run} A")),
            );
            if let Err(e) = self.set_homing_drive(
                si,
                (switch.then_some(Chopper::StealthChop), st.current),
                (switch.then_some(Chopper::SpreadCycle), None),
            ) {
                failed.push(format!(
                    "restoring {what} on stepper `{}` failed: {}",
                    s.name, e.msg
                ));
            }
        }
        if failed.is_empty() {
            // A halt or abort raised while the restore ran (it does not
            // look at the flag; the halt takes the lock once it is done):
            // the operation was cut into, so never report success. The
            // drivers are already back at their config.
            if r.is_ok() {
                self.abort_check(label)?;
            }
            return r;
        }
        // A driver may be left at the homing current (or in StealthChop):
        // fault, and make recovery set every driver up again before any
        // motor is energised.
        self.drivers_stale = true;
        let msg = format!(
            "{label}: {}; the drivers are set up again before the motors can be enabled (recover, then reload)",
            failed.join("; ")
        );
        self.fault(msg.clone());
        Err(MachineError::Faulted(match r {
            Ok(_) => msg,
            Err(first) => format!("{first}; then {msg}"),
        }))
    }

    fn home_stall_inner(
        &mut self,
        axis: Axis,
        st: &kiseki_config::StallConfig,
        h: &kiseki_config::HomingConfig,
        sensor: usize,
        input: u8,
        moved: &mut bool,
    ) -> Result<HomingReport, MachineError> {
        let ac = self.cfg.axis(axis).clone();
        let s = self.cfg.steppers[st.stepper].clone();
        self.homed[axis.index()] = false;
        let dir = if h.direction == Direction::Min {
            -1.0
        } else {
            1.0
        };
        let travel = (ac.max - ac.min) + 2.0 * h.retract + self.hopped_away(axis)?;
        let cond = TriggerCondition::Digital {
            input,
            level: true,
            min_ticks: 0,
        };
        // Distance over which the approach accelerates to its speed.
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(None, u, h.speed, Some(h.accel));
        let prof = planner::plan(travel, v, a).map_err(MachineError::Refused)?;
        let accel_dist = 0.5 * prof.accel * prof.ta * prof.ta;
        let full_step = s.rotation_distance / f64::from(s.full_steps.max(1));
        let mut backed_off = false;
        let mut clock_retries = 0;
        let approach: Approach = loop {
            let (rep, members) = match self.triggered(
                axis,
                dir * travel,
                h.speed,
                h.accel,
                sensor,
                cond,
                0.0,
            ) {
                Ok(r) => r,
                Err(TrigErr::Refused(e)) => return Err(e),
                Err(TrigErr::Host(HostError::ClockQuality { .. })) if clock_retries < 3 => {
                    clock_retries += 1;
                    continue;
                }
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    // The clock check runs before anything is armed or
                    // sent: nothing moved. A refusal, as on the
                    // switch-endstop path (`homing.rs` `approach`).
                    return Err(MachineError::Refused(format!(
                        "homing {axis}: clock model of device `{}` too poor ({uncertainty:?}, limit {:?}) after {clock_retries} retries; try again",
                        self.cfg.devices[device].name,
                        self.clock_limit(device)
                    )));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("triggered move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
            };
            // Also on `AlreadyTriggered` (nothing moved): on the safe side.
            *moved = true;
            for (r, &i) in rep.motors.iter().zip(&members) {
                self.motors[i].raw = r.final_position;
            }
            match &rep.outcome {
                Outcome::Triggered => {
                    // DIAG also shows driver errors (overtemperature,
                    // shorts, charge-pump undervoltage, a reset; Rev. 1.09
                    // fig. 15.1, p. 69): a stall only if the driver is clean.
                    // The move has stopped (stop group done): the
                    // status is read now.
                    if let Err(why) = self.stall_driver_clean(st.stepper) {
                        let msg = format!(
                            "the DIAG of stepper `{}` fired, but {why}: a driver error, not a stall; the axis is not homed",
                            s.name
                        );
                        self.fault(msg.clone());
                        return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                    }
                }
                Outcome::AlreadyTriggered => {
                    return Err(self.stall_err(axis, stall_already(&s.name, &rep)));
                }
                Outcome::NotTriggered if Self::ended_early(&rep) => {
                    return Err(self.halted_approach(&format!("homing {axis}"), &rep));
                }
                Outcome::NotTriggered => {
                    return Err(self.stall_err(
                        axis,
                        format!(
                            "no stall detected within {travel:.1} mm: SGTHRS {} too low (raise `threshold`), the DIAG jumper not fitted, or the homing direction is wrong",
                            st.threshold
                        ),
                    ));
                }
                Outcome::Fault(f) => {
                    let msg = format!("device fault {:?} on {:?} during homing", f.code, f.source);
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
                Outcome::StopUnconfirmed(_) | Outcome::StoppedAtDeadline => {
                    let msg = format!("stop not confirmed ({:?})", rep.outcome);
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
            }
            let ap = self.set_reference(
                axis,
                &rep,
                &members,
                h.position,
                h.speed,
                backed_off,
                clock_retries,
            )?;
            if ap.travel < accel_dist {
                // Reported while still accelerating: the axis started at
                // the end, or the threshold is too sensitive.
                if backed_off {
                    return Err(self.stall_err(
                        axis,
                        format!(
                            "stall reported after {:.2} mm, before the move reached its speed ({accel_dist:.2} mm), twice: SGTHRS {} too high (lower `threshold`) or the axis is obstructed",
                            ap.travel, st.threshold
                        ),
                    ));
                }
                backed_off = true;
                self.axis_move(axis, -dir * h.retract * 2.0, h.speed, h.accel)?;
                self.abort_point(axis)?;
                continue;
            }
            if ap.overshoot >= 2.0 * full_step {
                return Err(self.stall_err(
                    axis,
                    format!(
                        "the motors ran {:.3} mm past the stall (two full steps = {:.3} mm): the rotor may have slipped, the reference is not trustworthy; lower the homing speed or check the stop latency",
                        ap.overshoot,
                        2.0 * full_step
                    ),
                ));
            }
            break ap;
        };
        self.abort_point(axis)?;
        self.homed[axis.index()] = true;
        let homed = self.homed;
        self.retract_axis_to(axis, h.position - dir * h.retract, h.speed, h.accel, homed)?;
        Ok(HomingReport {
            axis,
            correction: approach.shift,
            approaches: vec![approach],
            eddy_probe: None,
            notes: Vec::new(),
        })
    }

    fn stall_err(&self, axis: Axis, msg: String) -> MachineError {
        MachineError::Homing {
            axis,
            msg: format!("sensorless: {msg}"),
        }
    }

    /// Ok when the TMC2209 of stepper `si` reports no error (GSTAT reset,
    /// drv_err, uv_cp; DRV_STATUS overtemperature, shorts); the reason
    /// otherwise, an unreadable status included.
    fn stall_driver_clean(&mut self, si: usize) -> Result<(), String> {
        let (d, m) = (
            self.cfg.steppers[si].motor.device,
            self.cfg.steppers[si].motor.index,
        );
        let c = &mut self.devs[d].client;
        let st = kiseki_host::tmc2209::MotorBus::new(c, m)
            .and_then(|mut b| kiseki_host::tmc2209::status(&mut b))
            .map_err(|e| format!("its driver status is unreadable ({e})"))?;
        if st.reset() {
            return Err(format!(
                "its driver reports a reset (GSTAT {:#x}): registers back at defaults, motor supply dip?",
                st.gstat
            ));
        }
        st.check().map_err(|e| format!("its {e}"))
    }

    /// ", driver status: ..." for an error message (empty if clean or
    /// unreadable).
    fn driver_status_text(&mut self, si: usize) -> String {
        let (d, m) = (
            self.cfg.steppers[si].motor.device,
            self.cfg.steppers[si].motor.index,
        );
        let c = &mut self.devs[d].client;
        match kiseki_host::tmc2209::MotorBus::new(c, m)
            .and_then(|mut b| kiseki_host::tmc2209::status(&mut b))
        {
            Ok(s) => match s.check() {
                Ok(()) => String::new(),
                Err(e) => format!("; {e}"),
            },
            Err(e) => format!("; driver status unreadable: {e}"),
        }
    }

    /// Change the driver of stepper `si` from the settings `from` to `to`
    /// (each a chopper and a run current overriding the config's, `None`:
    /// the config's; StallGuard settings included) with
    /// [`kiseki_host::tmc2209::retune_motor`]: only the registers that
    /// differ, in an order that never raises the coil current above the
    /// higher of the two settings, verified (IFCNT read after every write,
    /// IHOLD_IRUN included, the sequence stopped at the first lost one;
    /// GCONF and CHOPCONF read back; status clean). The motor is not
    /// released: the device accepts these writes on an enabled motor at
    /// standstill (user decision 2026-12-06); only a failure after a write
    /// releases it (`touched`: the driver may be between the two
    /// settings). When the
    /// driver ends in StealthChop with a change, the motor stands the
    /// settle time (StealthChop's standstill tuning, datasheet Rev. 1.09
    /// pp. 38, 45). Nothing is armed or moving here.
    pub(crate) fn set_homing_drive(
        &mut self,
        si: usize,
        from: (Option<Chopper>, Option<f64>),
        to: (Option<Chopper>, Option<f64>),
    ) -> Result<(), SwitchErr> {
        let early = |msg: String| SwitchErr {
            touched: false,
            msg,
        };
        let late = |msg: String| SwitchErr { touched: true, msg };
        let cfg = self.cfg.clone();
        let s = &cfg.steppers[si];
        let (d, m) = (s.motor.device, s.motor.index);
        // A `SET_TMC_FIELD` TOFF stays through the switch and the restore.
        let toff = self.toff.get(si).copied().flatten();
        let with_toff = |s: kiseki_host::tmc2209::Settings| kiseki_host::tmc2209::Settings {
            toff: toff.or(s.toff),
            ..s
        };
        let (Some(fs), Some(ts)) = (
            driver_settings(&cfg, &self.kin, si, from.0, from.1).map(with_toff),
            driver_settings(&cfg, &self.kin, si, to.0, to.1).map(with_toff),
        ) else {
            return Err(early("no TMC2209 register bus".into()));
        };
        self.service(&[])
            .map_err(|l| early(self.fault_lost(l).to_string()))?;
        let c = &mut self.devs[d].client;
        let r = kiseki_host::tmc2209::retune_motor(c, m, &fs, &ts).map_err(|e| SwitchErr {
            touched: e.written,
            msg: e.error.to_string(),
        })?;
        if r.settle {
            let settle = self.opts.settle;
            let clk = self.clock();
            let t0 = clk.now();
            while clk.elapsed(t0) < settle {
                clk.sleep(std::time::Duration::from_millis(20));
                self.service(&[])
                    .map_err(|l| late(self.fault_lost(l).to_string()))?;
            }
        }
        Ok(())
    }
}

/// "StealthChop and the homing current 0.4 A" for a message: the chopper
/// and the current, whichever are set.
/// Why an `AlreadyTriggered` StallGuard move did not move: the DIAG held at
/// arm time (no trigger tick), or fired after the arm but before the move
/// started (K-798).
fn stall_already(stepper: &str, rep: &kiseki_host::trigger::TriggeredReport) -> String {
    if rep.trigger_tick.is_some() {
        format!(
            "DIAG of stepper `{stepper}` fired after the stop was armed but before the move started (nothing moved): noise on the DIAG line or a driver error; see `driver status`"
        )
    } else {
        format!(
            "DIAG of stepper `{stepper}` was active when the stop was armed (at standstill): driver error or wiring; see `driver status`"
        )
    }
}

fn homing_what(chopper: Option<&str>, current: Option<String>) -> String {
    match (chopper, current) {
        (Some(c), Some(i)) => format!("{c} and {i}"),
        (Some(c), None) => c.to_string(),
        (None, Some(i)) => i,
        (None, None) => "its settings".to_string(),
    }
}

/// A failed [`Inner::set_homing_drive`].
pub(crate) struct SwitchErr {
    /// A register write was attempted (or the device was lost after the
    /// writes): the driver may be left between the two settings (a
    /// fault, not a refusal).
    pub touched: bool,
    /// What failed.
    pub msg: String,
}

/// Time between two SG_RESULT samples of the tuning helper (two register
/// reads each: TSTEP, then SG_RESULT).
pub(crate) const SG_SAMPLE_EVERY: std::time::Duration = std::time::Duration::from_millis(10);

/// Samples one tuning move must have room for at speed (the move must
/// hold the homing speed for this many sample intervals).
const SG_MIN_SAMPLES: u32 = 10;

/// Most samples one tuning move keeps.
const SG_SAMPLES_MAX: usize = 10_000;

/// A TSTEP read slower than this skips its SG_RESULT read: one sampler
/// pass then makes at most one slow read (a client timeout, 500 ms) plus
/// this, which with the 250 ms lifeline interval keeps the host's gap to
/// every device under the 1 s minimum host-loss timeout (the `IdleHook`
/// contract, `kiseki-host` `trigger.rs`). A healthy read takes a few ms on
/// either bus kind (a socket-line read about 1.8 ms on the device plus the
/// link round trip, docs/tmc2209.md "Socket lines"), far below this.
const SG_READ_SLOW: std::time::Duration = std::time::Duration::from_millis(50);

/// SG_RESULT reads during a triggered move, polled from its wait loop.
/// A sample counts only when the chip's own TSTEP (read just before) says
/// the motor turns at least at `1 / (1 + 1/8)` of the homing speed:
/// SG_RESULT is updated every full step and is unstable at low velocity
/// (Rev. 1.09 pp. 59-60), so the acceleration and the deceleration are
/// left out. The 1/8 margin covers the chip clock's spread (11.5..12.5
/// MHz, p. 77) and TSTEP's 1/16 hysteresis (p. 28).
pub(crate) struct SgSampler {
    device: usize,
    motor: u8,
    tstep_max: u32,
    last: Option<std::time::Instant>,
    /// SG_RESULT values read at speed.
    pub samples: Vec<u16>,
    /// Reads taken below speed (not counted).
    pub below_speed: usize,
    /// TSTEP reads slower than [`SG_READ_SLOW`] (SG_RESULT not read).
    pub slow: usize,
    /// The first failed read; sampling stops there (the move goes on).
    pub err: Option<HostError>,
}

impl SgSampler {
    fn new(device: usize, motor: u8, tstep_cruise: u32) -> Self {
        Self {
            device,
            motor,
            tstep_max: tstep_cruise.saturating_add(tstep_cruise / 8),
            last: None,
            samples: Vec::new(),
            below_speed: 0,
            slow: 0,
            err: None,
        }
    }
}

impl crate::homing::MoveSampler for SgSampler {
    /// Take one sample if [`SG_SAMPLE_EVERY`] has passed: TSTEP, then
    /// (at speed, and only if the TSTEP read took at most
    /// [`SG_READ_SLOW`]) SG_RESULT. Blocking register reads of a round
    /// trip each: the caller arms the trigger on the device that drives
    /// every motor of the move, so the stop is local and no host relay or
    /// keepalive of the move waits on this.
    fn poll(
        &mut self,
        devs: &mut [kiseki_host::trigger::Device<kiseki_host::relay::HubLink>],
        now: std::time::Instant,
    ) {
        if self.err.is_some() || self.samples.len() >= SG_SAMPLES_MAX {
            return;
        }
        if self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < SG_SAMPLE_EVERY)
        {
            return;
        }
        self.last = Some(now);
        let Some(d) = devs.get_mut(self.device) else {
            return;
        };
        let c = &mut d.client;
        let t0 = c.clock().now();
        let t = match c.read_driver_reg(self.motor, kiseki_host::tmc2209::reg::TSTEP) {
            Ok(t) => t,
            Err(e) => {
                self.err = Some(e);
                return;
            }
        };
        if c.clock().elapsed(t0) > SG_READ_SLOW {
            // A slow bus: skip the second read so one pass of the wait
            // loop stays bounded (the `IdleHook` contract).
            self.slow += 1;
            return;
        }
        if t > self.tstep_max {
            self.below_speed += 1;
            return;
        }
        match c.read_driver_reg(self.motor, kiseki_host::tmc2209::reg::SG_RESULT) {
            // 10 bits, 0..510 (Rev. 1.09 p. 29).
            Ok(sg) => self.samples.push((sg & 0x3FF) as u16),
            Err(e) => self.err = Some(e),
        }
    }
}

/// Result of the StallGuard tuning helper ([`crate::Machine::stall_tune`]).
#[derive(Debug, Clone)]
pub struct StallTuneReport {
    /// Axis.
    pub axis: Axis,
    /// The DIAG stepper whose SG_RESULT was read.
    pub stepper: String,
    /// Axis speed of the move (the homing speed within the limits), mm/s.
    pub speed: f64,
    /// Planned move, mm (signed, axis coordinates).
    pub distance: f64,
    /// Distance actually moved, mm (signed).
    pub moved: f64,
    /// SG_RESULT read at speed, in order.
    pub samples: Vec<u16>,
    /// Reads taken below speed (accelerating or decelerating), not in
    /// `samples`.
    pub below_speed: usize,
    /// Reads skipped because the bus answered slowly (a TSTEP read over
    /// 50 ms), not in `samples`.
    pub slow_reads: usize,
    /// DIAG fired and stopped the move (an axis end reached, or the
    /// configured threshold fires running free).
    pub stalled: bool,
    /// The configured `threshold` (SGTHRS) the move ran with.
    pub threshold: u8,
    /// Other axes unhomed by the helper: after a stall, the axes that
    /// share a motor with `axis` (CoreXY: Y for X, X for Y); empty
    /// otherwise.
    pub also_unhomed: Vec<Axis>,
}

impl StallTuneReport {
    /// Lowest SG_RESULT at speed.
    pub fn min(&self) -> Option<u16> {
        self.samples.iter().copied().min()
    }

    /// Highest SG_RESULT at speed.
    pub fn max(&self) -> Option<u16> {
        self.samples.iter().copied().max()
    }

    /// Mean SG_RESULT at speed.
    pub fn mean(&self) -> Option<f64> {
        (!self.samples.is_empty()).then(|| {
            self.samples.iter().map(|&v| f64::from(v)).sum::<f64>() / self.samples.len() as f64
        })
    }

    /// Largest threshold that does not fire at the lowest reading: DIAG
    /// fires at `SG_RESULT <= 2 x SGTHRS` (Rev. 1.09 p. 29), so SGTHRS
    /// must stay below `min / 2`. `None` without samples, at a lowest
    /// reading under 3, or when DIAG stopped the move (the readings then
    /// include the stall).
    pub fn limit(&self) -> Option<u8> {
        if self.stalled {
            return None;
        }
        let m = self.min()?;
        let l = (m.checked_sub(1)?) / 2;
        (l >= 1).then(|| l.min(255) as u8)
    }

    /// Suggested `threshold`: a quarter of the lowest reading, so DIAG
    /// fires at about half of it, a margin below the free-running band
    /// for the load a stall adds (the datasheet's tuning procedure,
    /// section 11.2, p. 59, then refines it on the machine). `None`
    /// without samples, at a lowest reading under 4, or when DIAG stopped
    /// the move.
    pub fn suggested(&self) -> Option<u8> {
        if self.stalled {
            return None;
        }
        let s = self.min()? / 4;
        (s >= 1).then(|| s.min(255) as u8)
    }
}

impl Inner {
    /// [`crate::Machine::stall_tune`] under the lock.
    pub(crate) fn stall_tune_run(
        &mut self,
        axis: Axis,
        distance: Option<f64>,
    ) -> Result<StallTuneReport, MachineError> {
        let label = format!("stallguard tune {axis}");
        let refuse = |m: String| MachineError::Refused(format!("{label}: {m}"));
        self.per_axis_homing(axis)?;
        let cfg = self.cfg.clone();
        let ac = cfg.axis(axis);
        let (Some(st), Some(h)) = (ac.stall.clone(), ac.homing.clone()) else {
            return Err(refuse(
                "the axis has no sensorless homing (`endstop stall=\"<stepper>\"`)".into(),
            ));
        };
        // A module on a socket line (Octopus, Manta) is sampled like a
        // driver on a shared bus: the device reads socket lines during
        // motion with the stop armed, and every write here (setup and
        // restore, `set_homing_drive`) runs with the motor idle (enabled
        // or not), which the device requires on both (docs/tmc2209.md
        // "Socket lines").
        let s = cfg.steppers[st.stepper].clone();
        let Some(es) = ac.endstop.clone() else {
            return Err(refuse("no DIAG input".into()));
        };
        let members = self.kin.axis_motors(axis).to_vec();
        if let Some(&i) = members
            .iter()
            .find(|&&i| self.motors[i].device != es.device)
        {
            return Err(refuse(format!(
                "a motor of the axis ({}) is on device `{}`, the DIAG on `{}`: the SG_RESULT reads would delay the host's stop relay; the helper needs every motor of the axis on the DIAG's device",
                cfg.steppers
                    .iter()
                    .find(|st| st.motor.device == self.motors[i].device
                        && st.motor.index == self.motors[i].index)
                    .map_or("?", |st| st.name.as_str()),
                cfg.devices[self.motors[i].device].name,
                cfg.devices[es.device].name
            )));
        }
        let dir = if h.direction == Direction::Min {
            -1.0
        } else {
            1.0
        };
        let span = ac.max - ac.min;
        let ai = axis.index();
        // An unhomed axis has no default: from an unknown position half the
        // axis can run into either end (or, for a Z that homes to max, the
        // nozzle into the bed) with only StallGuard as the stop.
        if distance.is_none() && !self.homed[ai] {
            return Err(refuse(format!(
                "{axis} is not homed, so there is no safe default move from an unknown position: place the carriage by hand well inside the travel and pass a short signed DISTANCE (mm) that stays clear of both ends"
            )));
        }
        // Default on a homed axis: away from the homing end, half the axis.
        let d = distance.unwrap_or(-dir * span / 2.0);
        if !d.is_finite() || d == 0.0 || d.abs() > span {
            return Err(refuse(format!(
                "DISTANCE={d}: must be a distance other than 0 of at most the axis length {span} mm"
            )));
        }
        if self.homed[ai] {
            let to = self
                .referenced_coord(axis)
                // The homing error's text without its "homing X:" (this
                // is no homing).
                .map_err(|e| {
                    refuse(match e {
                        MachineError::Homing { msg, .. } => msg,
                        e => e.to_string(),
                    })
                })?
                + d;
            if !(to >= ac.min && to <= ac.max) {
                return Err(refuse(format!(
                    "the move to {to:.2} leaves the axis limits {}..{}",
                    ac.min, ac.max
                )));
            }
        }
        let mut u = [0.0; 3];
        u[ai] = 1.0;
        let (v, a) = self.limits(None, u, h.speed, Some(h.accel));
        let prof = planner::plan(d.abs(), v, a).map_err(refuse)?;
        let hold = SG_SAMPLE_EVERY.as_secs_f64() * SG_MIN_SAMPLES as f64;
        if prof.tc < hold {
            return Err(refuse(format!(
                "{:.1} mm is too short to reach the homing speed {v} mm/s and hold it for {hold} s ({SG_MIN_SAMPLES} samples): at least {:.1} mm",
                d.abs(),
                prof.accel * prof.ta * prof.ta + v * hold
            )));
        }
        self.plan_triggered(axis, d, h.speed, h.accel)
            .map_err(refuse)?;
        let (_, _, active) = self
            .endstop_state(axis)?
            .ok_or_else(|| refuse("no DIAG input".into()))?;
        if active {
            let why = self.driver_status_text(st.stepper);
            return Err(refuse(format!(
                "the DIAG of stepper `{}` ({}) reads active at standstill: a driver error, a wiring or jumper fault{why}",
                s.name, es.name
            )));
        }
        // Motor speed of the DIAG stepper at the axis speed (CoreXY: A and
        // B both turn at the axis speed for a single-axis move, constant
        // shares +-1; only the DIAG stepper is sampled).
        let share = self.axis_share(st.stepper, axis).map_err(refuse)?.abs();
        let tstep = kiseki_host::tmc2209::tstep(v * share / s.rotation_distance, s.full_steps);
        let sampler = SgSampler::new(s.motor.device, s.motor.index, tstep);
        self.with_stall_drive(axis, &st, &label, |me| {
            me.stall_tune_inner(axis, &label, d, &h, &es, sampler, v, &st, &s.name)
        })
    }

    /// The other axes driven by a motor of `axis` (CoreXY: Y for X and X
    /// for Y; none on a cartesian printer).
    fn axes_sharing_motors(&self, axis: Axis) -> Vec<Axis> {
        let members = self.kin.axis_motors(axis);
        Axis::ALL
            .into_iter()
            .filter(|&b| b != axis && self.kin.axis_motors(b).iter().any(|i| members.contains(i)))
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn stall_tune_inner(
        &mut self,
        axis: Axis,
        label: &str,
        d: f64,
        h: &kiseki_config::HomingConfig,
        es: &kiseki_config::EndstopConfig,
        mut sampler: SgSampler,
        speed: f64,
        st: &kiseki_config::StallConfig,
        sname: &str,
    ) -> Result<StallTuneReport, MachineError> {
        let ai = axis.index();
        let cond = TriggerCondition::Digital {
            input: es.index,
            level: true,
            min_ticks: 0,
        };
        let was = self.homed[ai];
        // The axis's own coordinate (no toolhead position needed): only
        // the distance moved is reported.
        let (start, _) = self.homing_coord_here(axis)?;
        let mut clock_retries = 0;
        let rep = loop {
            // The move may end anywhere (DIAG, a fault): the axis is
            // unhomed from here on.
            self.homed[ai] = false;
            match self.triggered_sampled(
                axis,
                d,
                h.speed,
                h.accel,
                es.device,
                cond,
                0.0,
                Some(&mut sampler),
            ) {
                Ok((rep, members)) => {
                    for (r, &i) in rep.motors.iter().zip(&members) {
                        self.motors[i].raw = r.final_position;
                    }
                    break rep;
                }
                Err(TrigErr::Refused(e)) => {
                    self.homed[ai] = was;
                    return Err(e);
                }
                Err(TrigErr::Host(HostError::ClockQuality { .. })) if clock_retries < 3 => {
                    clock_retries += 1;
                }
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    // Checked before anything is armed or sent.
                    self.homed[ai] = was;
                    return Err(MachineError::Refused(format!(
                        "{label}: clock model of device `{}` too poor ({uncertainty:?}, limit {:?}) after {clock_retries} retries; try again",
                        self.cfg.devices[device].name,
                        self.clock_limit(device)
                    )));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("{label}: the move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        let stalled = match &rep.outcome {
            Outcome::Triggered => {
                // DIAG also shows driver errors (Rev. 1.09 fig. 15.1, p. 69).
                if let Err(why) = self.stall_driver_clean(st.stepper) {
                    let msg = format!(
                        "{label}: the DIAG of stepper `{sname}` fired, but {why}: a driver error"
                    );
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
                // The motors ran into the end until the stop. On a
                // kinematics where they also drive another axis (CoreXY),
                // what each one lost there moves that axis too, and the
                // helper does not check the overshoot past the stall as
                // homing does: that axis is unhomed as well. A move that
                // ends at its planned end keeps it homed (it moved the
                // other axis by nothing); an abort or a fault faults the
                // machine, which unhomes every axis (as for homing).
                for b in self.axes_sharing_motors(axis) {
                    self.homed[b.index()] = false;
                }
                true
            }
            Outcome::NotTriggered if Self::ended_early(&rep) => {
                return Err(self.halted_approach(label, &rep));
            }
            Outcome::NotTriggered => false,
            Outcome::AlreadyTriggered => {
                // The device refuses to start a move whose condition holds
                // at arm time, or the DIAG fired before the move started
                // (K-798): nothing moved, so a refusal, and the homed state
                // (with it the G-code layer's G92 offset) stays.
                self.homed[ai] = was;
                return Err(MachineError::Refused(format!(
                    "{label}: the {}",
                    stall_already(sname, &rep)
                )));
            }
            Outcome::Fault(f) => {
                let msg = format!("{label}: device fault {:?} on {:?}", f.code, f.source);
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
            Outcome::StopUnconfirmed(_) | Outcome::StoppedAtDeadline => {
                let msg = format!("{label}: stop not confirmed ({:?})", rep.outcome);
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
        };
        self.abort_check(label)?;
        // As a failed homing: also when the axis was not homed before.
        self.reference_changed(Which::Axis(axis), MotorChange::Unhomed);
        if let Some(e) = sampler.err.take() {
            return Err(MachineError::Device {
                device: self.cfg.devices[sampler.device].name.clone(),
                source: HostError::Invalid(format!(
                    "{label}: reading SG_RESULT of stepper `{sname}` failed after {} samples: {e}",
                    sampler.samples.len()
                )),
            });
        }
        Ok(StallTuneReport {
            axis,
            stepper: sname.to_string(),
            speed,
            distance: d,
            moved: self.homing_coord_here(axis)?.0 - start,
            samples: sampler.samples,
            below_speed: sampler.below_speed,
            slow_reads: sampler.slow,
            stalled,
            threshold: st.threshold,
            also_unhomed: if stalled {
                self.axes_sharing_motors(axis)
            } else {
                Vec::new()
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// K-798: an `AlreadyTriggered` with a trigger tick fired after the
    /// arm; without one the DIAG held at arm time.
    #[test]
    fn already_triggered_wording_tells_arm_time_from_after_the_arm() {
        let mut r = kiseki_host::trigger::TriggeredReport {
            outcome: Outcome::AlreadyTriggered,
            trigger_tick: None,
            motors: Vec::new(),
            stops: Vec::new(),
            unreachable: Vec::new(),
            recovered: Vec::new(),
            lost_arming: Vec::new(),
            unanswered: Vec::new(),
            reference_uncertainty: None,
            late_steps: None,
            step_lags: Vec::new(),
        };
        assert!(stall_already("x", &r).contains("was active when the stop was armed"));
        r.trigger_tick = Some(12);
        let m = stall_already("x", &r);
        assert!(
            m.contains("fired after the stop was armed but before the move started"),
            "{m}"
        );
    }

    fn rep(samples: &[u16]) -> StallTuneReport {
        StallTuneReport {
            axis: Axis::X,
            stepper: "x".into(),
            speed: 40.0,
            distance: 100.0,
            moved: 100.0,
            samples: samples.to_vec(),
            below_speed: 0,
            slow_reads: 0,
            stalled: false,
            threshold: 60,
            also_unhomed: Vec::new(),
        }
    }

    #[test]
    fn summary_limit_and_suggestion() {
        let r = rep(&[200, 180, 190]);
        assert_eq!((r.min(), r.max()), (Some(180), Some(200)));
        assert!((r.mean().unwrap() - 190.0).abs() < 1e-9);
        // 2 x 89 = 178 < 180: never fires running free; 90 would (180).
        assert_eq!(r.limit(), Some(89));
        assert_eq!(r.suggested(), Some(45));
        let r = rep(&[]);
        assert_eq!(
            (r.min(), r.mean(), r.limit(), r.suggested()),
            (None, None, None, None)
        );
        assert_eq!(rep(&[3]).limit(), Some(1));
        assert_eq!(rep(&[2]).limit(), None);
        assert_eq!(rep(&[0]).limit(), None);
        assert_eq!(rep(&[3]).suggested(), None);
        assert_eq!(rep(&[4]).suggested(), Some(1));
        assert_eq!(rep(&[510]).limit(), Some(254));
        assert_eq!(rep(&[510]).suggested(), Some(127));
        let mut r = rep(&[200, 180]);
        r.stalled = true;
        assert_eq!((r.limit(), r.suggested()), (None, None), "stalled");
        assert_eq!(r.min(), Some(180));
    }
}
