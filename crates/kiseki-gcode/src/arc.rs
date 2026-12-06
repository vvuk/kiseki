// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! G2/G3 arcs in the XY plane, turned into chords.
//!
//! An arc runs from the current point to the end point around a centre,
//! clockwise (G2) or counter-clockwise (G3), seen from +Z. The centre is
//! given as an offset from the start (`I`, `J`) or found from a radius
//! (`R`: positive for the arc of at most half a turn, negative for the
//! longer one). The arc is cut into chords of equal angle, as few as keep
//! every chord within [`CHORD_TOLERANCE`] of the arc (the chord height,
//! or sagitta, of a chord spanning angle `a` on radius `r` is
//! `r (1 - cos(a / 2))`), at most [`MAX_CHORDS`]. The last chord ends
//! exactly on the commanded end point.
//!
//! When the end point lies a little off the circle through the start
//! (rounded `I`/`J` in a file), the radius goes linearly from the start's
//! to the end's along the sweep, so both ends are met exactly; a mismatch
//! above [`RADIUS_TOLERANCE`] is refused.

use std::f64::consts::{PI, TAU};

/// Largest distance of a chord from the true arc, mm.
pub const CHORD_TOLERANCE: f64 = 0.01;

/// Most chords one arc is cut into. Only arcs of a radius above about
/// 2 m over a full turn need more; they are then cut into this many and
/// their chords lie further from the arc than [`CHORD_TOLERANCE`].
pub const MAX_CHORDS: usize = 1024;

/// Largest difference between the start's and the end's distance from the
/// centre (`I`/`J` form), and largest amount by which `R` may fall short
/// of half the distance from start to end (`R` form), mm.
pub const RADIUS_TOLERANCE: f64 = 0.05;

/// Points closer than this are the same point, mm (zero radius, an `R`
/// arc with no chord).
const COINCIDENT: f64 = 1e-6;

/// An `I`/`J` arc whose end lies within this distance of its start is a
/// full circle, mm: well below the 0.001 mm a slicer prints coordinates
/// to, well above the float noise of coordinates up to metres (about
/// 1e-13 mm). An end further away is an arc to that end.
pub const FULL_CIRCLE_SNAP: f64 = 1e-4;

/// How the centre of an arc is given.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Centre {
    /// `I`, `J`: the centre relative to the start point (a missing word is 0).
    Offset(f64, f64),
    /// `R`: the radius; positive takes the arc of at most half a turn,
    /// negative the longer one.
    Radius(f64),
}

/// A planned arc: the chord end points after the start, the last exactly
/// `end`, at equal steps of angle (and so of the fraction of the sweep).
#[derive(Debug, Clone, PartialEq)]
pub struct Chords {
    /// The centre the arc turns around.
    pub centre: [f64; 2],
    /// The radius at the start.
    pub radius: f64,
    /// Signed sweep, radians (positive counter-clockwise).
    pub sweep: f64,
    /// Chord end points.
    pub points: Vec<[f64; 2]>,
}

