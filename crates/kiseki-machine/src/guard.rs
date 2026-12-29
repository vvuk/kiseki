// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy travel guard (beans ksk-3mdo, slice 1, and ksk-hmok, slice 2): the low travels with
//! the eddy probe as the Z endstop run as triggered moves ([`GuardedTravel`]): the X/Y travel
//! of a bed measurement ([`Inner::measure_bed`]: `probe.at`, Z tilt, bed mesh), its Z descent
//! to `scan-height`, and eddy Z homing's move to the Z `xy-position` (which is also Z tilt's
//! travel back to the homing point when it homes Z again). The trigger is the device's eddy
//! threshold ([`TriggerCondition::EddyProbe`], the one Z homing arms) at the **guard height**
//! `g`: the calibrated height under the coil fell to `g` or below. The
//! motors stop on the device (relayed by the host when the coil is on
//! another device, with the keepalive), and the measurement is refused with where it happened and how close the bed was;
//! the machine stays Ready.
//!
//! The guard height of each travel is
//! [`kiseki_config::probing::TravelGuard::height_for`]: the larger of the
//! `guard-height` distance and what `guard-slope` needs for that kind of
//! move at its speed ([`kiseki_config::probing::GuardNeed`]: the same in
//! every direction); with `guard-height "off"` the travels are plain
//! moves.
//!
//! The travel is one straight toolhead move planned as
//! [`Inner::move_toolhead`] plans it (the same limits and trapezoid, the
//! same exact whole-microstep targets checked through the mirror), queued
//! whole on every moving motor; a motor whose whole microstep does not
//! change stays out of the group, as [`Inner::execute`] leaves it idle.
//!
//! On a stop ([`Inner::guarded_travel`]):
//!
//! 1. Every member's position is the device's read-back (bit-exact against
//!    the mirror); the toolhead is forward kinematics of it.
//! 2. A stationary reading at the stop (`settle-ms` + one `dwell-ms`).
//! 3. Z up (probing: by `scan-height - g` + [`GUARD_LIFT_MARGIN`]; homing:
//!    by its own lift), clamped to Z's `position-max` when Z is homed, a
//!    blind lift otherwise. The guard lifts an unhomed Z blind at most once
//!    until Z homes (this lift and the one before eddy Z homing's move
//!    together, [`Inner::guard_blind_lift`]): a later stop leaves Z where
//!    it stopped and a later homing that would need the lift first is
//!    refused, both with [`GUARD_RAISE_Z_ADVICE`].
//! 4. The speed of the planned profile where the motors stopped above
//!    [`KEEP_HOMED_SPEED`]: the axes the stopped motors drive (X and Y on
//!    CoreXY, the travelling ones on a cartesian printer) are no longer
//!    homed. Z stays homed (its motors were not in the group).
//! 5. [`GuardStop`] is kept on the machine (cleared when the next probing
//!    procedure starts, [`Inner::bed_probe`]) for coarse pre-levelling
//!    (ksk-dscn).
//! 6. The refusal: [`MachineError::Probe`] containing [`GUARD_STOPPED`]
//!    ([`guard_stopped`]).
//!
//! An erroring or stale coil stream, a lost keepalive, a stop the device
//! did not confirm, a halted device or an abort fault the machine, as in
//! eddy Z homing.

use crate::MachineError;
use crate::homing::TrigErr;
use crate::kinematics::KinematicsModel;
use crate::machine::Inner;
use crate::planner::{self, Phases, Profile};
use kiseki_config::Axis;
use kiseki_config::eddy_probe::MapHeight;
use kiseki_host::HostError;
use kiseki_host::motion::Mirror;
use kiseki_host::trigger::{MotorMove, Outcome, TriggeredReport};
use kiseki_motion_eval::{FRAC_BITS, ONE, RawPosition};
use kiseki_proto::{GroupError, TriggerCondition};
use std::time::Duration;

use kiseki_config::probing::GuardNeed;
pub use kiseki_config::probing::{GUARD_HEIGHT_MAX, default_guard_height as guard_height};

/// After a guard stop at or below this speed (mm/s, the planned profile's
/// speed where the motors stopped) the stopped axes stay homed; above it
/// they are marked not homed: the stop has no deceleration and steps may
/// be lost. PROPOSED (decision 1 (a)).
pub const KEEP_HOMED_SPEED: f64 = 50.0;

/// Z after a guard stop rises by `scan-height - g` plus this, mm.
pub const GUARD_LIFT_MARGIN: f64 = 1.0;

/// What to do when the travel guard will not lift an unhomed Z blind
/// again ([`Inner::guard_blind_lift`]).
pub(crate) const GUARD_RAISE_Z_ADVICE: &str = "Raise Z yourself (`FORCE_MOVE Z=<mm>`, or by hand with the motors released) until `eddy probe` reads well above the bed, then home Z";

