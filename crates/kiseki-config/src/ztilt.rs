// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `z-tilt` node: independent levelling of the several motors of the
//! Z axis (a bed or gantry carried by three or more lead screws), and the
//! Z switch probe's `probe-offset` (`docs/config.md`, "Z tilt").
//!
//! All PROPOSED vocabulary (bean ksk-o3tw).

use crate::{AxisConfig, Errs, Origin, Role, StepperConfig};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;

const ZTILT_CHILDREN: &str = "pivot, point, speed, lift, probe-speed, samples, sample-retract, \
     sample-tolerance, tolerance, max-iterations, max-correction, max-total-correction, max-skew";

/// Smallest triangle the pivots and the probe points must span, mm²: a
/// 10 x 20 mm right triangle. Less is collinear for the plane fit.
pub const MIN_SPAN_AREA: f64 = 100.0;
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
pub const LIFT_MARGIN: f64 = 1.0;

/// Raw `z-tilt` as parsed.
#[derive(Clone, Debug)]
pub(crate) struct RawZTilt {
    pivots: Vec<(String, f64, f64, Origin)>,
    points: Vec<(f64, f64)>,
    speed: f64,
    lift: f64,
    probe_speed: f64,
    samples: u32,
    sample_retract: f64,
    sample_tolerance: f64,
    tolerance: f64,
    max_iterations: u32,
    max_correction: f64,
    max_total_correction: f64,
    max_skew: Option<f64>,
    origin: Origin,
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
    /// axis's `probe-offset`).
    pub points: Vec<(f64, f64)>,
    /// Travel speed between points, mm/s.
    pub speed: f64,
    /// Z for travel and the start of every probe descent, mm.
    pub lift: f64,
    /// Probe approach speed, mm/s.
    pub probe_speed: f64,
    /// Samples per point.
    pub samples: u32,
    /// Lift between samples, mm.
    pub sample_retract: f64,
    /// Largest spread (max - min) of one point's samples, mm.
    pub sample_tolerance: f64,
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
    /// Where it is defined.
    pub origin: Origin,
}

fn ranged(ctx: &mut Ctx<'_>, c: &KdlNode, lo: f64, hi: f64) -> Option<f64> {
    shape(ctx, c, 1, &[], false);
    let v = child_f64(ctx, c)?;
    if !v.is_finite() || !(lo..=hi).contains(&v) || v == 0.0 && lo == 0.0 {
        ctx.err(
            c.span().offset(),
            format!(
                "`{}` {v} is outside {lo}..={hi}{}",
                c.name().value(),
                if lo == 0.0 { " (and not 0)" } else { "" }
            ),
        );
        return None;
    }
    Some(v)
}

