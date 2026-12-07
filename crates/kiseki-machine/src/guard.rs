// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The eddy travel guard, slice 1 (bean ksk-3mdo,
//! `docs/eddy-travel-guard-proposal.md`): the X/Y travel of a bed
//! measurement with the eddy probe as the Z endstop ([`Inner::measure_bed`]:
//! `probe.at`, Z tilt, bed mesh) runs as a triggered move. The trigger is the
//! device's eddy threshold ([`TriggerCondition::EddyProbe`], the one Z homing
//! arms) at the **guard height** `g`: the calibrated height under the coil
//! fell to `g` or below. The motors stop on the device (relayed by the host
//! when the coil is on another device, with the keepalive), and the
//! measurement is refused with where it happened and how close the bed was;
//! the machine stays Ready.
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
//! 3. Z up by `scan-height - g` + [`GUARD_LIFT_MARGIN`], clamped to Z's
//!    `position-max`.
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

/// Largest default guard height, mm (calibrated height under the coil).
/// PROPOSED (decision 3 of the proposal): the default per procedure is
/// [`guard_height`].
pub const GUARD_HEIGHT_MAX: f64 = 1.0;

/// After a guard stop at or below this speed (mm/s, the planned profile's
/// speed where the motors stopped) the stopped axes stay homed; above it
/// they are marked not homed: the stop has no deceleration and steps may
/// be lost. PROPOSED (decision 1 (a)), until hwtest "abrupt stop at speed
/// keeps steps" measures it.
pub const KEEP_HOMED_SPEED: f64 = 50.0;

/// Z after a guard stop rises by `scan-height - g` plus this, mm.
pub const GUARD_LIFT_MARGIN: f64 = 1.0;

/// In the message of every guard stop ([`guard_stopped`]).
pub(crate) const GUARD_STOPPED: &str = "travel stopped by the eddy travel guard";

/// Did a measurement fail because the travel guard stopped the travel
/// (the bed came within the guard height under the coil)?
pub(crate) fn guard_stopped(e: &MachineError) -> bool {
    matches!(e, MachineError::Probe(m) if m.contains(GUARD_STOPPED))
}