#[cfg(test)]
fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The chords of the arc from `start` to `end` (XY, mm) around `centre`,
/// clockwise (G2) or not (G3). `I`/`J` with `end` within
/// [`FULL_CIRCLE_SNAP`] of `start` is a full turn. An arc whose whole
/// sagitta is within [`CHORD_TOLERANCE`] is one chord. `Err` says why the
/// arc is malformed (non-finite input included).
pub fn plan(
    start: [f64; 2],
    end: [f64; 2],
    centre: Centre,
    clockwise: bool,
) -> Result<Chords, String> {
    if !(start.iter().chain(&end).all(|v| v.is_finite())) {
        return Err("the start or the end is not a finite point".into());
    }
    // Everything below works on vectors relative to the start (the end
    // `d`, the centre-to-start `v0`), never on the centre's coordinates:
    // a radius of 1e15 mm puts the centre where a float has steps of
    // 0.1 mm, while `d` and the chord points' offsets keep full precision.
    let d = [end[0] - start[0], end[1] - start[1]];
    let chord = d[0].hypot(d[1]);
    let (v0, full) = match centre {
        Centre::Offset(i, j) => {
            if !(i.is_finite() && j.is_finite()) {
                return Err(format!("I{i} J{j} is not a centre"));
            }
            ([-i, -j], chord <= FULL_CIRCLE_SNAP)
        }
        Centre::Radius(r) => {
            if !r.is_finite() || r == 0.0 {
                return Err(format!("R{r} is not a radius"));
            }
            if chord <= COINCIDENT {
                return Err(
                    "an R arc needs an end point away from the start (a full circle needs I/J)"
                        .into(),
                );
            }
            let rr = r.abs();
            let half = chord / 2.0;
            if rr < half - RADIUS_TOLERANCE {
                return Err(format!(
                    "radius {rr} is too small: start and end are {chord} mm apart"
                ));
            }
            // Distance of the centre from the chord's midpoint; the
            // product form neither overflows nor cancels near `half`.
            let h = (rr - half).max(0.0).sqrt() * (rr + half).sqrt();
            let dir = [d[0] / chord, d[1] / chord];
            // The unit normal to the left of start -> end.
            let left = [-dir[1], dir[0]];
            // The shorter arc turns around a centre on its inner side: left
            // when counter-clockwise, right when clockwise; the longer one
            // around the other.
            let side = if clockwise == (r > 0.0) { -1.0 } else { 1.0 };
            // start - centre = (start - mid) - side * h * left.
            (
                [
                    -half * dir[0] - side * h * left[0],
                    -half * dir[1] - side * h * left[1],
                ],
                false,
            )
        }
    };
    let c = [start[0] - v0[0], start[1] - v0[1]];
    let v1 = [v0[0] + d[0], v0[1] + d[1]];
    let r0 = v0[0].hypot(v0[1]);
    let r1 = v1[0].hypot(v1[1]);
    if !(r0.is_finite() && r1.is_finite() && c[0].is_finite() && c[1].is_finite()) {
        return Err("the centre is not a finite point".into());
    }
    if r0 <= COINCIDENT || r1 <= COINCIDENT {
        return Err("zero radius: the centre is on the start or the end point".into());
    }
    let u0 = [v0[0] / r0, v0[1] / r0];
    // r1 - r0 = (|v1|^2 - |v0|^2) / (r0 + r1) = d.(d + 2 v0) / (r0 + r1),
    // exact where the plain difference of two huge radii is not.
    let dr = (d[0] * (d[0] + 2.0 * v0[0]) + d[1] * (d[1] + 2.0 * v0[1])) / (r0 + r1);
    if !dr.is_finite() {
        return Err("the centre is not a finite point".into());
    }
    if dr.abs() > RADIUS_TOLERANCE {
        return Err(format!(
            "the end point is not on the circle: radius {r0:.4} at the start, {r1:.4} at the end (at most {RADIUS_TOLERANCE} mm apart)"
        ));
    }
    let turn = if full {
        TAU
    } else {
        // The angle from v0 to v1 (counter-clockwise, in (-pi, pi]), from
        // the cross and dot products divided by r0: no cancellation.
        let cross = u0[0] * d[1] - u0[1] * d[0];
        let dot = r0 + u0[0] * d[0] + u0[1] * d[1];
        let ccw = cross.atan2(dot);
        let a = if clockwise { -ccw } else { ccw }.rem_euclid(TAU);
        // The same angle at both ends (only when the radii differ): a turn.
        if a <= 0.0 { TAU } else { a }
    };
    let rmax = r0.max(r1);
    // The sagitta of a chord over angle `a` is r (1 - cos(a/2)) =
    // 2 r sin^2(a/4): at most the tolerance for a <= 4 asin(sqrt(tol / 2r))
    // (the half-angle form keeps its precision at any radius, where
    // `acos(1 - tol / r)` rounds to 0 above r = 1e14).
    let fits = |a: f64| 2.0 * rmax * (a / 4.0).sin().powi(2) <= CHORD_TOLERANCE;
    let n = if turn <= PI && fits(turn) {
        // The whole arc is within the tolerance of the straight move.
        1
    } else {
        let step = if CHORD_TOLERANCE >= rmax {
            PI
        } else {
            4.0 * (CHORD_TOLERANCE / (2.0 * rmax)).sqrt().asin()
        };
        let n = (turn / step).ceil();
        if n >= MAX_CHORDS as f64 {
            MAX_CHORDS
        } else {
            (n as usize).max(1)
        }
    };
    let sweep = if clockwise { -turn } else { turn };
    let mut points = Vec::with_capacity(n);
    // The point at fraction t, as an offset from the start:
    // c + (r0 + dr t) R(th) u0 - start = r0 (R(th) - 1) u0 + dr t R(th) u0,
    // with cos(th) - 1 = -2 sin^2(th/2). Its error is a few ulps of its own
    // size, far below the spacing of the points, so they advance along
    // the arc monotonically for any finite input.
    for k in 1..n {
        let t = k as f64 / n as f64;
        let th = sweep * t;
        let (s, co) = th.sin_cos();
        let cm = -2.0 * (th / 2.0).sin().powi(2);
        let rot = [co * u0[0] - s * u0[1], s * u0[0] + co * u0[1]];
        let off = [
            r0 * (cm * u0[0] - s * u0[1]) + dr * t * rot[0],
            r0 * (cm * u0[1] + s * u0[0]) + dr * t * rot[1],
        ];
        points.push([start[0] + off[0], start[1] + off[1]]);
    }
    points.push(end);
    Ok(Chords {
        centre: c,
        radius: r0,
        sweep,
        points,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The largest distance from the circle `(c, r)` between angles
    /// `a` and `a + da` to the chord between its ends, sampled.
    fn chord_height(c: [f64; 2], r: f64, p: [f64; 2], q: [f64; 2]) -> f64 {
        let ang = |x: [f64; 2]| (x[1] - c[1]).atan2(x[0] - c[0]);
        let (a, b) = (ang(p), ang(q));
        let mut da = b - a;
        if da > PI {
            da -= TAU;
        } else if da < -PI {
            da += TAU;
        }
        let len = dist(p, q);
        let mut worst = 0.0f64;
        for s in 0..=200 {
            let t = a + da * s as f64 / 200.0;
            let x = [c[0] + r * t.cos(), c[1] + r * t.sin()];
            // Distance to the segment p..q.
            let u = (((x[0] - p[0]) * (q[0] - p[0]) + (x[1] - p[1]) * (q[1] - p[1])) / (len * len))
                .clamp(0.0, 1.0);
            let f = [p[0] + u * (q[0] - p[0]), p[1] + u * (q[1] - p[1])];
            worst = worst.max(dist(x, f));
        }
        worst
    }

    fn check_bound(start: [f64; 2], ch: &Chords) {
        let mut prev = start;
        for &p in &ch.points {
            let h = chord_height(ch.centre, ch.radius, prev, p);
            assert!(h <= CHORD_TOLERANCE + 1e-9, "chord height {h}");
            prev = p;
        }
    }

    #[test]
    fn quarter_ccw_and_cw() {
        // G3 X0 Y10 I-10 J0 from (10, 0): a quarter turn around (0, 0)
        // through the first quadrant.
        let ch = plan([10.0, 0.0], [0.0, 10.0], Centre::Offset(-10.0, 0.0), false).unwrap();
        assert_eq!(ch.centre, [0.0, 0.0]);
        assert!((ch.sweep - PI / 2.0).abs() < 1e-12);
        assert_eq!(*ch.points.last().unwrap(), [0.0, 10.0]);
        assert!(ch.points.iter().all(|p| p[0] >= -1e-12 && p[1] >= -1e-12));
        check_bound([10.0, 0.0], &ch);
        // Fewest chords that hold the bound: one fewer would not.
        let n = ch.points.len();
        let a = (PI / 2.0) / (n - 1) as f64;
        assert!(10.0 * (1.0 - (a / 2.0).cos()) > CHORD_TOLERANCE, "{n}");
        // G2 between the same points: three quarters the other way round.
        let cw = plan([10.0, 0.0], [0.0, 10.0], Centre::Offset(-10.0, 0.0), true).unwrap();
        assert!((cw.sweep + 1.5 * PI).abs() < 1e-12);
        assert!(cw.points.iter().any(|p| p[0] < -9.0));
        assert!(cw.points.iter().any(|p| p[1] < -9.0));
        assert_eq!(*cw.points.last().unwrap(), [0.0, 10.0]);
        check_bound([10.0, 0.0], &cw);
    }

    #[test]
    fn radius_form_picks_the_arc_by_sign() {
        let (s, e) = ([10.0, 0.0], [0.0, 10.0]);
        // Shorter CCW arc: centre (0, 0); longer CCW: centre (10, 10).
        let a = plan(s, e, Centre::Radius(10.0), false).unwrap();
        assert!(dist(a.centre, [0.0, 0.0]) < 1e-9, "{:?}", a.centre);
        assert!((a.sweep - PI / 2.0).abs() < 1e-9);
        let b = plan(s, e, Centre::Radius(-10.0), false).unwrap();
        assert!(dist(b.centre, [10.0, 10.0]) < 1e-9, "{:?}", b.centre);
        assert!((b.sweep - 1.5 * PI).abs() < 1e-9);
        // Shorter CW arc: centre (10, 10); longer CW: centre (0, 0).
        let c = plan(s, e, Centre::Radius(10.0), true).unwrap();
        assert!(dist(c.centre, [10.0, 10.0]) < 1e-9, "{:?}", c.centre);
        assert!((c.sweep + PI / 2.0).abs() < 1e-9);
        let d = plan(s, e, Centre::Radius(-10.0), true).unwrap();
        assert!(dist(d.centre, [0.0, 0.0]) < 1e-9, "{:?}", d.centre);
        assert!((d.sweep + 1.5 * PI).abs() < 1e-9);
        for (ch, _) in [(&a, 0), (&b, 1), (&c, 2), (&d, 3)] {
            assert_eq!(*ch.points.last().unwrap(), e);
            check_bound(s, ch);
        }
        // A half circle with R a hair short of half the chord (rounding).
        let h = plan([0.0, 0.0], [20.0, 0.0], Centre::Radius(9.999), false).unwrap();
        assert!(dist(h.centre, [10.0, 0.0]) < 1e-9);
        assert!((h.sweep.abs() - PI).abs() < 1e-9);
    }

    #[test]
    fn full_circle_with_offsets() {
        let s = [50.0, 50.0];
        let ch = plan(s, s, Centre::Offset(0.0, 20.0), true).unwrap();
        assert!((ch.sweep + TAU).abs() < 1e-12);
        assert_eq!(*ch.points.last().unwrap(), s);
        check_bound(s, &ch);
        // It goes all the way round: through the far side of the circle.
        assert!(ch.points.iter().any(|p| (p[1] - 90.0).abs() < 0.5));
        let ccw = plan(s, s, Centre::Offset(-5.0, 0.0), false).unwrap();
        assert!((ccw.sweep - TAU).abs() < 1e-12);
        check_bound(s, &ccw);
    }

    #[test]
    fn rounded_offsets_spiral_onto_the_end() {
        // The end 0.003 mm off the circle: accepted, landed exactly.
        let e = [0.0, 10.003];
        let ch = plan([10.0, 0.0], e, Centre::Offset(-10.0, 0.0), false).unwrap();
        assert_eq!(*ch.points.last().unwrap(), e);
        // Every chord point lies between the two radii.
        for p in &ch.points {
            let r = dist(*p, ch.centre);
            assert!((10.0 - 1e-9..=10.003 + 1e-9).contains(&r), "{r}");
        }
    }

    #[test]
    fn segment_count_is_capped_and_small_arcs_are_one_chord() {
        // A full turn of radius 5 m would need more chords than the cap.
        let ch = plan([0.0, 0.0], [0.0, 0.0], Centre::Offset(5000.0, 0.0), false).unwrap();
        assert_eq!(ch.points.len(), MAX_CHORDS);
        // A tiny arc is one chord.
        let t = plan([0.0, 0.0], [0.002, 0.0], Centre::Offset(0.001, 0.0), false).unwrap();
        assert_eq!(t.points, vec![[0.002, 0.0]]);
    }

    /// Every chord advances along the arc: its displacement points along
    /// the arc's direction of travel at the chord's middle angle.
    fn check_monotone(start: [f64; 2], ch: &Chords) {
        let u0 = [
            (start[0] - ch.centre[0]) / ch.radius,
            (start[1] - ch.centre[1]) / ch.radius,
        ];
        let n = ch.points.len();
        let mut prev = start;
        for (k, &p) in ch.points.iter().enumerate() {
            let th = ch.sweep * (k as f64 + 0.5) / n as f64;
            let (s, c) = th.sin_cos();
            let rot = [c * u0[0] - s * u0[1], s * u0[0] + c * u0[1]];
            let sign = ch.sweep.signum();
            let tangent = [-rot[1] * sign, rot[0] * sign];
            let step = [p[0] - prev[0], p[1] - prev[1]];
            let along = step[0] * tangent[0] + step[1] * tangent[1];
            assert!(
                along > 0.0,
                "chord {k} of {n} steps back by {along} (radius {})",
                ch.radius
            );
            prev = p;
        }
    }

    /// Radii from 1e-3 to 1e18 mm, both R signs and both directions,
    /// chords from 0.001 to 100 mm (finding 2 of the review): finite
    /// points, end exact, chords monotone along the arc, the chord-height
    /// bound where the cap does not apply, and one chord whenever the
    /// whole arc lies within the tolerance of the straight move.
    #[test]
    fn any_radius_gives_finite_monotone_chords() {
        for e in -3..=18 {
            let r = 10f64.powi(e);
            for len in [0.001, 0.5, 100.0] {
                let len = f64::min(len, 1.9 * r);
                let (s, end) = ([3.0, 7.0], [3.0 + len * 0.6, 7.0 + len * 0.8]);
                for sign in [1.0, -1.0] {
                    for cw in [false, true] {
                        let ch = plan(s, end, Centre::Radius(sign * r), cw)
                            .unwrap_or_else(|e| panic!("R{} {cw}: {e}", sign * r));
                        let n = ch.points.len();
                        assert!((1..=MAX_CHORDS).contains(&n));
                        assert!(
                            ch.points
                                .iter()
                                .all(|p| p[0].is_finite() && p[1].is_finite())
                        );
                        assert_eq!(*ch.points.last().unwrap(), end);
                        check_monotone(s, &ch);
                        if r <= 1e6 && n < MAX_CHORDS {
                            check_bound(s, &ch);
                        }
                        // The minor arc's whole sagitta, about len^2 / 8r.
                        if sign > 0.0 && len * len / (8.0 * r) < 0.5 * CHORD_TOLERANCE {
                            assert_eq!(n, 1, "R{r} chord {len}");
                        }
                    }
                }
            }
            // Full circles with I/J at the same radius.
            let ch = plan([0.0, 0.0], [0.0, 0.0], Centre::Offset(r, 0.0), true).unwrap();
            assert!((ch.sweep + TAU).abs() < 1e-12);
            check_monotone([0.0, 0.0], &ch);
            if r <= 1e3 {
                check_bound([0.0, 0.0], &ch);
            }
        }
        // The cases of the review: a 100 mm near-straight arc is one chord.
        for r in [1e14, 2e14, 1e15, 3e15, 1e17, 1e160] {
            let ch = plan([0.0, 0.0], [100.0, 0.0], Centre::Radius(r), true).unwrap();
            assert_eq!(ch.points, vec![[100.0, 0.0]], "R{r}");
        }
    }

    /// An I/J end within [`FULL_CIRCLE_SNAP`] of the start is a full
    /// circle; just beyond it, ahead or behind, the arc to that end
    /// (finding 4 of the review).
    #[test]
    fn end_near_start_snaps_to_a_full_circle() {
        let s = [10.0, 0.0];
        let c = Centre::Offset(-10.0, 0.0);
        for d in [2e-6, 0.5 * FULL_CIRCLE_SNAP, 0.99 * FULL_CIRCLE_SNAP] {
            for e in [[10.0, d], [10.0, -d]] {
                let ch = plan(s, e, c, false).unwrap();
                assert_eq!(ch.sweep, TAU, "{e:?}");
                assert_eq!(*ch.points.last().unwrap(), e);
                check_bound(s, &ch);
            }
        }
        let d = 2.0 * FULL_CIRCLE_SNAP;
        // Ahead in the direction of travel (CCW): a tiny arc.
        let ahead = plan(s, [10.0, d], c, false).unwrap();
        assert!(ahead.sweep > 0.0 && ahead.sweep < 1e-4, "{}", ahead.sweep);
        assert_eq!(ahead.points.len(), 1);
        // Behind: all the way round, short of a turn by that much.
        let behind = plan(s, [10.0, -d], c, false).unwrap();
        assert!(
            behind.sweep < TAU && behind.sweep > TAU - 1e-4,
            "{}",
            behind.sweep
        );
    }

    #[test]
    fn malformed_arcs_are_refused() {
        let s = [10.0, 0.0];
        let refused = |e: [f64; 2], c: Centre| plan(s, e, c, false).unwrap_err();
        assert!(refused([0.0, 10.0], Centre::Radius(0.0)).contains("not a radius"));
        assert!(refused([0.0, 10.0], Centre::Radius(f64::NAN)).contains("not a radius"));
        assert!(refused(s, Centre::Radius(5.0)).contains("full circle needs I/J"));
        assert!(refused([30.0, 0.0], Centre::Radius(9.9)).contains("too small"));
        assert!(refused([0.0, 10.0], Centre::Offset(0.0, 0.0)).contains("zero radius"));
        assert!(refused([0.0, 10.0], Centre::Offset(-10.0, 10.0)).contains("zero radius"));
        assert!(refused([0.0, 10.2], Centre::Offset(-10.0, 0.0)).contains("not on the circle"));
        assert!(refused([0.0, 10.0], Centre::Offset(f64::MAX, f64::MAX)).contains("finite"));
        assert!(refused([0.0, 10.0], Centre::Radius(f64::INFINITY)).contains("not a radius"));
        assert!(refused([0.0, 10.0], Centre::Offset(f64::NAN, 0.0)).contains("not a centre"));
        assert!(refused([0.0, f64::INFINITY], Centre::Radius(5.0)).contains("finite"));
        assert!(refused([f64::NAN, 1.0], Centre::Offset(1.0, 0.0)).contains("finite"));
        assert!(refused([1e300, 0.0], Centre::Offset(-1e308, 1e308)).contains("finite"));
    }
}
