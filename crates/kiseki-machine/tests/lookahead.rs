// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lookahead planning and segment generation, without devices: junction
//! speeds, pass invariants (property tests), and exactness of the sampled
//! per-motor trajectories on the wire grid.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_machine::lookahead::*;
use kiseki_machine::trajectory::*;
use kiseki_motion_eval::{ONE, Segment, end_state, ends_at_rest, state_after};
use proptest::prelude::*;

/// Axis limits: velocity and acceleration of x, y, z, e.
const VMAX: [f64; 4] = [300.0, 300.0, 15.0, 50.0];
const AMAX: [f64; 4] = [3000.0, 3000.0, 200.0, 5000.0];
const TOOL_V: f64 = 300.0;
const TOOL_A: f64 = 3000.0;
/// CoreXY rows (A, B, Z) and the extruder, mm of motor travel per mm.
const ROWS: [[f64; 4]; 4] = [
    [1.0, 1.0, 0.0, 0.0],
    [1.0, -1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];
const SPM: [f64; 4] = [80.0, 80.0, 400.0, 400.0];
/// Motor speed limit, mm of motor travel per second (step-rate limit).
const MOTOR_V: [f64; 4] = [1500.0, 1500.0, 400.0, 30.0];

/// A move with the limits the machine would give it.
fn spec(a: [f64; 4], b: [f64; 4], feed: f64) -> Option<MoveSpec> {
    let mut m = MoveSpec::line(a, b, 1.0, 1.0)?;
    let only = m.extrude_only();
    let (mut v, mut acc) = (feed, f64::INFINITY);
    if !only {
        v = v.min(TOOL_V);
        acc = acc.min(TOOL_A);
    }
    for i in 0..4 {
        let s = m.dir[i].abs();
        if s > 1e-12 {
            v = v.min(VMAX[i] / s);
            acc = acc.min(AMAX[i] / s);
        }
    }
    for (r, mv) in ROWS.iter().zip(MOTOR_V) {
        let s = (0..4).map(|j| r[j] * m.dir[j]).sum::<f64>().abs();
        if s > 1e-12 {
            v = v.min(mv / s);
        }
    }
    m.v_max = v;
    m.accel = acc;
    Some(m)
}

fn chain(pts: &[[f64; 4]], feed: f64, c: &Cornering) -> Vec<MoveSpec> {
    let mut out: Vec<MoveSpec> = Vec::new();
    for w in pts.windows(2) {
        if let Some(mut m) = spec(w[0], w[1], feed) {
            m.v_junction = out.last().map_or(0.0, |p| junction_speed(p, &m, c));
            out.push(m);
        }
    }
    out
}

fn total_time(ms: &[MoveSpec], sp: &[Speeds]) -> f64 {
    ms.iter()
        .zip(sp)
        .map(|(m, s)| Trapezoid::new(m.length, s.entry, s.exit, m.v_max, m.accel).duration())
        .sum()
}

#[test]
fn junction_speed_follows_the_circular_arc_model() {
    let c = Cornering::from_square_corner(5.0, 3000.0, 1.0);
    let base = spec([0.0, 0.0, 1.0, 0.0], [10.0, 0.0, 1.0, 0.0], 300.0).unwrap();
    let mut last = f64::INFINITY;
    for deg in [1.0f64, 5.0, 20.0, 45.0, 90.0, 120.0, 150.0, 179.0] {
        let t = deg.to_radians();
        let b = spec(
            [10.0, 0.0, 1.0, 0.0],
            [10.0 + 10.0 * t.cos(), 10.0 * t.sin(), 1.0, 0.0],
            300.0,
        )
        .unwrap();
        let v = junction_speed(&base, &b, &c);
        // Closed form: R = δ s / (1 - s), s = cos(φ/2), v = sqrt(a R).
        let s = (t / 2.0).cos();
        let r = c.deviation * s / (1.0 - s);
        let want = (base.accel.min(b.accel) * r)
            .sqrt()
            .min(base.v_max.min(b.v_max));
        assert!(
            (v - want).abs() < 1e-9 * want.max(1.0),
            "{deg}°: {v} vs {want}"
        );
        assert!(v <= last + 1e-12, "monotonic in the angle");
        last = v;
        println!("deflection {deg:5.1}°: junction {v:8.3} mm/s");
    }
    // 90° at the configured accel: exactly the square-corner speed.
    let b = spec([10.0, 0.0, 1.0, 0.0], [10.0, 10.0, 1.0, 0.0], 300.0).unwrap();
    assert!((junction_speed(&base, &b, &c) - 5.0).abs() < 1e-9);
    // Extruder speed step limit: travel into an extruding move.
    let ex = spec([10.0, 0.0, 1.0, 0.0], [20.0, 0.0, 1.0, 0.5], 300.0).unwrap();
    let v = junction_speed(&base, &ex, &c);
    assert!((v * ex.dir[3] - 1.0).abs() < 1e-9, "{v}: E jumps by 1 mm/s");
    // A retraction (extrude-only) is always a stop.
    let r = spec([10.0, 0.0, 1.0, 0.0], [10.0, 0.0, 1.0, -1.0], 40.0).unwrap();
    assert!(r.extrude_only());
    assert_eq!(junction_speed(&base, &r, &c), 0.0);
}

fn path() -> impl Strategy<Value = (Vec<[f64; 4]>, f64)> {
    (
        prop::collection::vec(
            (
                0.0..300.0f64,
                0.0..300.0f64,
                prop::bool::weighted(0.1),
                prop::bool::weighted(0.2),
                0.02..5.0f64,
            ),
            2..40,
        ),
        5.0..400.0f64,
    )
        .prop_map(|(raw, feed)| {
            let mut p = [150.0, 150.0, 1.0, 0.0];
            let mut out = vec![p];
            for (x, y, zhop, small, frac) in raw {
                if small {
                    // A short chord near the last point (slicer arcs).
                    p[0] = (p[0] + frac * 0.2).min(300.0);
                    p[1] = (p[1] + frac * 0.1).min(300.0);
                } else {
                    p[0] = x;
                    p[1] = y;
                }
                if zhop {
                    p[2] += 0.4;
                }
                p[3] += 0.03 * frac;
                out.push(p);
            }
            (out, feed)
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn passes_respect_every_limit_and_keep_the_path((pts, feed) in path()) {
        let c = Cornering::from_square_corner(5.0, TOOL_A, 1.0);
        let ms = chain(&pts, feed, &c);
        prop_assume!(!ms.is_empty());
        let sp = plan(&ms, 0.0);
        prop_assert_eq!(sp[0].entry, 0.0);
        prop_assert_eq!(sp.last().unwrap().exit, 0.0);
        let mut t = 0.0;
        let mut prev_end: Option<[f64; 4]> = None;
        for (i, (m, s)) in ms.iter().zip(&sp).enumerate() {
            if i + 1 < sp.len() {
                prop_assert_eq!(s.exit, sp[i + 1].entry, "speeds continuous");
            }
            prop_assert!(s.entry <= m.v_junction + 1e-9 && s.entry <= m.v_max + 1e-9);
            prop_assert!(
                (s.entry * s.entry - s.exit * s.exit).abs() <= 2.0 * m.accel * m.length * (1.0 + 1e-9) + 1e-12,
                "reachable within the move"
            );
            let tr = Trapezoid::new(m.length, s.entry, s.exit, m.v_max, m.accel);
            prop_assert!(tr.vp <= m.v_max * (1.0 + 1e-12) + 1e-12);
            prop_assert!(tr.accel <= m.accel * (1.0 + 1e-9));
            let ps = pieces(m, &tr, t);
            // Geometry: pieces continue each other and end at the move's end.
            let first = ps.first().unwrap();
            let p0 = first.pose_at(first.t0);
            for j in 0..4 {
                prop_assert!((p0[j] - m.start[j]).abs() < 1e-9);
                if let Some(pe) = prev_end {
                    prop_assert!((pe[j] - p0[j]).abs() < 1e-9);
                }
            }
            for p in &ps {
                // Per-axis and per-motor velocity and acceleration.
                let vmax = p.v.max(p.v + p.a * p.duration).max(0.0);
                for j in 0..4 {
                    prop_assert!(vmax * m.dir[j].abs() <= VMAX[j] * (1.0 + 1e-9) + 1e-9,
                        "axis {j} speed {}", vmax * m.dir[j].abs());
                    prop_assert!(p.a.abs() * m.dir[j].abs() <= AMAX[j] * (1.0 + 1e-6) + 1e-9,
                        "axis {j} accel");
                }
                for (r, mv) in ROWS.iter().zip(MOTOR_V) {
                    let s = (0..4).map(|j| r[j] * m.dir[j]).sum::<f64>().abs();
                    prop_assert!(vmax * s <= mv * (1.0 + 1e-9) + 1e-9, "motor speed");
                }
            }
            let last = ps.last().unwrap();
            let pe = last.pose_at(last.t1());
            for j in 0..4 {
                prop_assert!((pe[j] - m.end[j]).abs() < 1e-6, "ends at the move's end: {pe:?} {:?}", m.end);
            }
            prev_end = Some(pe);
            t += tr.duration();
        }
        // Total time: never slower than stopping at every corner, never
        // faster than cruising every move at its own limit.
        let mut stop = ms.clone();
        for m in &mut stop {
            m.v_junction = 0.0;
        }
        let t_stop = total_time(&stop, &plan(&stop, 0.0));
        let t_lower: f64 = ms.iter().map(|m| m.length / m.v_max).sum();
        prop_assert!(t <= t_stop * (1.0 + 1e-9) + 1e-12, "{t} vs stop-at-corners {t_stop}");
        prop_assert!(t >= t_lower * (1.0 - 1e-9), "{t} vs bound {t_lower}");
    }

    #[test]
    fn appending_moves_keeps_a_committed_prefix_feasible((pts, feed) in path(), cut in 1usize..20) {
        // Commit the first `cut` moves under the plan of a shorter window,
        // then plan the rest of a longer window from the committed exit:
        // it must still reach rest within the limits.
        let c = Cornering::from_square_corner(5.0, TOOL_A, 1.0);
        let ms = chain(&pts, feed, &c);
        prop_assume!(ms.len() > cut + 1);
        let short = &ms[..(cut + 1).min(ms.len())];
        let sp = plan(short, 0.0);
        let exit = sp[cut - 1].exit;
        let rest = plan(&ms[cut..], exit);
        prop_assert_eq!(rest[0].entry, exit);
        // Reach: the first remaining move can go from `exit` to its exit.
        let m = &ms[cut];
        prop_assert!((rest[0].entry.powi(2) - rest[0].exit.powi(2)).abs()
            <= 2.0 * m.accel * m.length * (1.0 + 1e-9) + 1e-9);
        prop_assert_eq!(rest.last().unwrap().exit, 0.0);
        // And the backward limit of the longer window admits the exit.
        let full = plan(&ms, 0.0);
        prop_assert!(exit <= full[cut].entry + 1e-9, "{exit} vs {}", full[cut].entry);
    }
}

/// Every sample of every motor of a planned polyline, generated on a
/// 20 kHz grid, against the ideal continuous trajectory.
#[test]
fn sampled_segments_follow_the_ideal_trajectory() {
    let c = Cornering::from_square_corner(5.0, TOOL_A, 1.0);
    let mut pts = vec![[150.0, 150.0, 1.0, 0.0]];
    // A circle of small chords, a sharp corner, a Z hop and a retraction.
    for i in 1..=120 {
        let a = 2.0 * std::f64::consts::PI * f64::from(i) / 120.0;
        let e = 0.02 * f64::from(i);
        pts.push([
            150.0 + 20.0 * (a.cos() - 1.0) + 20.0,
            150.0 + 20.0 * a.sin(),
            1.0,
            e,
        ]);
    }
    // A small circle of 0.2 mm chords (dense: about 1 ms per chord).
    let l = *pts.last().unwrap();
    for i in 1..=63 {
        let a = 2.0 * std::f64::consts::PI * f64::from(i) / 63.0;
        pts.push([
            l[0] + 2.0 * (1.0 - a.cos()),
            l[1] + 2.0 * a.sin(),
            1.0,
            l[3] + 0.006 * f64::from(i),
        ]);
    }
    let l = *pts.last().unwrap();
    pts.push([l[0] + 30.0, l[1], 1.0, l[3] + 1.0]);
    pts.push([l[0] + 30.0, l[1], 1.0, l[3] + 0.2]); // retract
    pts.push([l[0] + 30.0, l[1], 1.4, l[3] + 0.2]); // hop
    pts.push([l[0] + 30.0, l[1] + 40.0, 1.4, l[3] + 0.2]); // travel
    let ms = chain(&pts, 200.0, &c);
    let sp = plan(&ms, 0.0);
    let mut all = Vec::new();
    let mut t = 0.0;
    for (m, s) in ms.iter().zip(&sp) {
        let tr = Trapezoid::new(m.length, s.entry, s.exit, m.v_max, m.accel);
        all.extend(pieces(m, &tr, t));
        t += tr.duration();
    }
    let period = 1.0 / 20_000.0 * (1.0 + 87e-6); // a drifting device clock
    let grid0 = SampleGrid {
        t_ref: -0.000_013,
        k_ref: 1,
        period,
    };
    let mut counts = Vec::new();
    for (fit, tol) in [FitOptions::LEGACY, FitOptions::DEFAULT]
        .into_iter()
        .flat_map(|f| [0.0, 0.1, 0.25].map(|t| (f, t)))
    {
        let maps: Vec<MotorMap> = (0..4)
            .map(|i| MotorMap {
                c: [0, 1, 2, 3].map(|j| ROWS[i][j] * SPM[i]),
                base: 0.5 + 1000.0 * i as f64,
            })
            .collect();
        let start: Vec<i128> = maps.iter().map(|m| m.target(pts[0])).collect();
        let mut dg = DeviceGen {
            next_k: 1,
            motors: maps
                .iter()
                .zip(&start)
                .enumerate()
                .map(|(i, (m, &s))| {
                    let mut g = MotorGen::new(*m, s, tol, 1 << 24, 120.0);
                    g.fit = fit;
                    (i, g)
                })
                .collect(),
        };
        let end = *pts.last().unwrap();
        let targets: Vec<i128> = maps.iter().map(|m| m.target(end)).collect();
        for (i, p) in all.iter().enumerate() {
            let last = i + 1 == all.len();
            dg.add(p, &grid0, last.then_some(&targets[..])).unwrap();
            if i % 50 == 49 {
                dg.close_all().unwrap();
            }
        }
        let mut worst = 0.0f64;
        let mut worst_last = 0.0f64;
        let mut segs = 0;
        for (mi, (_, g)) in dg.motors.iter().enumerate() {
            let mut pos = start[mi];
            let mut k = 1u64;
            let mut last_end = None;
            for (si, w) in g.out.iter().enumerate() {
                let is_last = si + 1 == g.out.len();
                let s = Segment {
                    duration: w.duration,
                    d1: w.d1,
                    d2: w.d2,
                    d3: w.d3,
                };
                for j in 1..=w.duration {
                    let p = state_after(pos, &s, j).unwrap().position;
                    let tk = grid0.t(k + u64::from(j) - 1);
                    let piece = all
                        .iter()
                        .find(|p| tk < p.t1())
                        .unwrap_or(all.last().unwrap());
                    let ideal = maps[mi].at(piece.pose_at(tk.min(piece.t1())));
                    let err = (raw_f64(p) - ideal).abs();
                    if is_last {
                        worst_last = worst_last.max(err);
                    } else {
                        worst = worst.max(err);
                    }
                }
                let e = end_state(pos, &s).unwrap();
                pos = e.position;
                k += u64::from(w.duration);
                last_end = Some(e);
                segs += 1;
            }
            let e = last_end.unwrap();
            assert!(ends_at_rest(&e), "motor {mi} ends at rest");
            assert_eq!(
                pos >> 55,
                targets[mi] >> 55,
                "motor {mi} ends on its target"
            );
            assert_eq!(pos, g.tail);
            let _ = ONE;
        }
        let cubics: u64 = dg.motors.iter().map(|(_, g)| g.cubics).sum();
        println!(
            "{fit:?} tolerance {tol}: {} pieces -> {segs} segments ({cubics} cubic) over 4 motors; worst |sample - ideal| {worst:.2e} µstep (final rest segment {worst_last:.3})",
            all.len()
        );
        // Every segment but the last follows the ideal within the merge
        // tolerance (twice: the extension test plus the anchoring) and the
        // rounding / boundary terms (module docs, about 1e-4).
        assert!(worst <= tol + KINK_TOLERANCE + 1e-3, "worst {worst}");
        // The final one lands on the middle of the target microstep, at
        // most half a microstep from the ideal end.
        assert!(
            worst_last <= 0.5 + 2.0 * tol + KINK_TOLERANCE + 1e-3,
            "final {worst_last}"
        );
        let kinks: u64 = dg.motors.iter().map(|(_, g)| g.kinks).sum();
        println!("  1-sample corner segments: {kinks}");
        counts.push((fit, tol, segs, kinks, cubics));
    }
    // The default fit: never more segments than before, fewer once there
    // is a tolerance (corners and dense stretches fitted); at tolerance 0
    // this job gets no cubic and the same corners (the stream is not
    // bit-identical to LEGACY in general, only the bound is the same).
    for &(fit, tol, segs, kinks, cubics) in &counts {
        if fit != FitOptions::DEFAULT {
            continue;
        }
        let (_, _, old, old_kinks, _) = counts
            .iter()
            .find(|c| c.0 == FitOptions::LEGACY && c.1 == tol)
            .copied()
            .unwrap();
        assert!(segs <= old, "tolerance {tol}: {segs} vs {old}");
        if tol > 0.0 {
            assert!(segs < old, "tolerance {tol}: {segs} vs {old}");
            assert!(kinks < old_kinks, "tolerance {tol}: kinks {kinks}");
            assert!(cubics > 0, "tolerance {tol}: no cubic");
        }
    }
}