/// [`GUARD_RAISE_Z_ADVICE`] where every axis is unhomed: the refusal of a
/// second blind lift in a bare `G28` after X and Y had homed
/// (`Machine::home`), where `G28 Z` alone would be refused for X and Y.
pub(crate) const GUARD_RAISE_Z_ADVICE_ALL: &str = "Raise Z yourself (`FORCE_MOVE Z=<mm>`, or by hand with the motors released) until `eddy probe` reads well above the bed, then home all axes (G28)";

/// Appended to a guard stop that failed `Machine::home`
/// ([`Inner::guard_stop_unhomed_every_axis`]), Z lifted after the stop.
pub(crate) const GUARD_HOMING_UNHOMED: &str = "Homing failed after it had moved, so X, Y and Z are not homed: home all axes (G28) once the bed is level.";

/// As [`GUARD_HOMING_UNHOMED`] when Z was not lifted after the stop: the
/// nozzle may be a fraction of a millimetre over the bed, and X/Y homing is
/// not guarded, so Z goes up first.
pub(crate) const GUARD_HOMING_UNHOMED_Z_LOW: &str = "Homing failed after it had moved, so X, Y and Z are not homed, and Z was not lifted: raise Z first (`FORCE_MOVE Z=<mm>`, or by hand with the motors released) until `eddy probe` reads well above the bed, then home all axes (G28) once the bed is level.";

/// What a guard stop says to do about X and Y it unhomed (`axes`, stopped
/// at `stop_speed`); `z_lifted`: Z went up after the stop. Not lifted, the
/// nozzle may be a fraction of a millimetre over the bed and homing X/Y is
/// not guarded, so the advice raises Z first.
pub(crate) fn xy_unhomed_text(axes: &[Axis], stop_speed: f64, z_lifted: bool) -> String {
    if axes.is_empty() {
        return String::new();
    }
    let names: Vec<&str> = axes
        .iter()
        .map(|a| if *a == Axis::X { "X" } else { "Y" })
        .collect();
    let first = if z_lifted {
        ""
    } else {
        "raise Z first (Z was not lifted) until `eddy probe` reads well above the bed, then "
    };
    format!(
        " {} stopped abruptly at {stop_speed:.0} mm/s (more than {KEEP_HOMED_SPEED} mm/s) and {} no longer homed: {first}home {}.",
        names.join(" and "),
        if names.len() > 1 { "are" } else { "is" },
        names.join(" ")
    )
}

/// The sentence a guard stop in a failed `Machine::home` gets
/// ([`GUARD_HOMING_UNHOMED`] or [`GUARD_HOMING_UNHOMED_Z_LOW`]).
pub(crate) fn homing_unhomed_text(z_lifted: bool) -> &'static str {
    if z_lifted {
        GUARD_HOMING_UNHOMED
    } else {
        GUARD_HOMING_UNHOMED_Z_LOW
    }
}

/// In the message of every guard stop ([`guard_stopped`]).
pub(crate) const GUARD_STOPPED: &str = "travel stopped by the eddy travel guard";

/// Did a measurement (or a homing) fail because the travel guard stopped
/// the travel (the bed came within the guard height under the coil)?
pub(crate) fn guard_stopped(e: &MachineError) -> bool {
    matches!(e, MachineError::Probe(m) | MachineError::Homing { msg: m, .. } if m.contains(GUARD_STOPPED))
}

/// Which low travel the guard watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardedTravel {
    /// The X/Y travel of a bed measurement, at `scan-height`.
    Travel,
    /// The Z descent to `scan-height` before a bed measurement's travel.
    Descent,
    /// Eddy Z homing's X/Y move to the Z `xy-position` (also Z tilt's
    /// travel back to the homing point), at whatever Z the toolhead is.
    Homing,
}

/// How Z is lifted after a guard stop.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GuardLift {
    /// By how much, mm.
    pub by: f64,
    /// Z is homed: the lift is clamped to `position-max`; else a blind
    /// lift of `by`.
    pub z_known: bool,
}

/// The speed, mm/s, of trapezoid `p` at `s` mm from its start.
pub(crate) fn profile_speed_at(p: &Profile, s: f64) -> f64 {
    let s = s.clamp(0.0, p.distance);
    let up = (2.0 * p.accel * s).sqrt();
    let down = (2.0 * p.accel * (p.distance - s)).sqrt();
    up.min(down).min(p.peak)
}

/// The stationary reading at a guard stop.
#[derive(Debug, Clone, PartialEq)]
pub enum GuardReading {
    /// A calibrated height under the coil, mm.
    Height(f64),
    /// Closer than the lowest calibrated height (the value), mm.
    BelowRange(f64),
    /// Farther than the highest calibrated height (the value), mm.
    AboveRange(f64),
    /// Amplitude-high: no bed seen under the coil.
    Far,
    /// The reading failed (sensor errors, a device error).
    Failed(String),
}

