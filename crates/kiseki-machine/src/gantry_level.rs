// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Quad gantry levelling (`quad-gantry-level` in the config,
//! `docs/host-architecture.md` "Quad gantry level"): measure the bed near
//! each corner of a gantry that hangs from four Z motors, and move each
//! motor until the four heights agree.
//!
//! **Model.** A side rail is a line between its front and back corner, the
//! X beam a line between the rails. What the four motors do to the gantry
//! is therefore bilinear in X and Y ([`Gantry`]), and it can twist as well
//! as tilt. A bed is described by its height at the four corners of the
//! gantry. Nothing here fits a plane.
//!
//! **Sign.** Moving the motor of a corner by `+d` raises that corner of the
//! gantry, so the gap between nozzle and bed grows by `d` there and by
//! `sum w_i d_i` at a point with the corner weights `w_i`. A measured
//! height ([`PointProbe::z`]) is the Z at which the nozzle would touch the
//! bed: larger is a bed closer to the nozzle. A gap that grew by `g` is a
//! bed that reads `g` lower, so a correction `d` turns the corner heights
//! `H` into `H - d`. With `d_i = H_i - mean(H)` every corner then reads
//! `mean(H)`. A corner whose bed reads high goes up. The four corrections
//! sum to zero.
//!
//! **Clearance.** Which motor is really at which corner, and which way it
//! turns, is known only from the readings. If no motor moved more than
//! `s`, the bed at a point rose by at most `s * sum |w_i|`, whichever motor
//! is where. [`Level`] keeps every travel and correction clear by that
//! bound, not by the prediction.
//!
//! The heights of travel and descent come from [`Level`] alone, and each
//! point is measured through [`Inner::measure_bed`] with the height set in
//! its [`BedProbe`].
//!
//! **Eddy probe.** The first pass searches for the bed: down from
//! `travel-height` until the coil reads it ([`Inner::guarded_search`]).
//! After that the bed is known well enough to arrive at each point with
//! the coil at `scan-height`, and nothing descends any more. A bed out of
//! range there is further off than [`limit`] allows, so it is a mismatch;
//! searching for it would only bring the nozzle nearer to a gantry that
//! does not do as it is told. Every travel is watched by the guard
//! ([`crate::guard`]).

use crate::MachineError;
use crate::ProbeMethod;
use crate::guard::{GUARD_LIFT_MARGIN, GuardLift, GuardedTravel, guard_stopped};
use crate::machine::Inner;
use crate::probe::{BedProbe, PointProbe, READS_FAR, out_of_window, scan_needs_eddy};
use kiseki_config::Axis;
use kiseki_config::eddy_probe::MapHeight;
use kiseki_config::eddy_tap::TapConfig;
use kiseki_config::gantry_level::{
    CORNERS, DESCENT_CLEARANCE, EddyAround, Gantry, GantryLevelConfig, LevelSettings,
    covered_depth, first_pass_depth, prediction_limit, settings_problems,
};
use kiseki_config::probing::{GUARD_CLEARANCE, GUARD_MARGIN, GuardNeed};
use kiseki_config::ztilt::LIFT_MARGIN;

const OP: &str = "quad-gantry-level";

/// Eddy probe: a pass read from no further above `scan-height` than this
/// can end the run, mm.
const AT_SCAN_HEIGHT: f64 = 0.1;

/// A correction smaller than this is not worth a round, mm.
const LEAST_CORRECTION: f64 = 0.05;

/// How to see which motor is at which corner.
const MOVE_ONE_MOTOR: &str = "Run `STEPPER_BUZZ STEPPER=<name>` for each Z motor and watch that its own corner goes up first, then down";

/// What one run changes of the config's settings (`QUAD_GANTRY_LEVEL`'s
/// parameters); `None` keeps the config's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GantryLevelParams {
    /// `tolerance`, mm.
    pub tolerance: Option<f64>,
    /// `retries`.
    pub retries: Option<u32>,
    /// `max-correction`, mm.
    pub max_correction: Option<f64>,
    /// `travel-height`, mm.
    pub travel_height: Option<f64>,
    /// How the points are measured; `None`: what the probe does.
    pub method: Option<ProbeMethod>,
}

/// Progress of a run.
#[derive(Debug, Clone)]
pub enum GantryLevelEvent {
    /// A probing pass finished.
    Probed {
        /// Corrections made before it.
        round: usize,
        /// The points, in the order of the corners.
        points: Vec<PointProbe>,
        /// Largest less smallest height, mm.
        spread: f64,
    },
    /// A correction was made.
    Corrected {
        /// Which one, from 1.
        round: usize,
        /// The part of the need it covers.
        scale: f64,
        /// Why `scale` is below 1; `None` when it is 1. The last limit
        /// that made it smaller.
        limit: Option<CorrectionLimit>,
        /// Per corner: the corner, its stepper, what it moved, mm (+ = up).
        corrections: Vec<(&'static str, String, f64)>,
    },
}

/// Why a correction covers only part of the need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorrectionLimit {
    /// A corner needs more than `max-correction`.
    MaxCorrection,
    /// Switch probe: the nozzle could reach the bed before the probe
    /// triggers.
    NozzleClear,
    /// Eddy probe: the coil would leave the range it reads.
    CoilRange,
}

