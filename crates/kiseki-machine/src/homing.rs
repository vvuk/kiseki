// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Homing on the triggered-move primitive (`kiseki_host::trigger`,
//! `docs/triggered-stops.md`).
//!
//! Per axis, from the config's `homing` block:
//!
//! 1. Z with `xy-position`: move X/Y there first (both must be homed).
//! 2. Read the endstop (`kiseki/input/levels`): pressed -> back off
//!    `2 x retract`; still pressed -> error (wrong polarity or wiring).
//!    Fast approach toward the endstop at `speed`, at most the axis travel
//!    plus `2 x retract`. Already triggered at arm time: back off and try
//!    once more.
//! 3. Retract `retract` mm, slow approach at `second-speed` (at most
//!    `2 x retract`), retract again. With `second-approach #false` the
//!    slow approach is left out: the fast approach's trigger tick is the
//!    reference, then the final retract.
//!
//! Every motor that moves the axis is in the stop group (CoreXY X and Y:
//! both A and B; Z: all Z motors, which stop on the same motion tick of
//! their device). The sensor may be on another device: the host relays the
//! stop and the keepalive. The axis position at the trigger tick is set to
//! the homing `position` from the bit-exact mirror at that tick (the
//! reference), not from where the motors stopped; overshoot only moves the
//! motors further and is tracked exactly.
//!
//! A triggered move is queued whole (at most the device queue depth,
//! bean blt-em7r): each approach is three segments per motor.

use crate::MachineError;
use crate::machine::{Inner, MoveReport};
use crate::planner::{self, Phases};
use kiseki_config::{Axis, Direction};
use kiseki_host::HostError;
use kiseki_host::trigger::{MotorMove, Outcome, TriggerSource, TriggeredMove, TriggeredReport};
use kiseki_motion_eval::ONE;
use kiseki_proto::{GroupRef, TriggerCondition};

/// Why a triggered approach did not run.
pub(crate) enum TrigErr {
    /// Refused before anything was armed or sent.
    Refused(MachineError),
    /// From `trigger::run`.
    Host(HostError),
}

/// Group slot used for homing.
pub(crate) const HOMING_GROUP: u8 = 1;

/// One approach toward the endstop.
#[derive(Debug, Clone)]
pub struct Approach {
    /// Speed, mm/s.
    pub speed: f64,
    /// Correction this approach's reference applied to the axis position,
    /// mm (where the endstop says the axis was at the trigger minus where
    /// the host thought it was).
    pub shift: f64,
    /// Travel from the start of the approach to the trigger, mm.
    pub travel: f64,
    /// Overshoot past the trigger point, mm (largest over the motors).
    pub overshoot: f64,
    /// Uncertainty of the reference, mm (clock uncertainty x speed;
    /// zero when the sensor and motors share a device).
    pub uncertainty: f64,
    /// Measured stop latency (trigger to stop), s, if known.
    pub stop_latency: Option<f64>,
    /// Arming found the endstop already triggered (then backed off).
    pub backed_off: bool,
    /// Clock-quality refusals retried.
    pub clock_retries: usize,
}

/// Result of homing one axis.
#[derive(Debug, Clone)]
pub struct HomingReport {
    /// Axis.
    pub axis: Axis,
    /// Fast, then slow approach (only the fast one with a single approach).
    pub approaches: Vec<Approach>,
    /// Shift applied to the axis position by the final reference, mm
    /// (the difference between where the host thought the axis was and
    /// where the endstop says it is).
    pub correction: f64,
    /// Eddy-probe homing: the stationary reading that set Z.
    pub eddy_probe: Option<crate::EddyProbeMeasurement>,
    /// Things that happened and were absorbed, for the user's log (the
    /// G-code layer replies with them): the eddy probe approach's
    /// "stop not confirmed, every motor already at rest" case
    /// (`docs/eddy-probe.md` "Approach bounds").
    pub notes: Vec<String>,
}

impl Inner {
    /// Whether a triggered move that ended without a trigger or a fault
    /// stopped short of its planned end: the device stopped the motors
    /// itself (halted from outside, for example another client's
    /// `kiseki/halt`), so "did not trigger" would be wrong. A healthy
    /// missed trigger runs every motor to its planned end (the read-back
    /// is checked bit-exactly against the mirror).
    pub(crate) fn ended_early(rep: &kiseki_host::trigger::TriggeredReport) -> bool {
        rep.motors.iter().any(|m| m.final_position != m.planned_end)
    }

