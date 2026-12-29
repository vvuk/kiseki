// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Homing on the triggered-move primitive (`kiseki_host::trigger`,
//! `docs/triggered-stops.md`).
//!
//! First, once per [`crate::Machine::home`] call (not for Z tilt's
//! internal Z re-homing): every axis of the call with a `hop` moves by it,
//! X, Y, Z ([`Inner::plan_hop`], [`Inner::run_hop`]).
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

use crate::kinematics::{HomeKind, KinematicsModel};
use crate::machine::{Inner, MoveReport};
use crate::planner::{self, Phases};
use crate::references::{MotorChange, Which};
use crate::{MachineError, State};
use kiseki_config::{Axis, Direction};
use kiseki_host::HostError;
use kiseki_host::trigger::{
    LATE_STEPS_MOTION_TICKS, MotorMove, Outcome, TriggerSource, TriggeredMove, TriggeredReport,
};
use kiseki_motion_eval::ONE;
use kiseki_proto::{GroupRef, TriggerCondition};

/// Something read from the devices while a triggered move runs, polled on
/// every pass of its wait (the rules of
/// [`kiseki_host::trigger::IdleHook`] apply: do not block).
pub(crate) trait MoveSampler {
    /// One pass at host time `now`.
    fn poll(
        &mut self,
        devs: &mut [kiseki_host::trigger::Device<kiseki_host::relay::HubLink>],
        now: std::time::Instant,
    );
}

/// Why a triggered approach did not run.
pub(crate) enum TrigErr {
    /// Refused before anything was armed or sent.
    Refused(MachineError),
    /// From `trigger::run`.
    Host(HostError),
}

/// How a homing hop moves ([`Inner::plan_hop`]).
#[derive(Debug, Clone, Copy)]
pub(crate) enum HopKind {
    /// Homed axis: a limit-checked move to this coordinate.
    To(f64),
    /// Unhomed axis: a blind relative move of this many mm.
    Blind(f64),
}

/// A planned homing hop.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hop {
    pub axis: Axis,
    pub kind: HopKind,
    pub speed: f64,
    pub accel: f64,
}

/// What is left of a blind back-off below this is not moved, mm: the
/// first one ended on a whole microstep.
const BACK_OFF_LEAST: f64 = 0.05;

/// What is left of a default hop below this is not moved, mm: the first one
/// ended on a whole microstep.
const HOP_LEAST: f64 = 0.05;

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

/// Why a homing stage that needs the toolhead position before the axis has
/// its reference cannot run (never "home first": homing is what sets it).
pub(crate) const NO_POSITION_FOR_HOMING: &str = "the kinematics gives no toolhead position for the motors before this axis has its reference, and this stage needs one";

impl Inner {
    /// Whether a triggered move that ended without a trigger or a fault
    /// stopped short of its planned end: the device stopped the motors
    /// itself (halted from outside, for example another client's
    /// `kiseki/halt`), so "did not trigger" would be wrong. A healthy
    /// missed trigger runs every motor to its planned end (the read-back
    /// is checked bit-exactly against the mirror). Also when the sensor's
    /// device no longer held the arming (halted or reset from outside): a
    /// device that holds only the sensor stops no motor, so the motors ran
    /// to their end but the trigger could not fire (K-355). And when the
    /// sensor's device did not answer after the approach (its group list or
    /// its disarm): an unanswered request faults the machine
    /// (`docs/decisions.md`), and "did not trigger" is not known.
    pub(crate) fn ended_early(rep: &kiseki_host::trigger::TriggeredReport) -> bool {
        rep.motors.iter().any(|m| m.final_position != m.planned_end)
            || !rep.lost_arming.is_empty()
            || !rep.unanswered.is_empty()
    }