/// Result of a successful run.
#[derive(Debug, Clone)]
pub struct GantryLevelReport {
    /// Corrections made.
    pub rounds: usize,
    /// Spread of every pass, mm.
    pub spreads: Vec<f64>,
    /// Per corner: the corner, its stepper, its total correction, mm.
    pub total: Vec<(&'static str, String, f64)>,
    /// Homing Z again at the end.
    pub rehome: crate::HomingReport,
}

/// The fixed inputs of a run, and every height it travels at.
struct Level {
    gantry: Gantry,
    /// From the heights at the points to those at the corners.
    solver: [[f64; 4]; 4],
    /// Nozzle positions of the four points.
    nozzles: [(f64, f64); 4],
    motors: [usize; 4],
    names: [String; 4],
    s: LevelSettings,
    max_depth: f64,
    sample_tolerance: f64,
    bp: BedProbe,
    offset: (f64, f64),
    /// How high above the bed the probe triggers, at least 0.
    trigger: f64,
    /// [`Gantry::reach`] over everywhere the nozzle and the probe go.
    reach: f64,
    /// What only an eddy probe needs.
    eddy: Option<Eddy>,
    /// `METHOD=tap`: after the coil has read a point, the nozzle touches it.
    tap: Option<TapConfig>,
}

/// The heights of the coil over the bed that an eddy probe is held to, mm.
struct Eddy {
    /// The first pass's search ends here.
    entry: f64,
    /// The lowest Z of that search ([`EddyAround::floor`]).
    floor: f64,
    /// The highest calibrated height.
    top: f64,
    /// The guard height of the first pass ([`EddyAround::first_guard`]).
    first_guard: f64,
    /// The half-width of the reading window ([`EddyAround::depth`]).
    depth: f64,
}

/// A run's state, kept current for the caller's fault message.
#[derive(Default)]
struct Run {
    /// Per corner: every correction, whole microsteps moved.
    total: [f64; 4],
    spreads: Vec<f64>,
    round: usize,
    /// The corner heights of the first pass: what an undo returns to.
    first: [f64; 4],
    /// The corner heights measured before the last correction.
    before: [f64; 4],
    /// The largest move of the last correction, mm; 0 when the last pass
    /// is repeated without one.
    step: f64,
    /// The error already says what stays applied.
    complete: bool,
}

fn err(msg: impl Into<String>) -> MachineError {
    MachineError::GantryLevel(msg.into())
}

/// An error's text inside this procedure's own.
fn text(e: MachineError) -> String {
    match e {
        MachineError::Probe(m) | MachineError::Refused(m) => m,
        e => e.to_string(),
    }
}

fn largest(v: &[f64; 4]) -> f64 {
    v.iter().fold(0.0, |a, d| a.max(d.abs()))
}

fn less(a: &[f64; 4], b: &[f64; 4]) -> [f64; 4] {
    std::array::from_fn(|i| a[i] - b[i])
}

/// What each corner's motor has to move for a level gantry: its height
/// less the mean of the four (the module docs, "Sign").
fn need(corners: &[f64; 4]) -> [f64; 4] {
    let mean = corners.iter().sum::<f64>() / 4.0;
    corners.map(|h| h - mean)
}

impl Level {
    /// The bed's height at the gantry's corners, from the four readings.
    fn corners(&self, z: &[f64; 4]) -> [f64; 4] {
        self.solver
            .map(|row| row.iter().zip(z).map(|(a, b)| a * b).sum())
    }

    fn probe_at(&self, nozzle: (f64, f64)) -> (f64, f64) {
        (nozzle.0 + self.offset.0, nozzle.1 + self.offset.1)
    }

    /// The higher of the bed under the nozzle and under the probe.
    fn top(&self, bed: &[f64; 4], nozzle: (f64, f64)) -> f64 {
        self.gantry
            .height(bed, nozzle)
            .max(self.gantry.height(bed, self.probe_at(nozzle)))
    }

    /// The most the bed can have risen anywhere when no motor moved more
    /// than `step`, plus the trigger height and a margin.
    fn clear(&self, step: f64) -> f64 {
        self.trigger + self.reach * step + LIFT_MARGIN
    }

    /// How far above the predicted bed to travel after a correction of
    /// `step`. The prediction itself lies at most `reach * step` below the
    /// bed measured before, so twice that clears the bed wherever the
    /// motors are.
    fn gap(&self, step: f64) -> f64 {
        self.bp.travel_z().max(self.clear(2.0 * step))
    }

    /// The Z of travel at `nozzle` over the predicted `bed` after a
    /// correction of `step`. An eddy coil goes at the gap over its own bed,
    /// to read there, and higher only where the nozzle needs it.
    fn over(&self, bed: &[f64; 4], step: f64, nozzle: (f64, f64)) -> f64 {
        let gap = self.gap(step);
        if self.eddy.is_none() {
            return self.top(bed, nozzle) + gap;
        }
        (self.gantry.height(bed, self.probe_at(nozzle)) + gap)
            .max(self.gantry.height(bed, nozzle) + self.clear(2.0 * step))
    }

    /// Switch probe: does the probe trigger before the nozzle reaches the
    /// bed at every point, once the measured `bed` has changed by a
    /// correction of `step`, whichever motor is where? It keeps half the
    /// clearance that `max-depth` leaves, so that a gantry at that limit can
    /// still be corrected, in small steps at first.
    fn descents_clear(&self, bed: &[f64; 4], step: f64) -> bool {
        self.nozzles.iter().all(|&n| {
            let (wn, wp) = (
                self.gantry.weights(n),
                self.gantry.weights(self.probe_at(n)),
            );
            let nearer: f64 = (0..4).map(|i| (wn[i] - wp[i]) * bed[i]).sum();
            let off: f64 = (0..4).map(|i| (wn[i] - wp[i]).abs()).sum::<f64>() * step;
            off <= 0.0 || nearer + off <= self.trigger - DESCENT_CLEARANCE / 2.0
        })
    }

    /// Can the probe measure every point after `step` is taken from the
    /// `corners`? An eddy probe has to read it, also with the bed as far
    /// off as the check accepts; a switch probe has to trigger before the
    /// nozzle is there ([`Level::descents_clear`]).
    fn readable(&self, corners: &[f64; 4], step: &[f64; 4]) -> bool {
        let bed = less(corners, step);
        let most = largest(step);
        let Some(e) = &self.eddy else {
            return self.descents_clear(corners, most);
        };
        self.nozzles.iter().all(|&n| {
            let coil = self.over(&bed, most, n) - self.gantry.height(&bed, self.probe_at(n));
            coil + limit(self, most) <= e.top
        })
    }

    /// The Z at both ends of a straight travel that keeps the height of
    /// [`Level::over`] all the way: along a slanted line a twisted bed
    /// bulges above the line between its ends by up to a quarter of its
    /// twist.
    fn leg(&self, bed: &[f64; 4], step: f64, a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
        let g = &self.gantry;
        let twist =
            (bed[0] - bed[1] + bed[2] - bed[3]) / ((g.max.0 - g.min.0) * (g.max.1 - g.min.1));
        let bulge = (twist * (b.0 - a.0) * (b.1 - a.1)).abs() / 4.0;
        (
            self.over(bed, step, a) + bulge,
            self.over(bed, step, b) + bulge,
        )
    }

