// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sensorless homing: a TMC2209's StallGuard4 DIAG output as the trigger
//! (`endstop stall="<stepper>" threshold=N`; docs/tmc2209.md "Sensorless
//! homing", docs/triggered-stops.md).
//!
//! Sequence (all register traffic while nothing is armed or moving: socket
//! lines need a quiet device, and the device refuses register writes on an
//! enabled motor):
//!
//! 1. DIAG must read inactive at standstill (StallGuard is gated off below
//!    the TCOOLTHRS velocity, so an active line is a driver error, wiring
//!    or polarity): otherwise a homing error, nothing moves.
//! 2. Stepper in `driver-mode "spreadcycle"`: release that one motor,
//!    re-run the driver setup in StealthChop (StallGuard4 works only in
//!    StealthChop), mark it configured, enable, wait the settle time. With
//!    `current=A` the same for every motor of the axis (CoreXY: A and B),
//!    at that run current; the threshold is tuned at it.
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
//!    step 2 in reverse (SpreadCycle, run current). The restore runs on
//!    every exit after step 2, for every driver set up there. A failure of
//!    the setup or the restore once a motor was released faults the
//!    machine; a faulted machine never re-enables the motor, and after a
//!    failed restore recovery leaves it Connected (drivers set up again
//!    before any motor is energised).

use crate::MachineError;
use crate::homing::{Approach, HomingReport, TrigErr};
use crate::machine::{Inner, driver_settings};
use crate::planner;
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
        // The drivers to set up for the homing: the DIAG stepper switched
        // to StealthChop if it prints in SpreadCycle, and with `current=`
        // every motor of the axis (CoreXY: A and B both drive the move and
        // both hit the end) at the homing current.
        let plan: Vec<(usize, bool)> = cfg
            .steppers
            .iter()
            .enumerate()
            .filter(|(_, s)| s.role.moves(axis))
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
            match self.set_homing_drive(si, switch.then_some(Chopper::StealthChop), st.current) {
                Ok(()) => applied.push((si, switch)),
                Err(e) => {
                    let msg = format!(
                        "homing {axis}: setting stepper `{}` to {what} for StallGuard: {}",
                        cfg.steppers[si].name, e.msg
                    );
                    setup_err = Some((msg, e.touched));
                    break;
                }
            }
        }
        let r = match setup_err {
            None => self.home_stall_inner(axis, &st, &h, es.device, es.index, moved),
            Some((msg, false)) => Err(MachineError::Refused(msg)),
            Some((msg, true)) => {
                // The motor was released (or its registers partly
                // rewritten): the machine must not stay Ready with it off
                // or half set up, the other axis still marked homed.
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
            if let Err(e) = self.set_homing_drive(si, switch.then_some(Chopper::SpreadCycle), None)
            {
                failed.push(format!(
                    "restoring {what} on stepper `{}` failed: {}",
                    s.name, e.msg
                ));
            }
        }
        if failed.is_empty() {
            // A halt or abort raised while the restore ran (it does not
            // look at the flag; the halt takes the lock once it is done):
            // the homing was cut into, so never report success. The
            // drivers are already back at their config.
            if r.is_ok() {
                self.abort_point(axis)?;
            }
            return r;
        }
        // A driver may be left at the homing current (or in StealthChop):
        // fault, and make recovery set every driver up again before any
        // motor is energised.
        self.drivers_stale = true;
        let msg = format!(
            "homing {axis}: {}; the drivers are set up again before the motors can be enabled (recover, then reload)",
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
        let travel = (ac.max - ac.min) + 2.0 * h.retract;
        let cond = TriggerCondition::Digital {
            input,
            level: true,
            min_ticks: 0,
        };
        // Distance over which the approach accelerates to its speed.
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(u, h.speed, Some(h.accel));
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
            *moved = true;
            for (r, &i) in rep.motors.iter().zip(&members) {
                self.motors[i].raw = r.final_position;
            }
            match &rep.outcome {
                Outcome::Triggered => {
                    // DIAG also shows driver errors (overtemperature,
                    // shorts, charge-pump undervoltage, a reset; Rev. 1.09
                    // fig. 15.1, p. 69): a stall only if the driver is clean.
                    // The device is quiet now (stop group done), so its
                    // register line is free.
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
                    return Err(self.stall_err(
                        axis,
                        format!(
                            "DIAG of stepper `{}` was active when the stop was armed (at standstill): driver error or wiring; see `driver status`",
                            s.name
                        ),
                    ));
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
            );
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
        let cur = self.toolhead();
        let mut to = cur;
        to[axis.index()] = h.position - dir * h.retract;
        let homed = self.homed;
        self.move_toolhead(cur, to, h.speed, Some(h.accel), homed)?;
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

    /// Re-run the driver setup of stepper `si` with `chopper` and
    /// `run_current` overriding the config's (`None`: the config's;
    /// StallGuard settings included). [`kiseki_host::tmc2209::setup`]
    /// verifies the writes (IFCNT counts every one, IHOLD_IRUN included,
    /// which is write-only; GCONF and CHOPCONF read back). The device
    /// refuses register writes on an enabled motor, so the motor is
    /// released for the writes and enabled again (with the settle time) if
    /// it was enabled. Only this one motor is released; its microstep
    /// counter is kept by the driver, so the rotor returns to the same
    /// microstep on enable (VERIFY on hardware, hardware test 139).
    /// Nothing is armed or moving here.
    pub(crate) fn set_homing_drive(
        &mut self,
        si: usize,
        chopper: Option<Chopper>,
        run_current: Option<f64>,
    ) -> Result<(), SwitchErr> {
        let early = |msg: String| SwitchErr {
            touched: false,
            msg,
        };
        let late = |msg: String| SwitchErr { touched: true, msg };
        let cfg = self.cfg.clone();
        let s = &cfg.steppers[si];
        let (d, m) = (s.motor.device, s.motor.index);
        let settings = driver_settings(&cfg, si, chopper, run_current)
            .ok_or_else(|| early("no TMC2209 register bus".into()))?;
        self.service(&[]).map_err(|_| early("device lost".into()))?;
        let faulted = matches!(self.state, crate::State::Faulted(_));
        let c = &mut self.devs[d].client;
        let p = c
            .request::<kiseki_proto::Position>(&kiseki_proto::GetPosition { motor: m })
            .map_err(|e| early(e.to_string()))?
            .map_err(|e| early(format!("{e:?}")))?;
        if p.moving {
            return Err(early("motor still moving".into()));
        }
        // From here on the motor may be released or its registers partly
        // written: every failure is `touched`.
        if p.enabled {
            c.enable_motor(m, false).map_err(|e| late(e.to_string()))?;
        }
        kiseki_host::tmc2209::setup(c, m, &settings).map_err(|e| late(e.to_string()))?;
        // Never energise a motor of a faulted machine (a restore after a
        // failed homing leaves it released then).
        if p.enabled && !faulted {
            c.enable_motor(m, true).map_err(|e| late(e.to_string()))?;
            let settle = self.opts.settle;
            let clk = self.clock();
            let t0 = clk.now();
            while clk.elapsed(t0) < settle {
                clk.sleep(std::time::Duration::from_millis(20));
                self.service(&[]).map_err(|_| late("device lost".into()))?;
            }
        }
        Ok(())
    }
}

/// "StealthChop and the homing current 0.4 A" for a message: the chopper
/// and the current, whichever are set.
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
    /// The motor had been released or its driver written to: the failure
    /// leaves it off or half configured (a fault, not a refusal).
    pub touched: bool,
    /// What failed.
    pub msg: String,
}
