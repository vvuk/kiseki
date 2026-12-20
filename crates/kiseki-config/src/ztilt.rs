// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `z-tilt` node: independent levelling of the several motors of the
//! Z axis (a bed or gantry carried by three or more lead screws, or a
//! gantry lifted at its two ends by two), and the
//! Z switch probe's `probe-offset` (`docs/config.md`, "Z tilt"). The Z
//! probe is a switch-type probe or the eddy probe (`endstop eddy-probe=`,
//! bed probing slice b, ksk-61mc).
//!
//! All PROPOSED vocabulary (bean ksk-o3tw).

use crate::{AxisConfig, Drives, Errs, Origin, Role, StepperConfig};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const ZTILT_CHILDREN: &str = "pivot, point, tolerance, max-iterations, max-correction, max-total-correction, max-skew, coarse";
/// Added to the unknown-child help after [`ZTILT_CHILDREN`].
const ZTILT_NOTE: &str = " (travel, lift or scan-height, speeds and samples are in `probing`)";

/// Smallest triangle the pivots and the probe points must span, mm²: a
/// 10 x 20 mm right triangle. Less is collinear for the plane fit.
pub const MIN_SPAN_AREA: f64 = 100.0;
/// With two Z motors: least distance between the two pivots, least
/// spread of the probe points along the line between them, and least
/// spread across it of points that span a plane, mm. Less cannot tell the
/// gantry's tilt (or the bed's slope across the line) from probe noise.
pub const MIN_SPAN_LENGTH: f64 = 20.0;
/// With two Z motors: probe points count as one line along the pivots
/// when they spread across the pivot line by at most this share of their
/// spread along it. A slope across the line then shifts the fitted slope
/// along it by at most this share of itself.
pub const LINE_SHARE: f64 = 0.01;
/// With two Z motors and probe points that span a plane: the largest
/// squared correlation of the points' positions along and across the
/// pivot line. At this bound the plane fit's slope along the line is twice
/// as noisy as a line fit over the same spread (its variance grows by
/// `1 / (1 - r²)`); points closer to one slanted line cannot tell the two
/// slopes apart.
pub const MAX_CROSS_CORRELATION: f64 = 0.75;
/// Extra depth below the deepest expected trigger, mm: a probe descent
/// goes at most to `homing position - max-correction - this`. A point
/// whose bed lies more than `max-correction` below the homing point's
/// would need more than `max-correction` at some screw (the points lie
/// near the screws), which the run refuses anyway; so a dead probe presses
/// the bed into the nozzle by at most `max-correction + this` (2.5 mm on
/// the Trident example), not by the whole run's budget.
pub const PROBE_DEPTH_MARGIN: f64 = 0.5;
/// Extra clearance of `lift` above the trigger position beyond the largest
/// racking (`max-skew`, or `max-total-correction` if larger), mm. The
/// nozzle points can lie outside the pivot triangle, where the plane's
/// extrapolation exceeds the corrections at the pivots a little; 1 mm
/// covers that for any probe point within a bed's width of the pivots.
/// With an eddy probe as the Z endstop and the travel guard on, this
/// clearance is not required where `guard-slope` covers the slope of that
/// racking ([`racking_slope_pct`]): a bed that comes close during the
/// travel is then a guard stop, not a crash. The correction move, which the
/// guard does not watch, is bounded on the eddy path by its own rule with
/// the same margin ([`correction_clearance_problem`]).
pub const LIFT_MARGIN: f64 = 1.0;

/// Raw `z-tilt` as parsed.
#[derive(Clone, Debug)]
pub(crate) struct RawZTilt {
    pivots: Vec<(String, f64, f64, Origin)>,
    points: Vec<(f64, f64)>,
    tolerance: f64,
    max_iterations: u32,
    max_correction: f64,
    max_total_correction: f64,
    max_skew: Option<f64>,
    coarse: bool,
    origin: Origin,
    /// Where each value was written (checks after the parse report there).
    spots: kiseki_kdl::Spots,
}

/// Z tilt levelling.
#[derive(Clone, Debug, PartialEq)]
pub struct ZTiltConfig {
    /// Per Z motor: (index in [`crate::PrinterConfig::steppers`], pivot X,
    /// pivot Y): where its lead screw carries the bed (or gantry), in the
    /// toolhead's X/Y frame (may lie outside the X/Y limits). Every Z
    /// stepper has exactly one.
    pub pivots: Vec<(usize, f64, f64)>,
    /// Probe points: NOZZLE X/Y (the probe measures at point + the Z
    /// axis's `probe-offset`, or + the eddy probe's `offset` when Z homes
    /// on the eddy probe).
    pub points: Vec<(f64, f64)>,
    /// Done when the spread of the probed heights is at most this, mm.
    pub tolerance: f64,
    /// Most probe-and-correct rounds.
    pub max_iterations: u32,
    /// Largest correction of one motor in one round, mm.
    pub max_correction: f64,
    /// Largest correction of one motor summed over a run, mm.
    pub max_total_correction: f64,
    /// Largest difference between the Z motors' accumulated corrections
    /// (max - min over every run since the motors were last enabled), mm:
    /// bounds racking across runs. Every Z screw needs this much travel
    /// beyond `position-min`..`position-max` (docs/config.md "Z tilt").
    /// Default: `max-total-correction` (PROPOSED).
    pub max_skew: f64,
    /// Coarse steps for a need over `max-correction` within the caps
    ///: `None` when on (the
    /// default), else why they are off: `coarse #false`, or the nozzle
    /// cannot reach the pivots' centre where the steps park it.
    pub coarse_off: Option<String>,
    /// Set when a bed within the caps can lie beyond what one probing pass
    /// reads ([`ZTiltConfig::cap_depth`] against the reading window or the
    /// switch descent floor): such a bed is refused at run time. Shown in
    /// the config's description, not refused.
    pub cap_note: Option<String>,
    /// With two Z motors: the steepest slope of the bed across the line
    /// between the pivots, percent, that the bound of the correction move
    /// allows for ([`ZTiltConfig::correction_height`]): `probing {
    /// guard-slope }`, the slope the eddy path already assumes for the
    /// bed. The motors cannot change that slope. With the eddy probe and
    /// points that span a plane, a run measures it and refuses a steeper
    /// bed before moving; with points on one line it is an assumption.
    /// Unused with three or more motors.
    pub cross_slope_pct: f64,
    /// Where it is defined.
    pub origin: Origin,
}

/// With two Z motors, how the probe points measure the gantry's tilt
/// ([`two_pivot_points`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TwoPivotPoints {
    /// On one line along the pivots (within [`LINE_SHARE`]): a line fit;
    /// the bed's slope across the pivot line is not measured.
    Line,
    /// Spread across the pivot line too: a plane fit, whose slope along
    /// the line is the correction and whose slope across it is measured.
    Plane,
    /// Neither: the points cannot tell a slope along the pivot line from
    /// one across it. `across`: their spread across the line, mm; `r2`:
    /// the squared correlation of their positions along and across it.
    Confounded {
        /// Spread across the pivot line, mm.
        across: f64,
        /// Squared correlation, 0..=1.
        r2: f64,
    },
}