    /// Which single fault explains what the corner heights `before` became
    /// at the points `seen`, after the motors were told to move by `moved`?
    /// Two motors exchanged, one that turns the wrong way and one that does
    /// not turn are tried. Only what the readings support is named.
    fn suspects(
        &self,
        before: &[f64; 4],
        moved: &[f64; 4],
        seen: &[Option<PointProbe>; 4],
    ) -> String {
        let motor = |i: usize| format!("`{}` ({})", self.names[i], CORNERS[i]);
        let mut faults: Vec<([f64; 4], String)> = Vec::new();
        for a in 0..4 {
            for b in a + 1..4 {
                let mut d = *moved;
                d.swap(a, b);
                faults.push((d, format!("{} and {} are exchanged", motor(a), motor(b))));
            }
            for (sign, how) in [(-1.0, "turns the wrong way"), (0.0, "does not turn")] {
                let mut d = *moved;
                d[a] *= sign;
                faults.push((d, format!("{} {how}", motor(a))));
            }
        }
        let within = limit(self, largest(moved));
        let fits: Vec<String> = faults
            .into_iter()
            .filter(|(d, _)| {
                let bed = less(before, d);
                seen.iter()
                    .flatten()
                    .all(|p| (p.z - self.gantry.height(&bed, p.probe)).abs() <= within)
            })
            .map(|f| f.1)
            .collect();
        let what = match fits.as_slice() {
            _ if seen.iter().all(Option::is_none) => {
                "a Z motor may be at another corner than the config says, or turn the wrong way".into()
            }
            [] => "no single wrong motor explains the readings: check the probe, the belts and what is loose, too".into(),
            [one] => format!("if one thing is wrong with the motors, {one}"),
            many => format!(
                "if one thing is wrong with the motors, it is one of: {}",
                many.join("; ")
            ),
        };
        format!("{what}. {MOVE_ONE_MOTOR}")
    }

    /// `front-left (z1) +0.1234 mm, ...`
    fn list(&self, v: &[f64; 4]) -> String {
        (0..4)
            .map(|i| format!("{} ({}) {:+.4} mm", CORNERS[i], self.names[i], v[i]))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn per_corner(&self, v: &[f64; 4]) -> Vec<(&'static str, String, f64)> {
        (0..4)
            .map(|i| (CORNERS[i], self.names[i].clone(), v[i]))
            .collect()
    }
}

impl Inner {
    /// The whole procedure (the module docs). Requires X, Y and Z homed.
    pub(crate) fn gantry_level_run(
        &mut self,
        params: &GantryLevelParams,
        progress: &mut dyn FnMut(&GantryLevelEvent),
    ) -> Result<GantryLevelReport, MachineError> {
        let q = kiseki_config::capabilities::gantry_level(&self.cfg)
            .cloned()
            .map_err(MachineError::Refused)?;
        if self.homed != [true; 3] {
            let axes: String = ["X", "Y", "Z"]
                .iter()
                .zip(self.homed)
                .filter(|(_, h)| !h)
                .map(|(a, _)| *a)
                .collect();
            return Err(MachineError::NotHomed { axes });
        }
        // The run ends by homing Z: refused here if that cannot be done.
        self.per_axis_homing(Axis::Z)
            .map_err(|e| err(format!("refused: it ends by homing Z, and {}", text(e))))?;
        if self.zt_skew.is_none() {
            return Err(err(
                "refused: how far the Z motors differ is unknown (an earlier levelling correction or undo stopped part way, or the motors were already enabled when the host connected); release the motors (M84), level the gantry by hand if it is far off, home (G28) and run again",
            ));
        }
        let l = self.gantry_level_setup(&q, params)?;
        let mut run = Run::default();
        match self.gantry_level_rounds(&l, progress, &mut run) {
            Ok(()) => {}
            Err(MachineError::Faulted(m))
                if !run.complete && (run.total != [0.0; 4] || self.zt_skew.is_none()) =>
            {
                let left = if self.zt_skew.is_none() {
                    "; the last correction stopped part way: what the Z motors kept is unknown, so levelling is refused until the motors are released"
                } else {
                    ""
                };
                return Err(MachineError::Faulted(format!(
                    "{m}; {OP}: the corrections made before the fault stay applied ({}){left}; Z is no longer homed",
                    l.list(&run.total)
                )));
            }
            Err(e) => return Err(e),
        }
        let rehome = self.gantry_level_rehome(&l, &run)?;
        Ok(GantryLevelReport {
            rounds: run.round,
            spreads: run.spreads,
            total: l.per_corner(&run.total),
            rehome,
        })
    }

    /// Everything that is checked and computed before the first move.
    fn gantry_level_setup(
        &mut self,
        q: &GantryLevelConfig,
        params: &GantryLevelParams,
    ) -> Result<Level, MachineError> {
        let bp = self.bed_probe(None).map_err(|e| err(text(e)))?;
        scan_needs_eddy(OP, &bp, params.method)?;
        let tap = match params.method {
            Some(ProbeMethod::Tap) => Some(self.tap_start(OP, &q.points)?),
            _ => None,
        };
        let trigger = match bp {
            BedProbe::Switch { trigger, .. } => trigger,
            // The coil touches nothing.
            BedProbe::Eddy { .. } => 0.0,
        };
        let c = &q.settings;
        let s = LevelSettings {
            tolerance: params.tolerance.unwrap_or(c.tolerance),
            max_correction: params.max_correction.unwrap_or(c.max_correction),
            retries: params.retries.unwrap_or(c.retries),
            travel_height: params.travel_height.unwrap_or(c.travel_height),
        };
        let sample_tolerance = self.cfg.probing.sample_tolerance;
        let top = self.cfg.axis(Axis::Z).max;
        let covered = match bp {
            BedProbe::Switch { .. } => covered_depth(&q.gantry, bp.offset(), trigger),
            BedProbe::Eddy { .. } => f64::INFINITY,
        };
        let problem = settings_problems(&s, q.max_depth, sample_tolerance, trigger, top, covered);
        if let Some((_, m)) = problem.into_iter().next() {
            return Err(err(format!("refused: {m}")));
        }
        let eddy = match bp {
            BedProbe::Eddy { .. } => Some(self.gantry_level_eddy(q, &s)?),
            BedProbe::Switch { .. } => None,
        };
        let solver = q
            .gantry
            .solver(&q.points)
            .ok_or_else(|| err("refused: the probe points do not tell the corners apart"))?;
        let offset = bp.offset();
        let nozzles = q.points.map(|p| (p.0 - offset.0, p.1 - offset.1));
        // Where the coil is while the nozzle taps.
        let beyond = q.points.map(|p| (p.0 + offset.0, p.1 + offset.1));
        let beyond = beyond.iter().filter(|_| tap.is_some());
        let all = || q.points.iter().chain(&nozzles).chain(beyond.clone());
        let pick = |f: fn(f64, f64) -> f64, from: f64| {
            (
                all().map(|p| p.0).fold(from, f),
                all().map(|p| p.1).fold(from, f),
            )
        };
        let reach = q.gantry.reach(
            pick(f64::min, f64::INFINITY),
            pick(f64::max, f64::NEG_INFINITY),
        );
        Ok(Level {
            gantry: q.gantry,
            solver,
            nozzles,
            motors: q.motors,
            names: q.motors.map(|i| self.motors[i].stepper.clone()),
            s,
            max_depth: q.max_depth,
            sample_tolerance: tap.map_or(0.0, |t| t.tolerance).max(sample_tolerance),
            bp,
            offset,
            trigger: trigger.max(0.0),
            reach,
            eddy,
            tap,
        })
    }