/// The default guard height of a procedure whose reading window has
/// half-width `depth` (the bed mesh's `max-range`, Z tilt's window, the
/// `probe.at` depth): `min(1.0, (scan-height - depth) / 2)`. The window
/// rule keeps `scan-height - depth >= 0.5`, so it is at least 0.25 mm and
/// a bed the procedure accepts (never closer than `scan-height - depth`
/// under the coil) stays at least `g` away from it.
pub fn guard_height(scan_height: f64, depth: f64) -> f64 {
    GUARD_HEIGHT_MAX.min((scan_height - depth) / 2.0)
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
    /// The bed's height under the coil at the trigger: the travel Z minus
    /// the guard height.
    pub bed_height: f64,
    /// Nozzle X/Y where the motors stopped.
    pub stop_nozzle: (f64, f64),
    /// Coil X/Y where the motors stopped.
    pub stop_coil: (f64, f64),
    /// The stationary reading at the stop.
    pub reading: GuardReading,
    /// Speed of the planned profile where the motors stopped, mm/s.
    pub stop_speed: f64,
    /// Trigger to stop on the motor devices, s (the largest over them),
    /// when the devices recorded it.
    pub stop_latency: Option<f64>,
    /// X and Y still homed after the stop (stop speed at most
    /// [`KEEP_HOMED_SPEED`]).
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
struct Planned {
    from: [f64; 3],
    prof: Profile,
    motors: Vec<MotorMove>,
    members: Vec<usize>,
}

impl Inner {
    /// Travel the nozzle in X/Y to `to` at Z unchanged and `speed`, watched
    /// by the eddy probe at guard height `g` (see the module docs).
    /// `scan_height` and `offset` are the probing scan height and the coil
    /// offset. `Ok(())`: the travel reached `to`. A guard stop is
    /// [`MachineError::Probe`] with [`GUARD_STOPPED`] (machine Ready);
    /// every refusal before anything moved is `Probe` or `OutOfLimits`;
    /// every failure of the stop path is `Faulted`.
    pub(crate) fn guarded_travel(
        &mut self,
        op: &str,
        to: (f64, f64),
        speed: f64,
        offset: (f64, f64),
        scan_height: f64,
        g: f64,
    ) -> Result<(), MachineError> {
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
                "the travel guard height {g:.3} mm lies outside the calibrated range {:.3}..{:.3} mm of probe `{}` (scan-height {scan_height} too low for the procedure's reading window)",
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
        let Some(plan) = self.plan_guarded(to, speed)? else {
            return Ok(());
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
            match self.run_triggered(
                plan.motors.clone(),
                plan.members.clone(),
                sensor,
                cond,
                0.0,
                None,
            ) {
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
            Outcome::NotTriggered if !Self::ended_early(&rep) => return Ok(()),
            Outcome::NotTriggered => {
                return Err(self.halted_approach(&format!("{op}: guarded travel"), &rep));
            }
            Outcome::Fault(f) => {
                let msg = format!(
                    "{op}: device fault {:?} on {:?} during the guarded travel (motion stopped)",
                    f.code, f.source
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
        Err(self.guard_stop_handle(
            op,
            &plan,
            &rep,
            &members,
            !stopped,
            to,
            offset,
            scan_height,
            g,
        ))
    }

    /// Plan the guarded travel to `to` (Z unchanged): `None` when no motor
    /// changes its whole microstep (nothing to move). Refuses (nothing
    /// sent) a target outside the X/Y limits, a profile or stream that
    /// cannot be built, segments ending off target, a stream longer than
    /// the device queue.
    fn plan_guarded(&self, to: (f64, f64), speed: f64) -> Result<Option<Planned>, MachineError> {
        let from = self.toolhead();
        let to = [to.0, to.1, from[2]];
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
        let d = [to[0] - from[0], to[1] - from[1], 0.0];
        let dist = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if !dist.is_finite() {
            return Err(MachineError::Refused(format!("bad target {to:?}")));
        }
        if dist < 1e-9 {
            return Ok(None);
        }
        let mm_to = self.kin.motors_from_toolhead(to);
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
        let u = [d[0] / dist, d[1] / dist, 0.0];
        let (v, a) = self.limits(u, speed, None);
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
                crate::machine::step_cap(dev.info.caps.max_steps_per_tick),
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
            prof,
            motors,
            members,
        }))
    }

    /// Everything after a guard stop (module docs, steps 2-6): returns the
    /// refusal, or the fault when the machine faulted on the way.
    #[allow(clippy::too_many_arguments)]
    fn guard_stop_handle(
        &mut self,
        op: &str,
        plan: &Planned,
        rep: &TriggeredReport,
        members: &[usize],
        at_start: bool,
        target: (f64, f64),
        offset: (f64, f64),
        scan_height: f64,
        g: f64,
    ) -> MachineError {
        let mut at: Vec<f64> = self.motors.iter().map(crate::machine::Motor::mm).collect();
        for (r, &i) in rep.motors.iter().zip(members) {
            // No trigger tick (already past at arm): nothing moved.
            at[i] = self.motors[i].mm_at(r.at_trigger.unwrap_or(r.start_position));
        }
        let trig = self.kin.toolhead_from_motors(&at);
        let stop = self.toolhead();
        let s_stop = ((stop[0] - plan.from[0]).powi(2) + (stop[1] - plan.from[1]).powi(2)).sqrt();
        let stop_speed = if at_start {
            0.0
        } else {
            profile_speed_at(&plan.prof, s_stop)
        };
        let keep = stop_speed <= KEEP_HOMED_SPEED + 1e-9;
        let mut unhomed = Vec::new();
        if !keep {
            for a in [Axis::X, Axis::Y] {
                // Strictly the axis depends on a motor through the
                // pseudo-inverse's column, not the motor's row; for the two
                // kinds that exist (cartesian, CoreXY) both have the same
                // non-zero pattern. A new kinematics must revisit this.
                let drives = members.iter().any(|&i| self.kin.row(i)[a.index()] != 0.0);
                if drives && self.homed[a.index()] {
                    self.homed[a.index()] = false;
                    unhomed.push(a);
                }
            }
        }
        let xy_homed = self.homed[0] && self.homed[1];
        let coil = |p: (f64, f64)| (p.0 + offset.0, p.1 + offset.1);
        let mut rec = GuardStop {
            target,
            guard_height: g,
            at_start,
            trigger_nozzle: xy(trig),
            trigger_coil: coil(xy(trig)),
            bed_height: plan.from[2] - g,
            stop_nozzle: xy(stop),
            stop_coil: coil(xy(stop)),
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
        // 3. Z up, clamped to position-max.
        let z_now = self.toolhead()[2];
        let zmax = self.cfg.axis(Axis::Z).max;
        let z_to = (z_now + scan_height - g + GUARD_LIFT_MARGIN).min(zmax);
        let lift = if z_to > z_now + 1e-6 {
            match self.probe_move_z(z_to) {
                Ok(()) => {
                    rec.z_lifted_to = Some(self.toolhead()[2]);
                    format!("Z lifted to {}", mm(self.toolhead()[2]))
                }
                Err(e @ MachineError::Faulted(_)) => {
                    self.guard_stop = Some(rec);
                    return e;
                }
                Err(e) => format!("lifting Z failed ({e})"),
            }
        } else {
            format!("Z not lifted (already at its position-max {})", mm(zmax))
        };
        self.guard_stop = Some(rec.clone());
        let homed = if unhomed.is_empty() {
            String::new()
        } else {
            let axes: Vec<&str> = unhomed
                .iter()
                .map(|a| if *a == Axis::X { "X" } else { "Y" })
                .collect();
            format!(
                " {} stopped abruptly at {stop_speed:.0} mm/s (more than {KEEP_HOMED_SPEED} mm/s) and {} no longer homed: home {}.",
                axes.join(" and "),
                if axes.len() > 1 { "are" } else { "is" },
                axes.join(" ")
            )
        };
        let rel = rec.bed_height;
        let higher = if rel >= 0.0 {
            format!("{rel:.2} mm higher than")
        } else {
            format!("{:.2} mm lower than", -rel)
        };
        let (tc, tn, sn) = (rec.trigger_coil, rec.trigger_nozzle, rec.stop_nozzle);
        let what = if at_start {
            format!(
                "the bed was already within {g:.2} mm of the nozzle's level under the coil at X{} Y{} (nozzle X{} Y{}) before the travel, {higher} at the homing point; nothing moved in X/Y",
                mm(tc.0),
                mm(tc.1),
                mm(tn.0),
                mm(tn.1)
            )
        } else {
            let latency = rec
                .stop_latency
                .map(|l| format!(" ({:.1} ms after the trigger)", l * 1000.0))
                .unwrap_or_default();
            format!(
                "the bed came within {g:.2} mm of the nozzle's level under the coil at X{} Y{} (nozzle X{} Y{}), {higher} at the homing point; stopped at X{} Y{}{latency}",
                mm(tc.0),
                mm(tc.1),
                mm(tn.0),
                mm(tn.1),
                mm(sn.0),
                mm(sn.1)
            )
        };
        probe_err(format!(
            "{GUARD_STOPPED}: {what}, {}; {lift}. Level the bed by hand first.{homed}",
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

    #[test]
    fn marker() {
        assert!(guard_stopped(&MachineError::Probe(format!(
            "probing at X1 Y2 (eddy probe at X1 Y22): {GUARD_STOPPED}: ..."
        ))));
        assert!(!guard_stopped(&MachineError::Probe("other".into())));
        assert!(!guard_stopped(&MachineError::Faulted(GUARD_STOPPED.into())));
    }
}