    /// The machine's answer to an approach that a device ended early with
    /// no trigger: the existing fault policy for a device found halted
    /// (`docs/host-architecture.md`, "Fault policy"): fault the machine
    /// (every device halted, homing lost) and report what happened.
    pub(crate) fn halted_approach(
        &mut self,
        what: &str,
        rep: &kiseki_host::trigger::TriggeredReport,
    ) -> MachineError {
        // Each device once (CoreXY, several Z motors: many motors, one device).
        let mut devs: Vec<usize> = rep
            .motors
            .iter()
            .filter(|m| m.final_position != m.planned_end)
            .map(|m| m.device)
            .collect();
        devs.sort_unstable();
        devs.dedup();
        let names: Vec<String> = devs
            .into_iter()
            .map(|d| self.cfg.devices[d].name.clone())
            .collect();
        let msg = format!(
            "{what}: device(s) {} stopped the motors before the end of the approach with no trigger (halted from outside, or stopped by the device)",
            names.join(", ")
        );
        self.fault(msg.clone());
        MachineError::Faulted(msg)
    }

    fn homing_err(&self, axis: Axis, msg: impl Into<String>) -> MachineError {
        MachineError::Homing {
            axis,
            msg: msg.into(),
        }
    }

    /// Endstop of `axis`: (config, triggered now?).
    pub(crate) fn endstop_state(
        &mut self,
        axis: Axis,
    ) -> Result<Option<(kiseki_config::EndstopConfig, bool, bool)>, MachineError> {
        let Some(es) = self.cfg.axis(axis).endstop.clone() else {
            return Ok(None);
        };
        let name = self.cfg.devices[es.device].name.clone();
        let l = self.devs[es.device]
            .client
            .read_inputs()
            .map_err(|e| MachineError::Device {
                device: name.clone(),
                source: e,
            })?;
        // `connect` checked index < 32 (the width of the levels bitmask).
        let bit = 1u32.checked_shl(u32::from(es.index)).unwrap_or(0);
        if l.configured & bit == 0 {
            return Err(MachineError::Device {
                device: name,
                source: kiseki_host::HostError::Invalid(format!(
                    "endstop {} (input {}) is not configured on the device (device reset since bring-up?)",
                    es.name, es.index
                )),
            });
        }
        let level = l.levels & bit != 0;
        let triggered = level == es.active_high;
        Ok(Some((es, level, triggered)))
    }

    /// Home one axis. `moved` is set once anything moved, and on every
    /// fault (it is never cleared); a [`MachineError::Refused`] means nothing moved in this
    /// call. On any other failure this axis is unhomed (a fault unhomes
    /// every axis); [`crate::Machine::home`] then unhomes the rest.
    pub(crate) fn home_axis(
        &mut self,
        axis: Axis,
        moved_out: &mut bool,
    ) -> Result<HomingReport, MachineError> {
        let ai = axis.index();
        let was = self.homed[ai];
        // Homing moves bypass `queue_move`: the last queued direction no
        // longer describes the path (corner floor of `link_limit`).
        self.last_dir = None;
        // The whole plan is checked before anything moves: a refusal
        // leaves the machine unchanged (homing state included).
        self.validate_homing(axis)?;
        if axis == Axis::Z {
            // The bed mesh is relative to the Z reference this homing
            // replaces: discarded (PROPOSED, docs/host-architecture.md
            // "Bed mesh", lifetime).
            self.mesh = None;
        }
        let mut moved = false;
        let r = self.home_axis_run(axis, &mut moved);
        // A successful homing always moved (at least one approach). A
        // fault counts as moved too: it can cut a move that had already
        // started (abort, link loss) before `moved` was set, and it has
        // unhomed every axis anyway; counting it keeps the G-code layer's
        // clearing on the safe side.
        *moved_out |= moved || matches!(r, Ok(_) | Err(MachineError::Faulted(_)));
        match r {
            Ok(r) => {
                if axis == Axis::Z {
                    // Z's height is known again (`crate::guard`).
                    self.guard_blind_lift = false;
                }
                Ok(r)
            }
            Err(MachineError::Refused(m)) if moved => {
                // Not a refusal any more: the axis already moved.
                self.homed[ai] = false;
                Err(self.homing_err(
                    axis,
                    format!("{m} (after the axis had moved: the axis is not homed)"),
                ))
            }
            Err(e @ MachineError::Refused(_)) => {
                self.homed[ai] = was;
                Err(e)
            }
            Err(e) => {
                self.homed[ai] = false;
                Err(e)
            }
        }
    }