impl std::fmt::Display for GuardReading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GuardReading::Height(h) => write!(f, "reading {h:.2} mm there"),
            GuardReading::BelowRange(h) => {
                write!(
                    f,
                    "reading closer than {h:.2} mm there (below the calibration)"
                )
            }
            GuardReading::AboveRange(h) => write!(
                f,
                "reading farther than {h:.2} mm there (above the calibration)"
            ),
            GuardReading::Far => f.write_str("reading far there (no bed under the coil)"),
            GuardReading::Failed(e) => write!(f, "no reading there ({e})"),
        }
    }
}

/// What the travel guard recorded at its last stop (cleared when the
/// next probing procedure starts). Positions are bed X/Y, mm; heights in
/// the frame the last Z homing set (0 = the bed where Z homing measured
/// it, + = higher, closer to the nozzle).
#[derive(Debug, Clone, PartialEq)]
pub struct GuardStop {
    /// Which travel was stopped.
    pub travel: GuardedTravel,
    /// Nozzle X/Y the travel was going to.
    pub target: (f64, f64),
    /// The guard height, mm (calibrated height under the coil).
    pub guard_height: f64,
    /// The bed was already within the guard height when the travel was
    /// armed: nothing moved in X/Y.
    pub at_start: bool,
    /// Nozzle X/Y at the trigger tick (the bit-exact mirror; exact even if
    /// steps were lost in the stop).
    pub trigger_nozzle: (f64, f64),
    /// Coil X/Y at the trigger tick (nozzle + the eddy probe's `offset`).
    pub trigger_coil: (f64, f64),
    /// Toolhead Z at the trigger (the travel Z; the descent's Z at the
    /// trigger). Meaningless when Z was not homed.
    pub trigger_z: f64,
    /// The bed's height under the coil at the trigger: the Z at the
    /// trigger minus the guard height; `None` when Z was not homed.
    pub bed_height: Option<f64>,
    /// Nozzle X/Y where the motors stopped.
    pub stop_nozzle: (f64, f64),
    /// Coil X/Y where the motors stopped.
    pub stop_coil: (f64, f64),
    /// Toolhead Z where the motors stopped (before the lift).
    pub stop_z: f64,
    /// The stationary reading at the stop.
    pub reading: GuardReading,
    /// Speed of the planned profile where the motors stopped, mm/s.
    pub stop_speed: f64,
    /// Trigger to stop on the motor devices, s (the largest over them),
    /// when the devices recorded it.
    pub stop_latency: Option<f64>,
    /// X and Y still homed after the stop and what followed it: false
    /// after a stop faster than [`KEEP_HOMED_SPEED`] on an axis the
    /// stopped motors drive, and after a stop of eddy Z homing's move in
    /// `Machine::home` (`G28`), whose failure after motion unhomes every
    /// axis. (Z tilt's re-homing keeps X/Y as the stop left them.)
    pub xy_homed: bool,
    /// Z after the lift, if it was lifted.
    pub z_lifted_to: Option<f64>,
}

fn probe_err(msg: impl Into<String>) -> MachineError {
    MachineError::Probe(msg.into())
}

fn xy(v: [f64; 3]) -> (f64, f64) {
    (v[0], v[1])
}