    /// The machine's answer to an approach that a device ended early with
    /// no trigger: the existing fault policy for a device found halted
    /// (`docs/host-architecture.md`, "Faults"): fault the machine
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
        let names = |devs: &[usize]| -> String {
            devs.iter()
                .map(|&d| self.cfg.devices[d].name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut parts = Vec::new();
        if !devs.is_empty() {
            parts.push(format!(
                "device(s) {} stopped the motors before the end of the approach with no trigger (halted from outside, or stopped by the device)",
                names(&devs)
            ));
        }
        // Each device named once: a halted device that drives motors of the
        // approach and holds the sensor is already named above.
        let lost: Vec<usize> = rep
            .lost_arming
            .iter()
            .copied()
            .filter(|d| !devs.contains(d))
            .collect();
        if !lost.is_empty() {
            parts.push(format!(
                "device(s) {} holding the trigger lost its arming during the approach with no trigger (halted or reset from outside)",
                names(&lost)
            ));
        }
        let silent: Vec<usize> = rep
            .unanswered
            .iter()
            .copied()
            .filter(|d| !devs.contains(d) && !lost.contains(d))
            .collect();
        if !silent.is_empty() {
            parts.push(format!(
                "device(s) {} holding the trigger did not answer in time after the approach with no trigger (link lost or stalled, or device silent)",
                names(&silent)
            ));
        }
        if parts.is_empty() {
            // Not reached (`ended_early` holds); never an empty message.
            parts.push("the approach ended early with no trigger".into());
        }
        let msg = format!("{what}: {}", parts.join("; "));
        self.fault(msg.clone());
        MachineError::Faulted(msg)
    }

    fn homing_err(&self, axis: Axis, msg: impl Into<String>) -> MachineError {
        MachineError::Homing {
            axis,
            msg: msg.into(),
        }
    }

    /// Refused when the kinematics does not home `axis` along itself
    /// ([`HomeKind::Motors`]: delta towers, a polar angle; declared, not
    /// built). Asked before anything is armed, energised or moved.
    pub(crate) fn per_axis_homing(&self, axis: Axis) -> Result<(), MachineError> {
        match self.kin.homing(axis) {
            HomeKind::PerAxis => Ok(()),
            HomeKind::Motors { .. } => Err(MachineError::Refused(
                crate::kinematics::motors_homing_refusal(axis),
            )),
        }
    }

    /// Motor `i`'s travel per mm of `axis`, the same everywhere: what
    /// homing's moves along one axis (back-offs, approaches, the
    /// reference) are made of (proposal 5.3). Config validation refuses a
    /// kinematics whose `PerAxis` homing axis lacks one for a motor of
    /// the axis (`per_axis_homing_shares`); a motor the axis does not move
    /// has the share 0.
    pub(crate) fn axis_share(&self, i: usize, axis: Axis) -> Result<f64, String> {
        self.kin.const_share(i, axis).ok_or_else(|| {
            format!(
                "stepper `{}` has no constant share along {axis} in this kinematics: {axis} cannot move along itself without a toolhead position",
                self.motors.get(i).map_or("?", |m| m.stepper.as_str())
            )
        })
    }

    /// `axis`'s coordinate for motor travel `mm` (one per motor), for
    /// homing before the axis has its reference: `(value, true)` the
    /// toolhead's coordinate when the kinematics gives a position (always
    /// for the linear kinds: the value [`Inner::toolhead_of`] gives);
    /// else `(value, false)`, the axis's travel on its first motor with a
    /// non-zero constant share (`mm / share`), whose origin is arbitrary:
    /// only differences of it mean something (travel, progress). So
    /// homing never needs a position before it sets the reference, and
    /// never answers "home first".
    pub(crate) fn homing_coord(&self, axis: Axis, mm: &[f64]) -> Result<(f64, bool), MachineError> {
        if let Some(p) = self.kin.toolhead_from_motors(mm) {
            return Ok((p[axis.index()], true));
        }
        self.kin
            .axis_motors(axis)
            .iter()
            .find_map(|&i| match self.kin.const_share(i, axis) {
                Some(c) if c != 0.0 => mm.get(i).map(|v| (v / c, false)),
                _ => None,
            })
            .ok_or_else(|| {
                self.homing_err(
                    axis,
                    "the kinematics gives no toolhead position for the motors and no motor of the axis has a constant share along it: the axis cannot home along itself",
                )
            })
    }

    /// [`Inner::homing_coord`] where the motors stand.
    pub(crate) fn homing_coord_here(&self, axis: Axis) -> Result<(f64, bool), MachineError> {
        let mm: Vec<f64> = self.motors.iter().map(|m| m.mm()).collect();
        self.homing_coord(axis, &mm)
    }

    /// The toolhead position a homing stage needs before `axis` has its
    /// reference (the move to the Z `xy-position`, the eddy probe's coil
    /// over the bed): without one it is a homing error of `axis`, not
    /// [`MachineError::NoPosition`]'s "home first" (validation refuses
    /// these cases before anything moves; this is the backstop).
    pub(crate) fn homing_toolhead(&self, axis: Axis) -> Result<[f64; 3], MachineError> {
        self.toolhead()
            .map_err(|_| self.homing_err(axis, NO_POSITION_FOR_HOMING))
    }

    /// `axis`'s coordinate once it has its reference: the toolhead's
    /// where the kinematics gives a position (always for the linear
    /// kinds); otherwise from the motors that move only this axis, which
    /// the reference left standing at share x coordinate
    /// ([`Inner::set_reference`], [`Inner::set_axis_here`]). A motor of
    /// the axis that also moves another axis has no such reading: a
    /// homing error (never "home first").
    pub(crate) fn referenced_coord(&self, axis: Axis) -> Result<f64, MachineError> {
        if let Ok(p) = self.toolhead() {
            return Ok(p[axis.index()]);
        }
        let mut coord = None;
        for i in 0..self.motors.len() {
            let c = self
                .axis_share(i, axis)
                .map_err(|m| self.homing_err(axis, m))?;
            if c == 0.0 {
                continue;
            }
            let pure = Axis::ALL
                .iter()
                .all(|&a| a == axis || self.kin.const_share(i, a) == Some(0.0));
            if !pure {
                return Err(self.homing_err(
                    axis,
                    format!(
                        "stepper `{}` also moves another axis, and the kinematics gives no toolhead position to place {axis} from",
                        self.motors[i].stepper
                    ),
                ));
            }
            coord.get_or_insert(self.motors[i].mm() / c);
        }
        coord.ok_or_else(|| self.homing_err(axis, "no motor moves the axis"))
    }

    /// Move `axis` alone to `to` once it has its reference (the retracts
    /// that end homing): a toolhead move where the kinematics gives a
    /// position (always for the linear kinds), else a move of the axis's
    /// own motors along their constant shares from
    /// [`Inner::referenced_coord`]. `check`: the axes whose limits apply,
    /// as for [`Inner::move_toolhead`].
    pub(crate) fn retract_axis_to(
        &mut self,
        axis: Axis,
        to: f64,
        speed: f64,
        accel: f64,
        check: [bool; 3],
    ) -> Result<(), MachineError> {
        if let Ok(cur) = self.toolhead() {
            let mut t = cur;
            t[axis.index()] = to;
            return self
                .move_toolhead(cur, t, speed, Some(accel), check)
                .map(|_| ());
        }
        let c = self.cfg.axis(axis);
        if check[axis.index()] && !(to >= c.min - 1e-9 && to <= c.max + 1e-9) {
            return Err(MachineError::OutOfLimits {
                axis,
                value: to,
                min: c.min,
                max: c.max,
            });
        }
        let here = self.referenced_coord(axis)?;
        // Each motor of the axis to its own absolute target (share x `to`),
        // as the toolhead move above sends it: motors that stood apart
        // after the reference (overshoot past their trigger microsteps)
        // agree afterwards. `referenced_coord` has refused a coupled one.
        let targets: Vec<(usize, i128)> = (0..self.motors.len())
            .map(|i| {
                let m = &self.motors[i];
                let c = self.axis_share(i, axis)?;
                let mm = if c == 0.0 { m.mm() } else { c * to };
                Ok((i, m.target_for(mm).1))
            })
            .collect::<Result<_, String>>()
            .map_err(|m| self.homing_err(axis, m))?;
        self.axis_move_to(axis, &targets, to - here, speed, accel)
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
        // longer describes the path (the classes and budget of `link_limit`).
        self.last_dir = None;
        self.seg_budget.reset();
        // The whole plan is checked before anything moves: a refusal
        // leaves the machine unchanged (homing state included).
        self.per_axis_homing(axis)?;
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
        if r.is_ok() {
            self.reference_changed(Which::Axis(axis), MotorChange::Homed);
        } else if moved && !matches!(self.state, State::Faulted(_)) {
            // A fault has reported every motor.
            self.reference_changed(Which::Axis(axis), MotorChange::Unhomed);
        }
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

    /// Why homing `axes` is refused, as far as no device is asked; else
    /// their hops.
    pub(crate) fn homing_refused(&self, axes: &[Axis]) -> Result<Vec<Hop>, MachineError> {
        // Z with `xy-position` moves X/Y there first (`move_to_homing_xy`).
        let z = self.cfg.axis(Axis::Z).homing.as_ref();
        let z_xy = z.is_some_and(|h| h.xy.is_some());
        self.eddy_probe_refuse_xy("home", axes.iter().any(|a| *a != Axis::Z || z_xy))?;
        // An axis the kinematics homes in motor space: refused before the
        // first axis moves, so nothing changed.
        for &a in axes {
            self.per_axis_homing(a)?;
        }
        let hops = axes.iter().map(|&a| self.plan_hop(a));
        Ok(hops
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// The hop of `axis` before a homing that includes it (`homing { hop }`,
    /// [`crate::Machine::home_moved`]), planned without moving: `None` for
    /// no hop (0, a homed axis already at the limit it hops toward, or
    /// [`Inner::blind_hop`] leaves none). Homed: to here + hop clamped to
    /// the axis limits; unhomed: a blind move of the axis's motors by
    /// [`Inner::blind_hop`]. Any problem is a
    /// [`MachineError::Refused`] (nothing moved).
    pub(crate) fn plan_hop(&self, axis: Axis) -> Result<Option<Hop>, MachineError> {
        let ac = self.cfg.axis(axis);
        let Some(h) = ac.homing.as_ref() else {
            return Ok(None);
        };
        if h.hop == 0.0 {
            return Ok(None);
        }
        let refuse = |m: String| MachineError::Refused(format!("homing {axis}: hop: {m}"));
        let (kind, d) = if self.homed[axis.index()] {
            let here = self
                .referenced_coord(axis)
                .map_err(|e| refuse(e.to_string()))?;
            let to = (here + h.hop).clamp(ac.min, ac.max);
            if (to - here).abs() < 1e-9 {
                return Ok(None);
            }
            (HopKind::To(to), to - here)
        } else {
            for i in 0..self.motors.len() {
                self.axis_share(i, axis).map_err(refuse)?;
            }
            let d = self.blind_hop(axis, h)?;
            if d == 0.0 {
                return Ok(None);
            }
            (HopKind::Blind(d), d)
        };
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(None, u, h.speed, Some(h.accel));
        planner::plan(d.abs(), v, a).map_err(refuse)?;
        Ok(Some(Hop {
            axis,
            kind,
            speed: h.speed,
            accel: h.accel,
        }))
    }

    /// How far an unhomed `axis` hops, mm: a written `hop` whole, every
    /// time. The default one only as far as Z then stands no higher than
    /// the hop above where the first one found it
    /// ([`Inner::default_hop_from`]): nothing after a homing that failed
    /// up there, the whole hop after one that was cut short at the bed.
    fn blind_hop(&self, axis: Axis, h: &kiseki_config::HomingConfig) -> Result<f64, MachineError> {
        let Some((from, absolute)) = self.default_hop_from.filter(|_| !h.hop_set) else {
            return Ok(h.hop);
        };
        let (here, now_absolute) = self.homing_coord_here(axis)?;
        if absolute != now_absolute {
            // Not comparable: not lifted again.
            return Ok(0.0);
        }
        let d = (from + h.hop - here).min(h.hop);
        Ok(if d < HOP_LEAST { 0.0 } else { d })
    }

    /// Run a hop from [`Inner::plan_hop`]; `moved` is set once it may have
    /// moved (anything but a refusal), then the abort point.
    pub(crate) fn run_hop(&mut self, hop: &Hop, moved: &mut bool) -> Result<(), MachineError> {
        // A move outside the queue, as every homing move.
        self.last_dir = None;
        self.seg_budget.reset();
        // Before the move: one that is cut short counts too. A homed Z's hop
        // counts as well, for the homings after one that failed up there.
        let here = self.homing_coord_here(hop.axis)?;
        if hop.axis == Axis::Z {
            self.default_hop_from.get_or_insert(here);
        }
        let away = |z: f64| -self.homing_dir(hop.axis) * z;
        let from = &self.hop_from[hop.axis.index()];
        if from.is_none_or(|f| f.1 != here.1 || away(here.0) < away(f.0)) {
            self.hop_from[hop.axis.index()] = Some(here);
        }
        let r = match hop.kind {
            HopKind::To(to) => {
                let homed = self.homed;
                self.retract_axis_to(hop.axis, to, hop.speed, hop.accel, homed)
            }
            HopKind::Blind(d) => self.axis_move(hop.axis, d, hop.speed, hop.accel),
        };
        *moved |= !matches!(r, Err(MachineError::Refused(_)));
        r?;
        self.abort_point(hop.axis)
    }

    /// +1 for an `axis` that homes toward `max`, else -1.
    fn homing_dir(&self, axis: Axis) -> f64 {
        match self.cfg.axis(axis).homing.as_ref().map(|h| h.direction) {
            Some(Direction::Max) => 1.0,
            _ => -1.0,
        }
    }

    /// How much farther from its endstop than without the hop `axis` stands
    /// now, mm, at most its `hop`. An approach's bound counts from where the
    /// axis stood before the hop, so it runs this much longer: it finds the
    /// endstop from every place it did without a hop and ends no lower.
    /// Also right after a homing that failed before this axis's turn, whose
    /// hop the next one need not repeat.
    pub(crate) fn hopped_away(&self, axis: Axis) -> Result<f64, MachineError> {
        let ai = axis.index();
        let (Some(h), Some((from, absolute))) = (&self.cfg.axis(axis).homing, self.hop_from[ai])
        else {
            return Ok(0.0);
        };
        let (here, now_absolute) = self.homing_coord_here(axis)?;
        if absolute != now_absolute {
            return Ok(0.0);
        }
        Ok((-self.homing_dir(axis) * (here - from)).clamp(0.0, h.hop.abs()))
    }

    /// What can stop the homing of `axes` and can be asked before the hop:
    /// asked here, while nothing has moved and every axis keeps its homing.
    /// An error leaves the homed axes homed, but for Z with an implausible
    /// eddy probe reading. `Some`: the height that probe read
    /// ([`Inner::eddy_before_hop`]).
    pub(crate) fn check_before_hop(
        &mut self,
        axes: &[Axis],
        z_hops: bool,
    ) -> Result<Option<f64>, MachineError> {
        for &axis in axes {
            // A switch that cannot be read; how it reads is judged later.
            if let Err(e) = self.endstop_state(axis) {
                return Err(MachineError::Refused(format!("homing {axis}: {e}")));
            }
            self.clocks_before_hop(axis)?;
        }
        if z_hops && axes.contains(&Axis::Z) && self.cfg.axis(Axis::Z).eddy_probe.is_some() {
            let r = self.eddy_before_hop();
            self.abort_point(Axis::Z)?;
            if r.is_err() {
                // As by a homing without a hop.
                self.homed[2] = false;
            }
            return r;
        }
        Ok(None)
    }

    /// The clock check of `axis`'s approach, with its retries.
    fn clocks_before_hop(&mut self, axis: Axis) -> Result<(), MachineError> {
        let ac = self.cfg.axis(axis);
        let sensor = if axis == Axis::Z && ac.eddy_probe.is_some() {
            self.cfg.eddy_probe.as_ref().map(|p| p.device)
        } else {
            ac.endstop.as_ref().map(|e| e.device)
        };
        let mut involved: Vec<usize> = sensor.into_iter().collect();
        for &i in self.kin.axis_motors(axis) {
            involved.push(self.motors[i].device);
        }
        involved.sort_unstable();
        involved.dedup();
        let mut retries = 0;
        loop {
            let policy = kiseki_host::trigger::ClockPolicy::default();
            match kiseki_host::trigger::ensure_clocks(policy, &mut self.devs, &involved) {
                Ok(()) => return Ok(()),
                Err(HostError::ClockQuality { .. }) if retries < 3 => retries += 1,
                Err(HostError::ClockQuality {
                    device,
                    uncertainty,
                }) => {
                    return Err(MachineError::Refused(format!(
                        "homing {axis}: clock model of device `{}` too poor ({uncertainty:?}, limit {:?}) after {retries} retries; nothing moved; try again",
                        self.dname(device),
                        self.clock_limit(device)
                    )));
                }
                Err(e) => return Err(MachineError::Refused(format!("homing {axis}: {e}"))),
            }
        }
    }

    /// The error of a [`crate::Machine::home_moved`] that failed on `a`
    /// (its hop or its homing) after something of the call had moved:
    /// every axis unhomed, and never [`MachineError::Refused`].
    /// `z_hopped`: Z's hop of the call ran, so a refusal's "Z did not
    /// move" is not true any more.
    pub(crate) fn homing_failed_after_move(
        &mut self,
        a: Axis,
        e: MachineError,
        z_hopped: bool,
    ) -> MachineError {
        self.homed = [false; 3];
        let e = self.guard_stop_unhomed_every_axis(e);
        // Z homing in place refused at the X/Y home corner after X and Y
        // homed (a bare `G28`): advice that works with X and Y unhomed
        // again.
        let coil = match &e {
            MachineError::Refused(m) if a == Axis::Z && m.contains("eddy probe coil is at") => {
                self.eddy_probe_coil_outside_after_xy()
            }
            _ => None,
        };
        if let Some(msg) = coil {
            return MachineError::Homing { axis: a, msg };
        }
        match e {
            // A later axis refused after an earlier one moved: not a
            // refusal any more.
            MachineError::Refused(m) => {
                // The `Homing` error names the axis itself: not twice
                // ("homing Z: homing z: ...").
                let m = if z_hopped {
                    m.replace("Z did not move", "Z did not move after its hop")
                } else {
                    m
                };
                let m = [
                    format!("homing {a}: "),
                    format!("homing {}: ", a.to_string().to_lowercase()),
                ]
                .iter()
                .find_map(|p| m.strip_prefix(p.as_str()))
                .map_or(m.clone(), str::to_string);
                // Its advice homes Z alone, which needs X and Y homed:
                // every axis here.
                let m = match m.strip_suffix(crate::guard::GUARD_RAISE_Z_ADVICE) {
                    Some(head) => format!("{head}{}", crate::guard::GUARD_RAISE_Z_ADVICE_ALL),
                    None => m,
                };
                MachineError::Homing {
                    axis: a,
                    msg: format!("{m} (after this homing had moved: every axis is unhomed)"),
                }
            }
            e => e,
        }
    }

    /// Check every stage of homing `axis` before any motion: config, both
    /// triggered approaches (planned and queueable whole), the back-offs
    /// and the retract target. Refused if anything would fail.
    pub(crate) fn validate_homing(&mut self, axis: Axis) -> Result<(), MachineError> {
        if axis == Axis::Z && self.cfg.axis(axis).eddy_probe.is_some() {
            return self.validate_eddy_probe_homing();
        }
        if axis == Axis::Z
            && let Some(n) = self.cfg.axis(axis).load_cell.clone()
        {
            return self.validate_load_cell_homing(&n);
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
        if axis == Axis::Z && h.xy.is_some() && self.toolhead().is_err() {
            return Err(MachineError::Refused(format!(
                "homing Z: the move to the Z `xy-position`: {NO_POSITION_FOR_HOMING}"
            )));
        }
        let Some(es) = cfg.axis(axis).endstop.clone() else {
            return Err(self.homing_err(axis, "no endstop"));
        };
        // A floating input (no pull anywhere) that reads triggered is
        // almost certainly a wiring or config mistake (e.g. an
        // open-collector probe without a pull-up): refuse before any
        // motion instead of backing off blind.
        if ac.endstop_floating() && self.endstop_state(axis)?.is_some_and(|e| e.2) {
            return Err(MachineError::Refused(format!(
                "homing {axis}: endstop {} reads triggered and nothing pulls its line (no resistor on the board, `pull=\"none\"`): a floating input; set `pull=\"up\"` (switch or open-collector probe to GND) or check the wiring",
                es.name
            )));
        }
        // Sensorless: the stall move needs the detection bring-up wrote
        // (checked again where the drivers are switched, `with_stall_drive`).
        if let Some(st) = &ac.stall {
            self.stall_detection_on(&format!("homing {axis}"), st.stepper)?;
        }
        let dir = if h.direction == Direction::Min {
            -1.0
        } else {
            1.0
        };
        let travel = (ac.max - ac.min) + 2.0 * h.retract + h.hop.abs();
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

    /// Z with `xy-position`: move X/Y there at the current Z (any hop ran
    /// before, [`Inner::run_hop`]) at the homing `xy-speed` and the X/Y
    /// homing acceleration, before anything of the Z homing itself, so Z homes over the chosen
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
            let cur = self.homing_toolhead(axis)?;
            let homed = self.homed;
            self.move_toolhead(cur, [x, y, cur[2]], h.xy_speed, Some(h.xy_accel), homed)?;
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
        if axis == Axis::Z
            && let Some(n) = self.cfg.axis(axis).load_cell.clone()
        {
            return self.home_load_cell_run(&n, moved);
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
        // 2 x retract away from the endstop, less what earlier attempts
        // already moved (`Inner::back_off_end`).
        // Read only for an axis homed before (a kinematics with no position
        // until homed has none to give otherwise); without one it is read
        // from the axis's own motors, and counts as unknown where it
        // cannot be.
        let here = if self.homed[axis.index()] {
            self.referenced_coord(axis).ok()
        } else {
            None
        };
        self.homed[axis.index()] = false;
        let dir = if h.direction == Direction::Min {
            -1.0
        } else {
            1.0
        };
        // Before a back-off, which is not part of the hop.
        let hopped = self.hopped_away(axis)?;
        let mut backed_off = false;
        if triggered {
            // Pressed before the approach (an axis resting on its switch):
            // back off, then it must read open. Unhomed this is the one
            // blind move of homing: 2 x retract away from the endstop, and
            // never past where the first such back-off was to end.
            backed_off = true;
            let mut d = h.retract * 2.0;
            if let Some(here) = here {
                let room = if dir < 0.0 {
                    ac.max - here
                } else {
                    here - ac.min
                };
                d = d.min(room.max(0.0));
            } else if let Some(left) = self.back_off_left(axis, dir)? {
                if left < BACK_OFF_LEAST {
                    return Err(self.homing_err(
                        axis,
                        "the endstop still reads triggered after an earlier homing backed off, so the axis does not back off again: check its wiring and `trigger=` (run `endstops` with the switch open and pressed); if the axis really is on its switch, move it off first",
                    ));
                }
                d = d.min(left);
            }
            // Before the move, as one that is cut short counts too, and
            // before the return below: the axis is unhomed from here on.
            let (from, absolute) = self.homing_coord_here(axis)?;
            self.back_off_end[axis.index()] = Some((from - dir * d, absolute));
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
                let d = (d * 100.0).round() / 100.0;
                return Err(self.homing_err(
                    axis,
                    format!(
                        "the endstop stays triggered after backing off {d} mm: check its wiring and `trigger=` (run `endstops` with the switch open and pressed)"
                    ),
                ));
            }
        }
        // The switch reads open: it is not stuck.
        self.back_off_end[axis.index()] = None;
        // At most the whole travel plus a little: from anywhere on the axis
        // the endstop is within the travel. Wrong polarity is caught above;
        // a wrong direction or a dead sensor drives into the far end for at
        // most this distance at `speed` (verify both with `endstops` and a
        // short jog before the first homing). Counted from below the hop.
        let travel = (ac.max - ac.min) + 2.0 * h.retract + hopped;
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
            let homed = self.homed;
            self.retract_axis_to(axis, h.position - dir * h.retract, h.speed, h.accel, homed)?;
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
        self.retract_axis_to(axis, h.position - dir * h.retract, h.speed, h.accel, check)?;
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
        let homed = self.homed;
        self.retract_axis_to(axis, h.position - dir * h.retract, h.speed, h.accel, homed)?;
        let correction = slow.shift;
        Ok(HomingReport {
            axis,
            correction,
            approaches: vec![fast, slow],
            eddy_probe: None,
            notes: Vec::new(),
        })
    }

    /// How far an unhomed `axis` that homes towards `dir` may still back
    /// off, mm: to [`Inner::back_off_end`]. `None`: no back-off since its
    /// switch last read open.
    fn back_off_left(&self, axis: Axis, dir: f64) -> Result<Option<f64>, MachineError> {
        let Some((end, absolute)) = self.back_off_end[axis.index()] else {
            return Ok(None);
        };
        let (here, now_absolute) = self.homing_coord_here(axis)?;
        // Not comparable: no further.
        Ok(Some(if absolute == now_absolute {
            (here - end) * dir
        } else {
            0.0
        }))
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
                let r = self.axis_share(i, axis)?;
                Ok((i, m.target_for(m.mm() + r * d).1))
            })
            .collect::<Result<_, String>>()
            .map_err(|m| MachineError::Refused(format!("{axis}: {m}")))?;
        self.axis_move_to(axis, &targets, d, speed, accel)
    }

    /// The motors to `targets` along `axis` with the profile of a move of
    /// `d` mm of the axis (its constant shares give the limits).
    pub(crate) fn axis_move_to(
        &mut self,
        axis: Axis,
        targets: &[(usize, i128)],
        d: f64,
        speed: f64,
        accel: f64,
    ) -> Result<(), MachineError> {
        let mut u = [0.0; 3];
        u[axis.index()] = 1.0;
        let (v, a) = self.limits(None, u, speed, Some(accel));
        let prof = planner::plan(d.abs(), v, a).map_err(MachineError::Refused)?;
        self.execute(targets, Some(&prof), d.abs()).map(|_| ())
    }

    /// [`crate::Machine::force_move`] under the lock: relative motor move
    /// by toolhead-axis distances `d`, no limits; moved axes unhomed.
    pub(crate) fn force_move(
        &mut self,
        d: [f64; 3],
        speed: f64,
    ) -> Result<MoveReport, MachineError> {
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        // Each axis's constant share (an axis not moved needs none): no
        // toolhead position is needed (proposal 5.3, `PerAxis` only).
        let targets: Vec<(usize, i128)> = (0..self.motors.len())
            .filter(|&i| self.motors[i].e == 0.0)
            .map(|i| {
                let m = &self.motors[i];
                let mut r = [0.0; 3];
                for a in Axis::ALL {
                    r[a.index()] = match self.axis_share(i, a) {
                        Ok(c) => c,
                        Err(_) if d[a.index()] == 0.0 => 0.0,
                        Err(e) => return Err(e),
                    };
                }
                let delta = r[0] * d[0] + r[1] * d[1] + r[2] * d[2];
                Ok((i, m.target_for(m.mm() + delta).1))
            })
            .collect::<Result<_, String>>()
            .map_err(|m| MachineError::Refused(format!("force move: {m}")))?;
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

    /// The motor of `stepper`; without one the error lists the names.
    pub(crate) fn stepper_named(&self, op: &str, stepper: &str) -> Result<usize, MachineError> {
        let mut all = self.motors.iter().map(|m| m.stepper.as_str());
        all.clone().position(|s| s == stepper).ok_or_else(|| {
            let names: Vec<&str> = all.by_ref().collect();
            MachineError::Refused(format!(
                "{op}: there is no stepper `{stepper}` ({})",
                names.join(", ")
            ))
        })
    }

    /// [`crate::Machine::stepper_buzz`] under the lock.
    pub(crate) fn stepper_buzz(&mut self, stepper: &str) -> Result<(), MachineError> {
        const OP: &str = "stepper-buzz";
        let i = self.stepper_named(OP, stepper)?;
        let axes: Vec<(Axis, f64)> = Axis::ALL
            .into_iter()
            .filter_map(|a| Some((a, self.axis_share(i, a).ok().filter(|s| *s != 0.0)?)))
            .collect();
        // Up for a Z motor, whichever way its share counts. A belt motor
        // and the extruder's go by their own direction.
        let (axis, by) = match axes[..] {
            [(a, share)] if self.motors[i].e == 0.0 => (Some(a), share * crate::BUZZ_MM),
            _ => (None, crate::BUZZ_MM),
        };
        // Whole microsteps, the same number there as back.
        let spm = self.motors[i].spm;
        let by = (by * spm).round() / spm;
        for _ in 0..crate::BUZZ_CYCLES {
            self.apply_corrections(OP, axis, &[(i, by)], crate::STEPPER_MOVE_SPEED)?;
            if let Err(e) = self.apply_corrections(OP, axis, &[(i, -by)], crate::STEPPER_MOVE_SPEED)
            {
                // It stands off its place, and that is counted.
                for (a, _) in &axes {
                    self.homed[a.index()] = false;
                }
                return Err(e);
            }
            let clk = self.clock();
            let from = clk.now();
            loop {
                self.probe_abort_point(OP)?;
                let left = crate::BUZZ_PAUSE.saturating_sub(clk.elapsed(from));
                if left.is_zero() {
                    break;
                }
                self.wait_serviced(left.min(std::time::Duration::from_millis(20)))?;
            }
        }
        Ok(())
    }

    /// [`crate::Machine::force_move_stepper`] under the lock.
    pub(crate) fn force_move_stepper(
        &mut self,
        stepper: &str,
        distance: f64,
        speed: f64,
    ) -> Result<(Axis, f64), MachineError> {
        const OP: &str = "force-move";
        let refused = |m: String| MachineError::Refused(format!("{OP}: {m}"));
        let i = self.stepper_named(OP, stepper)?;
        if self.motors[i].e != 0.0 {
            return Err(refused(format!("stepper `{stepper}` drives no axis")));
        }
        let mut drives = Vec::new();
        for a in Axis::ALL {
            let share = self.axis_share(i, a).map_err(refused)?;
            if share != 0.0 {
                drives.push((a, share));
            }
        }
        let (axis, share) = match drives[..] {
            [one] => one,
            [] => return Err(refused(format!("stepper `{stepper}` drives no axis"))),
            _ => {
                return Err(refused(format!(
                    "stepper `{stepper}` drives more than one axis, so by itself it moves the toolhead along neither: move an axis (X=, Y=)"
                )));
            }
        };
        let others = self.kin.axis_motors(axis).len() > 1;
        if others && distance.abs() > crate::STEPPER_MOVE_MAX {
            return Err(refused(format!(
                "{distance} mm is too far for `{stepper}` alone: {axis} has other motors, and moving one of them racks the mechanics; at most {} mm at a time",
                crate::STEPPER_MOVE_MAX
            )));
        }
        // Whole microsteps, the same number there as back.
        let spm = self.motors[i].spm;
        let d = (share * distance * spm).round() / spm;
        if d == 0.0 {
            return Err(refused(format!(
                "{distance} mm is less than half a microstep of `{stepper}`: nothing to move"
            )));
        }
        // An error that is no fault moved nothing.
        let moved = self.apply_corrections(OP, Some(axis), &[(i, d)], speed)?;
        self.homed[axis.index()] = false;
        Ok((axis, moved.first().map_or(0.0, |m| m / share)))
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
            return self.set_reference(
                axis,
                &rep,
                &members,
                position,
                speed,
                backed_off,
                clock_retries,
            );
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
        sampler: Option<&mut dyn MoveSampler>,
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
    /// motor, the machine motor index (`members`). An eddy trigger runs
    /// inside an eddy hold ([`Inner::eddy_hold`], K-553).
    pub(crate) fn run_triggered(
        &mut self,
        motors: Vec<MotorMove>,
        members: Vec<usize>,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
        sampler: Option<&mut dyn MoveSampler>,
    ) -> Result<(TriggeredReport, Vec<usize>), TrigErr> {
        if !matches!(
            cond,
            TriggerCondition::EddyProbe { .. } | TriggerCondition::EddyContact { .. }
        ) {
            return self.run_triggered_now(motors, members, sensor, cond, min_us, sampler);
        }
        self.eddy_hold().map_err(TrigErr::Refused)?;
        let r = self.run_triggered_now(motors, members, sensor, cond, min_us, sampler);
        self.eddy_release();
        r
    }

    fn run_triggered_now(
        &mut self,
        motors: Vec<MotorMove>,
        members: Vec<usize>,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
        sampler: Option<&mut dyn MoveSampler>,
    ) -> Result<(TriggeredReport, Vec<usize>), TrigErr> {
        // A joined group is one stream, its leader's, and a stop group
        // names the leader only (the device refuses a follower there):
        // followers are left out of the move and their results derived
        // from the leader's afterwards, in the caller's order.
        let all = members.clone();
        if all.iter().all(|&i| !self.is_follower(i)) {
            return self.run_triggered_streams(motors, members, sensor, cond, min_us, sampler);
        }
        for &i in &all {
            if let Some(f) = self.groups.follow[i]
                && !all.contains(&f.leader)
            {
                return Err(TrigErr::Refused(MachineError::Refused(format!(
                    "stepper `{}` is in a joined motor group with `{}`: it moves only with its group",
                    self.motors[i].stepper, self.motors[f.leader].stepper
                ))));
            }
        }
        // The report gives the leaders' positions from the device; the
        // followers' are derived, so they are checked before the move (a
        // device that lost its grouping would move the leader alone).
        if let Err(l) = self.check_followers_at_rest(&all) {
            return Err(TrigErr::Host(HostError::Invalid(l.reason)));
        }
        let (motors, members): (Vec<MotorMove>, Vec<usize>) = motors
            .into_iter()
            .zip(members)
            .filter(|&(_, i)| !self.is_follower(i))
            .unzip();
        let (mut rep, members) =
            self.run_triggered_streams(motors, members, sensor, cond, min_us, sampler)?;
        let mut out = Vec::with_capacity(all.len());
        for &i in &all {
            let (lead, f) = match self.groups.follow[i] {
                Some(f) => (f.leader, Some(f)),
                None => (i, None),
            };
            let Some(k) = members.iter().position(|&j| j == lead) else {
                continue;
            };
            let mut r = rep.motors[k];
            if let Some(f) = f {
                use crate::motor_groups::derived;
                r.motor = self.motors[i].index;
                r.start_position = derived(r.start_position, f);
                r.planned_end = derived(r.planned_end, f);
                r.at_trigger = r.at_trigger.map(|p| derived(p, f));
                r.final_position = derived(r.final_position, f);
                r.overshoot = r.at_trigger.map(|a| r.final_position - a);
            }
            out.push(r);
        }
        rep.motors = out;
        Ok((rep, all))
    }

    fn run_triggered_streams(
        &mut self,
        motors: Vec<MotorMove>,
        members: Vec<usize>,
        sensor: usize,
        cond: TriggerCondition,
        min_us: f64,
        mut sampler: Option<&mut dyn MoveSampler>,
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
            c @ (TriggerCondition::EddyProbe { .. }
            | TriggerCondition::EddyContact { .. }
            | TriggerCondition::LoadCell { .. }) => c,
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
        self.history_move();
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
        let rep = match rep {
            Ok(r) => r,
            Err(e) => {
                use kiseki_proto::GroupError::{EddyProbeNotReady, LoadCellNotReady};
                let refused = matches!(
                    e,
                    HostError::ClockQuality { .. }
                        | HostError::Group(EddyProbeNotReady | LoadCellNotReady)
                );
                self.history_moved(refused);
                return Err(TrigErr::Host(e));
            }
        };
        // Late steps are not where their ticks say, also where the reference
        // stands (`late_steps` is about that alone).
        let mut sound = rep.step_lags.iter().all(|&(d, lag)| {
            let ticks = LATE_STEPS_MOTION_TICKS * self.devs[d].info.caps.motion_tick_ticks;
            lag.as_secs_f64() * self.devs[d].clock.rate <= f64::from(ticks)
        });
        for ((spec, r), &i) in mv.motors.iter().zip(&rep.motors).zip(&members) {
            let mut m = kiseki_host::motion::Mirror::new(r.start_position);
            let ran = u64::from(r.final_stream_ticks);
            if spec.segments.iter().all(|s| m.push(s).is_ok())
                && m.position_at(ran) == Some(r.final_position)
            {
                self.history_stream(i, &m, r.start_tick_ext, ran);
            } else {
                sound = false;
            }
        }
        self.history_moved(sound);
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
        let members = self.kin.axis_motors(axis).to_vec();
        let mut motors = Vec::new();
        for &i in &members {
            let m = &self.motors[i];
            let dev = &self.devs[m.device];
            let mt = f64::from(dev.info.caps.motion_tick_ticks.max(1));
            let ph = Phases::new(&prof, dev.clock.rate.max(1.0) / mt)?;
            let delta = self.axis_share(i, axis)? * d * m.spm * m.sign;
            let segs = planner::motor_segments(
                delta,
                &ph,
                crate::machine::step_cap(self.step_limit(m.device)),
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

    /// A diagnostic line (the daemon's stderr) per motor device whose
    /// steps lagged its clock during a triggered move that gives a
    /// reference, also under the refusal bound: any lag is abnormal, and
    /// this is where a hardware run sees it (K-793).
    pub(crate) fn note_step_lags(&self, what: &str, rep: &TriggeredReport) {
        for &(d, lag) in &rep.step_lags {
            note!(
                "{what}: device `{}` steps lagged its clock by {} us during the move",
                self.dname(d),
                (lag.as_secs_f64() * 1e6).round()
            );
        }
    }

    /// Shift the axis so that its position at the trigger tick is
    /// `position`. Works from the motors and the axis's constant shares
    /// (proposal 5.3): the toolhead position is used where the kinematics
    /// gives one (always for the linear kinds); without one the motors
    /// that move only this axis are referenced on their own and the shift
    /// is reported as 0 (there was no position to correct), and coupled
    /// motors are a homing error (nothing changed). The motors are at rest.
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
    ) -> Result<Approach, MachineError> {
        self.note_step_lags(&format!("homing {}", axis.name()), rep);
        // A motor device that ran late where the trigger tick cannot
        // account for it: the mirror at the trigger tick is not where the
        // motors were (K-793). Nothing is shifted.
        if let Some(l) = rep.late_steps {
            return Err(self.homing_err(
                axis,
                format!(
                    "{}; the reference is refused: home again",
                    l.reason(&self.dname(l.device))
                ),
            ));
        }
        // The event comes at the homing's end.
        self.reference_lost(Which::Axis(axis), MotorChange::Homed);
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
        let (trig, absolute) = self.homing_coord(axis, &at)?;
        let (from, _) = self.homing_coord(axis, &start_mm)?;
        let shift = position - trig;
        // Per motor its shares along X, Y, Z: `pure` (moves only this
        // axis) needs the other two to be a constant 0; any share this
        // motor lacks makes it coupled.
        let mut rows = Vec::with_capacity(self.motors.len());
        for i in 0..self.motors.len() {
            let r = Axis::ALL.map(|a| self.kin.const_share(i, a));
            let pure = (0..3).all(|j| j == ai || r[j] == Some(0.0));
            let coupled = !(pure && r[ai].is_some_and(|c| c != 0.0) && members.contains(&i));
            let c = self
                .axis_share(i, axis)
                .map_err(|m| self.homing_err(axis, m))?;
            if coupled && !absolute && c != 0.0 {
                return Err(self.homing_err(
                    axis,
                    format!(
                        "stepper `{}` also moves another axis, and the kinematics gives no toolhead position at the trigger to set its reference from",
                        self.motors[i].stepper
                    ),
                ));
            }
            rows.push((c, coupled));
        }
        for (i, (m, (c, coupled))) in self.motors.iter_mut().zip(rows).enumerate() {
            if !coupled {
                // A motor that moves only this axis (cartesian, every Z
                // motor of a gantry): its own whole microstep at the
                // trigger is the reference, so motors that stopped one
                // microstep apart (rounding direction) agree afterwards.
                m.offset_mm += c * position - at[i];
            } else {
                // Coupled motors (CoreXY A/B): shift along the axis only.
                m.offset_mm += c * shift;
            }
        }
        Ok(Approach {
            speed,
            // No position before: nothing was corrected.
            shift: if absolute { shift } else { 0.0 },
            travel: (trig - from).abs(),
            overshoot,
            uncertainty: unc,
            stop_latency: rep.stop_latency(),
            backed_off,
            clock_retries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A miss with every motor at its planned end is a healthy miss unless
    /// the sensor device lost its arming or answered neither its group list
    /// nor its disarm (K-355; the machine-level paths are in
    /// `tests/integration/homing_halted.rs`).
    #[test]
    fn ended_early_counts_a_lost_arming_and_an_unanswered_sensor() {
        use kiseki_host::trigger::{MotorResult, Outcome, TriggeredReport};
        let m = MotorResult {
            device: 0,
            motor: 0,
            start_tick: 0,
            start_tick_ext: 0,
            start_position: 0,
            planned_end: 100,
            trigger_tick: None,
            at_trigger: None,
            final_position: 100,
            final_stream_ticks: 10,
            overshoot: None,
            at_trigger_uncertainty: None,
        };
        let rep = TriggeredReport {
            outcome: Outcome::NotTriggered,
            trigger_tick: None,
            motors: vec![m],
            stops: Vec::new(),
            unreachable: Vec::new(),
            recovered: Vec::new(),
            lost_arming: Vec::new(),
            unanswered: Vec::new(),
            reference_uncertainty: None,
            late_steps: None,
            step_lags: Vec::new(),
        };
        assert!(!Inner::ended_early(&rep));
        let lost = TriggeredReport {
            lost_arming: vec![1],
            ..rep.clone()
        };
        assert!(Inner::ended_early(&lost));
        let silent = TriggeredReport {
            unreachable: vec![1],
            unanswered: vec![1],
            ..rep.clone()
        };
        assert!(Inner::ended_early(&silent));
        // A sensor device that missed only its disarm (the list answered)
        // is not `unanswered` (the host decides); `unreachable` alone does
        // not end the approach early.
        let late = TriggeredReport {
            unreachable: vec![1],
            ..rep
        };
        assert!(!Inner::ended_early(&late));
    }

    /// Homing's own texts for a kinematics without a position before the
    /// reference, or one that homes in motor space: never "home first"
    /// (K-592; run end to end with the test-only variant, K-593).
    #[test]
    fn homing_refusals_never_send_the_user_to_home_first() {
        let m = MachineError::Refused(crate::kinematics::motors_homing_refusal(Axis::X));
        let h = MachineError::Homing {
            axis: Axis::Z,
            msg: NO_POSITION_FOR_HOMING.into(),
        };
        for e in [m, h] {
            let t = e.to_string();
            assert!(!t.contains("home first"), "{t}");
            assert!(!t.contains("G28"), "{t}");
        }
        assert_ne!(MachineError::NoPosition.to_string(), NO_POSITION_FOR_HOMING);
    }
}