    /// Check every stage of homing `axis` before any motion: config, both
    /// triggered approaches (planned and queueable whole), the back-offs
    /// and the retract target. Refused if anything would fail.
    fn validate_homing(&mut self, axis: Axis) -> Result<(), MachineError> {
        if axis == Axis::Z && self.cfg.axis(axis).eddy_probe.is_some() {
            return self.validate_eddy_probe_homing();
        }
        let cfg = self.cfg.clone();
        let ac = cfg.axis(axis);
        let h = ac
            .homing
            .clone()
            .ok_or_else(|| self.homing_err(axis, "the axis has no `homing` in the config"))?;
        if let (Axis::Z, Some((x, y))) = (axis, h.xy)
            && !(self.homed[0] && self.homed[1])
        {
            return Err(self.homing_err(axis, format!("Z homes at X{x} Y{y}: home X and Y first")));
        }
        let Some(es) = cfg.axis(axis).endstop.clone() else {
            return Err(self.homing_err(axis, "no endstop"));
        };
        // A floating input (no pull anywhere) that reads triggered is
        // almost certainly a wiring or config mistake (e.g. an
        // open-collector probe without a pull-up): refuse before any
        // motion instead of backing off blind.
        if ac.stall.is_none() && es.floating() && self.endstop_state(axis)?.is_some_and(|e| e.2) {
            return Err(MachineError::Refused(format!(
                "homing {axis}: endstop {} reads triggered and nothing pulls its line (no resistor on the board, `pull=\"none\"`): a floating input; set `pull=\"up\"` (switch or open-collector probe to GND) or check the wiring",
                es.name
            )));
        }
        let dir = if h.direction == Direction::Min {
            -1.0
        } else {
            1.0
        };
        let travel = (ac.max - ac.min) + 2.0 * h.retract;
        self.plan_triggered(axis, dir * travel, h.speed, h.accel)
            .map_err(|m| MachineError::Refused(format!("homing {axis}: fast approach: {m}")))?;
        if let Some(s) = h.second_speed {
            self.plan_triggered(axis, dir * h.retract * 2.0, s, h.accel)
                .map_err(|m| MachineError::Refused(format!("homing {axis}: slow approach: {m}")))?;
        }
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(None, u, h.speed, Some(h.accel));
        for d in [h.retract, h.retract * 2.0] {
            planner::plan(d, v, a)
                .map_err(|m| MachineError::Refused(format!("homing {axis}: retract: {m}")))?;
        }
        let to = h.position - dir * h.retract;
        if !(to.is_finite() && to >= ac.min && to <= ac.max) {
            return Err(MachineError::Refused(format!(
                "homing {axis}: the retract target {to} is outside the axis limits {}..{}",
                ac.min, ac.max
            )));
        }
        Ok(())
    }

    /// Z with `xy-position`: move X/Y there at the current Z (no Z hop)
    /// before anything of the Z homing itself, so Z homes over the chosen
    /// point (`STALLGUARD_TUNE` tunes Z in place, without it). Shared by the
    /// switch and the sensorless path; X and Y must be homed
    /// ([`Inner::validate_homing`] refuses otherwise, and the move is
    /// checked against the X/Y limits as any toolhead move). Nothing for
    /// X, Y or a Z without `xy-position`.
    pub(crate) fn move_to_homing_xy(
        &mut self,
        axis: Axis,
        h: &kiseki_config::HomingConfig,
        moved: &mut bool,
    ) -> Result<(), MachineError> {
        if let (Axis::Z, Some((x, y))) = (axis, h.xy) {
            let cur = self.toolhead()?;
            let v = self.cfg.kinematics.max_velocity;
            let homed = self.homed;
            self.move_toolhead(cur, [x, y, cur[2]], v, None, homed)?;
            *moved = true;
            self.abort_point(axis)?;
        }
        Ok(())
    }

    /// Abort check between homing stages (nothing is moving).
    pub(crate) fn abort_point(&mut self, axis: Axis) -> Result<(), MachineError> {
        self.abort_check(&format!("homing {axis}"))
    }