fn int(ctx: &mut Ctx<'_>, c: &KdlNode, lo: u32, hi: u32) -> Option<u32> {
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
        speed: 100.0,
        lift: 5.0,
        probe_speed: 5.0,
        samples: 1,
        sample_retract: 2.0,
        sample_tolerance: 0.01,
        tolerance: 0.01,
        max_iterations: 5,
        max_correction: 1.0,
        max_total_correction: 2.0,
        max_skew: None,
        origin: ctx.origin(off),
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
                "speed" => z.speed = ranged(ctx, c, 0.0, 10_000.0)?,
                "lift" => z.lift = ranged(ctx, c, 0.0, 100.0)?,
                "probe-speed" => z.probe_speed = ranged(ctx, c, 0.0, 50.0)?,
                "samples" => z.samples = int(ctx, c, 1, 20)?,
                "sample-retract" => z.sample_retract = ranged(ctx, c, 0.0, 20.0)?,
                "sample-tolerance" => z.sample_tolerance = ranged(ctx, c, 0.0, 1.0)?,
                "tolerance" => z.tolerance = ranged(ctx, c, 0.0, 1.0)?,
                "max-iterations" => z.max_iterations = int(ctx, c, 1, 20)?,
                "max-correction" => z.max_correction = ranged(ctx, c, 0.0, 20.0)?,
                "max-total-correction" => z.max_total_correction = ranged(ctx, c, 0.0, 50.0)?,
                "max-skew" => z.max_skew = Some(ranged(ctx, c, 0.0, 50.0)?),
                _ => {
                    unknown_child(ctx, "z-tilt", c, ZTILT_CHILDREN);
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
    e: &mut Errs,
) -> Option<ZTiltConfig> {
    let r = raw?;
    let o = &r.origin;
    let zs: Vec<usize> = (0..steppers.len())
        .filter(|&i| steppers[i].role == Role::Z)
        .collect();
    let names = || {
        zs.iter()
            .map(|&i| format!("`{}`", steppers[i].name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let before = e.0.len();
    let skew = r.max_skew.unwrap_or(r.max_total_correction);
    if zs.len() < 3 {
        e.at(
            o,
            format!(
                "z-tilt needs at least three Z motors, each its own `stepper` mapped in `kinematics` (`z \"z1\" \"z2\" \"z3\"`); this config has {}",
                zs.len()
            ),
            Some("two-motor Z (a line, not a plane) is not supported yet (bean ksk-o3tw follow-ups)".into()),
        );
    }
    let mut pivots: Vec<(usize, f64, f64)> = Vec::new();
    for (name, x, y, po) in &r.pivots {
        match steppers.iter().position(|s| s.name == *name) {
            Some(i) if steppers[i].role == Role::Z => {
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
                format!("z-tilt: no stepper named `{name}`"),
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
                o,
                format!(
                    "z-tilt: Z stepper `{}` has no `pivot` (every Z motor needs one: where its lead screw carries the bed)",
                    steppers[i].name
                ),
                Some(format!("add `pivot \"{}\" <x> <y>`", steppers[i].name)),
            );
        }
    }
    if pivots.len() >= 3 {
        let pv: Vec<(f64, f64)> = pivots.iter().map(|p| (p.1, p.2)).collect();
        let a = span_area(&pv);
        if a < MIN_SPAN_AREA {
            e.at(
                o,
                format!("z-tilt: the pivots are (nearly) on one line (largest triangle {a:.1} mm², at least {MIN_SPAN_AREA} needed): they cannot define a plane"),
                Some("check the pivot coordinates (X Y of each lead screw)".into()),
            );
        }
    }
    let need = zs.len().max(3);
    if r.points.len() < need {
        e.at(
            o,
            format!(
                "z-tilt: {} probe `point`s; at least {need} needed (at least three and at least one per Z motor)",
                r.points.len()
            ),
            None,
        );
    }
    let off = axes[2].as_ref().and_then(|z| z.probe_offset);
    let probe_xy: Vec<(f64, f64)> = r
        .points
        .iter()
        .map(|&(x, y)| {
            let (ox, oy) = off.unwrap_or((0.0, 0.0));
            (x + ox, y + oy)
        })
        .collect();
    if r.points.len() >= 3 {
        let a = span_area(&probe_xy);
        if a < MIN_SPAN_AREA {
            e.at(
                o,
                format!("z-tilt: the probe points are (nearly) on one line (largest triangle {a:.1} mm², at least {MIN_SPAN_AREA} needed): the bed plane cannot be fitted"),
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
                o,
                format!("z-tilt: point {} {} is given twice", p.0, p.1),
                None,
            );
        }
    }
    if let [Some(x), Some(y), Some(z)] = axes {
        for (&(nx, ny), &(px, py)) in r.points.iter().zip(&probe_xy) {
            if !(x.min..=x.max).contains(&nx) || !(y.min..=y.max).contains(&ny) {
                e.at(
                    o,
                    format!(
                        "z-tilt: point X{nx} Y{ny} (nozzle) is outside the X/Y limits X{}..{} Y{}..{}",
                        x.min, x.max, y.min, y.max
                    ),
                    Some(format!(
                        "points are where the NOZZLE goes; the probe measures at point + probe-offset (here X{px} Y{py})"
                    )),
                );
            }
        }
        if z.probe.is_some() {
            e.at(
                o,
                "z-tilt with the eddy-current probe (`endstop probe=`) is not supported yet; it needs a switch-type Z probe as the Z endstop",
                None,
            );
        } else if z.stall.is_some() || z.endstop.is_none() {
            e.at(
                o,
                "z-tilt needs a switch-type Z probe as the Z endstop (`axis \"z\" { endstop \"<device>:<input>\" ... }`)",
                None,
            );
        }
        match &z.homing {
            Some(h) if h.direction == crate::Direction::Min && h.xy.is_some() => {
                if z.probe_offset.is_none() {
                    e.at(
                        o,
                        "z-tilt: the Z axis has no `probe-offset`: give the probe's X/Y offset from the nozzle in `axis \"z\" { probe-offset x=... y=... }` (0 0 if the probe is at the nozzle, e.g. Tap)",
                        None,
                    );
                }
                if !(z.min..=z.max).contains(&r.lift) || r.lift <= h.position {
                    e.at(
                        o,
                        format!(
                            "z-tilt: lift {} is not inside the Z limits {}..{} above the probe's trigger position {}",
                            r.lift, z.min, z.max, h.position
                        ),
                        None,
                    );
                }
                let rack = skew.max(r.max_total_correction);
                if r.lift - h.position < rack + LIFT_MARGIN {
                    e.at(
                        o,
                        format!(
                            "z-tilt: lift {} is only {} mm above the trigger position {}, less than the largest racking {rack} (max-skew, max-total-correction) plus {LIFT_MARGIN} mm: a tilted bed could reach the probe while travelling",
                            r.lift,
                            r.lift - h.position,
                            h.position,
                        ),
                        Some("raise `lift` or lower `max-skew` / `max-total-correction`".into()),
                    );
                }
                if r.lift + skew > z.max {
                    e.at(
                        o,
                        format!(
                            "z-tilt: lift {} plus max-skew {skew} is above position-max {}: a racked motor would be driven past the top of the axis while probing",
                            r.lift, z.max
                        ),
                        Some("lower `lift` or `max-skew`".into()),
                    );
                }
                if let Some((hx, hy)) = h.xy
                    && pivots.len() >= 3
                    && span_area(&pivots.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>())
                        >= MIN_SPAN_AREA
                {
                    let pv: Vec<(f64, f64)> = pivots.iter().map(|p| (p.1, p.2)).collect();
                    let (ox, oy) = off.unwrap_or((0.0, 0.0));
                    let depth = max_probe_depth(&pv, (hx + ox, hy + oy), &probe_xy, r.max_correction);
                    if depth >= r.max_correction + PROBE_DEPTH_MARGIN {
                        e.at(
                            o,
                            format!(
                                "z-tilt: with a first-round tilt of up to max-correction {} at every screw, a probe point can lie {depth:.2} mm below the homing point, past the descent floor ({} mm below it): a healthy probe would report `did not trigger`",
                                r.max_correction,
                                r.max_correction + PROBE_DEPTH_MARGIN
                            ),
                            Some("lower `max-correction`, or home Z nearer the centre of the pivots (`xy-position`)".into()),
                        );
                    }
                }
                if r.probe_speed > z.max_velocity || r.probe_speed > h.speed {
                    e.at(
                        o,
                        format!(
                            "z-tilt: probe-speed {} is above the Z homing speed {} or the Z limit {}",
                            r.probe_speed, h.speed, z.max_velocity
                        ),
                        None,
                    );
                }
            }
            _ => e.at(
                o,
                "z-tilt needs Z homing toward the bed on the probe: `homing { direction \"min\"; xy-position X Y; ... }` on axis Z",
                None,
            ),
        }
    }
    if r.tolerance < r.sample_tolerance {
        e.at(
            o,
            format!(
                "z-tilt: tolerance {} is below sample-tolerance {}: a point's mean is only known to about sample-tolerance / 2, so the spread of a level bed can read up to sample-tolerance and the run could never converge",
                r.tolerance, r.sample_tolerance
            ),
            Some("raise `tolerance` to at least `sample-tolerance`, or tighten `sample-tolerance` (a more repeatable probe)".into()),
        );
    }
    if r.max_correction > skew {
        e.at(
            o,
            format!(
                "z-tilt: max-correction {} is above max-skew {skew}",
                r.max_correction
            ),
            None,
        );
    }
    if r.max_correction > r.max_total_correction {
        e.at(
            o,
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
        speed: r.speed,
        lift: r.lift,
        probe_speed: r.probe_speed,
        samples: r.samples,
        sample_retract: r.sample_retract,
        sample_tolerance: r.sample_tolerance,
        tolerance: r.tolerance,
        max_iterations: r.max_iterations,
        max_correction: r.max_correction,
        max_total_correction: r.max_total_correction,
        max_skew: skew,
        origin: r.origin,
    })
}

/// Deepest a probe point can lie below the homing probe position, mm, for
/// every bed plane whose screw corrections (height at each pivot minus the
/// mean) are within `+-max_correction`. The depth is linear in the plane's
/// gradient and the allowed gradients form a convex polygon, so the maximum
/// is at a vertex: the crossing of two of the bounds `|g . (p_i - c)| = m`.
fn max_probe_depth(
    pivots: &[(f64, f64)],
    homing: (f64, f64),
    points: &[(f64, f64)],
    max_correction: f64,
) -> f64 {
    let n = pivots.len() as f64;
    let c = (
        pivots.iter().map(|p| p.0).sum::<f64>() / n,
        pivots.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let a: Vec<(f64, f64)> = pivots.iter().map(|p| (p.0 - c.0, p.1 - c.1)).collect();
    let m = max_correction;
    let mut vertices: Vec<(f64, f64)> = Vec::new();
    for i in 0..a.len() {
        for j in i + 1..a.len() {
            let det = a[i].0 * a[j].1 - a[i].1 * a[j].0;
            if det.abs() < 1e-9 {
                continue;
            }
            for (si, sj) in [(m, m), (m, -m), (-m, m), (-m, -m)] {
                let g = (
                    (si * a[j].1 - sj * a[i].1) / det,
                    (a[i].0 * sj - a[j].0 * si) / det,
                );
                if a.iter()
                    .all(|q| (g.0 * q.0 + g.1 * q.1).abs() <= m * (1.0 + 1e-9) + 1e-9)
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