/// The unit direction from the first of two pivots to the second, and the
/// unit normal (the direction turned left by a quarter); `None` when they
/// are at one place.
pub fn pivot_axes(pivots: [(f64, f64); 2]) -> Option<((f64, f64), (f64, f64))> {
    let [a, b] = pivots;
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx.hypot(dy);
    (l > 1e-9).then(|| ((dx / l, dy / l), (-dy / l, dx / l)))
}

/// With two Z motors at `pivots`: whether the probe X/Y `points` lie on one
/// line along the pivots, span a plane that tells a slope along the pivot
/// line from one across it (at least three points, spread at least
/// [`MIN_SPAN_LENGTH`] across, correlation at most
/// [`MAX_CROSS_CORRELATION`]), or neither. The config refuses `Confounded`
/// and a spread along the line under [`MIN_SPAN_LENGTH`]; the run fits by
/// the same rule.
pub fn two_pivot_points(pivots: [(f64, f64); 2], points: &[(f64, f64)]) -> TwoPivotPoints {
    let Some((u, n)) = pivot_axes(pivots) else {
        return TwoPivotPoints::Confounded {
            across: 0.0,
            r2: 1.0,
        };
    };
    let s: Vec<f64> = points.iter().map(|p| u.0 * p.0 + u.1 * p.1).collect();
    let t: Vec<f64> = points.iter().map(|p| n.0 * p.0 + n.1 * p.1).collect();
    let range = |v: &[f64]| {
        v.iter().copied().fold(f64::NEG_INFINITY, f64::max)
            - v.iter().copied().fold(f64::INFINITY, f64::min)
    };
    let (along, across) = (range(&s), range(&t));
    if points.is_empty() || across <= LINE_SHARE * along {
        return TwoPivotPoints::Line;
    }
    let k = points.len() as f64;
    let (ms, mt) = (s.iter().sum::<f64>() / k, t.iter().sum::<f64>() / k);
    let (mut sss, mut stt, mut sst) = (0.0, 0.0, 0.0);
    for (a, b) in s.iter().zip(&t) {
        let (ds, dt) = (a - ms, b - mt);
        sss += ds * ds;
        stt += dt * dt;
        sst += ds * dt;
    }
    let r2 = if sss * stt > 0.0 {
        (sst * sst / (sss * stt)).min(1.0)
    } else {
        1.0
    };
    if across >= MIN_SPAN_LENGTH - 1e-9 && r2 <= MAX_CROSS_CORRELATION {
        TwoPivotPoints::Plane
    } else {
        TwoPivotPoints::Confounded { across, r2 }
    }
}

impl ZTiltConfig {
    /// How far the bed at a probe point can lie above or below the bed at
    /// `home_probe` (the bed X/Y Z homing measured) for every first-round
    /// tilt whose screw corrections are within `max-correction`, mm (the
    /// bound is symmetric), with the probe at point + `offset`. Switch
    /// probe: the config keeps the descent floor below it; eddy probe: the
    /// half-width of the reading window
    /// ([`crate::probing::eddy_window_problem`]).
    ///
    /// With the eddy probe it also covers the later rounds: every
    /// correction leaves the bed level at its first height over the
    /// pivots' centre ([`ZTiltConfig::corrected_level`]), which can lie
    /// further from the homing point's than any probe point when the
    /// homing point is far from that centre. So this is the larger of the
    /// two.
    pub fn probe_depth(&self, home_probe: (f64, f64), offset: (f64, f64)) -> f64 {
        let pv = self.pivot_xy();
        let pts: Vec<(f64, f64)> = self
            .points
            .iter()
            .map(|&(x, y)| (x + offset.0, y + offset.1))
            .collect();
        max_probe_depth(&pv, home_probe, &pts, self.max_correction)
            .max(self.corrected_level(home_probe))
    }

    /// How far the bed at a probe point (point + `offset`) can lie above
    /// or below the bed at `home_probe` for every bed Z tilt may correct
    /// from freshly enabled motors, mm: every plane whose screw corrections
    /// `c_i` satisfy `|c_i| <= max-total-correction` and `max - min of c_i
    /// <= max-skew` (`D_cap`). The allowed gradients form a convex polygon, so the
    /// maximum is at one of its vertices.
    pub fn cap_depth(&self, home_probe: (f64, f64), offset: (f64, f64)) -> f64 {
        let pts: Vec<(f64, f64)> = self
            .points
            .iter()
            .map(|&(x, y)| (x + offset.0, y + offset.1))
            .collect();
        cap_depth(
            &self.pivot_xy(),
            home_probe,
            &pts,
            self.max_total_correction,
            self.max_skew,
        )
    }

    fn pivot_xy(&self) -> Vec<(f64, f64)> {
        self.pivots.iter().map(|p| (p.1, p.2)).collect()
    }

    /// The pivots' centre (their mean X/Y).
    pub fn pivot_centre(&self) -> (f64, f64) {
        centre(&self.pivot_xy())
    }

    /// How far above or below the bed at `home_probe` (where Z homing
    /// measured it) the bed lies after any correction of a run, mm, for
    /// every first-round tilt within `max-correction` at every screw. The
    /// corrections of a round are the fitted plane at each pivot minus
    /// their mean, so they sum to zero and the bed's height over the
    /// pivots' centre never changes; with the pivots as declared every
    /// correction leaves the bed level at that height (`docs/config.md`
    /// "Z tilt", "The correction move").
    pub fn corrected_level(&self, home_probe: (f64, f64)) -> f64 {
        let pv = self.pivot_xy();
        max_probe_depth(&pv, home_probe, &[centre(&pv)], self.max_correction)
    }

    /// The highest the bed can stand under the nozzle while Z tilt moves
    /// its Z motors together (one move, one profile), mm above the bed at `home_probe`, and where
    /// (nozzle X/Y, or the pivots' centre). The toolhead is parked at the
    /// travel height over a probe point (the last one after a pass, the
    /// one that failed before an undo, or on the travel between two, a
    /// stop that could not lift Z) or, at the Z homing point, with the
    /// nozzle at `home_probe - offset`. A correction moves the bed under
    /// it linearly from where it stood to the level of
    /// [`ZTiltConfig::corrected_level`]; an undo moves it back to where the
    /// run started. So the bed under the parked nozzle is at most the
    /// highest of that level and the first-round bed at every place the
    /// nozzle can be parked (a point between two lies between their
    /// heights). The bound assumes the pivots as declared (mis-declared
    /// pivots: bean ksk-yieg) and that the Z motors move together, as
    /// `apply_corrections` in kiseki-machine does: moved one at a time, the
    /// bed outside the pivots' triangle would pass above both its start
    /// and its end.
    ///
    /// Two pivots: the motors tilt the bed only along the line between
    /// them, and the bed can also slope across it, which no correction
    /// changes. Under the nozzle parked at `q` that slope adds up to
    /// [`ZTiltConfig::cross_slope_pct`] times `q`'s distance from the
    /// homing point across the pivot line, at the start and the end of
    /// the move alike.
    pub fn correction_height(
        &self,
        home_probe: (f64, f64),
        offset: (f64, f64),
    ) -> (f64, (f64, f64)) {
        let mut best = (f64::NEG_INFINITY, (0.0, 0.0));
        for (d, x, q) in self.correction_parts(home_probe, offset) {
            if d + x > best.0 + 1e-9 {
                best = (d + x, q);
            }
        }
        best
    }