    /// [`Inner::abort_point`] for any operation: `label` starts the
    /// message ("homing X").
    pub(crate) fn abort_check(&mut self, label: &str) -> Result<(), MachineError> {
        if self.abort.load(std::sync::atomic::Ordering::SeqCst) {
            let r = self.abort_reason(format!("{label}: aborted"));
            self.fault(r.clone());
            return Err(MachineError::Faulted(r));
        }
        Ok(())
    }

    fn home_axis_run(
        &mut self,
        axis: Axis,
        moved: &mut bool,
    ) -> Result<HomingReport, MachineError> {
        if axis == Axis::Z && self.cfg.axis(axis).eddy_probe.is_some() {
            return self.home_eddy_probe_run(moved);
        }
        if self.cfg.axis(axis).stall.is_some() {
            return self.home_stall_run(axis, moved);
        }
        let cfg = self.cfg.clone();
        let ac = cfg.axis(axis);
        let h = ac
            .homing
            .clone()
            .ok_or_else(|| self.homing_err(axis, "the axis has no `homing` in the config"))?;
        self.move_to_homing_xy(axis, &h, moved)?;
        let (es, _, mut triggered) = self
            .endstop_state(axis)?
            .ok_or_else(|| self.homing_err(axis, "no endstop"))?;
        // Position known (axis homed before this homing): the back-off is
        // bounded by the axis limits; otherwise it is a blind move of
        // 2 x retract away from the endstop.
        let known = self.homed[axis.index()];
        let here = self.toolhead()?[axis.index()];
        self.homed[axis.index()] = false;
        let dir = if h.direction == Direction::Min {
            -1.0
        } else {
            1.0
        };
        let mut backed_off = false;
        if triggered {
            // Pressed before the approach (an axis resting on its switch):
            // back off, then it must read open. Unhomed this is the one
            // blind move of homing: 2 x retract away from the endstop.
            backed_off = true;
            let mut d = h.retract * 2.0;
            if known {
                let room = if dir < 0.0 {
                    ac.max - here
                } else {
                    here - ac.min
                };
                d = d.min(room.max(0.0));
            }
            if d <= 0.0 {
                return Err(self.homing_err(
                    axis,
                    "the endstop reads triggered at the far end of the axis: check its wiring and `trigger=`",
                ));
            }
            self.axis_move(axis, -dir * d, h.speed, h.accel)?;
            *moved = true;
            self.abort_point(axis)?;
            triggered = self.endstop_state(axis)?.is_some_and(|e| e.2);
            if triggered {
                return Err(self.homing_err(
                    axis,
                    format!(
                        "the endstop stays triggered after backing off {d} mm: check its wiring and `trigger=` (run `endstops` with the switch open and pressed)"
                    ),
                ));
            }
        }
        // At most the whole travel plus a little: from anywhere on the axis
        // the endstop is within the travel. Wrong polarity is caught above;
        // a wrong direction or a dead sensor drives into the far end for at
        // most this distance at `speed` (verify both with `endstops` and a
        // short jog before the first homing).
        let travel = (ac.max - ac.min) + 2.0 * h.retract;
        let cond = TriggerCondition::Digital {
            input: es.index,
            level: es.active_high,
            min_ticks: 0,
        };
        let min_us = es.min_duration_us;

        let mut fast = self.approach(
            axis,
            dir * travel,
            h.speed,
            h.accel,
            es.device,
            cond,
            min_us,
            h.retract,
            h.position,
            moved,
        )?;
        fast.backed_off |= backed_off;
        self.abort_point(axis)?;
        let Some(second_speed) = h.second_speed else {
            // Single approach (`second-approach #false`): the fast trigger
            // is the reference; final retract to an absolute position.
            self.homed[axis.index()] = true;
            let cur = self.toolhead()?;
            let mut to = cur;
            to[axis.index()] = h.position - dir * h.retract;
            let homed = self.homed;
            self.move_toolhead(cur, to, h.speed, Some(h.accel), homed)?;
            return Ok(HomingReport {
                axis,
                correction: fast.shift,
                approaches: vec![fast],
                eddy_probe: None,
                notes: Vec::new(),
            });
        };
        // Now the axis position is known (from the fast trigger): the
        // retract goes to an absolute, in-limits position.
        let mut check = self.homed;
        check[axis.index()] = true;
        let cur = self.toolhead()?;
        let mut to = cur;
        to[axis.index()] = h.position - dir * h.retract;
        self.move_toolhead(cur, to, h.speed, Some(h.accel), check)?;
        self.abort_point(axis)?;
        let slow = self.approach(
            axis,
            dir * h.retract * 2.0,
            second_speed,
            h.accel,
            es.device,
            cond,
            min_us,
            h.retract,
            h.position,
            moved,
        )?;
        self.abort_point(axis)?;
        self.homed[axis.index()] = true;
        // Final retract to an absolute position: overshoot does not stay
        // in the result.
        let cur = self.toolhead()?;
        let mut to = cur;
        to[axis.index()] = h.position - dir * h.retract;
        let homed = self.homed;
        self.move_toolhead(cur, to, h.speed, Some(h.accel), homed)?;
        let correction = slow.shift;
        Ok(HomingReport {
            axis,
            correction,
            approaches: vec![fast, slow],
            eddy_probe: None,
            notes: Vec::new(),
        })
    }