    /// The checks of an eddy probe, those of config load with this run's
    /// settings and the calibration in force, and its heights.
    fn gantry_level_eddy(
        &self,
        q: &GantryLevelConfig,
        s: &LevelSettings,
    ) -> Result<Eddy, MachineError> {
        let probing = &self.cfg.probing;
        let around = EddyAround {
            gantry: &q.gantry,
            probing,
            offset: self.cfg.probe_xy_offset(),
            speeds: self.guard_speeds(),
            // `bed_probe` refused a probe without a calibration.
            top: self
                .eddy_probe
                .as_ref()
                .and_then(|p| p.map.as_ref())
                .map_or(0.0, |m| m.h_hi),
            trigger: self
                .eddy_probe
                .as_ref()
                .map_or(0.0, |p| p.cfg.trigger_height),
        };
        let scan = probing.height.z();
        let depth = around.depth(s);
        let name = format!("{depth:.2} mm (what the bed may be off after a correction)");
        let problem = kiseki_config::probing::eddy_window_problem(scan, depth, &name, around.top)
            .or_else(|| {
                kiseki_config::probing::guard_problem(
                    probing,
                    around.offset,
                    around.speeds,
                    (depth, &format!("the depth {depth:.2}")),
                    around.top,
                )
                .map(|(m, help)| format!("{m}: {help}"))
            })
            .or_else(|| {
                let first = around.problems(s, q.max_depth).into_iter().next();
                first.map(|(_, m, help)| format!("{m}: {help}"))
            });
        match problem {
            Some(m) => Err(err(format!("refused: {m}"))),
            None => Ok(Eddy {
                entry: around.entry(),
                floor: around.floor(q.max_depth),
                top: around.top,
                first_guard: around.first_guard(s),
                depth,
            }),
        }
    }