/// A coordinate in a message: at most three decimals, no trailing zeros.
fn mm(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// What the travel planned before arming.
pub(crate) struct Planned {
    from: [f64; 3],
    to: [f64; 3],
    pub(crate) prof: Profile,
    pub(crate) motors: Vec<MotorMove>,
    pub(crate) members: Vec<usize>,
}

/// A guarded move that the coil ended.
struct GuardHit {
    plan: Planned,
    rep: TriggeredReport,
    members: Vec<usize>,
    /// The bed was already that close when the move was armed.
    at_start: bool,
}

impl Inner {
    /// The guard height of a travel with `need` (its kind and speed,
    /// [`GuardNeed`]) for a procedure of reading-window half-width `depth`:
    /// the `probing` settings' [`kiseki_config::probing::TravelGuard::height_for`]
    /// at the configured `scan-height`; `None` when the guard is off.
    pub(crate) fn travel_guard_height(&self, need: GuardNeed, depth: f64) -> Option<f64> {
        let p = &self.cfg.probing;
        p.guard.height_for(p.height.z(), depth, need)
    }

    /// A homing that failed after motion has just unhomed every axis
    /// (`Machine::home`): when the failure is a guard stop, its record and
    /// its message say so ("As
    /// built: slice 2"). Any other error is returned as it is.
    pub(crate) fn guard_stop_unhomed_every_axis(&mut self, e: MachineError) -> MachineError {
        if !guard_stopped(&e) {
            return e;
        }
        let mut z_lifted = false;
        if let Some(gs) = &mut self.guard_stop {
            gs.xy_homed = false;
            z_lifted = gs.z_lifted_to.is_some();
        }
        match e {
            MachineError::Homing { axis, msg } => MachineError::Homing {
                axis,
                msg: format!("{msg} {}", homing_unhomed_text(z_lifted)),
            },
            e => e,
        }
    }

    /// The speeds the guarded moves run at (the probing speed, Z's travel
    /// speed, the kinematics' `max-velocity`) and the time they take to
    /// stop: the same the load check uses.
    pub(crate) fn guard_speeds(&self) -> kiseki_config::probing::GuardSpeeds {
        kiseki_config::probing::GuardSpeeds::of(
            &self.cfg.probing,
            self.cfg.axis(Axis::Z),
            self.cfg.kinematics.max_velocity,
            self.eddy_probe
                .as_ref()
                .map_or(0.0, |p| p.cfg.extra_trigger_s()),
        )
    }

    /// Move the toolhead straight to `to` at `speed` (and `accel`, or the
    /// limits' own without one), watched by the eddy
    /// probe at guard height `g` (see the module docs); `kind` says which
    /// travel it is (messages, record), `offset` is the coil offset and
    /// `lift` the Z lift after a stop. `Ok(())`: the travel reached `to`. A
    /// guard stop is [`MachineError::Probe`] with [`GUARD_STOPPED`]
    /// (machine Ready); every refusal before anything moved is `Probe` or
    /// `OutOfLimits`; every failure of the stop path is `Faulted`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn guarded_travel(
        &mut self,
        op: &str,
        kind: GuardedTravel,
        to: [f64; 3],
        speed: f64,
        accel: Option<f64>,
        offset: (f64, f64),
        g: f64,
        lift: GuardLift,
    ) -> Result<(), MachineError> {
        self.guarded_travel_scanned(op, kind, to, speed, accel, offset, g, lift, None)
    }

    /// [`Inner::guarded_travel`] that also reads the bed on the way when
    /// `scan` is given (`crate::scan`): on `Ok` it holds the readings of
    /// the whole travel, each with the toolhead position it was taken at.
    /// The eddy stream is idle again when this returns, whatever happened.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn guarded_travel_scanned(
        &mut self,
        op: &str,
        kind: GuardedTravel,
        to: [f64; 3],
        speed: f64,
        accel: Option<f64>,
        offset: (f64, f64),
        g: f64,
        lift: GuardLift,
        scan: Option<&mut crate::scan::RowScan>,
    ) -> Result<(), MachineError> {
        match self.guarded_run(op, to, speed, accel, g, scan)? {
            None => Ok(()),
            Some(hit) => Err(self.guard_stop_handle(op, kind, &hit, offset, g, lift)),
        }
    }

    /// Move straight to `to` until the coil reads a bed at height `g` or
    /// closer, which is what the move is for: `true` when it did, with the
    /// toolhead where the motors stopped (or where it was, when the coil
    /// read that at the start), `false` when it arrived at `to` first. No
    /// lift, no record, no unhoming. Errors as [`Inner::guarded_travel`].
    pub(crate) fn guarded_search(
        &mut self,
        op: &str,
        to: [f64; 3],
        speed: f64,
        g: f64,
    ) -> Result<bool, MachineError> {
        self.guarded_run(op, to, speed, None, g, None)
            .map(|hit| hit.is_some())
    }

    /// The triggered move of [`Inner::guarded_travel_scanned`] and
    /// [`Inner::guarded_search`]: `None` when it reached `to`.
    fn guarded_run(
        &mut self,
        op: &str,
        to: [f64; 3],
        speed: f64,
        accel: Option<f64>,
        g: f64,
        mut scan: Option<&mut crate::scan::RowScan>,
    ) -> Result<Option<GuardHit>, MachineError> {
        let p = self
            .eddy_probe
            .as_ref()
            .ok_or_else(|| probe_err("the config has no `probe`"))?;
        let map = p
            .map
            .as_ref()
            .ok_or_else(|| probe_err(format!("probe `{}` is not calibrated", p.cfg.name)))?;
        let f = (g > 0.0).then(|| map.freq_at(g)).flatten().ok_or_else(|| {
            probe_err(format!(
                "the travel guard height {g:.3} mm lies outside the calibrated range {:.3}..{:.3} mm of probe `{}`: check `probing {{ guard-height; guard-slope }}` against the calibration; nothing moved",
                map.h_lo, map.h_hi, p.cfg.name
            ))
        })?;
        let cond = TriggerCondition::EddyProbe {
            eddy_probe: 0,
            above: true,
            threshold: p.cfg.data_of_freq(f),
            count: p.cfg.trigger_samples,
        };
        let sensor = p.cfg.device;
        let Some(plan) = self.plan_guarded(to, speed, accel)? else {
            return Ok(None);
        };
        // Every member must stand where the host thinks it is before
        // anything is armed or sent, as `prepare` checks before a plain
        // move: the deltas are computed from the host's positions.
        for &i in &plan.members {
            let l = match self.read_position(i) {
                Ok(p) if !p.moving && p.position == self.motors[i].raw => continue,
                Ok(p) => crate::machine::Lost {
                    device: Some(self.motors[i].device),
                    reason: format!(
                        "{op}: guarded travel: stepper `{}`: device position {} (moving {}) differs from the host's {}; nothing moved",
                        self.motors[i].stepper, p.position, p.moving, self.motors[i].raw
                    ),
                },
                Err(l) => l,
            };
            return Err(self.fault_lost(l));
        }
        let mut retries = 0;
        let (rep, members) = loop {
            let run = match scan.as_deref_mut() {
                Some(s) => self.run_scanned(&plan, sensor, cond, s),
                None => self.run_triggered(
                    plan.motors.clone(),
                    plan.members.clone(),
                    sensor,
                    cond,
                    0.0,
                    None,
                ),
            };
            match run {
                Ok(r) => break r,
                Err(TrigErr::Refused(e)) => return Err(probe_err(format!("guarded travel: {e}"))),
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    // Refused before anything was armed or sent.
                    if retries < 3 {
                        retries += 1;
                        continue;
                    }
                    return Err(probe_err(format!(
                        "guarded travel: clock model of device `{}` too poor ({uncertainty:?}) after {retries} retries; nothing moved; try again",
                        self.dname(device)
                    )));
                }
                Err(TrigErr::Host(HostError::Group(GroupError::EddyProbeNotReady))) => {
                    // Refused at arm: nothing of the travel ran.
                    return Err(probe_err(
                        "the device refused to arm the eddy probe trigger of the guarded travel (no eddy probe sample, or no fresh error-free one): check `eddy probe`; nothing moved",
                    ));
                }
                Err(TrigErr::Host(HostError::Aborted)) => {
                    self.probe_abort_point(op)?;
                    let msg = format!("{op}: guarded travel aborted");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("{op}: guarded travel failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        // The device's read-back, checked bit-exactly against the mirror.
        let mut moved_elsewhere = Vec::new();
        for (r, &i) in rep.motors.iter().zip(&members) {
            if r.start_position != self.motors[i].raw {
                moved_elsewhere.push(format!(
                    "stepper `{}`: device position {} at the start differs from the host's {}",
                    self.motors[i].stepper, r.start_position, self.motors[i].raw
                ));
            }
            self.motors[i].raw = r.final_position;
        }
        if !moved_elsewhere.is_empty() {
            let msg = format!("{op}: guarded travel: {}", moved_elsewhere.join("; "));
            self.fault(msg.clone());
            return Err(MachineError::Faulted(msg));
        }
        let stopped = match &rep.outcome {
            Outcome::Triggered => true,
            Outcome::AlreadyTriggered => false,
            // The bed within g at the destination: every motor had finished
            // when the trigger came, so there was nothing left to stop.
            Outcome::StopUnconfirmed(_)
                if crate::eddy_probe::every_motor_finished_before_the_trigger(&rep) =>
            {
                true
            }
            Outcome::NotTriggered if !Self::ended_early(&rep) => {
                return match scan {
                    Some(s) => self.place_samples(&plan, &rep, s).map(|()| None),
                    None => Ok(None),
                };
            }
            Outcome::NotTriggered => {
                return Err(self.halted_approach(&format!("{op}: guarded travel"), &rep));
            }
            Outcome::Fault(f) => {
                let msg = format!(
                    "{op}: {} during the guarded travel (motion stopped)",
                    crate::eddy_probe::device_fault(f)
                );
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
            Outcome::StopUnconfirmed(_) | Outcome::StoppedAtDeadline => {
                let msg = format!(
                    "{op}: guarded travel ended badly: {:?}; {}",
                    rep.outcome,
                    self.stop_path_detail(&rep, &members)
                );
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
        };
        Ok(Some(GuardHit {
            plan,
            rep,
            members,
            at_start: !stopped,
        }))
    }

    /// Plan the guarded travel to `to`: `None` when no motor changes its
    /// whole microstep (nothing to move). Refuses (nothing sent) a target
    /// outside the X/Y limits or above Z's `position-max` (Z's lower limit
    /// is not checked: a probe trigger can lie below it, as for
    /// [`Inner::probe_move_z`]), a profile or stream that cannot be built,
    /// segments ending off target, a stream longer than the device queue.
    pub(crate) fn plan_guarded(
        &self,
        to: [f64; 3],
        speed: f64,
        accel: Option<f64>,
    ) -> Result<Option<Planned>, MachineError> {
        let from = self.toolhead()?;
        let zc = self.cfg.axis(Axis::Z);
        if to[2] > from[2] + 1e-9 && to[2] > zc.max + 1e-9 {
            return Err(MachineError::OutOfLimits {
                axis: Axis::Z,
                value: to[2],
                min: zc.min,
                max: zc.max,
            });
        }
        for a in [Axis::X, Axis::Y] {
            let i = a.index();
            let c = self.cfg.axis(a);
            if !(to[i] >= c.min - 1e-9 && to[i] <= c.max + 1e-9) {
                return Err(MachineError::OutOfLimits {
                    axis: a,
                    value: to[i],
                    min: c.min,
                    max: c.max,
                });
            }
        }
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if !dist.is_finite() {
            return Err(MachineError::Refused(format!("bad target {to:?}")));
        }
        if dist < 1e-9 {
            return Ok(None);
        }
        // Refused (nothing sent) where the kinematics cannot reach `to` or
        // the line to it.
        self.check_line(from, to)?;
        let mm_to = self.motors_for(to, Some(&self.motor_mm()))?;
        let moving: Vec<(usize, RawPosition)> = self
            .motors
            .iter()
            .zip(mm_to)
            .enumerate()
            .filter(|(_, (m, _))| m.e == 0.0)
            .map(|(i, (m, v))| (i, m.target_for(v).1))
            .filter(|&(i, t)| t >> FRAC_BITS != self.motors[i].raw >> FRAC_BITS)
            .collect();
        if moving.is_empty() {
            return Ok(None);
        }
        let u = [d[0] / dist, d[1] / dist, d[2] / dist];
        let (v, a) = self.limits(Some((from, dist)), u, speed, accel);
        let prof = planner::plan(dist, v, a).map_err(MachineError::Refused)?;
        let mut motors = Vec::new();
        let mut members = Vec::new();
        for (i, target) in moving {
            let m = &self.motors[i];
            let dev = &self.devs[m.device];
            let mt = f64::from(dev.info.caps.motion_tick_ticks.max(1));
            let ph =
                Phases::new(&prof, dev.clock.rate.max(1.0) / mt).map_err(MachineError::Refused)?;
            let delta = (target - m.raw) as f64 / ONE as f64;
            let segs = planner::motor_segments(
                delta,
                &ph,
                crate::machine::step_cap(self.step_limit(m.device)),
                self.opts.max_segment_ticks,
            )
            .map_err(|e| MachineError::Refused(format!("stepper `{}`: {e}", m.stepper)))?;
            let mut mirror = Mirror::new(m.raw);
            for s in &segs {
                mirror
                    .push(s)
                    .map_err(|e| MachineError::Refused(format!("stepper `{}`: {e}", m.stepper)))?;
            }
            if mirror.end_position() >> FRAC_BITS != target >> FRAC_BITS {
                return Err(MachineError::Refused(format!(
                    "stepper `{}`: segments end off target (wire rounding)",
                    m.stepper
                )));
            }
            if segs.len() > usize::from(dev.info.caps.queue_depth) {
                return Err(MachineError::Refused(format!(
                    "the guarded travel needs {} segments on stepper `{}`, the device queue holds {} (triggered moves are queued whole)",
                    segs.len(),
                    m.stepper,
                    dev.info.caps.queue_depth
                )));
            }
            motors.push(MotorMove {
                device: m.device,
                motor: m.index,
                segments: segs,
            });
            members.push(i);
        }
        Ok(Some(Planned {
            from,
            to,
            prof,
            motors,
            members,
        }))
    }

    /// Everything after a guard stop (module docs, steps 2-6): returns the
    /// refusal, or the fault when the machine faulted on the way.
    fn guard_stop_handle(
        &mut self,
        op: &str,
        kind: GuardedTravel,
        hit: &GuardHit,
        offset: (f64, f64),
        g: f64,
        lift: GuardLift,
    ) -> MachineError {
        let GuardHit {
            plan,
            rep,
            members,
            at_start,
        } = hit;
        let at_start = *at_start;
        let mut at: Vec<f64> = self.motors.iter().map(crate::machine::Motor::mm).collect();
        for (r, &i) in rep.motors.iter().zip(members) {
            // No trigger tick (already past at arm): nothing moved.
            at[i] = self.motors[i].mm_at(r.at_trigger.unwrap_or(r.start_position));
        }
        // The motors have stopped. Without a toolhead position for the
        // trigger or the stop nothing below (unhoming, lift, report) can
        // be done honestly: the machine faults (devices halted).
        let (Ok(trig), Ok(stop)) = (self.toolhead_of(&at), self.toolhead()) else {
            let msg = format!(
                "{op}: guarded travel stopped, and the kinematics has no toolhead position for the motors at the trigger or the stop"
            );
            self.fault(msg.clone());
            return MachineError::Faulted(msg);
        };
        let s_stop = (0..3)
            .map(|k| (stop[k] - plan.from[k]).powi(2))
            .sum::<f64>()
            .sqrt();
        let stop_speed = if at_start {
            0.0
        } else {
            profile_speed_at(&plan.prof, s_stop)
        };
        let keep = stop_speed <= KEEP_HOMED_SPEED + 1e-9;
        let mut unhomed = Vec::new();
        if !keep {
            for a in [Axis::X, Axis::Y] {
                // The axes whose value depends on a stopped motor.
                let drives = members.iter().any(|&i| self.kin.motor_axes(i)[a.index()]);
                if drives && self.homed[a.index()] {
                    self.homed[a.index()] = false;
                    unhomed.push(a);
                }
            }
        }
        let xy_homed = self.homed[0] && self.homed[1];
        let coil = |p: (f64, f64)| (p.0 + offset.0, p.1 + offset.1);
        let mut rec = GuardStop {
            travel: kind,
            target: xy(plan.to),
            guard_height: g,
            at_start,
            trigger_nozzle: xy(trig),
            trigger_coil: coil(xy(trig)),
            trigger_z: trig[2],
            bed_height: lift.z_known.then(|| trig[2] - g),
            stop_nozzle: xy(stop),
            stop_coil: coil(xy(stop)),
            stop_z: stop[2],
            reading: GuardReading::Failed("not read".into()),
            stop_speed,
            stop_latency: rep.stop_latency(),
            xy_homed,
            z_lifted_to: None,
        };
        self.guard_stop = Some(rec.clone());
        // 2. Stationary reading at the stop.
        let t = self.cfg.probing.clone();
        let read = self
            .wait_serviced(Duration::from_secs_f64(t.settle_ms / 1000.0))
            .and_then(|()| self.eddy_probe_measure(Duration::from_secs_f64(t.dwell_ms / 1000.0)));
        let (h_lo, h_hi) = self
            .eddy_probe
            .as_ref()
            .and_then(|p| p.map.as_ref())
            .map_or((0.0, 0.0), |m| (m.h_lo, m.h_hi));
        rec.reading = match read {
            Ok(m) if m.errors > 0 => GuardReading::Failed(format!("errors: {m}")),
            Ok(m) if m.far > 0 => GuardReading::Far,
            Ok(m) => match m.height {
                Some(MapHeight::Height(h)) => GuardReading::Height(h),
                Some(MapHeight::BelowRange) => GuardReading::BelowRange(h_lo),
                Some(MapHeight::AboveRange) => GuardReading::AboveRange(h_hi),
                None => GuardReading::Failed("not calibrated".into()),
            },
            Err(MachineError::EddyProbe(e)) if e == "aborted" => {
                self.guard_stop = Some(rec);
                if let Err(e) = self.probe_abort_point(op) {
                    return e;
                }
                return probe_err(format!("{GUARD_STOPPED}; aborted"));
            }
            Err(e @ MachineError::Faulted(_)) => {
                self.guard_stop = Some(rec);
                return e;
            }
            Err(e) => GuardReading::Failed(e.to_string()),
        };
        self.guard_stop = Some(rec.clone());
        // 3. Z up: clamped to position-max when Z is known, else blind.
        // Nothing moved since the stop.
        let z_now = stop[2];
        let zmax = self.cfg.axis(Axis::Z).max;
        let lift_text = if lift.z_known {
            let z_to = (z_now + lift.by).min(zmax);
            if z_to > z_now + 1e-6 {
                match self.probe_move_z(z_to) {
                    Ok(()) => {
                        // `None` only where the kinematics has no toolhead
                        // position after the lift: reported as unknown.
                        rec.z_lifted_to = self.toolhead().ok().map(|p| p[2]);
                        rec.z_lifted_to.map_or_else(
                            || "Z lifted (to an unknown height)".to_string(),
                            |z| format!("Z lifted to {}", mm(z)),
                        )
                    }
                    Err(e @ MachineError::Faulted(_)) => {
                        self.guard_stop = Some(rec);
                        return e;
                    }
                    Err(e) => format!("lifting Z failed ({e})"),
                }
            } else {
                format!("Z not lifted (already at its position-max {})", mm(zmax))
            }
        } else if self.guard_blind_lift {
            // At most one blind lift until Z homes (`Inner::guard_blind_lift`).
            format!(
                "Z not lifted (Z is not homed and was already lifted blind once by the travel guard since it was last homed). {GUARD_RAISE_Z_ADVICE}"
            )
        } else {
            let zc = self.cfg.axis(Axis::Z).clone();
            let (speed, accel) = zc
                .homing
                .as_ref()
                .map_or((zc.max_velocity, zc.max_accel), |h| (h.speed, h.accel));
            let r = self.axis_move(Axis::Z, lift.by, speed, accel);
            // Counted even when the move failed part way.
            self.guard_blind_lift = true;
            match r {
                Ok(()) => {
                    rec.z_lifted_to = self.toolhead().ok().map(|p| p[2]);
                    format!("Z lifted by {} mm (Z not homed)", mm(lift.by))
                }
                Err(e @ MachineError::Faulted(_)) => {
                    self.guard_stop = Some(rec);
                    return e;
                }
                Err(e) => format!("lifting Z failed ({e})"),
            }
        };
        self.guard_stop = Some(rec.clone());
        let homed = xy_unhomed_text(&unhomed, stop_speed, rec.z_lifted_to.is_some());
        let higher = match rec.bed_height {
            Some(rel) if rel >= 0.0 => format!(", {rel:.2} mm higher than at the homing point"),
            Some(rel) => format!(", {:.2} mm lower than at the homing point", -rel),
            None => String::new(),
        };
        let (tc, tn, sn) = (rec.trigger_coil, rec.trigger_nozzle, rec.stop_nozzle);
        let under = format!(
            "under the coil at X{} Y{} (nozzle X{} Y{})",
            mm(tc.0),
            mm(tc.1),
            mm(tn.0),
            mm(tn.1)
        );
        let during = match kind {
            GuardedTravel::Travel => String::new(),
            GuardedTravel::Descent => {
                format!(" while Z went down to the scan height Z{}", mm(plan.to[2]))
            }
            GuardedTravel::Homing => format!(
                " on the way to the Z homing point (nozzle X{} Y{})",
                mm(plan.to[0]),
                mm(plan.to[1])
            ),
        };
        let what = if at_start {
            let nothing = if kind == GuardedTravel::Descent {
                "nothing moved"
            } else {
                "nothing moved in X/Y"
            };
            format!(
                "the bed was already within {g:.2} mm of the nozzle's level {under} before the travel{during}{higher}; {nothing}"
            )
        } else {
            let latency = rec
                .stop_latency
                .map(|l| format!(" ({:.1} ms after the trigger)", l * 1000.0))
                .unwrap_or_default();
            let at = if kind == GuardedTravel::Descent {
                format!("Z{}", mm(rec.stop_z))
            } else {
                format!("X{} Y{}", mm(sn.0), mm(sn.1))
            };
            format!(
                "the bed came within {g:.2} mm of the nozzle's level {under}{during}{higher}; stopped at {at}{latency}"
            )
        };
        probe_err(format!(
            "{GUARD_STOPPED}: {what}, {}; {lift_text}. Level the bed by hand first.{homed}",
            rec.reading
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_guard_height() {
        // Trident eddy fixture: scan-height 3, depth 1.
        assert_eq!(guard_height(3.0, 1.0), 1.0);
        // Ender + Eddy USB: scan-height 2.5, depth 1.
        assert_eq!(guard_height(2.5, 1.0), 0.75);
        // The window rule's least scan-height - depth.
        assert_eq!(guard_height(1.5, 1.0), 0.25);
    }

    #[test]
    fn speed_along_a_trapezoid() {
        let p = planner::plan(100.0, 200.0, 2000.0).unwrap();
        assert_eq!(profile_speed_at(&p, 0.0), 0.0);
        assert_eq!(profile_speed_at(&p, 100.0), 0.0);
        assert!((profile_speed_at(&p, 50.0) - 200.0).abs() < 1e-9);
        // 0.625 mm into the 10 mm ramp: sqrt(2 a s) = 50.
        assert!((profile_speed_at(&p, 0.625) - 50.0).abs() < 1e-9);
        assert!((profile_speed_at(&p, 99.375) - 50.0).abs() < 1e-9);
        // Clamped outside.
        assert_eq!(profile_speed_at(&p, -1.0), 0.0);
        assert_eq!(profile_speed_at(&p, 101.0), 0.0);
    }

    /// Review finding 1 of the ksk-hmok delta review: where Z was not
    /// lifted after a stop, every piece of advice that homes X/Y raises Z
    /// first; where it was, the advice is as before.
    #[test]
    fn advice_raises_z_first_when_z_was_not_lifted() {
        // X/Y unhomed by a stop at speed.
        let lifted = xy_unhomed_text(&[Axis::X, Axis::Y], 200.0, true);
        assert_eq!(
            lifted,
            " X and Y stopped abruptly at 200 mm/s (more than 50 mm/s) and are no longer homed: home X Y."
        );
        let low = xy_unhomed_text(&[Axis::X, Axis::Y], 200.0, false);
        assert!(
            low.ends_with(
                "no longer homed: raise Z first (Z was not lifted) until `eddy probe` reads well above the bed, then home X Y."
            ),
            "{low}"
        );
        let one = xy_unhomed_text(&[Axis::Y], 120.0, false);
        assert!(one.starts_with(" Y stopped") && one.contains("is no longer homed: raise Z first"));
        assert!(one.ends_with("then home Y."), "{one}");
        assert_eq!(xy_unhomed_text(&[], 200.0, false), "");
        // A failed `Machine::home`.
        assert_eq!(homing_unhomed_text(true), GUARD_HOMING_UNHOMED);
        let t = homing_unhomed_text(false);
        let raise = t.find("raise Z first").unwrap();
        let g28 = t.find("home all axes (G28)").unwrap();
        assert!(raise < g28, "{t}");
        assert!(t.contains("Z was not lifted"), "{t}");
        assert!(!GUARD_HOMING_UNHOMED.contains("raise Z"));
    }

    #[test]
    fn marker() {
        assert!(guard_stopped(&MachineError::Probe(format!(
            "probing at X1 Y2 (eddy probe at X1 Y22): {GUARD_STOPPED}: ..."
        ))));
        assert!(!guard_stopped(&MachineError::Probe("other".into())));
        assert!(!guard_stopped(&MachineError::Faulted(GUARD_STOPPED.into())));
    }
}