    /// Relative move of one axis's motors (homing back-off before the axis
    /// position is known; limits cannot apply).
    pub(crate) fn axis_move(
        &mut self,
        axis: Axis,
        d: f64,
        speed: f64,
        accel: f64,
    ) -> Result<(), MachineError> {
        let targets: Vec<(usize, i128)> = (0..self.motors.len())
            .map(|i| {
                let m = &self.motors[i];
                let r = self.kin.linear_map().row(i)[axis.index()];
                (i, m.target_for(m.mm() + r * d).1)
            })
            .collect();
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(None, u, speed, Some(accel));
        let prof = planner::plan(d.abs(), v, a).map_err(MachineError::Refused)?;
        self.execute(&targets, Some(&prof), d.abs()).map(|_| ())
    }

    /// [`crate::Machine::force_move`] under the lock: relative motor move
    /// by toolhead-axis distances `d`, no limits; moved axes unhomed.
    pub(crate) fn force_move(
        &mut self,
        d: [f64; 3],
        speed: f64,
    ) -> Result<MoveReport, MachineError> {
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let targets: Vec<(usize, i128)> = (0..self.motors.len())
            .filter(|&i| self.motors[i].e == 0.0)
            .map(|i| {
                let m = &self.motors[i];
                let r = self.kin.linear_map().row(i);
                let delta = r[0] * d[0] + r[1] * d[1] + r[2] * d[2];
                (i, m.target_for(m.mm() + delta).1)
            })
            .collect();
        // Plan first: a refused move (too long, not finite) never started
        // and leaves the axes homed. Unhome immediately before `execute`,
        // so a fault or abort mid-move leaves them unhomed.
        let prof = if dist < 1e-9 {
            None
        } else {
            let u = [d[0] / dist, d[1] / dist, d[2] / dist];
            let (v, a) = self.limits(None, u, speed, None);
            Some(planner::plan(dist, v, a).map_err(MachineError::Refused)?)
        };
        for a in Axis::ALL {
            if d[a.index()] != 0.0 {
                self.homed[a.index()] = false;
            }
        }
        match prof {
            None => self.execute(&targets, None, 0.0),
            Some(prof) => self.execute(&targets, Some(&prof), dist),
        }
    }