    /// Probe and correct until the four heights agree.
    fn gantry_level_rounds(
        &mut self,
        l: &Level,
        progress: &mut dyn FnMut(&GantryLevelEvent),
        run: &mut Run,
    ) -> Result<(), MachineError> {
        // Every other pass runs backwards, so each starts where the one
        // before it ended.
        let mut order = [0, 1, 2, 3];
        // The predicted corner heights after the last correction.
        let mut bed: Option<[f64; 4]> = None;
        // What the last correction moved.
        let mut last = [0.0; 4];
        loop {
            let mut points: [Option<PointProbe>; 4] = Default::default();
            // An eddy probe has read the bed from `scan-height` all along.
            let mut close = bed.is_some();
            // The first reading that a correction does not explain. The
            // travels are clear of the bed whichever motor is where, so the
            // pass goes on, to tell which motor it is.
            let mut wrong: Option<String> = None;
            for i in order {
                let corner = format!("the {} corner ({})", CORNERS[i], l.names[i]);
                let r = self
                    .gantry_level_point(l, run, bed.as_ref(), i)
                    .and_then(|p| self.gantry_level_tap(l, p));
                let p = match r {
                    Ok(p) => p,
                    Err(e @ MachineError::Faulted(_)) => return Err(e),
                    // Nothing was corrected since the bed was last measured.
                    Err(e) if run.step == 0.0 => {
                        let m = format!("{corner}: {}", text(e));
                        return Err(self.gantry_level_fail(l, run, m));
                    }
                    Err(e) => {
                        let stopped = guard_stopped(&e);
                        let missed = out_of_window(&e) || not_triggered(&e);
                        let far = text_of(&e).contains(READS_FAR);
                        let first = wrong.is_none();
                        let why = wrong.take().unwrap_or_else(|| {
                            format!(
                                "after correction {} {corner} could not be measured: {}",
                                run.round,
                                text(e)
                            )
                        });
                        if missed {
                            wrong = Some(why);
                            continue;
                        }
                        let why = if stopped || !first {
                            format!("{why}; {}", l.suspects(&run.before, &last, &points))
                        } else if far {
                            format!(
                                "{why}: check the probe; or the corner moved the wrong way. {MOVE_ONE_MOTOR}"
                            )
                        } else {
                            why
                        };
                        return Err(self.gantry_level_undo(l, run, why));
                    }
                };
                // Checked at once: the travel to the next point relies on
                // the prediction no more than it has to.
                if let Some(bed) = &bed {
                    let predicted = l.gantry.height(bed, p.probe);
                    let was = l.gantry.height(&run.before, p.probe);
                    let off = (p.z - predicted).abs();
                    let limit = self::limit(l, run.step);
                    if off > limit && run.step == 0.0 {
                        let m = format!(
                            "{corner} reads {:.4} mm from scan-height and read {was:.4} mm in the pass before, with nothing moved in between (more than {limit:.4} apart): check the probe, its calibration and what is loose",
                            p.z
                        );
                        return Err(self.gantry_level_fail(l, run, m));
                    }
                    // Higher than any wiring of the motors explains: the
                    // heights of the next travel do not hold.
                    let beyond = p.z - was > l.reach * run.step + limit;
                    let z = p.z;
                    points[i] = Some(p);
                    if off > limit && wrong.is_none() {
                        wrong = Some(format!(
                            "correction {} did not do what it should: the bed at {corner} reads {:+.4} mm from before, and {:+.4} mm was expected (off by {off:.4} mm, more than {limit:.4})",
                            run.round,
                            z - was,
                            predicted - was,
                        ));
                    }
                    if beyond {
                        break;
                    }
                    close &= l.tap.is_some()
                        || run.step == 0.0
                        || self.toolhead()?[2] - z <= l.gap(0.0) + AT_SCAN_HEIGHT;
                } else {
                    points[i] = Some(p);
                }
            }
            if let Some(why) = wrong {
                let why = format!("{why}; {}", l.suspects(&run.before, &last, &points));
                return Err(self.gantry_level_undo(l, run, why));
            }
            order.reverse();
            let points: Vec<PointProbe> = points.into_iter().flatten().collect();
            let z: [f64; 4] = std::array::from_fn(|i| points.get(i).map_or(f64::NAN, |p| p.z));
            let spread = z.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                - z.iter().copied().fold(f64::INFINITY, f64::min);
            progress(&GantryLevelEvent::Probed {
                round: run.round,
                points,
                spread,
            });
            run.spreads.push(spread);
            let corners = l.corners(&z);
            if run.round == 0 {
                run.first = corners;
            }
            if spread <= l.s.tolerance {
                if close || l.eddy.is_none() || l.tap.is_some() {
                    return Ok(());
                }
                // Level, but read from further away than the probe is good
                // for: once more from `scan-height`, nothing moved.
                run.before = corners;
                run.step = 0.0;
                last = [0.0; 4];
                bed = Some(corners);
                continue;
            }
            let c = need(&corners);
            if run.round >= l.s.retries as usize {
                let m = format!(
                    "the gantry is not level after {} corrections (retries): the heights still differ by {spread:.4} mm, tolerance {} mm (each pass: {}); remaining error {}",
                    run.round,
                    l.s.tolerance,
                    run.spreads
                        .iter()
                        .map(|v| format!("{v:.4}"))
                        .collect::<Vec<_>>()
                        .join(" -> "),
                    l.list(&c)
                );
                return Err(self.gantry_level_fail(l, run, m));
            }
            let most = largest(&c);
            let budget = f64::from(l.s.retries) * l.s.max_correction;
            if run.round == 0 && most > budget {
                let m = format!(
                    "the gantry is too far out of level: it needs {}, and a run corrects a corner by at most {budget} mm (retries {} x max-correction {}); level it by hand first, or raise `retries` or `max-correction`",
                    l.list(&c),
                    l.s.retries,
                    l.s.max_correction
                );
                return Err(self.gantry_level_fail(l, run, m));
            }
            let mut scale = (l.s.max_correction / most).min(1.0);
            let mut limit = (scale < 1.0).then_some(CorrectionLimit::MaxCorrection);
            // A tilt that lifts the coil further off the bed than the
            // nozzle leaves an eddy probe less range for the clearance, and
            // one that brings the nozzle nearer than a switch probe leaves
            // its descents less.
            while !l.readable(&corners, &c.map(|d| d * scale)) {
                scale *= 0.8;
                limit = Some(match l.eddy {
                    Some(_) => CorrectionLimit::CoilRange,
                    None => CorrectionLimit::NozzleClear,
                });
                if scale * most < LEAST_CORRECTION {
                    let m = format!(
                        "the gantry is so far out of level that the nozzle cannot clear the bed where the probe measures it: it needs {}; level it by hand first",
                        l.list(&c)
                    );
                    return Err(self.gantry_level_fail(l, run, m));
                }
            }
            let step = c.map(|d| d * scale);
            let moved = self.gantry_level_correct(l, run, &corners, &step)?;
            run.round += 1;
            run.before = corners;
            run.step = largest(&moved);
            last = moved;
            run.total = std::array::from_fn(|i| run.total[i] + moved[i]);
            bed = Some(less(&corners, &moved));
            progress(&GantryLevelEvent::Corrected {
                round: run.round,
                scale,
                limit,
                corrections: l.per_corner(&moved),
            });
            self.probe_abort_point(OP)?;
        }
    }

    /// Measure one point. The first pass (`bed` `None`) travels at
    /// `travel-height` and searches `max-depth` below the bed Z was homed
    /// on. Later passes follow the predicted bed: a switch searches no
    /// deeper than a reading the check would accept, an eddy probe reads
    /// where it arrives.
    fn gantry_level_point(
        &mut self,
        l: &Level,
        run: &Run,
        bed: Option<&[f64; 4]>,
        i: usize,
    ) -> Result<PointProbe, MachineError> {
        let to = l.nozzles[i];
        let (z, depth) = match bed {
            None if let Some(e) = &l.eddy => return self.gantry_level_search(l, e, to),
            None => {
                let z = l.s.travel_height;
                let p =
                    self.measure_bed(&l.bp.at_travel_z(z), OP, to, first_pass_depth(l.max_depth))?;
                return not_too_high(l, p);
            }
            Some(bed) => {
                let here = self.toolhead()?;
                let (start, end) = l.leg(bed, run.step, (here[0], here[1]), to);
                if here[2] < start - self.z_half_microstep() {
                    self.probe_move_z(start)?;
                    self.probe_abort_point(OP)?;
                }
                // Only the upper Z limit holds: a bed that reads low is
                // followed below `position-min`, as a descent goes there.
                let zc = self.cfg.axis(Axis::Z);
                if end > zc.max + 1e-9 {
                    return Err(MachineError::OutOfLimits {
                        axis: Axis::Z,
                        value: end,
                        min: zc.min,
                        max: zc.max,
                    });
                }
                if let Some(e) = &l.eddy {
                    return self.gantry_level_read(l, e, bed, run.step, to, end);
                }
                let from = self.toolhead()?;
                let speed = self.cfg.probing.speed;
                self.move_toolhead(from, [to.0, to.1, end], speed, None, [true, true, false])?;
                self.probe_abort_point(OP)?;
                let expected = l.gantry.height(bed, l.probe_at(to));
                (end, limit(l, run.step) - expected)
            }
        };
        self.measure_bed(&l.bp.at_travel_z(z), OP, to, depth)
    }

    /// With `METHOD=tap`: the point the coil has just read as `seen`,
    /// touched by the nozzle. Every travel height of the next moves counts
    /// from the tapped height.
    fn gantry_level_tap(
        &mut self,
        l: &Level,
        seen: PointProbe,
    ) -> Result<PointProbe, MachineError> {
        let (Some(t), Some(e)) = (&l.tap, &l.eddy) else {
            return Ok(seen);
        };
        self.tap_seen(&l.bp, OP, t, seen.probe, e.depth, seen.z)
    }

