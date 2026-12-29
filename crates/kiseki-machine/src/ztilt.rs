// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt levelling (`z-tilt` in the config, bean ksk-o3tw,
//! `docs/host-architecture.md`, "Z tilt"): measure the bed at a few points
//! with the Z probe (`Inner::measure_bed`, `crate::probe`: switch descents
//! or stationary eddy readings at the probing scan height), fit the bed plane, and
//! move each Z motor alone by the plane's height at its pivot, until the
//! probed heights agree.
//!
//! Geometry. The bed (or gantry) rests on the Z motors' lead-screw nuts at
//! the pivots `P_i`. Moving motor `i` by `d` (+ = the motor's +Z, nozzle
//! away from the bed) raises the nozzle-to-bed gap at `P_i` by `d`; for
//! small corrections the bed stays a plane, so the gap change anywhere is
//! the plane through the pivots' changes. A larger measured height `h`
//! ([`PointProbe::z`], the bed surface Z) is a bed closer to the
//! nozzle. With the fitted plane `h(x, y) = a + b x + c y`
//! (least squares over the probe X/Y, which is nozzle + `probe-offset`),
//! motor `i` moves by `h(P_i) - mean_j h(P_j)`: afterwards the plane is
//! flat at its mean height (the corrections sum to zero: the least total
//! motion). Any number of motors from three works (more than three: each
//! still moves by the plane at its own pivot, so the bed stays planar).
//! Two motors carry a line (a gantry lifted at its two ends): they can
//! change only the slope along the line between the pivots. The fit
//! ([`fit_bed`]) keeps only that slope, in the same plane form with no
//! slope across the line, and everything else above holds unchanged. Probe
//! points on one line along the pivots get a line fit and cannot see a
//! slope across it; points that span a plane get a plane fit, whose slope
//! across the line ([`cross_slope`]) is taken out of the spread the run
//! judges (the motors cannot change it) and, with the eddy probe, checked
//! against what the correction move's clearance allows. Points that cannot
//! tell the two slopes apart are refused at load. A slope across the line
//! stays after the run.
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
//! (PROPOSED; with the eddy probe Z stays homed and its reference is first
//! shifted by the predicted bed shift at the homing point, [`home_shift`],
//! so the re-homing's approach floor bounds it);
//! on a failure after a
//! correction, the re-homing's included, Z is left unhomed and the message
//! says which corrections stay applied.
//!
//! Coarse steps (ksk-kejx): a need
//! over `max-correction` within `max-total-correction` and `max-skew` is
//! corrected first in steps of at most `max-correction` along the plane's
//! own direction, each with the nozzle parked over the pivots' centre and
//! checked against what the declared pivots predict; then Z is homed again
//! and the rounds above run from a fresh round 0.

use crate::machine::Inner;
use crate::planner;
use crate::probe::{BedProbe, PointProbe, out_of_window, scan_needs_eddy};
use crate::{MachineError, ProbeKind, ProbeMethod};
use kiseki_config::Axis;
use kiseki_config::eddy_tap::TapConfig;

/// Progress of a Z tilt run.
#[derive(Debug, Clone)]
pub enum ZTiltEvent {
    /// A probing pass finished (`round` 0 is before any correction).
    Probed {
        /// Probing pass: the normal round it follows (0 before any normal
        /// correction, and again after the coarse steps' hand-over).
        round: usize,
        /// `Some(n)`: the pass checks coarse step `n` (before the
        /// hand-over).
        coarse_step: Option<usize>,
        /// The points.
        points: Vec<PointProbe>,
        /// Max - min of the points' heights, mm. With two Z motors and
        /// points that span a plane, of the heights less the bed's fitted
        /// slope across the pivot line ([`cross_slope`]), which the motors
        /// cannot change.
        spread: f64,
    },
    /// Corrections applied (per stepper, mm, + = away from the nozzle).
    Corrected {
        /// Correction round (1-based).
        round: usize,
        /// Per Z stepper: name, correction this round.
        corrections: Vec<(String, f64)>,
    },
    /// A coarse step applied: the
    /// plane's need scaled by `alpha` to at most `max-correction`.
    CoarseCorrected {
        /// Coarse step (1-based).
        step: usize,
        /// The scale of the need, at most 1.
        alpha: f64,
        /// Per Z stepper: name, what it moved, mm.
        corrections: Vec<(String, f64)>,
    },
    /// The prediction check after a coarse step: the largest difference
    /// at a point between the measured change and the one the declared
    /// pivots predict, mm, against its limit.
    CoarseChecked {
        /// Coarse step (1-based).
        step: usize,
        /// Largest residual, mm.
        residual: f64,
        /// Limit, mm (a quarter of the step plus twice sample-tolerance).
        limit: f64,
    },
    /// The coarse steps are done: Z homed again, the normal rounds start
    /// from a fresh round 0.
    CoarseHandover {
        /// Coarse steps taken.
        steps: usize,
        /// The re-homing's correction of the predicted reference, mm.
        rehome_correction: f64,
    },
}

