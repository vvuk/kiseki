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
//! so the re-homing's approach floor bounds it:
//! `docs/bed-probing-proposal.md` decision 3 (b)); on a failure after a
//! correction, the re-homing's included, Z is left unhomed and the message
//! says which corrections stay applied.

use crate::machine::Inner;
use crate::planner;
use crate::probe::{BedProbe, PointProbe, out_of_window};
use crate::{MachineError, ProbeKind};
use kiseki_config::Axis;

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

/// The bed shift at `at` (+ = the gap there grew) after each pivot moved
/// by `total` (whole microsteps actually moved, + = away from the
/// nozzle): the plane through the pivots' moves (least squares with more
/// than three pivots), evaluated at `at`. `None` when the pivots do not
/// define a plane.
pub fn home_shift(pivots: &[(f64, f64)], total: &[f64], at: (f64, f64)) -> Option<f64> {
    let pts: Vec<(f64, f64, f64)> = pivots
        .iter()
        .zip(total)
        .map(|(&(x, y), &d)| (x, y, d))
        .collect();
    let p = fit_plane(&pts)?;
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

    fn z_tilt_cfg(&self) -> Result<kiseki_config::ztilt::ZTiltConfig, MachineError> {
        self.cfg.z_tilt.clone().ok_or_else(|| {
            MachineError::Refused(
                "no `z-tilt` in the printer config (pivots and probe points, docs/config.md \"Z tilt\")"
                    .into(),
            )
        })
    }

    /// Move each Z motor in `corr` (machine motor index, mm) by its
    /// distance, together, then fold the moved microsteps into the motor's
    /// `offset_mm` so logical Z is unchanged. Returns what each moved (whole
    /// microsteps).
    ///
    /// The motors move in one move under one profile, so the bed under
    /// the parked nozzle goes linearly from where it stood to where the
    /// correction leaves it. The load-time bound of this move with an eddy
    /// probe (`kiseki_config::ztilt::ZTiltConfig::correction_height`,
    /// `correction_clearance_problem`) relies on that: moved one at a time,
    /// the bed outside the pivots' triangle can pass above both its start
    /// and its end, and that bound would not hold. Sequencing the motors
    /// needs a different bound.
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
        let bp = self
            .bed_probe(None)
            .map_err(|e| Self::zt_err(probe_msg(e)))?;
        let depth = self.zt_depth(&t, &bp)?;
        let mut total = vec![0.0f64; motors.len()];
        let mut spreads: Vec<f64> = Vec::new();
        let mut round = 0usize;
        // Set when the error already says all there is (a faulted undo).
        let mut complete = false;
        let r = self.z_tilt_rounds(
            &t,
            &bp,
            depth,
            &motors,
            &names,
            &pivots,
            progress,
            &mut total,
            &mut spreads,
            &mut round,
            &mut complete,
        );
        match r {
            Ok(()) => {}
            Err(MachineError::Faulted(m))
                if !complete && (total.iter().any(|d| *d != 0.0) || self.zt_skew.is_none()) =>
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
            let levelled = |total: &[f64]| {
                format!(
                    "levelled (spread {:.4} mm, corrections {} stay applied)",
                    spreads.last().copied().unwrap_or(0.0),
                    applied_list(&names, total)
                )
            };
            if bp.kind() == ProbeKind::Eddy {
                // Z stays homed, its reference shifted by what the
                // corrections did to the bed under the coil's homing point
                // (decision 3 (b) of docs/bed-probing-proposal.md), so the
                // re-homing is an ordinary homed eddy homing whose approach
                // floor bounds every motion toward the bed.
                let Some(shift) = self.zt_home_shift(&pivots, &total) else {
                    self.homed[2] = false;
                    return Err(Self::zt_err(format!(
                        "{}, but the bed shift at the homing point cannot be predicted (the pivots do not define a plane), so Z was not homed again; Z is not homed: home Z (G28 Z) before printing",
                        levelled(&total)
                    )));
                };
                let z = self.toolhead()[2];
                self.set_axis_here(Axis::Z, z + shift);
            }
            // Z tilt keeps its own failure handling (only Z unhomed, or
            // every axis after a fault): not the G28 rule of
            // `Machine::home`.
            match self.home_axis(Axis::Z, &mut false) {
                Ok(r) => Some(r),
                Err(e) => {
                    // Whatever stage failed (a refusal before any motion
                    // leaves the shifted, never measured reference; a
                    // failure in the final retract a measured one): Z is
                    // not trusted afterwards.
                    self.homed[2] = false;
                    let advice = if crate::guard::guard_stopped(&e) {
                        // The travel back to the homing point met a bed
                        // that rose toward it (the travel guard).
                        "level the bed by hand first, then home Z (G28 Z) before printing"
                    } else {
                        "check the eddy probe near the bed first (an unhomed approach is the long one), then home Z (G28 Z) before printing"
                    };
                    let m = format!(
                        "{}, but re-homing Z failed: {e}; Z is not homed: {advice}",
                        levelled(&total)
                    );
                    return Err(if matches!(e, MachineError::Faulted(_)) {
                        MachineError::Faulted(format!("z-tilt: {m}"))
                    } else {
                        Self::zt_err(m)
                    });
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

    /// Undo every correction this run made (exact: whole microsteps back,
    /// so the Z reference is valid again) and build the error for `why`.
    /// When the undo itself fails, say what stays applied and unhome Z.
    fn zt_undo_run(
        &mut self,
        motors: &[usize],
        total: &[f64],
        speed: f64,
        why: String,
        complete: &mut bool,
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
                    // Keep the fault kind; the message is complete: the
                    // caller adds nothing.
                    *complete = true;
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
        bp: &BedProbe,
        depth: f64,
        motors: &[usize],
        names: &[String],
        pivots: &[(f64, f64)],
        progress: &mut dyn FnMut(&ZTiltEvent),
        total: &mut [f64],
        spreads: &mut Vec<f64>,
        round: &mut usize,
        complete: &mut bool,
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
                match self.measure_bed(bp, "z-tilt", (x, y), depth) {
                    Ok(p) => points.push(p),
                    Err(e @ MachineError::Faulted(_)) => return Err(e),
                    Err(e) => {
                        // Switch: a descent that did not trigger; eddy: a
                        // reading outside the calibrated range or a travel
                        // guard stop. Either can be a tilt grown by
                        // mis-declared pivots (a sensor error is a sensor
                        // error).
                        let grown = match bp {
                            BedProbe::Switch { .. } => true,
                            BedProbe::Eddy { .. } => {
                                out_of_window(&e) || crate::guard::guard_stopped(&e)
                            }
                        };
                        let m = probe_msg(e);
                        if total.iter().any(|d| *d != 0.0) {
                            // Probing failed after a correction: with
                            // swapped or wrong pivots a big first tilt is
                            // doubled and the next point lies below the
                            // descent floor or outside the eddy reading
                            // window. Undo the run's corrections the way a
                            // detected divergence does (for any failure:
                            // the run cannot finish).
                            let why = if grown {
                                format!(
                                    "{m}; after a correction this can also mean the pivots are mis-declared (order of the Z motors swapped, wrong coordinates) so the tilt grew"
                                )
                            } else {
                                m
                            };
                            return Err(self.zt_undo_run(motors, total, corr_speed, why, complete));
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
                return Err(self.zt_undo_run(motors, total, corr_speed, why, complete));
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