    /// Eddy probe, first pass: travel to `to` at `travel-height`, and
    /// unless the bed reads from there go down until it does, but no lower
    /// than where a bed `max-depth` below the expected one comes into
    /// range.
    fn gantry_level_search(
        &mut self,
        l: &Level,
        e: &Eddy,
        to: (f64, f64),
    ) -> Result<PointProbe, MachineError> {
        let r = self
            .eddy_hold()
            .and_then(|()| self.gantry_level_search_held(l, e, to));
        self.eddy_release();
        r.map_err(|e| match e {
            MachineError::Probe(m) => {
                let tail = self.probe_safe_lift(l.s.travel_height);
                MachineError::Probe(format!("{m}{tail}"))
            }
            e => e,
        })
    }

    fn gantry_level_search_held(
        &mut self,
        l: &Level,
        e: &Eddy,
        to: (f64, f64),
    ) -> Result<PointProbe, MachineError> {
        let guard = (!self.cfg.probing.guard.off).then_some(e.first_guard);
        let here = self.toolhead()?;
        if here[2] < l.s.travel_height {
            self.probe_move_z(l.s.travel_height)?;
        } else {
            self.gantry_level_travel(l, [here[0], here[1], l.s.travel_height], guard)?;
        }
        self.probe_abort_point(OP)?;
        let z = self.toolhead()?[2];
        self.gantry_level_travel(l, [to.0, to.1, z], guard)?;
        self.probe_abort_point(OP)?;
        let t = &self.cfg.probing;
        let (settle, dwell) = (t.settle_ms / 1000.0, t.dwell_ms / 1000.0);
        self.wait_serviced(std::time::Duration::from_secs_f64(settle))?;
        let far = match self.eddy_probe_measure(std::time::Duration::from_secs_f64(dwell)) {
            Ok(m) => m.errors == 0 && m.height == Some(MapHeight::AboveRange),
            Err(e @ MachineError::Faulted(_)) => return Err(e),
            // The measurement below fails the same way and says how.
            Err(_) => false,
        };
        let here = self.toolhead()?;
        if far && here[2] > e.floor {
            let speed = self.guard_speeds().descent;
            let to = [here[0], here[1], e.floor];
            let found = self.guarded_search(OP, to, speed, e.entry)?;
            self.probe_abort_point(OP)?;
            if !found {
                return Err(MachineError::Probe(format!(
                    "the coil found no bed down to Z{:.2}, so the bed there is more than {:.2} mm lower than at the homing point, or the probe sees nothing: level the gantry by hand first (lower it at that corner), and check the probe",
                    e.floor,
                    e.top - e.floor
                )));
            }
        }
        let z = self.toolhead()?[2];
        let p = self.measure_bed(&l.bp.at_travel_z(z), OP, to, e.depth)?;
        not_too_high(l, p)
    }

    /// Eddy probe, later passes: travel to `to` at `z`, where the coil is
    /// at the gap over the predicted `bed`, and read there.
    fn gantry_level_read(
        &mut self,
        l: &Level,
        e: &Eddy,
        bed: &[f64; 4],
        step: f64,
        to: (f64, f64),
        z: f64,
    ) -> Result<PointProbe, MachineError> {
        let here = self.toolhead()?;
        // What the move loses of its height while it stops.
        let (across, down) = ((to.0 - here[0]).hypot(to.1 - here[1]), here[2] - z);
        let speeds = self.guard_speeds();
        let sink = if across < 1.0 {
            speeds.descent
        } else {
            (speeds.travel * down.max(0.0) / across).min(self.cfg.axis(Axis::Z).max_velocity)
        };
        let need = GuardNeed {
            drop: sink * speeds.stop_s,
            ..GuardNeed::xy_travel(l.offset, speeds.travel, speeds.stop_s)
        };
        // The predicted bed says how much nearer the nozzle is than the
        // coil. The guard never stops over a bed the check accepts.
        // After a tap the nozzle starts where the coil read.
        let taps = l.nozzles.iter().filter(|_| l.tap.is_some());
        let starts = taps.map(|&n| l.probe_at(n));
        let nearer = l
            .nozzles
            .iter()
            .copied()
            .chain(starts)
            .fold(0.0, |a: f64, n| {
                a.max(l.gantry.height(bed, n) - l.gantry.height(bed, l.probe_at(n)))
            });
        let guard = self.travel_guard_height(need, e.depth).map(|g| {
            g.max(nearer + need.drop + GUARD_CLEARANCE)
                .min(l.gap(step) - limit(l, step) - GUARD_MARGIN)
        });
        let r = self
            .eddy_hold()
            .and_then(|()| self.gantry_level_travel(l, [to.0, to.1, z], guard))
            .and_then(|()| self.probe_abort_point(OP))
            .and_then(|()| self.toolhead())
            .and_then(|t| self.measure_bed(&l.bp.at_travel_z(t[2]), OP, to, e.depth));
        self.eddy_release();
        r
    }

    /// One straight travel with the eddy probe, watched at the guard height
    /// `guard` unless the guard is off.
    fn gantry_level_travel(
        &mut self,
        l: &Level,
        to: [f64; 3],
        guard: Option<f64>,
    ) -> Result<(), MachineError> {
        let from = self.toolhead()?;
        let speeds = self.guard_speeds();
        let (kind, speed) = if (to[0] - from[0]).hypot(to[1] - from[1]) < 1.0 {
            (GuardedTravel::Descent, speeds.descent)
        } else {
            (GuardedTravel::Travel, speeds.travel)
        };
        let Some(g) = guard else {
            return self
                .move_toolhead(from, to, speed, None, [true, true, false])
                .map(|_| ());
        };
        let lift = GuardLift {
            by: (self.cfg.probing.height.z() - g).max(0.0) + GUARD_LIFT_MARGIN,
            z_known: true,
        };
        self.guarded_travel(OP, kind, to, speed, None, l.offset, g, lift)
    }