/// Result of a successful Z tilt run.
#[derive(Debug, Clone)]
pub struct ZTiltReport {
    /// Correction rounds applied (after the coarse steps, if any).
    pub rounds: usize,
    /// Coarse steps applied before the rounds.
    pub coarse_steps: usize,
    /// Spread of every probing pass, mm.
    pub spreads: Vec<f64>,
    /// Per Z stepper: name, total correction of the run, mm.
    pub total: Vec<(String, f64)>,
    /// The last re-homing of Z (`None`: nothing was corrected).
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

/// Least-squares line `z = a + b s` through `pts` (x, y, z), `s` the
/// position along the unit direction `u`, returned as the plane
/// `[a, b u.x, b u.y]` (constant across `u`). `None` when the points do
/// not spread along `u` (relative to their spread in X/Y: points on one
/// line across `u`, or at one place).
pub fn fit_line(pts: &[(f64, f64, f64)], u: (f64, f64)) -> Option<[f64; 3]> {
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let s = |p: &(f64, f64, f64)| u.0 * p.0 + u.1 * p.1;
    let ms = pts.iter().map(s).sum::<f64>() / n;
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let mz = pts.iter().map(|p| p.2).sum::<f64>() / n;
    let (mut sss, mut ssz, mut sxy) = (0.0, 0.0, 0.0);
    for p in pts {
        let (d, z) = (s(p) - ms, p.2 - mz);
        sss += d * d;
        ssz += d * z;
        sxy += (p.0 - mx).powi(2) + (p.1 - my).powi(2);
    }
    // As in `fit_plane`, relative to the points' own spread.
    if sss <= 1e-9 * sxy {
        return None;
    }
    let b = ssz / sss;
    Some([mz - b * ms, b * u.0, b * u.1])
}

/// The unit direction from the first pivot to the second of two pivots
/// (a gantry carried at its two ends) and the unit normal; `None` for any
/// other count or two pivots at one place.
fn line_axes(pivots: &[(f64, f64)]) -> Option<((f64, f64), (f64, f64))> {
    let [a, b] = pivots else {
        return None;
    };
    kiseki_config::ztilt::pivot_axes([*a, *b])
}

/// How two pivots measure the bed from the probed `pts`
/// ([`kiseki_config::ztilt::two_pivot_points`], the config's rule).
fn two_kind(
    pts: &[(f64, f64, f64)],
    pivots: &[(f64, f64)],
) -> Option<kiseki_config::ztilt::TwoPivotPoints> {
    let [a, b] = pivots else {
        return None;
    };
    let xy: Vec<(f64, f64)> = pts.iter().map(|p| (p.0, p.1)).collect();
    Some(kiseki_config::ztilt::two_pivot_points([*a, *b], &xy))
}

/// The bed's fitted height `z = a + b x + c y` from the probed `pts` (x, y,
/// z) for the Z motors at `pivots`, as far as the motors can correct it:
/// three or more pivots carry a plane ([`fit_plane`]); two carry a line, a
/// gantry that tilts only along the line between its pivots. With two,
/// points on one line along the pivots get a line fit ([`fit_line`]);
/// points that span a plane get a plane fit, of which only the slope along
/// the pivot line is kept, through the plane's height over the pivots'
/// centre (the bed's slope across the line, [`cross_slope`], is not the
/// motors' to correct, and on its own moves nothing). `None` for points
/// that cannot tell the two slopes apart (the config refuses them).
pub fn fit_bed(pts: &[(f64, f64, f64)], pivots: &[(f64, f64)]) -> Option<[f64; 3]> {
    use kiseki_config::ztilt::TwoPivotPoints;
    let Some(kind) = two_kind(pts, pivots) else {
        return fit_plane(pts);
    };
    let (u, _) = line_axes(pivots)?;
    match kind {
        TwoPivotPoints::Line => fit_line(pts, u),
        TwoPivotPoints::Plane => {
            let p = fit_plane(pts)?;
            let k = p[1] * u.0 + p[2] * u.1;
            let c = (
                (pivots[0].0 + pivots[1].0) / 2.0,
                (pivots[0].1 + pivots[1].1) / 2.0,
            );
            let hc = p[0] + p[1] * c.0 + p[2] * c.1;
            Some([hc - k * (u.0 * c.0 + u.1 * c.1), k * u.0, k * u.1])
        }
        TwoPivotPoints::Confounded { .. } => None,
    }
}

/// With two pivots and probed `pts` that span a plane: the bed's fitted
/// slope across the line between the pivots, mm per mm along the normal
/// of [`kiseki_config::ztilt::pivot_axes`]. `None` otherwise (three or
/// more pivots, or points on one line, which cannot measure it).
pub fn cross_slope(pts: &[(f64, f64, f64)], pivots: &[(f64, f64)]) -> Option<f64> {
    if two_kind(pts, pivots)? != kiseki_config::ztilt::TwoPivotPoints::Plane {
        return None;
    }
    let (_, n) = line_axes(pivots)?;
    let p = fit_plane(pts)?;
    Some(p[1] * n.0 + p[2] * n.1)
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

/// The bed shift at `at` (+ = the gap there grew) after each pivot moved
/// by `total` (whole microsteps actually moved, + = away from the
/// nozzle): the plane through the pivots' moves (least squares with more
/// than three pivots; with two the line through both, constant across it:
/// [`fit_bed`]), evaluated at `at`. `None` when the pivots do not define
/// a plane (or a line).
pub fn home_shift(pivots: &[(f64, f64)], total: &[f64], at: (f64, f64)) -> Option<f64> {
    let pts: Vec<(f64, f64, f64)> = pivots
        .iter()
        .zip(total)
        .map(|(&(x, y), &d)| (x, y, d))
        .collect();
    let p = fit_bed(&pts, pivots)?;
    Some(p[0] + p[1] * at.0 + p[2] * at.1)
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

/// A measurement's error as text for a Z tilt message (the
/// [`MachineError::Probe`] text is self-describing).
fn probe_msg(e: MachineError) -> String {
    match e {
        MachineError::Probe(m) => m,
        e => e.to_string(),
    }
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

    /// The config's Z tilt, refused as the API's `capabilities.z_tilt`
    /// reports it (`kiseki_config::capabilities::z_tilt`: a `z-tilt` node
    /// and a probe).
    fn z_tilt_cfg(&self) -> Result<kiseki_config::ztilt::ZTiltConfig, MachineError> {
        kiseki_config::capabilities::z_tilt(&self.cfg)
            .cloned()
            .map_err(MachineError::Refused)
    }

    /// Move each Z motor in `corr` (machine motor index, mm) by its
    /// distance, together, then fold the moved microsteps into the motor's
    /// `offset_mm` so logical Z is unchanged. Returns what each moved (whole
    /// microsteps). `op` names the procedure in a fault (also the quad
    /// gantry level's, `crate::gantry_level`). `FORCE_MOVE STEPPER=` moves
    /// one motor of any `axis` through here ([`Inner::force_move_stepper`]),
    /// `STEPPER_BUZZ` also one that drives no axis or several (`None`).
    ///
    /// The motors move in one move under one profile, so the bed under
    /// the parked nozzle goes linearly from where it stood to where the
    /// correction leaves it (also what the coarse steps' parking over the
    /// pivots' centre relies on, `Inner::zt_park`). The load-time bound of this move with an eddy
    /// probe (`kiseki_config::ztilt::ZTiltConfig::correction_height`,
    /// `correction_clearance_problem`) relies on that: moved one at a time,
    /// the bed outside the pivots' triangle can pass above both its start
    /// and its end, and that bound would not hold. Sequencing the motors
    /// needs a different bound.
    pub(crate) fn apply_corrections(
        &mut self,
        op: &str,
        axis: Option<Axis>,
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
        // The Z motor group runs split for the correction (each member its
        // own move) and joined again after (`crate::motor_groups`; the
        // failure table of docs/host-architecture.md "Motor groups").
        let mut split = Vec::new();
        if dist > 0.0 {
            let ms: Vec<usize> = corr.iter().map(|c| c.0).collect();
            split = match self.split_for(&ms) {
                Ok(s) => s,
                // Refused, or the device reads joined: nothing moved.
                Err(Ok(m)) => return Err(MachineError::Refused(m)),
                Err(Err(lost)) => return Err(self.fault_lost(lost)),
            };
            // Planned after the split: its limit binds the move.
            let (v, a) = self.limits(
                None,
                Axis::ALL.map(|a| f64::from(u8::from(Some(a) == axis))),
                speed,
                None,
            );
            let prof = planner::plan(dist, v, a);
            let r = prof
                .map_err(MachineError::Refused)
                .and_then(|prof| self.execute(&targets, Some(&prof), dist));
            if let Err(e) = r {
                if matches!(e, MachineError::Faulted(_)) {
                    // Stopped part way: what the motors kept is unknown.
                    // The group stays split until `recover` joins it.
                    if axis == Some(Axis::Z) {
                        self.zt_skew = None;
                    }
                } else if let Err(why) = self.rejoin(&split) {
                    // Refused before anything moved, and the join after
                    // it failed: the machine cannot stay Ready split.
                    return Err(self.fault_lost(crate::machine::Lost {
                        device: None,
                        reason: format!("{op}: {why}"),
                    }));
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
                // There and back again is nothing, not a rounding error.
                if acc[i].abs() < 1e-9 {
                    acc[i] = 0.0;
                }
            }
        }
        if let Err(why) = self.rejoin(&split) {
            // The corrections stay applied (folded above) and are named;
            // Z is not homed; `recover` joins again.
            let list: Vec<String> = corr
                .iter()
                .zip(&moved)
                .map(|(&(i, _), d)| format!("{} {:+.4} mm", self.motors[i].stepper, d))
                .collect();
            let unhomed = axis.map_or(String::new(), |a| {
                self.homed[a.index()] = false;
                format!(", {a} is not homed")
            });
            return Err(self.fault_lost(crate::machine::Lost {
                device: None,
                reason: format!(
                    "{op}: {why}; this correction was applied ({}){unhomed}",
                    list.join(", ")
                ),
            }));
        }
        Ok(moved)
    }

    /// The whole procedure (see the module docs). Requires X, Y, Z homed.
    pub(crate) fn z_tilt_run(
        &mut self,
        method: Option<ProbeMethod>,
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
        // The run ends by homing Z again (`zt_rehome`): a Z this version
        // cannot home is refused here, before anything moves, not after
        // the corrections.
        if let Err(e) = self.per_axis_homing(Axis::Z) {
            let m = match e {
                MachineError::Refused(m) => m,
                e => e.to_string(),
            };
            return Err(Self::zt_err(format!(
                "refused: Z tilt homes Z again after its corrections, and {m}"
            )));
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
        let bp = self
            .bed_probe(None)
            .map_err(|e| Self::zt_err(probe_msg(e)))?;
        scan_needs_eddy("z-tilt", &bp, method)?;
        let depth = self.zt_depth(&t, &bp)?;
        let tap = match method {
            Some(ProbeMethod::Tap) => {
                let off = bp.offset();
                let beds: Vec<_> = t
                    .points
                    .iter()
                    .map(|p| (p.0 + off.0, p.1 + off.1))
                    .collect();
                Some(self.tap_start("z-tilt", &beds)?)
            }
            _ => None,
        };
        let mut run = Run::new(motors.len());
        let g = Geometry {
            t: &t,
            bp,
            tap,
            depth,
            motors: &motors,
            names: &names,
            pivots: &pivots,
        };
        let r = self.z_tilt_rounds(&g, progress, &mut run);
        match r {
            Ok(()) => {}
            Err(MachineError::Faulted(m))
                if !run.complete
                    && (run.total.iter().any(|d| *d != 0.0) || self.zt_skew.is_none()) =>
            {
                let left = if self.zt_skew.is_none() {
                    "; the last motion stopped part way: what the Z motors kept is unknown, so Z tilt is refused until the motors are released"
                } else {
                    ""
                };
                return Err(MachineError::Faulted(format!(
                    "{m}; z-tilt corrections applied before the fault stay applied ({}){left}; Z is no longer homed",
                    applied_list(&names, &run.total)
                )));
            }
            Err(e) => return Err(e),
        }
        let rehome = if run.phase.iter().any(|d| *d != 0.0) {
            // The bed moved under the homing point: Z again (PROPOSED).
            let what = format!(
                "levelled (spread {:.4} mm, corrections {} stay applied)",
                run.spreads.last().copied().unwrap_or(0.0),
                applied_list(&names, &run.total)
            );
            Some(self.zt_rehome(&bp, &pivots, &run.phase, &what)?)
        } else {
            // Nothing since the hand-over (or nothing at all).
            run.handover.take()
        };
        Ok(ZTiltReport {
            rounds: run.round,
            coarse_steps: run.coarse,
            spreads: run.spreads,
            total: names.into_iter().zip(run.total).collect(),
            rehome,
        })
    }

    /// Home Z again after corrections `moved` (whole microsteps, since Z
    /// was last homed) changed the bed under the homing point. With the
    /// eddy probe Z stays homed and its reference is first shifted by the
    /// predicted bed shift, so the re-homing is an ordinary homed
    /// eddy homing whose approach floor bounds every motion toward the bed.
    /// On failure Z is not homed and the error starts with `what`.
    fn zt_rehome(
        &mut self,
        bp: &BedProbe,
        pivots: &[(f64, f64)],
        moved: &[f64],
        what: &str,
    ) -> Result<crate::HomingReport, MachineError> {
        if bp.kind() == ProbeKind::Eddy {
            let Some(shift) = self.zt_home_shift(pivots, moved) else {
                self.homed[2] = false;
                return Err(Self::zt_err(format!(
                    "{what}, but the bed shift at the homing point cannot be predicted (the pivots do not define a plane), so Z was not homed again; Z is not homed: home Z (G28 Z) before printing"
                )));
            };
            let Ok(t) = self.toolhead() else {
                // The bed moved under the homing point: the old reference
                // is stale, and without a toolhead it cannot be shifted.
                self.homed[2] = false;
                return Err(Self::zt_err(format!(
                    "{what}, but the kinematics has no toolhead position for the motors, so Z was not homed again; Z is not homed: home Z (G28 Z) before printing"
                )));
            };
            if let Err(e) = self.set_axis_here(Axis::Z, t[2] + shift) {
                self.homed[2] = false;
                return Err(Self::zt_err(format!(
                    "{what}, but the Z reference could not be shifted ({e}), so Z was not homed again; Z is not homed: home Z (G28 Z) before printing"
                )));
            }
        }
        // Z tilt keeps its own failure handling (only Z unhomed, or every
        // axis after a fault): not the G28 rule of `Machine::home`.
        self.home_axis(Axis::Z, &mut false).map_err(|e| {
            // Whatever stage failed (a refusal before any motion leaves the
            // shifted, never measured reference; a failure in the final
            // retract a measured one): Z is not trusted afterwards.
            self.homed[2] = false;
            let advice = if crate::guard::guard_stopped(&e) {
                // The travel back to the homing point met a bed that rose
                // toward it (the travel guard).
                "level the bed by hand first, then home Z (G28 Z) before printing"
            } else {
                "check the eddy probe near the bed first (an unhomed approach is the long one), then home Z (G28 Z) before printing"
            };
            let m = format!("{what}, but re-homing Z failed: {e}; Z is not homed: {advice}");
            if matches!(e, MachineError::Faulted(_)) {
                MachineError::Faulted(format!("z-tilt: {m}"))
            } else {
                Self::zt_err(m)
            }
        })
    }

    /// How far the run's corrections moved the bed under the Z homing
    /// point (+ = away from the nozzle: the gap there grew by this), mm:
    /// [`home_shift`] at the Z `xy-position` (for the eddy probe the
    /// coil's own position).
    fn zt_home_shift(&self, pivots: &[(f64, f64)], total: &[f64]) -> Option<f64> {
        let home = self.cfg.axis(Axis::Z).homing.as_ref().and_then(|h| h.xy)?;
        home_shift(pivots, total, home)
    }

    /// How far below and above the homing point's bed a probe point's bed
    /// may lie for one measurement: the switch descent floor's depth
    /// (`max-correction`, the config keeps it), or with the eddy probe the
    /// half-width of the reading window for this geometry
    /// ([`kiseki_config::ztilt::ZTiltConfig::probe_depth`]), checked
    /// against the calibration before any motion (config load checks the
    /// same; this keeps it for a config built in code).
    fn zt_depth(
        &self,
        t: &kiseki_config::ztilt::ZTiltConfig,
        bp: &BedProbe,
    ) -> Result<f64, MachineError> {
        let BedProbe::Eddy {
            offset,
            scan_height,
        } = *bp
        else {
            return Ok(t.max_correction);
        };
        // `bed_probe` refused a Z homing without `xy-position`; it is the
        // coil's own position.
        let home = self
            .cfg
            .axis(Axis::Z)
            .homing
            .as_ref()
            .and_then(|h| h.xy)
            .unwrap_or_default();
        let d = t.probe_depth(home, offset);
        let height = self
            .eddy_probe
            .as_ref()
            .map_or(0.0, |p| p.cfg.calibrate.height);
        if let Some(m) = kiseki_config::probing::eddy_window_problem(
            scan_height,
            d,
            &format!(
                "{d:.2} mm (max-correction {} at the screws)",
                t.max_correction
            ),
            height,
        ) {
            return Err(Self::zt_err(format!(
                "{m}; nothing was corrected, Z stays homed"
            )));
        }
        if let Some((m, help)) = kiseki_config::probing::guard_problem(
            &self.cfg.probing,
            offset,
            self.guard_speeds(),
            (d, &format!("the depth {d:.2}")),
            height,
        ) {
            return Err(Self::zt_err(format!(
                "{m}: {help}; nothing was corrected, Z stays homed"
            )));
        }
        // The correction move, unwatched by the guard (config load checks
        // the same).
        if let Some((m, help)) = kiseki_config::ztilt::correction_clearance_problem(
            t,
            scan_height,
            home,
            offset,
            height,
            Some((&self.cfg.probing.guard, self.guard_speeds())),
            0.0,
        ) {
            return Err(Self::zt_err(format!(
                "{m}: {help}; nothing was corrected, Z stays homed"
            )));
        }
        Ok(d)
    }

    /// Park for a coarse step or its undo
    ///: the procedure's
    /// travel (guarded with the eddy probe) to the nozzle over the pivots'
    /// centre `G`, then Z up to `z` if it is higher. Inside the pivots' hull
    /// the bed under the nozzle changes by a convex combination of the
    /// motors' moves, so a park height of the bed there plus the largest
    /// rise plus [`kiseki_config::ztilt::LIFT_MARGIN`] clears it even with
    /// the pivots declared a few cm off.
    ///
    /// Z goes up first (to `z`, or stays where it is when higher: after a
    /// guard stop it was lifted), then across at that height: a park never
    /// lowers Z before the travel. At `speed` (see [`Inner::zt_speed`]).
    fn zt_park(&mut self, g: &Geometry<'_>, z: f64, speed: f64) -> Result<(), MachineError> {
        let c = g.t.pivot_centre();
        let at = |e: MachineError| match e {
            e @ MachineError::Faulted(_) => e,
            e => MachineError::Probe(format!(
                "parking over the pivots' centre X{:.1} Y{:.1} at Z{z:.2} failed: {}",
                c.0,
                c.1,
                probe_msg(e)
            )),
        };
        if !(self.homed[0] && self.homed[1] && self.homed[2]) {
            return Err(at(MachineError::Refused(
                "X, Y and Z must be homed (a travel guard stop can unhome X and Y)".into(),
            )));
        }
        let mut probing = self.cfg.probing.clone();
        probing.speed = speed;
        self.probe_travel(&g.bp, "z-tilt", &probing, c, g.depth, Some(z))
            .map_err(at)?;
        self.zt_abort_point()?;
        Ok(())
    }

    /// Before the motors move by `corr` where the toolhead stands, with
    /// `METHOD=tap`: Z up by the most the bed there can rise, wherever the
    /// motors are and whichever way they turn. The clearance checked for the
    /// eddy probe (`correction_clearance_problem`) is that of the places the
    /// nozzle stands at while the coil reads, and a tap leaves it at another.
    fn zt_tap_lift(&mut self, g: &Geometry<'_>, corr: &[f64]) -> Result<(), MachineError> {
        if g.tap.is_none() {
            return Ok(());
        }
        let here = self.toolhead()?;
        let most = corr.iter().fold(0.0, |a: f64, d| a.max(d.abs()));
        let mut reach = 0.0;
        for k in 0..g.pivots.len() {
            let mut one = vec![0.0; g.pivots.len()];
            one[k] = 1.0;
            reach += home_shift(g.pivots, &one, (here[0], here[1]))
                .ok_or_else(|| Self::zt_err("the pivots do not define a plane"))?
                .abs();
        }
        // A tap that failed may have left Z lower than the travel height.
        let from = here[2].max(self.clear_of_tap(g.bp.travel_z()));
        self.probe_move_z(from + reach * most)?;
        self.tap_lifted();
        self.zt_abort_point()
    }

    /// The travel speed of Z tilt's passes and parks: `probing { speed }`,
    /// but with the eddy probe at most [`crate::guard::KEEP_HOMED_SPEED`]
    /// once a coarse step is applied and until the hand-over. A coarse step
    /// with mis-declared pivots can tilt the bed past the travel guard's
    /// height; a guard stop at that speed keeps X and Y homed, so the undo
    /// can park over the pivots' centre and restore the start.
    fn zt_speed(&self, g: &Geometry<'_>, run: &Run) -> f64 {
        let v = self.cfg.probing.speed;
        if g.bp.kind() == ProbeKind::Eddy && !run.handed_over && run.coarse > 0 {
            v.min(crate::guard::KEEP_HOMED_SPEED)
        } else {
            v
        }
    }

    /// The park height of a correction or undo whose largest rise of the
    /// bed under the nozzle over `G` is `rise`: `max(travel height, b(G) +
    /// rise + LIFT_MARGIN)`, `b(G)` the bound the run keeps.
    fn zt_park_z(g: &Geometry<'_>, run: &Run, rise: f64) -> f64 {
        g.bp.travel_z()
            .max(run.bed_g + rise.max(0.0) + kiseki_config::ztilt::LIFT_MARGIN)
    }

    /// Undo every correction made since Z was last homed (exact: whole
    /// microsteps back, so the Z reference is valid again) and build the
    /// error for `why`. In the coarse phase the toolhead parks over the
    /// pivots' centre first ([`Inner::zt_park`]); after the hand-over the
    /// corrections since are within `max-correction` and the undo runs where
    /// the toolhead stands, as before coarse steps existed. When the undo
    /// itself fails, say what stays applied and unhome Z.
    fn zt_undo_run(&mut self, g: &Geometry<'_>, run: &mut Run, why: String) -> MachineError {
        let speed = self.cfg.probing.probe_speed;
        let undo: Vec<(usize, f64)> = g
            .motors
            .iter()
            .zip(run.phase.iter())
            .map(|(&i, &d)| (i, -d))
            .collect();
        let list = applied_list(g.names, &run.phase);
        let coarse: Vec<f64> = run
            .total
            .iter()
            .zip(&run.phase)
            .map(|(t, p)| t - p)
            .collect();
        let kept = if run.handed_over {
            format!(
                "; the coarse steps' corrections ({}) stay applied",
                applied_list(g.names, &coarse)
            )
        } else {
            String::new()
        };
        let mut r;
        if !run.handed_over && run.coarse > 0 {
            // The bed under the nozzle over G rises by at most the largest
            // pivot total (+ = the bed was lowered there).
            let rise = run.phase.iter().copied().fold(0.0, f64::max);
            let z = self.clear_of_tap(Self::zt_park_z(g, run, rise));
            let v = self.zt_speed(g, run);
            r = self.zt_park(g, z, v);
            // A guard stop on the way (eddy): Z was lifted and, at the
            // speed after a step, X and Y stay homed; park once more from
            // there.
            if r.as_ref().is_err_and(crate::guard::guard_stopped) {
                r = self.zt_park(g, z, v);
            }
        } else {
            r = self.zt_tap_lift(g, &run.phase);
        }
        self.tap_lifted();
        let r = r.and_then(|()| self.apply_corrections("Z tilt", Some(Axis::Z), &undo, speed));
        match r {
            Ok(_) => {
                for (k, d) in run.phase.iter_mut().enumerate() {
                    run.total[k] -= *d;
                    *d = 0.0;
                }
                let which = if run.handed_over {
                    "every correction since the coarse steps' re-homing"
                } else {
                    "every correction of this run"
                };
                Self::zt_err(format!(
                    "{why}; {which} was undone ({list}){kept}, Z stays homed"
                ))
            }
            Err(e) => {
                self.homed[2] = false;
                let all = applied_list(g.names, &run.total);
                let m = format!("{why}; undoing the corrections ({list}) FAILED: {e}");
                let state = if self.zt_skew.is_none() {
                    format!(
                        "the undo stopped part way: what remains applied is unknown (at most the corrections listed: {all})"
                    )
                } else {
                    format!("the undo did not move: the corrections ({all}) stay applied")
                };
                if let MachineError::Faulted(_) = e {
                    // Keep the fault kind; the message is complete: the
                    // caller adds nothing.
                    run.complete = true;
                    MachineError::Faulted(format!("z-tilt: {m}; {state}; Z is no longer homed"))
                } else {
                    Self::zt_err(format!(
                        "{m}; {state}; Z is no longer homed{}",
                        self.home_z_advice()
                    ))
                }
            }
        }
    }

    /// A failure that undoes nothing: what stays applied and whether Z is
    /// still homed (it is not once the bed moved under the homing point
    /// since Z was last homed).
    fn zt_fail(&mut self, g: &Geometry<'_>, run: &Run, msg: String) -> MachineError {
        if run.phase.iter().any(|d| *d != 0.0) {
            // The bed moved at the homing point too: the Z reference is
            // stale.
            self.homed[2] = false;
            Self::zt_err(format!(
                "{msg}; corrections applied so far stay applied ({}); Z is no longer homed{}",
                applied_list(g.names, &run.total),
                self.home_z_advice()
            ))
        } else if run.total.iter().any(|d| *d != 0.0) {
            Self::zt_err(format!(
                "{msg}; the coarse steps' corrections stay applied ({}){}",
                applied_list(g.names, &run.total),
                self.z_stays_homed()
            ))
        } else {
            Self::zt_err(format!(
                "{msg}; nothing was corrected{}",
                self.z_stays_homed()
            ))
        }
    }

    /// The probe-and-correct rounds of [`Inner::z_tilt_run`], with coarse
    /// steps first when the bed needs more than `max-correction`
    ///; `run` is kept current for
    /// the caller's fault message.
    fn z_tilt_rounds(
        &mut self,
        g: &Geometry<'_>,
        progress: &mut dyn FnMut(&ZTiltEvent),
        run: &mut Run,
    ) -> Result<(), MachineError> {
        let t = g.t;
        let corr_speed = self.cfg.probing.probe_speed;
        let sample_tolerance = g
            .tap
            .map_or(0.0, |t| t.tolerance)
            .max(self.cfg.probing.sample_tolerance);
        let off = g.bp.offset();
        let centre = t.pivot_centre();
        let step_cap = coarse_step_cap(t.max_total_correction, t.max_correction);
        // The pass before the last coarse step and what that step moved:
        // the prediction check's inputs.
        let mut stepped: Option<(Vec<PointProbe>, Vec<f64>)> = None;
        loop {
            let mut points = Vec::new();
            let v = self.zt_speed(g, run);
            let speed = (v != self.cfg.probing.speed).then_some(v);
            for &(x, y) in &t.points {
                let r = match &g.tap {
                    Some(t) => {
                        let at = (x + off.0, y + off.1);
                        self.tap_bed(&g.bp, "z-tilt", t, at, g.depth, speed)
                    }
                    None => self.measure_bed_with(&g.bp, "z-tilt", (x, y), g.depth, speed),
                };
                match r {
                    Ok(p) => points.push(p),
                    Err(e @ MachineError::Faulted(_)) => return Err(e),
                    Err(e) => {
                        // Switch: a descent that did not trigger; eddy: a
                        // reading outside the calibrated range or a travel
                        // guard stop. Either can be a tilt grown by
                        // mis-declared pivots (a sensor error is a sensor
                        // error).
                        let grown = match g.bp {
                            BedProbe::Switch { .. } => true,
                            BedProbe::Eddy { .. } => {
                                out_of_window(&e) || crate::guard::guard_stopped(&e)
                            }
                        };
                        let m = probe_msg(e);
                        if run.phase.iter().any(|d| *d != 0.0) {
                            // Probing failed after a correction: with
                            // swapped or wrong pivots a big first tilt is
                            // doubled and the next point lies below the
                            // descent floor or outside the eddy reading
                            // window. Undo the corrections the way a
                            // detected divergence does (for any failure:
                            // the run cannot finish).
                            let why = if grown {
                                format!(
                                    "{m}; after a correction this can also mean the pivots are mis-declared (order of the Z motors swapped, wrong coordinates) so the tilt grew"
                                )
                            } else {
                                m
                            };
                            return Err(self.zt_undo_run(g, run, why));
                        }
                        return Err(self.zt_fail(g, run, m));
                    }
                }
            }
            let pts: Vec<(f64, f64, f64)> =
                points.iter().map(|p| (p.probe.0, p.probe.1, p.z)).collect();
            // Two motors: the slope across their line is not theirs to
            // change, so the spread is judged without it.
            let cross = cross_slope(&pts, g.pivots);
            let s = match (cross, line_axes(g.pivots)) {
                (Some(k), Some((_, n))) => {
                    spread(pts.iter().map(|p| p.2 - k * (n.0 * p.0 + n.1 * p.1)))
                }
                _ => spread(points.iter().map(|p| p.z)),
            };
            let coarse_step = (!run.handed_over && run.coarse > 0).then_some(run.coarse);
            progress(&ZTiltEvent::Probed {
                round: run.round,
                coarse_step,
                points: points.clone(),
                spread: s,
            });
            run.spreads.push(s);
            let plane = fit_bed(&pts, g.pivots);
            if let Some(pl) = plane {
                run.bed_g = pl[0] + pl[1] * centre.0 + pl[2] * centre.1;
                // Two motors, points on one line along the pivots: the bed
                // over the pivots' centre can also stand higher by a slope
                // across the line that they cannot see, up to the one the
                // config allows for.
                if let (None, Some((_, n))) = (cross, line_axes(g.pivots)) {
                    let k = pts.len() as f64;
                    let tp = pts.iter().map(|p| n.0 * p.0 + n.1 * p.1).sum::<f64>() / k;
                    let tc = n.0 * centre.0 + n.1 * centre.1;
                    run.bed_g += t.cross_slope_pct / 100.0 * (tc - tp).abs();
                }
            }
            // The prediction check of a coarse step (decision 5).
            if let Some((before, moved)) = stepped.take() {
                let step = moved.iter().map(|d| d.abs()).fold(0.0, f64::max);
                let limit = 0.25 * step + 2.0 * sample_tolerance;
                let mut worst = (0.0f64, 0usize, 0.0, 0.0);
                for (k, (a, b)) in before.iter().zip(&points).enumerate() {
                    let measured = b.z - a.z;
                    let predicted = -home_shift(g.pivots, &moved, b.probe).unwrap_or(0.0);
                    let r = (measured - predicted).abs();
                    if r > worst.0 {
                        worst = (r, k, measured, predicted);
                    }
                }
                progress(&ZTiltEvent::CoarseChecked {
                    step: run.coarse,
                    residual: worst.0,
                    limit,
                });
                if worst.0 > limit {
                    let p = &points[worst.1];
                    let why = format!(
                        "coarse step {}: at the probe point X{:.1} Y{:.1} the bed moved by {:+.4} mm where the declared pivots predict {:+.4} mm (off by {:.4} mm, more than {limit:.4}: a quarter of the step plus twice sample-tolerance); the pivots are probably mis-declared (order of the Z motors swapped, wrong coordinates) or a motor runs the wrong way",
                        run.coarse, p.probe.0, p.probe.1, worst.2, worst.3, worst.0
                    );
                    return Err(self.zt_undo_run(g, run, why));
                }
            }
            if s <= t.tolerance {
                return Ok(());
            }
            // Two motors with the eddy probe: the correction move's
            // load-time clearance allows the bed a slope across the pivot
            // line of up to `cross_slope_pct` (`correction_height`). With
            // points that measure it, a steeper bed is refused before the
            // next move (after corrections: undone, which returns the bed
            // to the start, where it was within it or the run would have
            // stopped there).
            if let (BedProbe::Eddy { .. }, Some(k)) = (g.bp, cross)
                && k.abs() * 100.0 > t.cross_slope_pct + 1e-9
            {
                let m = format!(
                    "the bed slopes {:.2} % across the line between the two Z motors' pivots, more than the {} % (`probing {{ guard-slope }}`) that the clearance of the correction move allows for: the two motors cannot change that slope, and the nozzle parked at scan-height could meet the bed during the move; level the bed across that line by hand (its own screws or mounts), then run again",
                    k.abs() * 100.0,
                    t.cross_slope_pct
                );
                if run.phase.iter().any(|d| *d != 0.0) {
                    return Err(self.zt_undo_run(g, run, m));
                }
                return Err(self.zt_fail(g, run, m));
            }
            let best = run.spreads[run.phase_start..run.spreads.len() - 1]
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            if diverging(best, s, t.tolerance, sample_tolerance) {
                // Corrections made it worse by more than probe noise can
                // explain: a wrong pivot order or sign. Undo everything
                // since Z was homed (exact: whole microsteps back), so the
                // Z reference is valid again.
                let why = format!(
                    "diverging: the spread grew from {best:.4} to {s:.4} mm after a correction, more than probe noise explains; the pivots are probably mis-declared (order of the Z motors swapped, wrong coordinates) or a motor runs the wrong way"
                );
                return Err(self.zt_undo_run(g, run, why));
            }
            if run.round >= t.max_iterations as usize {
                let sp = &run.spreads[run.phase_start..];
                let m = format!(
                    "could not reach the tolerance in {} rounds (max-iterations): spread {s:.4} mm, tolerance {} mm (spreads {}); {}",
                    run.round,
                    t.tolerance,
                    sp.iter()
                        .map(|v| format!("{v:.4}"))
                        .collect::<Vec<_>>()
                        .join(" -> "),
                    if run.still {
                        "the last round moved no Z motor by a whole microstep, so what is left is no tilt the motors can correct: a bed that is not flat between the points, a probe noisier than sample-tolerance, or a tolerance too tight"
                    } else if run.round >= 2 && s > 0.7 * best {
                        "the spread is not shrinking: the pivot coordinates (position or scale) are probably wrong, besides a bed that is not flat, a probe noisier than sample-tolerance, or a tolerance too tight"
                    } else {
                        "a bed that is not flat, a probe noisier than sample-tolerance, or a tolerance too tight"
                    }
                );
                return Err(self.zt_fail(g, run, m));
            }
            let Some(plane) = plane else {
                return Err(self.zt_fail(g, run, "the probe points do not define a plane".into()));
            };
            let c = corrections(plane, g.pivots);
            let (worst, need) = c
                .iter()
                .enumerate()
                .map(|(k, d)| (k, d.abs()))
                .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
            // Coarse steps may still be taken: on, before the hand-over and
            // before any normal round.
            let coarse_on = t.coarse_off.is_none() && !run.handed_over && run.round == 0;
            if !coarse_on {
                // The checks of a run without coarse steps, in their order
                // and words: per stepper max-correction then the run's
                // total, then the racking.
                if let Some(m) = self.zt_round_caps(g, run, &c) {
                    return Err(self.zt_fail(g, run, m));
                }
            } else if let Some(m) = self.zt_caps(g, run, &c) {
                // The caps with the whole need, before anything moves
                // (decision 2): a run whose need is within them is never
                // stopped part way by a cap. After a step the need can
                // still reach a cap when the bed did not follow the steps
                // exactly (each check passes up to a quarter of the step
                // plus twice sample-tolerance): undo, parked, so the run
                // ends where it started.
                if run.coarse > 0 {
                    // What the next step would have done, not the advice of
                    // a refusal before moving: the undo puts the motors
                    // back where the run found them.
                    let m = self.zt_cap_after_step(g, run, &c).unwrap_or(m);
                    let why = format!(
                        "after {} coarse step(s): {m}; the bed did not follow the steps as the pivots predict (a bed that moved, pivots a little off, a noisy probe)",
                        run.coarse
                    );
                    return Err(self.zt_undo_run(g, run, why));
                }
                return Err(self.zt_fail(g, run, m));
            }
            if coarse_on && need > t.max_correction {
                // Reached only by steps that change direction: while they
                // point the same way the worst screw's total grows by
                // max-correction per step, so max-total-correction (above)
                // stops the run first. A backstop.
                if run.coarse >= step_cap {
                    let m = format!(
                        "the bed still needs {:+.4} mm at `{}` after {} coarse steps (at most ceil(max-total-correction / max-correction) + 1 = {step_cap}): not a plane? (a bed that is not flat, a wrong probe-offset)",
                        c[worst], g.names[worst], run.coarse
                    );
                    // Undone with the toolhead parked, Z homed, like every
                    // other cap of the coarse phase (user, 2026-12-07).
                    return Err(self.zt_undo_run(g, run, m));
                }
                // A coarse step: the plane's own direction scaled to
                // max-correction, so no point is driven past level.
                let alpha = (t.max_correction / need).min(1.0);
                let step: Vec<f64> = c.iter().map(|d| d * alpha).collect();
                // The bed under the nozzle over G rises by at most the
                // largest pivot lowering (- = the bed raised there).
                let rise = step.iter().copied().fold(0.0, |a: f64, d| a.max(-d));
                let z = Self::zt_park_z(g, run, rise);
                let v = self.zt_speed(g, run);
                if let Err(e) = self.zt_park(g, z, v) {
                    if matches!(e, MachineError::Faulted(_)) {
                        return Err(e);
                    }
                    let grown = crate::guard::guard_stopped(&e);
                    let m = probe_msg(e);
                    if run.phase.iter().any(|d| *d != 0.0) {
                        let why = if grown {
                            format!(
                                "{m}; after a correction this can also mean the pivots are mis-declared (order of the Z motors swapped, wrong coordinates) so the tilt grew"
                            )
                        } else {
                            m
                        };
                        return Err(self.zt_undo_run(g, run, why));
                    }
                    return Err(self.zt_fail(g, run, m));
                }
                self.zt_abort_point()?;
                let corr: Vec<(usize, f64)> =
                    g.motors.iter().copied().zip(step.iter().copied()).collect();
                let moved = match self.apply_corrections("Z tilt", Some(Axis::Z), &corr, corr_speed)
                {
                    Ok(m) => m,
                    Err(e @ MachineError::Faulted(_)) => return Err(e),
                    Err(e) => {
                        return Err(self.zt_fail(g, run, format!("correction refused: {e}")));
                    }
                };
                run.coarse += 1;
                run.bed_g += rise;
                for (k, d) in moved.iter().enumerate() {
                    run.total[k] += d;
                    run.phase[k] += d;
                }
                progress(&ZTiltEvent::CoarseCorrected {
                    step: run.coarse,
                    alpha,
                    corrections: g.names.iter().cloned().zip(moved.iter().copied()).collect(),
                });
                stepped = Some((points, moved));
                self.zt_abort_point()?;
                continue;
            }
            if coarse_on && run.coarse > 0 {
                // The hand-over (decision 6): Z homed again with the
                // shifted reference, then the normal rounds from a fresh
                // round 0, where every rule they rely on holds again.
                let what = format!(
                    "coarse steps applied ({}), the bed within max-correction",
                    applied_list(g.names, &run.total)
                );
                let h = match self.zt_rehome(&g.bp, g.pivots, &run.phase, &what) {
                    Ok(h) => h,
                    Err(e) => {
                        // The message lists the corrections and says Z is
                        // not homed: the caller adds nothing.
                        run.complete = true;
                        return Err(e);
                    }
                };
                progress(&ZTiltEvent::CoarseHandover {
                    steps: run.coarse,
                    rehome_correction: h.correction,
                });
                run.handover = Some(h);
                run.handed_over = true;
                run.phase.iter_mut().for_each(|d| *d = 0.0);
                run.phase_start = run.spreads.len();
                self.zt_abort_point()?;
                continue;
            }
            self.zt_abort_point()?;
            let corr: Vec<(usize, f64)> = g.motors.iter().copied().zip(c.iter().copied()).collect();
            let r = self
                .zt_tap_lift(g, &c)
                .and_then(|()| self.apply_corrections("Z tilt", Some(Axis::Z), &corr, corr_speed));
            let moved = match r {
                Ok(m) => m,
                Err(e @ MachineError::Faulted(_)) => return Err(e),
                Err(e) => return Err(self.zt_fail(g, run, format!("correction refused: {e}"))),
            };
            run.round += 1;
            run.still = moved.iter().all(|d| *d == 0.0);
            for (k, d) in moved.iter().enumerate() {
                run.total[k] += d;
                run.phase[k] += d;
            }
            progress(&ZTiltEvent::Corrected {
                round: run.round,
                corrections: g.names.iter().cloned().zip(moved).collect(),
            });
            self.zt_abort_point()?;
        }
    }

    /// The cap a need `c` reaches after a coarse step, said as what the
    /// steps would do (the caller undoes them): the run's total at a
    /// screw, or how far apart the Z motors would be.
    fn zt_cap_after_step(&self, g: &Geometry<'_>, run: &Run, c: &[f64]) -> Option<String> {
        let t = g.t;
        for (k, d) in c.iter().enumerate() {
            if (run.total[k] + d).abs() > t.max_total_correction {
                return Some(format!(
                    "the steps would take `{}` to {:+.4} mm in total, more than max-total-correction {}",
                    g.names[k],
                    run.total[k] + d,
                    t.max_total_correction
                ));
            }
        }
        let acc = self.zt_skew.clone().unwrap_or_default();
        let skew = spread(
            g.motors
                .iter()
                .zip(c)
                .map(|(&i, d)| acc.get(i).copied().unwrap_or(0.0) + d),
        );
        (skew > t.max_skew).then(|| {
            format!(
                "the steps would take the Z motors {skew:.4} mm apart, more than max-skew {}",
                t.max_skew
            )
        })
    }

    /// The checks of one round without coarse steps (`coarse #false`, the
    /// pivots' centre out of reach, after the hand-over or a normal
    /// round), in the order and words they had before coarse steps: per
    /// stepper `max-correction`, then the run's total; then the racking.
    fn zt_round_caps(&self, g: &Geometry<'_>, run: &Run, c: &[f64]) -> Option<String> {
        let t = g.t;
        for (k, d) in c.iter().enumerate() {
            if d.abs() > t.max_correction {
                let why = match t.coarse_off.as_deref() {
                    // Off for a reason other than the setting: say it.
                    Some(r) if r != "`coarse #false`" => {
                        format!(" (coarse steps are off: {r})")
                    }
                    _ => String::new(),
                };
                // With coarse steps off and nothing of the run moved, the
                // turn by hand at each screw too (user, 2026-12-07).
                let turns = if t.coarse_off.is_some() && run.total.iter().all(|d| *d == 0.0) {
                    format!("; {}", screw_turns(g.names, c))
                } else {
                    String::new()
                };
                return Some(format!(
                    "stepper `{}` needs {d:+.4} mm in one round, more than max-correction {}{why}: likely a geometry or wiring error (pivots, probe-offset, a motor's direction), or a bed far off level (level it by hand first){turns}",
                    g.names[k], t.max_correction
                ));
            }
            if (run.total[k] + d).abs() > t.max_total_correction {
                return Some(format!(
                    "stepper `{}` would reach {:+.4} mm in total, more than max-total-correction {}",
                    g.names[k],
                    run.total[k] + d,
                    t.max_total_correction
                ));
            }
        }
        self.zt_skew_cap(g, c, false)
    }

    /// `max-total-correction` and the racking `max-skew` with the whole
    /// need `c` (per pivot), or why not. Before anything of the run moved
    /// the refusal names the turn by hand at each screw.
    fn zt_caps(&self, g: &Geometry<'_>, run: &Run, c: &[f64]) -> Option<String> {
        let t = g.t;
        let fresh = run.total.iter().all(|d| *d == 0.0);
        let turns = || format!("; {}", screw_turns(g.names, c));
        for (k, d) in c.iter().enumerate() {
            if (run.total[k] + d).abs() > t.max_total_correction {
                return Some(if fresh {
                    format!(
                        "refused before moving: `{}` needs {d:+.4} mm, more than max-total-correction {} allows{}",
                        g.names[k],
                        t.max_total_correction,
                        turns()
                    )
                } else {
                    format!(
                        "stepper `{}` would reach {:+.4} mm in total, more than max-total-correction {}",
                        g.names[k],
                        run.total[k] + d,
                        t.max_total_correction
                    )
                });
            }
        }
        self.zt_skew_cap(g, c, fresh)
    }

    /// The racking `max-skew` with the need `c`, or why not; `turns`: the
    /// refusal of a run that moved nothing names the screw turns (when no
    /// earlier run racked the motors either).
    fn zt_skew_cap(&self, g: &Geometry<'_>, c: &[f64], turns: bool) -> Option<String> {
        let t = g.t;
        // Racking across runs (max-skew).
        let acc = self.zt_skew.clone().unwrap_or_default();
        let after: Vec<f64> = g
            .motors
            .iter()
            .zip(c)
            .map(|(&i, d)| acc.get(i).copied().unwrap_or(0.0) + d)
            .collect();
        let skew = spread(after.iter().copied());
        if skew > t.max_skew {
            let earlier = g
                .motors
                .iter()
                .any(|&i| acc.get(i).copied().unwrap_or(0.0) != 0.0);
            return Some(if turns && !earlier {
                format!(
                    "refused before moving: the Z motors would differ by {skew:.4} mm ({}), more than max-skew {} allows; {}",
                    g.names
                        .iter()
                        .zip(c)
                        .map(|(n, d)| format!("{n} {d:+.4}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    t.max_skew,
                    screw_turns(g.names, c)
                )
            } else {
                // Two motors: a reversed one turns each correction into a
                // shift of both ends, which the spread does not show.
                let reversed = if g.pivots.len() == 2 {
                    ", a Z motor running the wrong way"
                } else {
                    ""
                };
                format!(
                    "the Z motors would differ by {skew:.4} mm in corrections accumulated since they were last released ({}), more than max-skew {}: repeated runs are walking the motors apart (wrong probe-offset or pivots, a bed that is not flat{reversed}); {RESET}",
                    g.names
                        .iter()
                        .zip(&after)
                        .map(|(n, d)| format!("{n} {d:+.4}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    t.max_skew
                )
            });
        }
        None
    }
}

/// The fixed inputs of a run.
struct Geometry<'a> {
    t: &'a kiseki_config::ztilt::ZTiltConfig,
    bp: BedProbe,
    /// `METHOD=tap`: the nozzle touches the bed points the coil would read.
    tap: Option<TapConfig>,
    depth: f64,
    motors: &'a [usize],
    names: &'a [String],
    pivots: &'a [(f64, f64)],
}

/// A run's state, kept current for the caller's fault message.
struct Run {
    /// Per pivot: every correction of the run (the caps), whole
    /// microsteps moved.
    total: Vec<f64>,
    /// Per pivot: the corrections since Z was last homed (undo, re-homing).
    phase: Vec<f64>,
    /// Spread of every pass.
    spreads: Vec<f64>,
    /// Index in `spreads` of this phase's round 0.
    phase_start: usize,
    /// Normal rounds since the hand-over (or the start).
    round: usize,
    /// Coarse steps taken.
    coarse: usize,
    /// The re-homing of the hand-over, until a later one replaces it.
    handover: Option<crate::HomingReport>,
    /// Past the coarse steps' hand-over.
    handed_over: bool,
    /// Set when the error already says all there is (a faulted undo).
    complete: bool,
    /// The bed under the nozzle over the pivots' centre, at most, mm (the
    /// last pass's plane there, plus the rise of a coarse step since).
    bed_g: f64,
    /// The last normal round moved no Z motor by a whole microstep.
    still: bool,
}

impl Run {
    fn new(n: usize) -> Self {
        Run {
            total: vec![0.0; n],
            phase: vec![0.0; n],
            spreads: Vec::new(),
            phase_start: 0,
            round: 0,
            coarse: 0,
            handover: None,
            handed_over: false,
            complete: false,
            bed_g: 0.0,
            still: false,
        }
    }
}

/// Most coarse steps of a run: `ceil(max-total-correction /
/// max-correction) + 1` (decision 2).
pub fn coarse_step_cap(max_total_correction: f64, max_correction: f64) -> usize {
    (max_total_correction / max_correction - 1e-9)
        .ceil()
        .max(0.0) as usize
        + 1
}

/// What to turn by hand, per screw, for the need `c` (+ = the motor would
/// move away from the nozzle: the bed is too high there). With two Z
/// motors the screws usually carry the gantry, not the bed, so the turn is
/// said as the nozzle-to-bed gap at the screw.
fn screw_turns(names: &[String], c: &[f64]) -> String {
    format!(
        "with the motors released (M84) turn the screws by hand: {}, then home (G28) and run again",
        names
            .iter()
            .zip(c)
            .map(|(n, d)| if names.len() == 2 {
                format!(
                    "`{n}` make the nozzle-to-bed gap there about {:.2} mm {}",
                    d.abs(),
                    if *d >= 0.0 { "larger" } else { "smaller" }
                )
            } else {
                format!(
                    "`{n}` {} the bed there by about {:.2} mm",
                    if *d >= 0.0 { "lower" } else { "raise" },
                    d.abs()
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    )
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

    #[test]
    fn two_pivots_fit_a_line_along_them() {
        // A gantry along X at Y 110: the probed heights also carry a tilt
        // across it (a twisted bed), which the line ignores.
        let piv = [(-20.0, 110.0), (240.0, 110.0)];
        let h = |x: f64, y: f64| 0.2 + 0.004 * x + 0.001 * (y - 110.0);
        let pts: Vec<_> = [(10.0, 100.0), (210.0, 120.0), (10.0, 120.0), (210.0, 100.0)]
            .iter()
            .map(|&(x, y)| (x, y, h(x, y)))
            .collect();
        let p = fit_bed(&pts, &piv).unwrap();
        assert!((p[1] - 0.004).abs() < 1e-12 && p[2].abs() < 1e-15, "{p:?}");
        let c = corrections(p, &piv);
        assert!(
            (c[0] + 0.52).abs() < 1e-9 && (c[1] - 0.52).abs() < 1e-9,
            "{c:?}"
        );
        // Two points on one line along the pivots are enough; two at one X
        // are not, nor two on a slanted line (`two_pivots_keep_only_the_slope_along_their_line`).
        assert!(fit_bed(&[pts[0], pts[3]], &piv).is_some());
        assert!(fit_bed(&pts[..2], &piv).is_none());
        assert!(fit_bed(&[(10.0, 0.0, 0.0), (10.0, 200.0, 1.0)], &piv).is_none());
        // A slanted pivot line: the fit is along it.
        let sl = [(0.0, 0.0), (100.0, 100.0)];
        let p = fit_bed(&[(0.0, 0.0, 0.0), (50.0, 50.0, 1.0)], &sl).unwrap();
        assert!((p[0] + p[1] * 100.0 + p[2] * 100.0 - 2.0).abs() < 1e-12);
        assert!((p[0] + p[1] * 100.0 - 1.0).abs() < 1e-12, "{p:?}");
        // The bed shift between the pivots is the interpolation of their
        // moves, the same at any Y.
        for y in [0.0, 110.0, 300.0] {
            let s = home_shift(&piv, &[1.0, -1.0], (110.0, y)).unwrap();
            assert!(s.abs() < 1e-12, "{s}");
            let s = home_shift(&piv, &[1.0, 0.0], (-20.0, y)).unwrap();
            assert!((s - 1.0).abs() < 1e-12, "{s}");
        }
        assert!(home_shift(&[(5.0, 5.0), (5.0, 5.0)], &[1.0, 0.0], (0.0, 0.0)).is_none());
        // Three or more pivots: the plane fit, unchanged.
        let tri = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)];
        let q = [(0.0, 0.0, 1.0), (100.0, 0.0, 2.0), (0.0, 100.0, 3.0)];
        assert_eq!(fit_bed(&q, &tri), fit_plane(&q));
        assert_eq!(cross_slope(&q, &tri), None);
    }

    /// Review finding 1 of K-917: points whose positions along and across
    /// the pivot line correlate. A line fit takes part of a slope across
    /// the line for one along it; the plane fit keeps only the slope along.
    #[test]
    fn two_pivots_keep_only_the_slope_along_their_line() {
        let piv = [(-20.0, 110.0), (240.0, 110.0)];
        // A bed sloped only across the gantry (along Y).
        let h = |x: f64, y: f64| 0.3 + 0.0 * x + 0.004 * y;
        let pts = |xy: &[(f64, f64)]| -> Vec<(f64, f64, f64)> {
            xy.iter().map(|&(x, y)| (x, y, h(x, y))).collect()
        };
        // Three points that span a plane, positions correlated (r² 0.25).
        let p3 = pts(&[(10.0, 20.0), (210.0, 200.0), (10.0, 200.0)]);
        let p = fit_bed(&p3, &piv).unwrap();
        assert!(p[1].abs() < 1e-12 && p[2].abs() < 1e-15, "{p:?}");
        let c = corrections(p, &piv);
        assert!(c.iter().all(|d| d.abs() < 1e-9), "{c:?}");
        // The plane's height over the pivots' centre, (110, 110).
        assert!((p[0] - h(110.0, 110.0)).abs() < 1e-9, "{p:?}");
        // The slope across the line, along the normal (0, 1).
        let k = cross_slope(&p3, &piv).unwrap();
        assert!((k - 0.004).abs() < 1e-12, "{k}");
        // With a tilt along the line too, that tilt alone is kept.
        let p3: Vec<_> = p3.iter().map(|q| (q.0, q.1, q.2 + 0.002 * q.0)).collect();
        let p = fit_bed(&p3, &piv).unwrap();
        assert!((p[1] - 0.002).abs() < 1e-12 && p[2].abs() < 1e-15, "{p:?}");
        // Two diagonal points cannot tell the slopes apart: refused (the
        // config refuses them at load).
        let p2 = pts(&[(10.0, 20.0), (210.0, 200.0)]);
        assert_eq!(fit_bed(&p2, &piv), None);
        assert_eq!(cross_slope(&p2, &piv), None);
        // Points on one line along the pivots: the line fit; the slope
        // across is not measured.
        let pl = pts(&[(10.0, 110.0), (210.0, 110.0), (110.0, 110.5)]);
        assert!(fit_bed(&pl, &piv).is_some());
        assert_eq!(cross_slope(&pl, &piv), None);
    }

    /// Review nit 9 of K-917: the line fit's degeneracy is relative to the
    /// points' own spread, as the plane fit's is.
    #[test]
    fn fit_line_degeneracy_is_relative() {
        let u = (1.0, 0.0);
        // 10 µm apart along the line, far from the origin: a line.
        let near = [(1.0e5, 3.0, 0.0), (1.0e5 + 1e-5, 3.0, 1e-6)];
        let p = fit_line(&near, u).unwrap();
        assert!((p[1] - 0.1).abs() < 1e-6, "{p:?}");
        // 100 mm apart across the line, 1 nm along it: no line.
        assert_eq!(fit_line(&[(0.0, 0.0, 0.0), (1e-6, 100.0, 1.0)], u), None);
        // One place.
        assert_eq!(fit_line(&[(5.0, 5.0, 0.0), (5.0, 5.0, 1.0)], u), None);
    }

    #[test]
    fn home_shift_is_the_plane_through_the_pivot_moves() {
        let piv = [(-52.12, -32.11), (150.66, 344.10), (351.20, -33.17)];
        // At a pivot: that pivot's move; elsewhere linear (barycentric).
        for (k, &p) in piv.iter().enumerate() {
            let mut t = [0.0; 3];
            t[k] = 1.0;
            assert!((home_shift(&piv, &t, p).unwrap() - 1.0).abs() < 1e-9);
            for &q in piv.iter().filter(|&&q| q != p) {
                assert!(home_shift(&piv, &t, q).unwrap().abs() < 1e-9);
            }
        }
        // The fixture's homing point: weights about a third each, so a
        // zero-sum move barely shifts the bed there.
        let w: Vec<f64> = (0..3)
            .map(|k| {
                let mut t = [0.0; 3];
                t[k] = 1.0;
                home_shift(&piv, &t, (150.0, 100.0)).unwrap()
            })
            .collect();
        assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(w.iter().all(|v| (v - 1.0 / 3.0).abs() < 0.03), "{w:?}");
        // Collinear pivots: no plane.
        assert!(
            home_shift(
                &[(0.0, 0.0), (1.0, 0.0), (2.0, 0.0)],
                &[1.0, 0.0, 0.0],
                (0.0, 0.0)
            )
            .is_none()
        );
    }
}