    /// The terms of [`ZTiltConfig::correction_height`]: per place the
    /// height from the first-round tilt (linear in `max-correction`), the
    /// height from the slope across a two-pivot line (independent of it),
    /// and the place. The first is the level over the pivots' centre.
    fn correction_parts(
        &self,
        home_probe: (f64, f64),
        offset: (f64, f64),
    ) -> Vec<(f64, f64, (f64, f64))> {
        let pv = self.pivot_xy();
        let m = self.max_correction;
        let level = self.corrected_level(home_probe);
        let mut parts = vec![(level, 0.0, centre(&pv))];
        let home_nozzle = (home_probe.0 - offset.0, home_probe.1 - offset.1);
        let normal = match pv[..] {
            [a, b] => pivot_axes([a, b]).map(|(_, n)| n),
            _ => None,
        };
        for &q in self.points.iter().chain(std::iter::once(&home_nozzle)) {
            let d = max_probe_depth(&pv, home_probe, &[q], m);
            match normal {
                Some(n) => {
                    let x = self.cross_slope_pct / 100.0
                        * (n.0 * (q.0 - home_probe.0) + n.1 * (q.1 - home_probe.1)).abs();
                    parts.push((d, x, q));
                    parts.push((level, x, q));
                }
                None => parts.push((d, 0.0, q)),
            }
        }
        parts
    }
}

/// The mean X/Y of `p`.
fn centre(p: &[(f64, f64)]) -> (f64, f64) {
    let n = p.len().max(1) as f64;
    (
        p.iter().map(|v| v.0).sum::<f64>() / n,
        p.iter().map(|v| v.1).sum::<f64>() / n,
    )
}

/// Z tilt's correction move with an eddy probe (`docs/config.md` "Z
/// tilt", "The correction move"): the toolhead stays parked at
/// `scan_height` while the Z motors move together (one move), unwatched by
/// the travel guard, so `scan_height` must clear the highest bed under the
/// parked nozzle ([`ZTiltConfig::correction_height`]) by [`LIFT_MARGIN`].
/// `None` when it does; else the message and the help. `cal_height` is
/// `calibrate { height }`.
///
/// Each value the help names loads on its own: the `scan-height` it names
/// is also at least what the reading window, the travel guard's rule
/// (`guard`: the guard and the guarded moves' speeds, `None` to leave it
/// out) and `min_scan` (another rule's lowest `scan-height`, 0 for none)
/// need, with the calibration that fits it; the `max-correction` it names
/// also keeps the window and the guard rule at this `scan-height`.
pub fn correction_clearance_problem(
    t: &ZTiltConfig,
    scan_height: f64,
    home_probe: (f64, f64),
    offset: (f64, f64),
    cal_height: f64,
    guard: Option<(&crate::probing::TravelGuard, crate::probing::GuardSpeeds)>,
    min_scan: f64,
) -> Option<(String, String)> {
    use crate::probing::{EDDY_MIN_CLEARANCE, GUARD_MARGIN};
    let (h, at) = t.correction_height(home_probe, offset);
    if scan_height >= h + LIFT_MARGIN - 1e-9 {
        return None;
    }
    let cm = |v: f64| (v * 100.0).ceil() / 100.0;
    let fm = |v: f64| (v * 100.0).floor() / 100.0;
    let c = t.pivot_centre();
    let home_nozzle = (home_probe.0 - offset.0, home_probe.1 - offset.1);
    let near = |p: (f64, f64)| (at.0 - p.0).hypot(at.1 - p.1) < 1e-6;
    let (place, mv) = if near(c) {
        (
            format!(
                "the level every correction leaves it at (its height over the pivots' centre X{:.1} Y{:.1})",
                c.0, c.1
            ),
            format!(
                ", or move the Z homing `xy-position` nearer the pivots' centre X{:.1} Y{:.1}",
                c.0, c.1
            ),
        )
    } else if near(home_nozzle) {
        // The nozzle over the homing point: the coil offset tilts it; no
        // place to move.
        (
            format!(
                "under the nozzle parked over the Z homing point, at X{} Y{}",
                at.0, at.1
            ),
            String::new(),
        )
    } else {
        (
            format!(
                "under the nozzle parked over the probe point X{} Y{}",
                at.0, at.1
            ),
            format!(
                ", or move the probe point X{} Y{} nearer the Z homing `xy-position` X{} Y{}",
                at.0, at.1, home_probe.0, home_probe.1
            ),
        )
    };
    // The reading window of the raised scan-height: its depth grows with
    // max-correction as h does.
    let depth = t.probe_depth(home_probe, offset);
    let guard_floor = guard.and_then(|(g, s)| g.floor(offset, s));
    let need = cm((h + LIFT_MARGIN)
        .max(EDDY_MIN_CLEARANCE + depth)
        .max(guard_floor.map_or(0.0, |f| f + depth + GUARD_MARGIN))
        .max(min_scan));
    let cal = if need + depth > cal_height + 1e-9 {
        format!(
            " and `calibrate {{ height }}` to at least {} mm (recalibrate)",
            cm(need + depth)
        )
    } else {
        String::new()
    };
    let mut help = format!("raise `probing {{ scan-height }}` to at least {need} mm{cal}");
    // Where another rule needs a higher scan-height, lowering
    // max-correction alone does not load.
    if h > 0.0 && depth > 0.0 && scan_height >= min_scan - 1e-9 {
        // Every bound here is linear in max-correction, but for the slope
        // across a two-pivot line, which stays: the largest share `k` of it
        // that this rule, the reading window and the guard rule all keep at
        // this scan-height.
        let room = scan_height - LIFT_MARGIN;
        let rule =
            t.correction_parts(home_probe, offset)
                .iter()
                .fold(f64::INFINITY, |k, &(d, x, _)| {
                    if d > 0.0 {
                        k.min((room - x) / d)
                    } else if x > room {
                        f64::NEG_INFINITY
                    } else {
                        k
                    }
                });
        let k = rule
            .min((scan_height - EDDY_MIN_CLEARANCE) / depth)
            .min((cal_height - scan_height) / depth)
            .min(guard_floor.map_or(f64::INFINITY, |f| (scan_height - GUARD_MARGIN - f) / depth));
        let m = fm(t.max_correction * k);
        if m > 0.0 {
            help.push_str(&format!(", or lower `max-correction` to at most {m}"));
        }
    }
    help.push_str(&mv);
    let across = if t.pivots.len() == 2 {
        format!(
            " and a bed sloped up to {} % across the line between the two pivots (`probing {{ guard-slope }}`: the motors cannot change that slope)",
            t.cross_slope_pct
        )
    } else {
        String::new()
    };
    Some((
        format!(
            "probing scan-height {scan_height} does not clear the correction move: the toolhead stays parked at scan-height while the Z motors move together (one move, which the travel guard does not watch), and with a first-round tilt of up to max-correction {} at every screw{across} the bed can stand {h:.2} mm above the bed at the Z homing point: {place}; the nozzle must clear it by {LIFT_MARGIN} mm",
            t.max_correction
        ),
        help,
    ))
}

