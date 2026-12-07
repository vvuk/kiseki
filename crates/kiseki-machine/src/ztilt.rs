// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt levelling (`z-tilt` in the config, bean ksk-o3tw,
//! `docs/host-architecture.md`, "Z tilt"): probe the bed at a few points
//! with the switch-type Z probe, fit the bed plane, and move each Z motor
//! alone by the plane's height at its pivot, until the probed heights
//! agree.
//!
//! Geometry. The bed (or gantry) rests on the Z motors' lead-screw nuts at
//! the pivots `P_i`. Moving motor `i` by `d` (+ = the motor's +Z, nozzle
//! away from the bed) raises the nozzle-to-bed gap at `P_i` by `d`; for
//! small corrections the bed stays a plane, so the gap change anywhere is
//! the plane through the pivots' changes. A probe trigger at logical Z `h`
//! means the gap there equals the trigger gap; a larger `h` is a bed
//! closer to the nozzle. With the fitted plane `h(x, y) = a + b x + c y`
//! (least squares over the probe X/Y, which is nozzle + `probe-offset`),
//! motor `i` moves by `h(P_i) - mean_j h(P_j)`: afterwards the plane is
//! flat at its mean height (the corrections sum to zero: the least total
//! motion). Any number of motors from three works (more than three: each
//! still moves by the plane at its own pivot, so the bed stays planar).
//!
//! Position tracking. A correction is one ordinary move of only the Z
//! motors (`Inner::execute`: per-motor targets, one profile, the bit-exact
//! mirror and `raw` as for every move). Afterwards the moved microsteps are
//! folded into the motor's `offset_mm`, so every Z motor's machine-frame
//! position (`Motor::mm`) is what it was: logical Z does not change, the
//! kinematics keep seeing equal Z motors, and every later move keeps the
//! microstep difference between them (the correction persists while the
//! motors stay powered). The Z reference at the homing point is stale after
//! a correction (the bed moved there too): on success Z is homed again
//! (PROPOSED); on a failure after a correction Z is left unhomed and the
//! message says which corrections stay applied.

use crate::MachineError;
use crate::homing::TrigErr;
use crate::machine::Inner;
use crate::planner;
use kiseki_config::Axis;
use kiseki_config::ztilt::PROBE_DEPTH_MARGIN;
use kiseki_host::HostError;
use kiseki_host::trigger::Outcome;
use kiseki_proto::TriggerCondition;

/// One probed point.
#[derive(Debug, Clone)]
pub struct PointProbe {
    /// Nozzle X/Y.
    pub nozzle: (f64, f64),
    /// Probe X/Y (nozzle + probe-offset): where the bed was measured.
    pub probe: (f64, f64),
    /// Measured height: mean of the samples, logical Z at the trigger.
    pub z: f64,
    /// Every sample, mm.
    pub samples: Vec<f64>,
    /// Samples' max - min, mm.
    pub spread: f64,
}

/// Progress of a Z tilt run.
#[derive(Debug, Clone)]
pub enum ZTiltEvent {
    /// A probing pass finished (`round` 0 is before any correction).
    Probed {
        /// Probing pass.
        round: usize,
        /// The points.
        points: Vec<PointProbe>,
        /// Max - min of the points' heights, mm.
        spread: f64,
    },
    /// Corrections applied (per stepper, mm, + = away from the nozzle).
    Corrected {
        /// Correction round (1-based).
        round: usize,
        /// Per Z stepper: name, correction this round.
        corrections: Vec<(String, f64)>,
    },
}

/// Result of a successful Z tilt run.
#[derive(Debug, Clone)]
pub struct ZTiltReport {
    /// Correction rounds applied.
    pub rounds: usize,
    /// Spread of every probing pass, mm.
    pub spreads: Vec<f64>,
    /// Per Z stepper: name, total correction of the run, mm.
    pub total: Vec<(String, f64)>,
    /// Re-homing of Z afterwards (`None`: nothing was corrected).
    pub rehome: Option<crate::HomingReport>,
}