    /// One triggered approach of `d` mm; sets the axis reference from the
    /// trigger. Backs off once if the endstop is already triggered.
    #[allow(clippy::too_many_arguments)]
    fn approach(
        &mut self,
        axis: Axis,
        d: f64,
        speed: f64,
        accel: f64,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
        retract: f64,
        position: f64,
        moved: &mut bool,
    ) -> Result<Approach, MachineError> {
        let mut backed_off = false;
        let mut clock_retries = 0;
        loop {
            let (rep, members) = match self.triggered(axis, d, speed, accel, sensor, cond, min_us) {
                Ok(r) => r,
                Err(TrigErr::Refused(e)) => return Err(e),
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    if clock_retries < 3 {
                        clock_retries += 1;
                        continue;
                    }
                    // Nothing was armed or sent by this approach: a refusal
                    // (turned into a homing error by `home_axis` if the
                    // axis moved earlier).
                    return Err(MachineError::Refused(format!(
                        "homing {axis}: clock model of device `{}` too poor ({uncertainty:?}) after {clock_retries} retries; try again",
                        self.cfg.devices[device].name
                    )));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("triggered move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
            };
            *moved = true;
            // Track where every member stopped (checked bit-exactly).
            for (r, &i) in rep.motors.iter().zip(&members) {
                self.motors[i].raw = r.final_position;
            }
            match &rep.outcome {
                Outcome::Triggered => {}
                Outcome::AlreadyTriggered if !backed_off => {
                    backed_off = true;
                    self.axis_move(axis, -d.signum() * retract * 2.0, speed, accel)?;
                    self.abort_point(axis)?;
                    continue;
                }
                Outcome::AlreadyTriggered => {
                    return Err(self.homing_err(
                        axis,
                        format!(
                            "the endstop stays triggered after backing off {} mm: check its wiring and `trigger=` (run `endstops`)",
                            retract * 2.0
                        ),
                    ));
                }
                Outcome::NotTriggered if Self::ended_early(&rep) => {
                    return Err(self.halted_approach(&format!("homing {axis}"), &rep));
                }
                Outcome::NotTriggered => {
                    return Err(self.homing_err(
                        axis,
                        format!(
                            "the endstop did not trigger within {:.1} mm: check the sensor, its wiring and the homing direction",
                            d.abs()
                        ),
                    ));
                }
                Outcome::Fault(f) => {
                    let msg = format!("device fault {:?} on {:?} during homing", f.code, f.source);
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
                Outcome::StopUnconfirmed(devs) => {
                    let msg = format!(
                        "triggered, but no stop confirmed by device(s) {}",
                        devs.iter()
                            .map(|&d| self.cfg.devices[d].name.clone())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
                Outcome::StoppedAtDeadline => {
                    let msg = "motors still moving at the deadline; stopped by disarm".to_string();
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(format!("homing {axis}: {msg}")));
                }
            }
            return Ok(self.set_reference(
                axis,
                &rep,
                &members,
                position,
                speed,
                backed_off,
                clock_retries,
            ));
        }
    }

    /// Run one triggered move of axis `axis` by `d` mm. Returns the report
    /// and, per report motor, the machine motor index. A move that cannot
    /// be queued whole is refused before anything is armed.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn triggered(
        &mut self,
        axis: Axis,
        d: f64,
        speed: f64,
        accel: f64,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
    ) -> Result<(TriggeredReport, Vec<usize>), TrigErr> {
        self.triggered_sampled(axis, d, speed, accel, sensor, cond, min_us, None)
    }

    /// [`Inner::triggered`] that also polls `sampler` during the wait
    /// (the StallGuard tuning helper's SG_RESULT reads).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn triggered_sampled(
        &mut self,
        axis: Axis,
        d: f64,
        speed: f64,
        accel: f64,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
        sampler: Option<&mut crate::stall::SgSampler>,
    ) -> Result<(TriggeredReport, Vec<usize>), TrigErr> {
        let (motors, members) = self
            .plan_triggered(axis, d, speed, accel)
            .map_err(|m| TrigErr::Refused(MachineError::Refused(format!("homing {axis}: {m}"))))?;
        self.run_triggered(motors, members, sensor, cond, min_us, sampler)
    }

    /// Run planned member streams as one triggered move in the homing
    /// group slot (homing, probe descents, the eddy travel guard): the
    /// trigger on device `sensor`, thermal control and the periodic host
    /// tasks serviced during the wait. Returns the report and, per report
    /// motor, the machine motor index (`members`).
    pub(crate) fn run_triggered(
        &mut self,
        motors: Vec<MotorMove>,
        members: Vec<usize>,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
        mut sampler: Option<&mut crate::stall::SgSampler>,
    ) -> Result<(TriggeredReport, Vec<usize>), TrigErr> {
        let cond = match cond {
            TriggerCondition::Digital { input, level, .. } => {
                let rate = self.devs[sensor].clock.rate.max(1.0);
                TriggerCondition::Digital {
                    input,
                    level,
                    min_ticks: (min_us * 1e-6 * rate).round() as u32,
                }
            }
            c @ TriggerCondition::EddyProbe { .. } => c,
        };
        self.seq = self.seq.wrapping_add(1);
        let mv = TriggeredMove::new(
            GroupRef {
                group: HOMING_GROUP,
                seq: self.seq,
            },
            motors,
            TriggerSource {
                device: sensor,
                condition: cond,
            },
        );
        let mut mv = mv;
        mv.abort = Some(self.abort.clone());
        // Thermal control and the periodic host tasks keep running during
        // the approach; a thermal alarm or task error ends the move (the
        // caller faults: heaters off, halt).
        let clock = self.clock();
        let Inner {
            devs,
            hub,
            peripherals,
            periodic,
            ..
        } = self;
        let rep = kiseki_host::trigger::run_with_idle(&mv, devs, Some(hub), &mut |d| {
            if let Some(s) = sampler.as_deref_mut() {
                s.poll(d, clock.now());
            }
            crate::queue::host_tasks(peripherals, periodic, d, clock.now(), true)
        });
        let rep = rep.map_err(TrigErr::Host)?;
        for i in 0..self.devs.len() {
            self.last_sample[i] = self.clock().now();
        }
        Ok((rep, members))
    }

    /// Plan a triggered move of `axis` by `d` mm: per member motor its
    /// whole segment stream (which must fit the device queue), and the
    /// machine motor indices. Sends nothing.
    pub(crate) fn plan_triggered(
        &self,
        axis: Axis,
        d: f64,
        speed: f64,
        accel: f64,
    ) -> Result<(Vec<MotorMove>, Vec<usize>), String> {
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(None, u, speed, Some(accel));
        let prof = planner::plan(d.abs(), v, a)?;
        let members = self.kin.linear_map().axis_motors(axis);
        let mut motors = Vec::new();
        for &i in &members {
            let m = &self.motors[i];
            let dev = &self.devs[m.device];
            let mt = f64::from(dev.info.caps.motion_tick_ticks.max(1));
            let ph = Phases::new(&prof, dev.clock.rate.max(1.0) / mt)?;
            let delta = self.kin.linear_map().row(i)[axis.index()] * d * m.spm * m.sign;
            let segs = planner::motor_segments(
                delta,
                &ph,
                crate::machine::step_cap(dev.info.caps.max_steps_per_tick),
                self.opts.max_segment_ticks,
            )?;
            if segs.len() > usize::from(dev.info.caps.queue_depth) {
                return Err(format!(
                    "the approach needs {} segments, the device queue holds {} (triggered moves are queued whole, bean blt-em7r): raise the homing speed",
                    segs.len(),
                    dev.info.caps.queue_depth
                ));
            }
            motors.push(MotorMove {
                device: m.device,
                motor: m.index,
                segments: segs,
            });
        }
        Ok((motors, members))
    }

    /// Shift the axis so that its position at the trigger tick is
    /// `position`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_reference(
        &mut self,
        axis: Axis,
        rep: &TriggeredReport,
        members: &[usize],
        position: f64,
        speed: f64,
        backed_off: bool,
        clock_retries: usize,
    ) -> Approach {
        let ai = axis.index();
        let start: Vec<f64> = self.motors.iter().map(|m| m.mm()).collect();
        let mut at: Vec<f64> = start.clone();
        let mut overshoot = 0.0f64;
        let mut unc = 0.0f64;
        let mut start_mm = start.clone();
        for (r, &i) in rep.motors.iter().zip(members) {
            let m = &self.motors[i];
            start_mm[i] = m.mm_at(r.start_position);
            if let Some(p) = r.at_trigger {
                at[i] = m.mm_at(p);
            }
            if let Some(o) = r.overshoot {
                overshoot = overshoot.max((o as f64 / ONE as f64 / m.spm).abs());
            }
            if let Some(u) = r.at_trigger_uncertainty {
                unc = unc.max(u / m.spm);
            }
        }
        let p_trig = self.kin.linear_map().toolhead_from_motors(&at);
        let p_start = self.kin.linear_map().toolhead_from_motors(&start_mm);
        let shift = position - p_trig[ai];
        for (i, m) in self.motors.iter_mut().enumerate() {
            let r = self.kin.linear_map().row(i);
            let pure = (0..3).all(|j| j == ai || r[j] == 0.0);
            if pure && r[ai] != 0.0 && members.contains(&i) {
                // A motor that moves only this axis (cartesian, every Z
                // motor of a gantry): its own whole microstep at the
                // trigger is the reference, so motors that stopped one
                // microstep apart (rounding direction) agree afterwards.
                m.offset_mm += r[ai] * position - at[i];
            } else {
                // Coupled motors (CoreXY A/B): shift along the axis only.
                m.offset_mm += r[ai] * shift;
            }
        }
        Approach {
            speed,
            shift,
            travel: (p_trig[ai] - p_start[ai]).abs(),
            overshoot,
            uncertainty: unc,
            stop_latency: rep.stop_latency(),
            backed_off,
            clock_retries,
        }
    }
}