    /// Move the four motors by `step` where the toolhead stands, over the
    /// measured `corners`. Z first goes up to where the next pass starts,
    /// which also clears the correction itself. Returns what each moved.
    fn gantry_level_correct(
        &mut self,
        l: &Level,
        run: &Run,
        corners: &[f64; 4],
        step: &[f64; 4],
    ) -> Result<[f64; 4], MachineError> {
        let r = (|| {
            let here = self.toolhead()?;
            let at = (here[0], here[1]);
            // Whole microsteps can move a motor slightly further.
            let most = largest(step) + self.z_half_microstep();
            let z = l
                .over(&less(corners, step), most, at)
                .max(l.top(corners, at) + l.clear(most));
            if here[2] < z {
                self.probe_move_z(z)?;
            }
            self.probe_abort_point(OP)?;
            self.gantry_level_move(l, step)
        })();
        r.map_err(|e| match e {
            e @ MachineError::Faulted(_) => e,
            e => self.gantry_level_fail(l, run, format!("a correction was refused: {}", text(e))),
        })
    }

    /// The motors' move itself, at `probing { probe-speed }`.
    fn gantry_level_move(&mut self, l: &Level, d: &[f64; 4]) -> Result<[f64; 4], MachineError> {
        let corr: Vec<(usize, f64)> = l.motors.iter().copied().zip(*d).collect();
        let speed = self.cfg.probing.probe_speed;
        let moved = self.apply_corrections(OP, Some(Axis::Z), &corr, speed)?;
        Ok(std::array::from_fn(|i| {
            moved.get(i).copied().unwrap_or(0.0)
        }))
    }

    /// Take back every correction of the run, exactly (whole microsteps),
    /// so that the Z reference holds again, and build the error for `why`.
    ///
    /// The motors move together, so the bed under the toolhead goes
    /// straight from where it is now to where the first pass measured it.
    /// Where it is now is not known, only that the last correction raised
    /// it by at most `reach * step` over the pass before. Z goes above both.
    fn gantry_level_undo(&mut self, l: &Level, run: &mut Run, why: String) -> MachineError {
        let list = l.list(&run.total);
        // What the motors have moved apart changes only with a whole move.
        let apart = |m: &Inner| l.motors.map(|i| m.motors[i].offset_mm);
        let before = apart(self);
        let r = (|| {
            let here = self.toolhead()?;
            let at = (here[0], here[1]);
            let z = (l.top(&run.first, at) + l.clear(0.0))
                .max(l.top(&run.before, at) + l.clear(run.step))
                .max(l.s.travel_height);
            let z = self.clear_of_tap(z);
            if here[2] < z {
                self.probe_move_z(z)?;
            }
            self.tap_lifted();
            self.probe_abort_point(OP)?;
            self.gantry_level_move(l, &run.total.map(|d| -d))
        })();
        match r {
            Ok(_) => {
                run.total = [0.0; 4];
                err(format!(
                    "{why}; every correction of this run was undone ({list}), Z stays homed"
                ))
            }
            Err(e) => {
                self.homed[2] = false;
                let state = if self.zt_skew.is_none() {
                    "the undo stopped part way: how much of the corrections remains is unknown"
                } else if apart(self) != before {
                    run.total = [0.0; 4];
                    "the corrections were taken back before that"
                } else {
                    "the undo did not move: the corrections stay applied"
                };
                let faulted = matches!(e, MachineError::Faulted(_));
                let m = format!(
                    "{why}; undoing the corrections ({list}) FAILED: {}; {state}; Z is no longer homed",
                    text(e)
                );
                if faulted {
                    run.complete = true;
                    MachineError::Faulted(format!("{OP}: {m}"))
                } else {
                    err(format!("{m}{}", self.home_z_advice()))
                }
            }
        }
    }

    /// A failure that undoes nothing. Z stays homed only if nothing was
    /// corrected: a correction moves the bed at the homing point too.
    fn gantry_level_fail(&mut self, l: &Level, run: &Run, m: String) -> MachineError {
        if run.total == [0.0; 4] {
            err(format!(
                "{m}; nothing was corrected{}",
                self.z_stays_homed()
            ))
        } else {
            self.homed[2] = false;
            err(format!(
                "{m}; the corrections made stay applied ({}); Z is no longer homed{}",
                l.list(&run.total),
                self.home_z_advice()
            ))
        }
    }