/// Least-squares plane `z = a + b x + c y` through `pts` (x, y, z).
pub fn fit_plane(pts: &[(f64, f64, f64)]) -> Option<[f64; 3]> {
    // Normal equations, centred for conditioning.
    let n = pts.len() as f64;
    if pts.len() < 3 {
        return None;
    }
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let mz = pts.iter().map(|p| p.2).sum::<f64>() / n;
    let (mut sxx, mut sxy, mut syy, mut sxz, mut syz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for p in pts {
        let (x, y, z) = (p.0 - mx, p.1 - my, p.2 - mz);
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sxz += x * z;
        syz += y * z;
    }
    let det = sxx * syy - sxy * sxy;
    if det.abs() < 1e-9 * (sxx * syy).max(1.0) {
        return None;
    }
    let b = (sxz * syy - syz * sxy) / det;
    let c = (syz * sxx - sxz * sxy) / det;
    Some([mz - b * mx - c * my, b, c])
}

/// Corrections per pivot for `plane`: `h(P_i) - mean`.
pub fn corrections(plane: [f64; 3], pivots: &[(f64, f64)]) -> Vec<f64> {
    let h: Vec<f64> = pivots
        .iter()
        .map(|&(x, y)| plane[0] + plane[1] * x + plane[2] * y)
        .collect();
    let mean = h.iter().sum::<f64>() / h.len().max(1) as f64;
    h.iter().map(|v| v - mean).collect()
}

/// What resets the racking tracking (max-skew).
const RESET: &str = "to reset: release the motors (M84), level the bed by hand if it is far off, home (G28) and run again";

/// Divergence rule (PROPOSED, docs/host-architecture.md "Z tilt"): the
/// spread `s` of this pass against the smallest spread `best` of the
/// earlier passes of the run. A point's samples agree within
/// `sample_tolerance`, so its mean is within about `sample_tolerance / 2`
/// of the true height and a pass's spread within `sample_tolerance` of the
/// true spread: two passes can differ by up to `2 * sample_tolerance` from
/// noise alone. Diverging only when the spread grew by more than that (and
/// more than `tolerance`) AND by at least half again: a correct geometry
/// never makes the true spread grow, a swapped pivot about doubles it.
pub fn diverging(best: f64, s: f64, tolerance: f64, sample_tolerance: f64) -> bool {
    best.is_finite() && s > 1.5 * best && s - best > tolerance.max(2.0 * sample_tolerance)
}

fn applied_list(names: &[String], total: &[f64]) -> String {
    names
        .iter()
        .zip(total)
        .map(|(n, d)| format!("{n} {d:+.4}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn spread(v: impl Iterator<Item = f64> + Clone) -> f64 {
    let max = v.clone().fold(f64::NEG_INFINITY, f64::max);
    let min = v.fold(f64::INFINITY, f64::min);
    max - min
}

impl Inner {
    fn zt_err(msg: impl Into<String>) -> MachineError {
        MachineError::ZTilt(msg.into())
    }

    /// Abort check between stages (nothing moving): the fault path, as
    /// for homing.
    fn zt_abort_point(&mut self) -> Result<(), MachineError> {
        if self.abort.load(std::sync::atomic::Ordering::SeqCst) {
            let r = self.abort_reason("z-tilt: aborted");
            self.fault(r.clone());
            return Err(MachineError::Faulted(r));
        }
        Ok(())
    }

    fn z_tilt_cfg(&self) -> Result<kiseki_config::ztilt::ZTiltConfig, MachineError> {
        self.cfg.z_tilt.clone().ok_or_else(|| {
            MachineError::Refused(
                "no `z-tilt` in the printer config (pivots and probe points, docs/config.md \"Z tilt\")"
                    .into(),
            )
        })
    }

    /// Move Z alone to `z` (absolute; only the upper limit is checked: a
    /// probe trigger can lie below `position-min`).
    fn zt_move_z(&mut self, z: f64) -> Result<(), MachineError> {
        let zc = self.cfg.axis(Axis::Z).clone();
        if z > zc.max + 1e-9 {
            return Err(MachineError::OutOfLimits {
                axis: Axis::Z,
                value: z,
                min: zc.min,
                max: zc.max,
            });
        }
        let speed = zc.homing.as_ref().map_or(zc.max_velocity, |h| h.speed);
        let cur = self.toolhead();
        let mut to = cur;
        to[2] = z;
        self.move_toolhead(cur, to, speed, None, [true, true, false])
            .map(|_| ())
    }

    /// Best effort after a failure: Z back to the lift height (only while
    /// Ready; a faulted machine does not move).
    fn zt_safe_lift(&mut self, lift: f64) -> String {
        if !matches!(self.state, crate::State::Ready) {
            return " (machine faulted: the bed stays where it stopped)".into();
        }
        if self.toolhead()[2] >= lift - 1e-6 {
            return String::new();
        }
        match self.zt_move_z(lift) {
            Ok(()) => format!(" (bed moved back to Z{lift})"),
            Err(e) => format!(" (moving back to Z{lift} failed too: {e})"),
        }
    }

    /// One triggered descent of the Z probe by at most `travel` mm at
    /// `speed`: logical Z at the trigger tick (the bit-exact mirror at that
    /// tick, the reference homing uses). Nothing is re-referenced.
    fn probe_descent(&mut self, travel: f64, speed: f64) -> Result<f64, MachineError> {
        let zc = self.cfg.axis(Axis::Z).clone();
        let es = zc
            .endstop
            .clone()
            .ok_or_else(|| Self::zt_err("the Z axis has no endstop (probe)"))?;
        let accel = zc.homing.as_ref().map_or(zc.max_accel, |h| h.accel);
        let cond = TriggerCondition::Digital {
            input: es.index,
            level: es.active_high,
            min_ticks: 0,
        };
        let mut retries = 0;
        let (rep, members) = loop {
            match self.triggered(
                Axis::Z,
                -travel,
                speed,
                accel,
                es.device,
                cond,
                es.min_duration_us,
            ) {
                Ok(r) => break r,
                Err(TrigErr::Refused(e)) => {
                    let m = e.to_string();
                    let m = m.strip_prefix("homing z: ").unwrap_or(&m);
                    return Err(Self::zt_err(format!("probe descent refused: {m}")));
                }
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    if retries < 3 {
                        retries += 1;
                        continue;
                    }
                    return Err(Self::zt_err(format!(
                        "clock model of device `{}` too poor ({uncertainty:?}) after {retries} retries; try again",
                        self.dname(device)
                    )));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("probe: triggered move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        for (r, &i) in rep.motors.iter().zip(&members) {
            self.motors[i].raw = r.final_position;
        }
        let fail = |this: &mut Self, msg: String| {
            this.fault(msg.clone());
            MachineError::Faulted(format!("probe: {msg}"))
        };
        match &rep.outcome {
            Outcome::Triggered => {}
            Outcome::AlreadyTriggered => {
                return Err(Self::zt_err(
                    "the probe was already triggered when the descent was armed: check the probe (stuck, wiring, `trigger=`)",
                ));
            }
            Outcome::NotTriggered if Self::ended_early(&rep) => {
                return Err(self.halted_approach("probing", &rep));
            }
            Outcome::NotTriggered => {
                return Err(Self::zt_err(format!(
                    "the probe did not trigger within {travel:.2} mm of descent (down to {:.2}): no bed under the probe, a dead probe, or a bed tilted more than the probing depth (z-tilt max-correction, bed-mesh max-range) from the homing point (level it by hand first)",
                    self.toolhead()[2]
                )));
            }
            Outcome::Fault(f) => {
                return Err(fail(
                    self,
                    format!("device fault {:?} on {:?} while probing", f.code, f.source),
                ));
            }
            Outcome::StopUnconfirmed(d) => {
                let names: Vec<String> = d.iter().map(|&i| self.dname(i)).collect();
                return Err(fail(
                    self,
                    format!(
                        "triggered, but no stop confirmed by device(s) {}",
                        names.join(", ")
                    ),
                ));
            }
            Outcome::StoppedAtDeadline => {
                return Err(fail(
                    self,
                    "motors still moving at the deadline; stopped by disarm".into(),
                ));
            }
        }
        let mut at: Vec<f64> = self.motors.iter().map(crate::machine::Motor::mm).collect();
        for (r, &i) in rep.motors.iter().zip(&members) {
            if let Some(p) = r.at_trigger {
                at[i] = self.motors[i].mm_at(p);
            }
        }
        Ok(self.kin.toolhead_from_motors(&at)[2])
    }

    /// How far below the homing trigger position a descent of
    /// [`Inner::probe_point`] may go (before `PROBE_DEPTH_MARGIN`) when no
    /// procedure says: the bed mesh's `max-range`, else Z tilt's
    /// `max-correction`, else 1 mm.
    pub(crate) fn default_probe_depth(&self) -> f64 {
        self.cfg
            .bed_mesh
            .as_ref()
            .map(|m| m.max_range)
            .or_else(|| self.cfg.z_tilt.as_ref().map(|t| t.max_correction))
            .unwrap_or(1.0)
    }

    /// Probe the bed with the nozzle at `(x, y)` (the probe at that plus
    /// `probe-offset`) with the `probing` settings: travel at the lift
    /// height, `samples` descents with `sample-retract` between, back to
    /// the lift height. A descent goes at most `depth` +
    /// `PROBE_DEPTH_MARGIN` below the homing trigger position. Requires X,
    /// Y, Z homed and a switch probe as the Z endstop. On an error the bed
    /// goes back to the lift height when it can.
    pub(crate) fn probe_point(
        &mut self,
        x: f64,
        y: f64,
        depth: f64,
    ) -> Result<PointProbe, MachineError> {
        let t = self.cfg.probing.clone();
        let lift = t.lift;
        let r = self.probe_point_run(&t, x, y, depth);
        if let Err(e) = &r
            && !matches!(e, MachineError::Faulted(_) | MachineError::NotHomed { .. })
        {
            let tail = self.zt_safe_lift(lift);
            return Err(Self::zt_err(format!(
                "probing at X{x} Y{y}: {}{tail}",
                e.to_string().trim_start_matches("z-tilt: ")
            )));
        }
        r
    }

    fn probe_point_run(
        &mut self,
        t: &kiseki_config::probing::ProbingConfig,
        x: f64,
        y: f64,
        depth: f64,
    ) -> Result<PointProbe, MachineError> {
        if !(self.homed[0] && self.homed[1] && self.homed[2]) {
            let axes: String = ["X", "Y", "Z"]
                .iter()
                .zip(self.homed)
                .filter(|(_, h)| !h)
                .map(|(a, _)| *a)
                .collect();
            return Err(MachineError::NotHomed { axes });
        }
        let zc = self.cfg.axis(Axis::Z).clone();
        let h = zc
            .homing
            .clone()
            .ok_or_else(|| Self::zt_err("the Z axis has no homing"))?;
        let off = zc.probe_offset.unwrap_or((0.0, 0.0));
        // Up first, then across: the probe never travels low.
        self.zt_move_z(t.lift)?;
        self.zt_abort_point()?;
        let cur = self.toolhead();
        let homed = self.homed;
        self.move_toolhead(cur, [x, y, t.lift], t.speed, None, homed)?;
        self.zt_abort_point()?;
        if self.endstop_state(Axis::Z)?.is_some_and(|e| e.2) {
            return Err(Self::zt_err(format!(
                "the probe reads triggered at Z{} before the descent: check the probe (stuck, wiring, `trigger=`)",
                t.lift
            )));
        }
        // Deepest descent: past the trigger position by `depth` (Z tilt:
        // the largest correction one round may make, a point lower than
        // that would need more than max-correction at a screw, refused
        // anyway; bed mesh: max-range, a mesh that deep is refused), plus a
        // margin: a dead probe presses the bed into the nozzle by at most
        // depth + PROBE_DEPTH_MARGIN.
        let floor = h.position - depth - PROBE_DEPTH_MARGIN;
        let mut samples = Vec::new();
        for k in 0..t.samples {
            let from = self.toolhead()[2];
            let z = self.probe_descent(from - floor, t.probe_speed)?;
            samples.push(z);
            self.zt_abort_point()?;
            let up = if k + 1 < t.samples {
                (z + t.sample_retract).min(t.lift)
            } else {
                t.lift
            };
            self.zt_move_z(up)?;
            self.zt_abort_point()?;
        }
        let s = spread(samples.iter().copied());
        if s > t.sample_tolerance {
            return Err(Self::zt_err(format!(
                "samples {} spread {s:.4} mm, more than sample-tolerance {} mm: probe not repeatable (loose mount, debris, noise)",
                samples
                    .iter()
                    .map(|v| format!("{v:.4}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                t.sample_tolerance
            )));
        }
        Ok(PointProbe {
            nozzle: (x, y),
            probe: (x + off.0, y + off.1),
            z: samples.iter().sum::<f64>() / samples.len().max(1) as f64,
            samples,
            spread: s,
        })
    }

    /// Move each Z motor in `corr` (machine motor index, mm) by its
    /// distance, together, then fold the moved microsteps into the motor's
    /// `offset_mm` so logical Z is unchanged. Returns what each moved (whole
    /// microsteps).
    fn apply_corrections(
        &mut self,
        corr: &[(usize, f64)],
        speed: f64,
    ) -> Result<Vec<f64>, MachineError> {
        let before: Vec<f64> = corr.iter().map(|&(i, _)| self.motors[i].mm()).collect();
        let targets: Vec<(usize, kiseki_motion_eval::RawPosition)> = corr
            .iter()
            .map(|&(i, d)| {
                let m = &self.motors[i];
                (i, m.target_for(m.mm() + d).1)
            })
            .collect();
        let dist = corr.iter().map(|c| c.1.abs()).fold(0.0, f64::max);
        if dist > 0.0 {
            let (v, a) = self.limits([0.0, 0.0, 1.0], speed, None);
            let prof = planner::plan(dist, v, a).map_err(MachineError::Refused)?;
            if let Err(e) = self.execute(&targets, Some(&prof), dist) {
                if matches!(e, MachineError::Faulted(_)) {
                    // Stopped part way: what the motors kept is unknown.
                    self.zt_skew = None;
                }
                return Err(e);
            }
        }
        let mut moved = Vec::new();
        for (k, &(i, _)) in corr.iter().enumerate() {
            let d = self.motors[i].mm() - before[k];
            self.motors[i].offset_mm -= d;
            moved.push(d);
            if let Some(acc) = self.zt_skew.as_mut() {
                acc[i] += d;
            }
        }
        Ok(moved)
    }

    /// The whole procedure (see the module docs). Requires X, Y, Z homed.
    pub(crate) fn z_tilt_run(
        &mut self,
        progress: &mut dyn FnMut(&ZTiltEvent),
    ) -> Result<ZTiltReport, MachineError> {
        let t = self.z_tilt_cfg()?;
        if !(self.homed[0] && self.homed[1] && self.homed[2]) {
            let axes: String = ["X", "Y", "Z"]
                .iter()
                .zip(self.homed)
                .filter(|(_, h)| !h)
                .map(|(a, _)| *a)
                .collect();
            return Err(MachineError::NotHomed { axes });
        }
        // Config stepper index == machine motor index (both config order).
        let motors: Vec<usize> = t.pivots.iter().map(|p| p.0).collect();
        let names: Vec<String> = motors
            .iter()
            .map(|&i| self.motors[i].stepper.clone())
            .collect();
        let pivots: Vec<(f64, f64)> = t.pivots.iter().map(|p| (p.1, p.2)).collect();
        if self.zt_skew.is_none() {
            return Err(Self::zt_err(format!(
                "refused: how far the Z motors differ is unknown (an earlier Z tilt correction or undo stopped part way, or the motors were already enabled when the host connected); {RESET}"
            )));
        }
        let mut total = vec![0.0f64; motors.len()];
        let mut spreads: Vec<f64> = Vec::new();
        let mut round = 0usize;
        let r = self.z_tilt_rounds(
            &t,
            &motors,
            &names,
            &pivots,
            progress,
            &mut total,
            &mut spreads,
            &mut round,
        );
        match r {
            Ok(()) => {}
            Err(MachineError::Faulted(m))
                if total.iter().any(|d| *d != 0.0) || self.zt_skew.is_none() =>
            {
                let left = if self.zt_skew.is_none() {
                    "; the last motion stopped part way: what the Z motors kept is unknown, so Z tilt is refused until the motors are released"
                } else {
                    ""
                };
                return Err(MachineError::Faulted(format!(
                    "{m}; z-tilt corrections applied before the fault stay applied ({}){left}; Z is no longer homed",
                    applied_list(&names, &total)
                )));
            }
            Err(e) => return Err(e),
        }
        let rehome = if total.iter().any(|d| *d != 0.0) {
            // The bed moved under the homing point: Z again (PROPOSED).
            // Z tilt keeps its own failure handling (only Z unhomed, or
            // every axis after a fault): not the G28 rule of
            // `Machine::home`.
            match self.home_axis(Axis::Z, &mut false) {
                Ok(r) => Some(r),
                Err(e) => {
                    return Err(Self::zt_err(format!(
                        "levelled (spread {:.4} mm, corrections {} stay applied), but re-homing Z failed: {e}",
                        spreads.last().copied().unwrap_or(0.0),
                        applied_list(&names, &total)
                    )));
                }
            }
        } else {
            None
        };
        Ok(ZTiltReport {
            rounds: round,
            spreads,
            total: names.into_iter().zip(total).collect(),
            rehome,
        })
    }

    /// Undo every correction this run made (exact: whole microsteps back,
    /// so the Z reference is valid again) and build the error for `why`.
    /// When the undo itself fails, say what stays applied and unhome Z.
    fn zt_undo_run(
        &mut self,
        motors: &[usize],
        total: &mut [f64],
        speed: f64,
        why: String,
    ) -> MachineError {
        let names: Vec<String> = motors
            .iter()
            .map(|&i| self.motors[i].stepper.clone())
            .collect();
        let undo: Vec<(usize, f64)> = motors
            .iter()
            .zip(total.iter())
            .map(|(&i, &d)| (i, -d))
            .collect();
        match self.apply_corrections(&undo, speed) {
            Ok(_) => Self::zt_err(format!(
                "{why}; every correction of this run was undone ({}), Z stays homed",
                applied_list(&names, total)
            )),
            Err(e) => {
                self.homed[2] = false;
                let m = format!(
                    "{why}; undoing the corrections ({}) FAILED: {e}",
                    applied_list(&names, total)
                );
                let state = if self.zt_skew.is_none() {
                    "the undo stopped part way: what remains applied is unknown (at most the corrections listed)"
                } else {
                    "the undo did not move: the corrections listed stay applied"
                };
                if let MachineError::Faulted(_) = e {
                    // Keep the fault kind; the caller adds nothing (total
                    // is cleared).
                    total.iter_mut().for_each(|d| *d = 0.0);
                    MachineError::Faulted(format!("z-tilt: {m}; {state}; Z is no longer homed"))
                } else {
                    Self::zt_err(format!(
                        "{m}; {state}; Z is no longer homed: home Z (G28 Z) before printing"
                    ))
                }
            }
        }
    }

    /// The probe-and-correct rounds of [`Inner::z_tilt_run`]; `total`,
    /// `spreads` and `round` are kept current for the caller's fault
    /// message.
    #[allow(clippy::too_many_arguments)]
    fn z_tilt_rounds(
        &mut self,
        t: &kiseki_config::ztilt::ZTiltConfig,
        motors: &[usize],
        names: &[String],
        pivots: &[(f64, f64)],
        progress: &mut dyn FnMut(&ZTiltEvent),
        total: &mut [f64],
        spreads: &mut Vec<f64>,
        round: &mut usize,
    ) -> Result<(), MachineError> {
        let corr_speed = self.cfg.probing.probe_speed;
        let sample_tolerance = self.cfg.probing.sample_tolerance;
        let applied = |total: &[f64]| applied_list(names, total);
        let fail = |this: &mut Self, total: &[f64], msg: String| -> MachineError {
            if total.iter().any(|d| *d != 0.0) {
                // The bed moved at the homing point too: the Z reference
                // is stale.
                this.homed[2] = false;
                Self::zt_err(format!(
                    "{msg}; corrections applied so far stay applied ({}); Z is no longer homed: home Z (G28 Z) before printing",
                    applied(total)
                ))
            } else {
                Self::zt_err(format!("{msg}; nothing was corrected, Z stays homed"))
            }
        };
        loop {
            let mut points = Vec::new();
            for &(x, y) in &t.points {
                match self.probe_point(x, y, t.max_correction) {
                    Ok(p) => points.push(p),
                    Err(e @ MachineError::Faulted(_)) => return Err(e),
                    Err(e) => {
                        let m = e.to_string();
                        let m = m.trim_start_matches("z-tilt: ").to_string();
                        if total.iter().any(|d| *d != 0.0) {
                            // Probing failed after a correction: with
                            // swapped or wrong pivots a big first tilt is
                            // doubled and the next point lies below the
                            // descent floor. Undo the run's corrections the
                            // way a detected divergence does.
                            let why = format!(
                                "{m}; after a correction this can also mean the pivots are mis-declared (order of the Z motors swapped, wrong coordinates) so the tilt grew"
                            );
                            return Err(self.zt_undo_run(motors, total, corr_speed, why));
                        }
                        return Err(fail(self, total, m));
                    }
                }
            }
            let s = spread(points.iter().map(|p| p.z));
            progress(&ZTiltEvent::Probed {
                round: *round,
                points: points.clone(),
                spread: s,
            });
            spreads.push(s);
            if s <= t.tolerance {
                return Ok(());
            }
            let best = spreads[..spreads.len() - 1]
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            if diverging(best, s, t.tolerance, sample_tolerance) {
                // Corrections made it worse by more than probe noise can
                // explain: a wrong pivot order or sign. Undo everything
                // this run did (exact: whole microsteps back), so the Z
                // reference is valid again.
                let why = format!(
                    "diverging: the spread grew from {best:.4} to {s:.4} mm after a correction, more than probe noise explains; the pivots are probably mis-declared (order of the Z motors swapped, wrong coordinates) or a motor runs the wrong way"
                );
                return Err(self.zt_undo_run(motors, total, corr_speed, why));
            }
            if *round >= t.max_iterations as usize {
                return Err(fail(
                    self,
                    total,
                    format!(
                        "could not reach the tolerance in {round} rounds (max-iterations): spread {s:.4} mm, tolerance {} mm (spreads {}); {}",
                        t.tolerance,
                        spreads
                            .iter()
                            .map(|v| format!("{v:.4}"))
                            .collect::<Vec<_>>()
                            .join(" -> "),
                        if *round >= 2 && s > 0.7 * best {
                            "the spread is not shrinking: the pivot coordinates (position or scale) are probably wrong, besides a bed that is not flat, a probe noisier than sample-tolerance, or a tolerance too tight"
                        } else {
                            "a bed that is not flat, a probe noisier than sample-tolerance, or a tolerance too tight"
                        }
                    ),
                ));
            }
            let pts: Vec<(f64, f64, f64)> =
                points.iter().map(|p| (p.probe.0, p.probe.1, p.z)).collect();
            let Some(plane) = fit_plane(&pts) else {
                return Err(fail(
                    self,
                    total,
                    "the probe points do not define a plane".into(),
                ));
            };
            let c = corrections(plane, pivots);
            for (k, d) in c.iter().enumerate() {
                if d.abs() > t.max_correction {
                    return Err(fail(
                        self,
                        total,
                        format!(
                            "stepper `{}` needs {d:+.4} mm in one round, more than max-correction {}: likely a geometry or wiring error (pivots, probe-offset, a motor's direction), or a bed far off level (level it by hand first)",
                            names[k], t.max_correction
                        ),
                    ));
                }
                if (total[k] + d).abs() > t.max_total_correction {
                    return Err(fail(
                        self,
                        total,
                        format!(
                            "stepper `{}` would reach {:+.4} mm in total, more than max-total-correction {}",
                            names[k],
                            total[k] + d,
                            t.max_total_correction
                        ),
                    ));
                }
            }
            // Racking across runs (max-skew): refuse before moving.
            let acc = self.zt_skew.clone().unwrap_or_default();
            let after: Vec<f64> = motors
                .iter()
                .zip(&c)
                .map(|(&i, d)| acc.get(i).copied().unwrap_or(0.0) + d)
                .collect();
            let skew = spread(after.iter().copied());
            if skew > t.max_skew {
                return Err(fail(
                    self,
                    total,
                    format!(
                        "the Z motors would differ by {skew:.4} mm in corrections accumulated since they were last released ({}), more than max-skew {}: repeated runs are walking the motors apart (wrong probe-offset or pivots, a bed that is not flat); {RESET}",
                        names
                            .iter()
                            .zip(&after)
                            .map(|(n, d)| format!("{n} {d:+.4}"))
                            .collect::<Vec<_>>()
                            .join(", "),
                        t.max_skew
                    ),
                ));
            }
            self.zt_abort_point()?;
            let corr: Vec<(usize, f64)> = motors.iter().copied().zip(c.iter().copied()).collect();
            let moved = match self.apply_corrections(&corr, corr_speed) {
                Ok(m) => m,
                Err(e @ MachineError::Faulted(_)) => return Err(e),
                Err(e) => return Err(fail(self, total, format!("correction refused: {e}"))),
            };
            *round += 1;
            for (k, d) in moved.iter().enumerate() {
                total[k] += d;
            }
            progress(&ZTiltEvent::Corrected {
                round: *round,
                corrections: names.iter().cloned().zip(moved).collect(),
            });
            self.zt_abort_point()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_fit_and_corrections() {
        let pl = |x: f64, y: f64| 0.3 + 0.002 * x - 0.001 * y;
        let pts: Vec<_> = [(30.0, 30.0), (150.0, 295.0), (270.0, 30.0), (150.0, 150.0)]
            .iter()
            .map(|&(x, y)| (x, y, pl(x, y)))
            .collect();
        let p = fit_plane(&pts).unwrap();
        assert!((p[0] - 0.3).abs() < 1e-12 && (p[1] - 0.002).abs() < 1e-12);
        assert!((p[2] + 0.001).abs() < 1e-12);
        let piv = [(-5.0, 25.0), (150.0, 330.0), (305.0, 25.0)];
        let c = corrections(p, &piv);
        assert!(c.iter().sum::<f64>().abs() < 1e-12);
        // Moving each pivot by its correction flattens the plane.
        let h: Vec<f64> = piv
            .iter()
            .zip(&c)
            .map(|(&(x, y), d)| pl(x, y) - d)
            .collect();
        assert!(spread(h.iter().copied()) < 1e-12);
        assert!(fit_plane(&[(0.0, 0.0, 0.0), (1.0, 1.0, 0.0), (2.0, 2.0, 1.0)]).is_none());
    }
}