pub(crate) fn int(ctx: &mut Ctx<'_>, c: &KdlNode, lo: u32, hi: u32) -> Option<u32> {
    shape(ctx, c, 1, &[], false);
    let v = arg(ctx, c, 0, "an integer").and_then(|e| v_int::<i128>(ctx, e))?;
    if !(i128::from(lo)..=i128::from(hi)).contains(&v) {
        ctx.err(
            c.span().offset(),
            format!("`{}` {v} is outside {lo}..={hi}", c.name().value()),
        );
        return None;
    }
    u32::try_from(v).ok()
}

/// Parse `z-tilt { ... }`.
pub(crate) fn z_tilt(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<RawZTilt> {
    let off = node.span().offset();
    let mut z = RawZTilt {
        pivots: Vec::new(),
        points: Vec::new(),
        tolerance: 0.01,
        max_iterations: 5,
        max_correction: 1.0,
        max_total_correction: 2.0,
        max_skew: None,
        coarse: true,
        origin: ctx.origin(off),
        spots: kiseki_kdl::Spots::new(ctx, node),
    };
    let mut seen = Vec::new();
    let mut ok = true;
    for c in children(node) {
        let n = c.name().value();
        // `pivot` and `point` repeat; everything else once.
        if !matches!(n, "pivot" | "point") && !once(ctx, &mut seen, c) {
            continue;
        }
        let r: Option<()> = (|| {
            match n {
                "pivot" => {
                    shape(ctx, c, 3, &[], false);
                    let s = str_arg(ctx, c, 0, "the Z stepper's name")?;
                    let x = arg(ctx, c, 1, "the pivot X").and_then(|e| v_finite(ctx, e))?;
                    let y = arg(ctx, c, 2, "the pivot Y").and_then(|e| v_finite(ctx, e))?;
                    z.pivots.push((s, x, y, ctx.origin(c.span().offset())));
                }
                "point" => {
                    shape(ctx, c, 2, &[], false);
                    let x = arg(ctx, c, 0, "the nozzle X").and_then(|e| v_finite(ctx, e))?;
                    let y = arg(ctx, c, 1, "the nozzle Y").and_then(|e| v_finite(ctx, e))?;
                    z.points.push((x, y));
                }
                "tolerance" => z.tolerance = ranged_nonzero(ctx, c, 0.0, 1.0)?,
                "max-iterations" => z.max_iterations = int(ctx, c, 1, 20)?,
                "max-correction" => z.max_correction = ranged_nonzero(ctx, c, 0.0, 20.0)?,
                "max-total-correction" => {
                    z.max_total_correction = ranged_nonzero(ctx, c, 0.0, 50.0)?
                }
                "max-skew" => z.max_skew = Some(ranged_nonzero(ctx, c, 0.0, 50.0)?),
                "coarse" => {
                    shape(ctx, c, 1, &[], false);
                    let e = arg(ctx, c, 0, "#true or #false")?;
                    z.coarse = v_bool(ctx, e)?;
                }
                _ => {
                    // `unknown_child` worded by hand: the note is not a
                    // child name, so the recorder gets the names alone.
                    recorder::unknown_child(ctx, c, ZTILT_CHILDREN);
                    let name = c.name().value();
                    ctx.err_help(
                        c.name().span().offset(),
                        format!("unknown node `{name}` in `z-tilt`"),
                        Some(format!(
                            "{}`z-tilt` children are: {ZTILT_CHILDREN}{ZTILT_NOTE}",
                            did_you_mean(name, ZTILT_CHILDREN.split(", "))
                        )),
                    );
                    return None;
                }
            }
            Some(())
        })();
        ok &= r.is_some();
    }
    ok.then_some(z)
}

/// Twice the largest triangle area spanned by any three of `p` (mm²).
pub fn span_area(p: &[(f64, f64)]) -> f64 {
    let mut best = 0.0f64;
    for i in 0..p.len() {
        for j in i + 1..p.len() {
            for k in j + 1..p.len() {
                let (ax, ay) = (p[j].0 - p[i].0, p[j].1 - p[i].1);
                let (bx, by) = (p[k].0 - p[i].0, p[k].1 - p[i].1);
                best = best.max((ax * by - ay * bx).abs() / 2.0);
            }
        }
    }
    best
}

/// Validate a parsed `z-tilt` against the steppers and axes.
pub(crate) fn resolve(
    raw: Option<RawZTilt>,
    steppers: &[StepperConfig],
    axes: &[Option<AxisConfig>; 3],
    probing: &crate::probing::ProbingConfig,
    eddy: Option<&crate::eddy_probe::EddyProbeConfig>,
    kin_max_velocity: f64,
    e: &mut Errs,
) -> Option<ZTiltConfig> {
    let r = raw?;
    // `lift` (switch) or `scan-height` (eddy): the one travel height.
    let lift = probing.height.z();
    let setting = probing.height.setting();
    let o = &r.origin;
    let sp = &r.spots;
    let zs: Vec<usize> = (0..steppers.len())
        .filter(|&i| steppers[i].drives == Drives::Axis(Role::Z))
        .collect();
    let names = || {
        zs.iter()
            .map(|&i| format!("`{}`", steppers[i].name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let before = e.0.len();
    let skew = r.max_skew.unwrap_or(r.max_total_correction);
    if zs.len() < 2 {
        e.at(
            o,
            format!(
                "z-tilt needs at least two Z motors, each its own `stepper` mapped in `kinematics` (`z \"z1\" \"z2\"`); this config has {}",
                zs.len()
            ),
            Some("with one Z motor there is nothing to level against: level the bed by hand and use a bed mesh".into()),
        );
    }
    let mut pivots: Vec<(usize, f64, f64)> = Vec::new();
    for (name, x, y, po) in &r.pivots {
        match steppers.iter().position(|s| s.name == *name) {
            Some(i) if steppers[i].drives == Drives::Axis(Role::Z) => {
                if pivots.iter().any(|p| p.0 == i) {
                    e.at(
                        po,
                        format!("z-tilt: stepper `{name}` has two `pivot` lines"),
                        None,
                    );
                } else {
                    pivots.push((i, *x, *y));
                }
            }
            Some(_) => e.at(
                po,
                format!(
                    "z-tilt: stepper `{name}` does not drive Z; the Z motors are {}",
                    names()
                ),
                None,
            ),
            None => e.at(
                po,
                format!(
                    "z-tilt: no stepper named `{name}`{}",
                    e.found(name, "stepper")
                ),
                Some(format!(
                    "{}the Z motors are {}",
                    did_you_mean(name, zs.iter().map(|&i| steppers[i].name.as_str())),
                    names()
                )),
            ),
        }
    }
    for &i in &zs {
        if !r.pivots.iter().any(|p| p.0 == steppers[i].name) {
            e.at(
                // The `remove` that took it out, else the node.
                sp.at(&[&kiseki_kdl::Spots::keyed("pivot", &steppers[i].name)]),
                format!(
                    "z-tilt: Z stepper `{}` has no `pivot` (every Z motor needs one: where its lead screw carries the bed)",
                    steppers[i].name
                ),
                Some(format!("add `pivot \"{}\" <x> <y>`", steppers[i].name)),
            );
        }
    }
    if pivots.len() == 2 {
        let l = (pivots[1].1 - pivots[0].1).hypot(pivots[1].2 - pivots[0].2);
        if l < MIN_SPAN_LENGTH {
            let keys: Vec<String> = r
                .pivots
                .iter()
                .map(|p| kiseki_kdl::Spots::keyed("pivot", &p.0))
                .collect();
            e.at(
                sp.at(&keys.iter().map(String::as_str).collect::<Vec<_>>()),
                format!("z-tilt: the two pivots are {l:.1} mm apart, at least {MIN_SPAN_LENGTH} needed: they cannot define the gantry's tilt"),
                Some("check the pivot coordinates (X Y of each lead screw)".into()),
            );
        }
    }
    if pivots.len() >= 3 {
        let pv: Vec<(f64, f64)> = pivots.iter().map(|p| (p.1, p.2)).collect();
        let a = span_area(&pv);
        if a < MIN_SPAN_AREA {
            // The pivot written last.
            let keys: Vec<String> = r
                .pivots
                .iter()
                .map(|p| kiseki_kdl::Spots::keyed("pivot", &p.0))
                .collect();
            e.at(
                sp.at(&keys.iter().map(String::as_str).collect::<Vec<_>>()),
                format!("z-tilt: the pivots are (nearly) on one line (largest triangle {a:.1} mm², at least {MIN_SPAN_AREA} needed): they cannot define a plane"),
                Some("check the pivot coordinates (X Y of each lead screw)".into()),
            );
        }
    }
    // Two Z motors carry a line: two points fit it.
    let line = zs.len() == 2;
    let need = if line { 2 } else { zs.len().max(3) };
    if r.points.len() < need {
        e.at(
            sp.at(&["point"]),
            format!(
                "z-tilt: {} probe `point`s; at least {need} needed ({})",
                r.points.len(),
                if line {
                    "one per Z motor"
                } else {
                    "at least three and at least one per Z motor"
                }
            ),
            None,
        );
    }
    let is_eddy = axes[2].as_ref().is_some_and(|z| z.eddy_probe.is_some());
    // The probe's X/Y offset from the nozzle: the eddy probe's own
    // `offset` (the coil centre) when Z homes on it, else `probe-offset`.
    let off = if is_eddy {
        eddy.map_or((0.0, 0.0), |p| p.offset)
    } else {
        axes[2]
            .as_ref()
            .and_then(|z| z.probe_offset)
            .unwrap_or((0.0, 0.0))
    };
    let probe_xy: Vec<(f64, f64)> = r
        .points
        .iter()
        .map(|&(x, y)| (x + off.0, y + off.1))
        .collect();
    let probe_word = if is_eddy { "coil" } else { "probe" };
    // Coarse steps: off by the setting, or (below) where the nozzle cannot
    // park over the pivots' centre.
    let mut coarse_off = (!r.coarse).then(|| "`coarse #false`".to_string());
    let mut cap_note = None;
    if line && pivots.len() == 2 && r.points.len() >= 2 {
        let pv = [(pivots[0].1, pivots[0].2), (pivots[1].1, pivots[1].2)];
        let (dx, dy) = (pv[1].0 - pv[0].0, pv[1].1 - pv[0].1);
        let l = dx.hypot(dy);
        if l >= MIN_SPAN_LENGTH {
            let s = probe_xy.iter().map(|p| (p.0 * dx + p.1 * dy) / l);
            let w = s.clone().fold(f64::NEG_INFINITY, f64::max) - s.fold(f64::INFINITY, f64::min);
            if w < MIN_SPAN_LENGTH {
                e.at(
                    sp.at(&["point"]),
                    format!("z-tilt: the {probe_word} points spread {w:.1} mm along the line between the two pivots, at least {MIN_SPAN_LENGTH} needed: the gantry's tilt cannot be fitted"),
                    Some("put a point near each end of the gantry".into()),
                );
            } else if let TwoPivotPoints::Confounded { across, r2 } =
                two_pivot_points(pv, &probe_xy)
            {
                // A slope across the pivot line would leak into the fitted
                // slope along it: the motors would tilt the gantry for the
                // bed's own slope.
                let why = if across < MIN_SPAN_LENGTH {
                    format!(
                        "they spread {across:.1} mm across it: more than {} % of their {w:.1} mm along it, so not one line along the pivots, and less than {MIN_SPAN_LENGTH} mm, too little to measure the bed's slope across it",
                        LINE_SHARE * 100.0
                    )
                } else {
                    format!(
                        "they lie (nearly) on one line at an angle to it (correlation r² {r2:.2} of their positions along and across it, at most {MAX_CROSS_CORRELATION} allowed)"
                    )
                };
                e.at(
                    sp.at(&["point"]),
                    format!("z-tilt: with two Z motors the {probe_word} points must lie on one line along the line between the pivots, or span a plane: {why}; a slope of the bed across the pivot line, which the two motors cannot change, would then be taken for a tilt along it"),
                    Some("give every point the same position across the pivot line (with a gantry along X: the same Y), or add points at least 20 mm off the line of the others so that they span a plane".into()),
                );
            }
        }
    } else if r.points.len() >= 3 {
        let a = span_area(&probe_xy);
        if a < MIN_SPAN_AREA {
            e.at(
                sp.at(&["point"]),
                format!("z-tilt: the {probe_word} points are (nearly) on one line (largest triangle {a:.1} mm², at least {MIN_SPAN_AREA} needed): the bed plane cannot be fitted"),
                None,
            );
        }
    }
    for (i, p) in r.points.iter().enumerate() {
        if r.points[..i]
            .iter()
            .any(|q| (q.0 - p.0).hypot(q.1 - p.1) < 1e-6)
        {
            e.at(
                sp.at(&["point"]),
                format!("z-tilt: point {} {} is given twice", p.0, p.1),
                None,
            );
        }
    }
    if let [Some(x), Some(y), Some(z)] = axes {
        let inside =
            |(px, py): (f64, f64)| (x.min..=x.max).contains(&px) && (y.min..=y.max).contains(&py);
        for (&(nx, ny), &(px, py)) in r.points.iter().zip(&probe_xy) {
            if !inside((nx, ny)) {
                e.at(
                    sp.at(&["point"]),
                    format!(
                        "z-tilt: point X{nx} Y{ny} (nozzle) is outside the X/Y limits X{}..{} Y{}..{}",
                        x.min, x.max, y.min, y.max
                    ),
                    Some(if is_eddy {
                        format!(
                            "points are where the NOZZLE goes; the eddy coil measures at point + the eddy-probe `offset` (here X{px} Y{py})"
                        )
                    } else {
                        format!(
                            "points are where the NOZZLE goes; the probe measures at point + probe-offset (here X{px} Y{py})"
                        )
                    }),
                );
            }
            if is_eddy && !inside((px, py)) {
                // The X/Y limits are the only bed geometry known: a coil
                // off the bed reads far and is refused, but not over a
                // clip or an edge.
                e.at(
                    sp.at(&["point"]),
                    format!(
                        "z-tilt: for point X{nx} Y{ny} (nozzle) the eddy coil is at X{px} Y{py}, outside the X/Y limits X{}..{} Y{}..{} (coil offset X{} Y{})",
                        x.min, x.max, y.min, y.max, off.0, off.1
                    ),
                    Some("move the point so that point + the eddy-probe `offset` lies over the bed".into()),
                );
            }
        }
        if pivots.len() >= 2 && coarse_off.is_none() {
            let g = centre(&pivots.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>());
            if !inside(g) {
                coarse_off = Some(format!(
                    "the nozzle cannot reach the pivots' centre X{:.1} Y{:.1} (outside the X/Y limits X{}..{} Y{}..{}), where coarse steps park it",
                    g.0, g.1, x.min, x.max, y.min, y.max
                ));
            }
        }
        if is_eddy {
            match &z.homing {
                Some(h) if h.direction == crate::Direction::Min && h.xy.is_some() => {}
                _ => e.at(
                    o,
                    "z-tilt with the eddy probe needs Z homing toward the bed on the probe at an `xy-position` (`homing { direction \"min\"; xy-position X Y; ... }` on axis Z): the probed heights are relative to the bed there, and Z is homed there again after the corrections",
                    None,
                ),
            }
        } else if (z.stall.is_some() || z.endstop.is_none()) && z.load_cell.is_none() {
            e.at(
                o,
                "z-tilt needs a probe as the Z endstop: a switch-type probe (`axis \"z\" { endstop \"<device>:<input>\" ... }`) or the eddy probe (`endstop eddy-probe=`) or the load cell (`endstop load-cell=`)",
                None,
            );
        } else {
            crate::probing::check_switch(probing, z, "z-tilt", o, e);
        }
        match &z.homing {
            Some(h) if h.direction == crate::Direction::Min && h.xy.is_some() => {
                let rack = skew.max(r.max_total_correction);
                // Z of the bed at the homing point: the switch probe's
                // trigger `position`; with the eddy probe Z homing sets Z 0
                // at the bed.
                let (reference, what) = if is_eddy {
                    (0.0, "the bed at the homing point (Z 0)".to_string())
                } else {
                    (h.position, format!("the trigger position {}", h.position))
                };
                // Eddy probe with the travel guard on: the racking needs
                // no travel clearance where the guard covers the slope it
                // gives the bed ("As
                // built: slice 3"). The correction move is not a travel:
                // its own rule below (`correction_clearance_problem`).
                let pv: Vec<(f64, f64)> = pivots.iter().map(|p| (p.1, p.2)).collect();
                let guard = &probing.guard;
                let rack_slope = pivots_span(&pv).then(|| racking_slope_pct(&pv, rack));
                let covered = is_eddy
                    && !guard.off
                    && rack_slope.is_some_and(|s| s <= guard.slope_pct + 1e-9);
                if !covered && lift - reference < rack + LIFT_MARGIN {
                    let room = ((lift - reference - LIFT_MARGIN) * 100.0).floor() / 100.0;
                    let mut help = if room > 0.0 {
                        format!(
                            "raise `probing {{ {setting} }}` to at least {} or lower `max-skew` / `max-total-correction` to at most {room}",
                            reference + rack + LIFT_MARGIN
                        )
                    } else {
                        format!(
                            "raise `probing {{ {setting} }}` to at least {}",
                            reference + rack + LIFT_MARGIN
                        )
                    };
                    let mut why = String::new();
                    // A `guard-slope` remedy is named with what the guard
                    // rule then also needs at this scan-height (review
                    // finding 5 of ksk-ipvt): the steeper slope raises the
                    // guard height every guarded move needs.
                    let slope_also = |slope: f64| -> String {
                        let (Some(p), Some(home)) = (eddy, h.xy) else {
                            return String::new();
                        };
                        if rack_slope.is_none() {
                            return String::new();
                        }
                        let pts: Vec<(f64, f64)> = probe_xy.clone();
                        let d = max_probe_depth(&pv, home, &pts, r.max_correction)
                            .max(max_probe_depth(&pv, home, &[centre(&pv)], r.max_correction));
                        let mut q = probing.clone();
                        q.guard.off = false;
                        q.guard.slope_pct = slope;
                        q.guard.slope_origin = Some(o.clone());
                        match crate::probing::guard_problem(
                            &q,
                            p.offset,
                            crate::probing::GuardSpeeds::of(&q, z, kin_max_velocity),
                            (d, &format!("the depth {d:.2}")),
                            p.calibrate.height,
                        ) {
                            Some((_, help)) => {
                                // Its scan-height (or calibration) remedy
                                // only: lowering `guard-slope` is the
                                // other way round.
                                let need = help
                                    .split(", or lower `guard-slope`")
                                    .next()
                                    .unwrap_or_default();
                                format!(
                                    "; at this scan-height the travel guard's slope rule then also needs: {need}"
                                )
                            }
                            None => String::new(),
                        }
                    };
                    if let (true, Some(s)) = (is_eddy, rack_slope) {
                        let w = pivot_width(&pv);
                        // The racking the guard would cover, mm.
                        let ok_rack = (guard.slope_pct / 100.0 * w * 100.0).floor() / 100.0;
                        if guard.off {
                            why = " (the travel guard is off: `guard-height \"off\"`)".into();
                            help.push_str(&format!(
                                ", or turn the travel guard on (remove `guard-height \"off\"`) with a `guard-slope` of at least {} %: it then covers the racking and this clearance is not needed{}",
                                (s * 100.0).ceil() / 100.0,
                                slope_also((s * 100.0).ceil() / 100.0)
                            ));
                        } else {
                            why = format!(
                                " (the travel guard covers a bed sloped up to guard-slope {} %, less than the {s:.2} % this racking can tilt it: {rack} mm over {w:.1} mm, the narrowest width of the pivots)",
                                guard.slope_pct
                            );
                            help.push_str(&format!(
                                ", or raise `probing {{ guard-slope }}` to at least {} % (the guard then covers the racking and this clearance is not needed{}), or lower `max-skew` / `max-total-correction` to at most {ok_rack} (what guard-slope {} % covers)",
                                (s * 100.0).ceil() / 100.0,
                                slope_also((s * 100.0).ceil() / 100.0),
                                guard.slope_pct
                            ));
                        }
                    }
                    e.at(
                        sp.at(&["max-skew", "max-total-correction"]),
                        format!(
                            "z-tilt: probing {setting} {} is only {} mm above {what}, less than the largest racking {rack} (max-skew, max-total-correction) plus {LIFT_MARGIN} mm: a tilted bed could reach the probe while travelling{why}",
                            lift,
                            lift - reference,
                        ),
                        Some(help),
                    );
                }
                if lift + skew > z.max {
                    e.at(
                        sp.at(&["max-skew", "max-total-correction"]),
                        format!(
                            "z-tilt: probing {setting} {} plus max-skew {skew} is above position-max {}: a racked motor would be driven past the top of the axis while probing",
                            lift, z.max
                        ),
                        Some(format!("lower `probing {{ {setting} }}` or `max-skew`")),
                    );
                }
                if let Some(home_xy) = h.xy
                    && pivots_span(&pivots.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>())
                {
                    let pv: Vec<(f64, f64)> = pivots.iter().map(|p| (p.1, p.2)).collect();
                    // Where Z homing measured the bed: the eddy
                    // `xy-position` is the coil's own position, the switch
                    // one the nozzle's.
                    let home_probe = if is_eddy {
                        home_xy
                    } else {
                        (home_xy.0 + off.0, home_xy.1 + off.1)
                    };
                    let depth = max_probe_depth(&pv, home_probe, &probe_xy, r.max_correction);
                    // What one pass reads, against what the caps allow
                    // (the coarse proposal's load note).
                    let d_cap = cap_depth(&pv, home_probe, &probe_xy, r.max_total_correction, skew);
                    let reach = match eddy.filter(|_| is_eddy) {
                        Some(p) => {
                            let d = depth.max(max_probe_depth(
                                &pv,
                                home_probe,
                                &[centre(&pv)],
                                r.max_correction,
                            ));
                            let near = probing
                                .guard
                                .height_for(
                                    lift,
                                    d,
                                    crate::probing::GuardNeed::xy_travel(p.offset, probing.speed),
                                )
                                .map_or(lift - crate::probing::EDDY_MIN_CLEARANCE, |g| lift - g);
                            Some((
                                near.min(p.calibrate.height - lift),
                                "the eddy reading window and the travel guard",
                            ))
                        }
                        None if is_eddy => None,
                        None => Some((
                            r.max_correction + PROBE_DEPTH_MARGIN,
                            "the probe's descent floor",
                        )),
                    };
                    if let Some((reach, what)) = reach
                        && d_cap > reach + 1e-9
                    {
                        cap_note = Some(format!(
                            "a bed within max-total-correction {} and max-skew {skew} can lie up to {d_cap:.2} mm from the homing point's at a {probe_word} point, beyond the {reach:.2} mm one probing pass reads ({what}): such a bed is refused at run time (level it by hand)",
                            r.max_total_correction
                        ));
                    }
                    if is_eddy {
                        if let Some(p) = eddy {
                            let t = ZTiltConfig {
                                pivots: pivots.clone(),
                                points: r.points.clone(),
                                tolerance: r.tolerance,
                                max_iterations: r.max_iterations,
                                max_correction: r.max_correction,
                                max_total_correction: r.max_total_correction,
                                max_skew: skew,
                                coarse_off: None,
                                cap_note: None,
                                cross_slope_pct: probing.guard.slope_pct,
                                origin: r.origin.clone(),
                            };
                            // Later rounds read the bed at the level every
                            // correction leaves it at.
                            let level = t.corrected_level(home_probe);
                            let (depth, name) = if level > depth {
                                let c = t.pivot_centre();
                                (
                                    level,
                                    format!(
                                        "{level:.2} mm (how far the bed over the pivots' centre X{:.1} Y{:.1}, the level every correction leaves it at, can lie from the homing point's with a first-round tilt of up to max-correction {} at every screw)",
                                        c.0, c.1, r.max_correction
                                    ),
                                )
                            } else {
                                (
                                    depth,
                                    format!(
                                        "{depth:.2} mm (how far a probe point's bed can lie from the homing point's with a first-round tilt of up to max-correction {} at every screw)",
                                        r.max_correction
                                    ),
                                )
                            };
                            // Its remedies also name what the reading
                            // window, the guard rule and (where the guard
                            // does not cover the racking) the travel
                            // clearance need.
                            let floor = if covered {
                                0.0
                            } else {
                                reference + rack + LIFT_MARGIN
                            };
                            if let Some((m, help)) = correction_clearance_problem(
                                &t,
                                lift,
                                home_probe,
                                p.offset,
                                p.calibrate.height,
                                Some((
                                    &probing.guard,
                                    crate::probing::GuardSpeeds::of(probing, z, kin_max_velocity),
                                )),
                                floor,
                            ) {
                                e.at(
                                    sp.at(&["max-correction"]),
                                    format!("z-tilt: {m}"),
                                    Some(help),
                                );
                            }
                            crate::probing::check_eddy_window(
                                probing,
                                p.calibrate.height,
                                (depth, &name),
                                "z-tilt",
                                sp.at(&["max-correction"]),
                                e,
                            );
                            crate::probing::check_guard(
                                probing,
                                p.offset,
                                crate::probing::GuardSpeeds::of(probing, z, kin_max_velocity),
                                p.calibrate.height,
                                (depth, &format!("the depth {depth:.2}")),
                                "z-tilt",
                                sp.at(&["max-correction"]),
                                e,
                            );
                        }
                    } else if depth >= r.max_correction + PROBE_DEPTH_MARGIN {
                        e.at(
                            sp.at(&["max-correction"]),
                            format!(
                                "z-tilt: with a first-round tilt of up to max-correction {} at every screw, a probe point can lie {depth:.2} mm below the homing point, past the descent floor ({} mm below it): a healthy probe would report `did not trigger`",
                                r.max_correction,
                                r.max_correction + PROBE_DEPTH_MARGIN
                            ),
                            Some("lower `max-correction`, or home Z nearer the centre of the pivots (`xy-position`)".into()),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    if r.tolerance < probing.sample_tolerance {
        e.at(
            sp.at(&["tolerance"]),
            format!(
                "z-tilt: tolerance {} is below the probing sample-tolerance {}: a point's mean is only known to about sample-tolerance / 2, so the spread of a level bed can read up to sample-tolerance and the run could never converge",
                r.tolerance, probing.sample_tolerance
            ),
            Some("raise `tolerance` to at least `sample-tolerance`, or tighten `sample-tolerance` (a more repeatable probe)".into()),
        );
    }
    if r.max_correction > skew {
        e.at(
            sp.at(&["max-correction", "max-skew", "max-total-correction"]),
            format!(
                "z-tilt: max-correction {} is above max-skew {skew}",
                r.max_correction
            ),
            None,
        );
    }
    if r.max_correction > r.max_total_correction {
        e.at(
            sp.at(&["max-correction", "max-total-correction"]),
            format!(
                "z-tilt: max-correction {} is above max-total-correction {}",
                r.max_correction, r.max_total_correction
            ),
            None,
        );
    }
    if e.0.len() > before {
        return None;
    }
    Some(ZTiltConfig {
        pivots,
        points: r.points,
        tolerance: r.tolerance,
        max_iterations: r.max_iterations,
        max_correction: r.max_correction,
        max_total_correction: r.max_total_correction,
        max_skew: skew,
        coarse_off,
        cap_note,
        cross_slope_pct: probing.guard.slope_pct,
        origin: r.origin,
    })
}

/// Whether `pivots` define the bed's tilt: three or more spanning at least
/// [`MIN_SPAN_AREA`], or two at least [`MIN_SPAN_LENGTH`] apart.
pub fn pivots_span(pivots: &[(f64, f64)]) -> bool {
    match pivots {
        [a, b] => (b.0 - a.0).hypot(b.1 - a.1) >= MIN_SPAN_LENGTH,
        p if p.len() >= 3 => span_area(p) >= MIN_SPAN_AREA,
        _ => false,
    }
}

/// The narrowest width of the pivots, mm: the smallest distance between
/// two parallel lines that hold every pivot between them (for three
/// pivots the triangle's smallest altitude). The minimum lies across one
/// side of the pivots' convex hull, and every pair's normal gives a true
/// width, so the least width over the normals of every pair is it. Two
/// pivots (a gantry, tilting only along the line between them): their
/// distance.
pub fn pivot_width(pivots: &[(f64, f64)]) -> f64 {
    if let [a, b] = pivots {
        return (b.0 - a.0).hypot(b.1 - a.1);
    }
    let mut best = f64::INFINITY;
    for (i, a) in pivots.iter().enumerate() {
        for b in &pivots[i + 1..] {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let l = dx.hypot(dy);
            if l < 1e-9 {
                continue;
            }
            let n = (-dy / l, dx / l);
            let (lo, hi) = pivots
                .iter()
                .map(|p| n.0 * p.0 + n.1 * p.1)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                });
            best = best.min(hi - lo);
        }
    }
    best
}

/// The steepest slope, percent, a racking of `rack` mm gives the bed or
/// gantry carried at `pivots`: the Z motors' corrections differ by at most
/// `rack` (max - min), and the corrections are one plane, so its slope is
/// at most `rack` over the pivots' narrowest width ([`pivot_width`]),
/// reached when the plane rises across it. A plane has the same slope
/// everywhere, inside the pivot triangle or outside it.
pub fn racking_slope_pct(pivots: &[(f64, f64)], rack: f64) -> f64 {
    rack / pivot_width(pivots) * 100.0
}

impl ZTiltConfig {
    /// The slope, percent, of the largest racking the config allows
    /// (`max-skew`, or `max-total-correction` if larger) over the pivots:
    /// [`racking_slope_pct`]. With an eddy probe as the Z endstop and the
    /// travel guard on, the travel-clearance rule is skipped when this is
    /// at most `guard-slope` (`docs/config.md` "Z tilt").
    pub fn racking_slope_pct(&self) -> f64 {
        let pv: Vec<(f64, f64)> = self.pivots.iter().map(|p| (p.1, p.2)).collect();
        racking_slope_pct(&pv, self.max_skew.max(self.max_total_correction))
    }
}

/// Deepest a probe point can lie below the homing probe position, mm, for
/// every bed plane whose screw corrections (height at each pivot minus the
/// mean) are within `+-max_correction`: [`max_depth`] over those bounds.
fn max_probe_depth(
    pivots: &[(f64, f64)],
    homing: (f64, f64),
    points: &[(f64, f64)],
    max_correction: f64,
) -> f64 {
    let a = centred(pivots);
    let mut bounds: Vec<((f64, f64), f64)> = a.iter().map(|&v| (v, max_correction)).collect();
    bounds.extend(across(pivots));
    max_depth(&bounds, homing, points)
}

/// `D_cap` ([`ZTiltConfig::cap_depth`]): [`max_depth`] over the planes whose
/// screw corrections are within `+-total` and whose spread (max - min) is at
/// most `skew`.
pub fn cap_depth(
    pivots: &[(f64, f64)],
    homing: (f64, f64),
    points: &[(f64, f64)],
    total: f64,
    skew: f64,
) -> f64 {
    let a = centred(pivots);
    let mut bounds: Vec<((f64, f64), f64)> = a.iter().map(|&v| (v, total)).collect();
    for i in 0..a.len() {
        for j in i + 1..a.len() {
            bounds.push(((a[i].0 - a[j].0, a[i].1 - a[j].1), skew));
        }
    }
    bounds.extend(across(pivots));
    max_depth(&bounds, homing, points)
}

/// Two pivots carry a line: a correction has no slope across it. The
/// bound `|g . n| <= 0` with `n` the unit normal of the pivot line (none
/// for any other count).
fn across(pivots: &[(f64, f64)]) -> Option<((f64, f64), f64)> {
    let [a, b] = pivots else {
        return None;
    };
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx.hypot(dy);
    (l > 1e-9).then(|| ((-dy / l, dx / l), 0.0))
}

/// The pivots relative to their centre: a correction of gradient `g` is
/// `g . a_i` at pivot `i`.
fn centred(pivots: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let c = centre(pivots);
    pivots.iter().map(|p| (p.0 - c.0, p.1 - c.1)).collect()
}

/// Largest `g . (homing - p)` over the points `p` and every gradient `g`
/// with `|g . v| <= b` for each bound `(v, b)`. The depth is linear in the
/// gradient and the allowed gradients form a convex polygon (symmetric
/// about 0), so the maximum is at a vertex: the crossing of two of the
/// bounds.
fn max_depth(bounds: &[((f64, f64), f64)], homing: (f64, f64), points: &[(f64, f64)]) -> f64 {
    let mut vertices: Vec<(f64, f64)> = Vec::new();
    for i in 0..bounds.len() {
        for j in i + 1..bounds.len() {
            let ((a, bi), (b, bj)) = (bounds[i], bounds[j]);
            let det = a.0 * b.1 - a.1 * b.0;
            if det.abs() < 1e-9 {
                continue;
            }
            for (si, sj) in [(bi, bj), (bi, -bj), (-bi, bj), (-bi, -bj)] {
                let g = ((si * b.1 - sj * a.1) / det, (a.0 * sj - b.0 * si) / det);
                if bounds
                    .iter()
                    .all(|&(q, m)| (g.0 * q.0 + g.1 * q.1).abs() <= m * (1.0 + 1e-9) + 1e-9)
                {
                    vertices.push(g);
                }
            }
        }
    }
    let mut worst = 0.0f64;
    for &(px, py) in points {
        let v = (homing.0 - px, homing.1 - py);
        for g in &vertices {
            worst = worst.max(g.0 * v.0 + g.1 * v.1);
        }
    }
    worst
}