    /// Home Z on the levelled gantry. The reference is first shifted by
    /// what the corrections did to the gap at the homing point, so it is
    /// right to within the prediction while the toolhead travels there and
    /// comes down.
    fn gantry_level_rehome(
        &mut self,
        l: &Level,
        run: &Run,
    ) -> Result<crate::HomingReport, MachineError> {
        let home = self.cfg.axis(Axis::Z).homing.as_ref().and_then(|h| h.xy);
        // Homing brings an eddy probe's coil to `xy-position`, and the
        // nozzle for every other probe.
        let shift = home.map_or(0.0, |xy| {
            let probe = if l.eddy.is_some() {
                xy
            } else {
                l.probe_at(self.z_reference_point(xy))
            };
            l.gantry.height(&run.total, probe)
        });
        let r = (|| {
            if shift != 0.0 {
                let z = self.toolhead()?[2];
                self.set_axis_here(Axis::Z, z + shift)?;
            }
            self.home_axis(Axis::Z, &mut false)
        })();
        r.map_err(|e| {
            self.homed[2] = false;
            let m = format!(
                "the gantry is level (corrections {} stay applied), but homing Z again failed: {e}; Z is not homed: check the probe, then home Z (G28 Z) before printing",
                l.list(&run.total)
            );
            if matches!(e, MachineError::Faulted(_)) {
                MachineError::Faulted(format!("{OP}: {m}"))
            } else {
                err(m)
            }
        })
    }
}

/// Did a switch probe's descent end without a trigger?
fn not_triggered(e: &MachineError) -> bool {
    text_of(e).contains("did not trigger within")
}

fn text_of(e: &MachineError) -> &str {
    match e {
        MachineError::Probe(m) => m,
        _ => "",
    }
}

fn err_probe(m: String) -> MachineError {
    MachineError::Probe(m)
}

/// First pass: a bed further above the homing point's than `max-depth`
/// allows it to be below ends the run. The heights of travel and descent
/// rest on that.
fn not_too_high(l: &Level, p: PointProbe) -> Result<PointProbe, MachineError> {
    if p.z <= l.max_depth {
        return Ok(p);
    }
    Err(err_probe(format!(
        "the bed reads {:.2} mm higher there than at the homing point, more than max-depth {}: level the gantry by hand first",
        p.z, l.max_depth
    )))
}

/// How far a reading may be from the prediction after a correction of
/// `step` ([`prediction_limit`]).
fn limit(l: &Level, step: f64) -> f64 {
    prediction_limit(step, l.sample_tolerance, l.eddy.is_some())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn level() -> Level {
        let gantry = Gantry {
            min: (0.0, 0.0),
            max: (300.0, 300.0),
        };
        let points = [(20.0, 30.0), (20.0, 280.0), (280.0, 280.0), (280.0, 30.0)];
        Level {
            gantry,
            solver: gantry.solver(&points).unwrap(),
            nozzles: points.map(|p| (p.0, p.1 - 25.0)),
            motors: [0, 1, 2, 3],
            names: ["a", "b", "c", "d"].map(String::from),
            s: LevelSettings {
                tolerance: 0.02,
                max_correction: 1.0,
                retries: 10,
                travel_height: 10.0,
            },
            max_depth: 5.0,
            sample_tolerance: 0.01,
            bp: BedProbe::Switch {
                trigger: 2.0,
                offset: (0.0, 25.0),
                lift: 4.0,
                load_cell: None,
            },
            offset: (0.0, 25.0),
            trigger: 2.0,
            reach: 1.0,
            eddy: None,
            tap: None,
        }
    }

    /// A twist, which no plane describes, is solved and corrected whole.
    #[test]
    fn a_correction_levels_tilt_and_twist() {
        let l = level();
        let bed = [0.8, -0.5, 1.1, 0.2];
        let z = l.nozzles.map(|n| l.gantry.height(&bed, l.probe_at(n)));
        let d = need(&l.corners(&z));
        assert!(d.iter().sum::<f64>().abs() < 1e-9);
        for h in less(&bed, &d) {
            assert!((h - 0.4).abs() < 1e-9, "{h}");
        }
    }

    /// The Z of a leg keeps the gap all along it, over a twisted bed too.
    #[test]
    fn a_leg_keeps_its_gap() {
        let l = level();
        for bed in [[2.0, -2.0, 2.0, -2.0], [-2.0, 2.0, -2.0, 2.0]] {
            for (a, b) in [(0, 1), (1, 2), (0, 2), (3, 1)] {
                let (a, b) = (l.nozzles[a], l.nozzles[b]);
                let (za, zb) = l.leg(&bed, 0.0, a, b);
                for k in 0..=100 {
                    let t = f64::from(k) / 100.0;
                    let at = (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
                    let z = za + t * (zb - za);
                    assert!(z - l.top(&bed, at) >= l.gap(0.0) - 1e-9, "{at:?}");
                }
            }
        }
    }

    /// Whichever motor is at whichever corner and whichever way each
    /// turns, the gap after a correction leaves the margin above the
    /// trigger height.
    #[test]
    fn the_gap_covers_every_wrong_wiring() {
        let l = level();
        let bed = [1.0, -1.0, 0.6, -0.6];
        let d = [1.0, -0.7, 0.3, -0.6];
        let predicted = less(&bed, &d);
        let mut seen = 0;
        for code in 0..256usize {
            let at: [usize; 4] = std::array::from_fn(|i| (code >> (2 * i)) & 3);
            if (0..4).any(|i| !at.contains(&i)) {
                continue;
            }
            for signs in 0..16 {
                seen += 1;
                let real: [f64; 4] = std::array::from_fn(|i| {
                    let s = if signs >> i & 1 == 0 { 1.0 } else { -1.0 };
                    s * d[at[i]]
                });
                let bed = less(&bed, &real);
                for n in l.nozzles {
                    let z = l.top(&predicted, n) + l.gap(1.0);
                    assert!(z - l.top(&bed, n) >= l.trigger + LIFT_MARGIN - 1e-9);
                }
            }
        }
        assert_eq!(seen, 24 * 16);
    }

    /// One wrong motor, for many gantries and for points near to and far
    /// from its corners: what really happened is always among what is named,
    /// and a motor named alone is never an innocent one.
    #[test]
    fn a_motor_that_is_right_is_never_named_alone() {
        let layouts = [
            (15.0, 285.0, 15.0, 285.0),
            (75.0, 225.0, 75.0, 225.0),
            (0.0, 150.0, 0.0, 300.0),
            (45.0, 210.0, 30.0, 270.0),
        ];
        let mut seed = 1u64;
        let mut rnd = || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as f64 / f64::from(1u32 << 31) * 2.0 - 1.0
        };
        let (mut alone, mut all) = (0, 0);
        for (x0, x1, y0, y1) in layouts {
            let l = level();
            let points = [(x0, y0), (x0, y1), (x1, y1), (x1, y0)];
            for _ in 0..300 {
                let before = [(); 4].map(|()| 3.0 * rnd());
                let d = need(&before);
                let moved = d.map(|v| v / largest(&d).max(1.0));
                for a in 0..4 {
                    for b in 0..4 {
                        // b < a: exchanged; b == a: the wrong way.
                        if b > a {
                            continue;
                        }
                        let mut real = moved;
                        if a == b {
                            real[a] = -real[a];
                        } else {
                            real.swap(a, b);
                        }
                        let bed = less(&before, &real);
                        let seen = points.map(|p| {
                            let z = l.gantry.height(&bed, p) + 0.02 * rnd();
                            Some(PointProbe {
                                nozzle: p,
                                probe: p,
                                z,
                                samples: vec![z],
                                spread: 0.0,
                                kind: crate::ProbeKind::Switch,
                            })
                        });
                        let was = l.gantry.weights(points[0]);
                        assert!((was.iter().sum::<f64>() - 1.0).abs() < 1e-9);
                        let predicted = less(&before, &moved);
                        if seen.iter().flatten().all(|p| {
                            (p.z - l.gantry.height(&predicted, p.probe)).abs()
                                <= limit(&l, largest(&moved))
                        }) {
                            continue;
                        }
                        let s = l.suspects(&before, &moved, &seen);
                        let name = |i: usize| format!("`{}` ({})", l.names[i], CORNERS[i]);
                        let truth = if a == b {
                            format!("{} turns the wrong way", name(a))
                        } else {
                            format!("{} and {} are exchanged", name(b), name(a))
                        };
                        assert!(s.contains(&truth), "{truth}: {s}");
                        all += 1;
                        alone += usize::from(!s.contains("one of"));
                    }
                }
            }
        }
        println!("{alone} of {all} named alone");
        assert!(alone > all / 4, "{alone} of {all}");
    }
}
