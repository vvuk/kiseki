// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A trapezoid in toolhead space maps exactly onto order-2 wire segments
//! per motor for cartesian and CoreXY: the evaluated (bit-exact, shared
//! evaluator) motor positions equal the ideal discrete trapezoid at every
//! sample, up to the wire's coefficient rounding, which stays inside the
//! `docs/motion.md` bound.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::{Drives, KinematicsKind, Role};
use kiseki_host::motion::Mirror;
use kiseki_machine::kinematics::{Kinematics, KinematicsModel};
use kiseki_machine::planner::{Phases, motor_segments, plan, rounding_bound};
use kiseki_motion_eval::{END_D1_TOLERANCE, ONE, Segment, end_state, ends_at_rest};

fn kin(kind: KinematicsKind) -> Kinematics {
    Kinematics::from_roles(
        kind,
        Role::of(kind)
            .iter()
            .copied()
            .chain([Role::Z])
            .map(Drives::Axis),
    )
    .unwrap()
}

/// Returns (worst error, worst bound) in microsteps over all samples.
fn check_move(
    k: &Kinematics,
    p0: [f64; 3],
    p1: [f64; 3],
    feed: f64,
    accel: f64,
    f: f64,
    spm: [f64; 4],
) -> (f64, f64) {
    let d: Vec<f64> = (0..3).map(|i| p1[i] - p0[i]).collect();
    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let prof = plan(dist, feed, accel).unwrap();
    let ph = Phases::new(&prof, f).unwrap();
    // The discrete profile respects the limits.
    let peak = ph.peak() * dist * f;
    assert!(
        peak <= prof.peak * (1.0 + 1e-9),
        "peak {peak} > {}",
        prof.peak
    );
    assert!(ph.peak() / f64::from(ph.n1) * dist * f * f <= accel * (1.0 + 1e-9));
    let m0 = k.motors_from_toolhead(p0, None).unwrap();
    let m1 = k.motors_from_toolhead(p1, None).unwrap();
    let (mut worst, mut worst_bound) = (0.0f64, 0.0f64);
    let mut motor_paths = Vec::new();
    for i in 0..k.motors() {
        // Integer microstep targets, aimed at the middle of the step.
        let start = (m0[i] * spm[i]).round() as i128 * i128::from(ONE);
        let target = (m1[i] * spm[i]).round() as i128 * i128::from(ONE) + i128::from(ONE / 2);
        let delta = (target - start) as f64 / ONE as f64;
        let segs = motor_segments(delta, &ph, 120.0, kiseki_motion_eval::MAX_DURATION).unwrap();
        assert!(segs.len() <= 3, "{} segments", segs.len());
        assert!(segs.iter().all(|s| s.d3 == 0), "order <= 2");
        let mut mirror = Mirror::new(start);
        for s in &segs {
            mirror.push(s).unwrap();
        }
        // Ends at rest, inside the device's tolerance.
        let mut pos = start;
        let mut last = None;
        for s in &segs {
            let e = end_state(
                pos,
                &Segment {
                    duration: s.duration,
                    d1: s.d1,
                    d2: s.d2,
                    d3: s.d3,
                },
            )
            .unwrap();
            pos = e.position;
            last = Some(e);
        }
        let last = last.unwrap();
        assert!(
            ends_at_rest(&last),
            "residual {} > {END_D1_TOLERANCE}",
            last.d1
        );
        let bound = rounding_bound(&segs);
        worst_bound = worst_bound.max(bound);
        let mut path = Vec::new();
        for kk in 0..=ph.total() {
            let ideal = start as f64 / ONE as f64 + delta * ph.sigma(kk);
            let got = mirror.position_at(kk).unwrap() as f64 / ONE as f64;
            let err = (got - ideal).abs();
            assert!(
                err <= bound + 1e-9,
                "motor {i} sample {kk}: error {err} > bound {bound}"
            );
            worst = worst.max(err);
            path.push(got / spm[i]);
        }
        // Lands on the target microstep.
        assert_eq!(mirror.end_position() >> 55, target >> 55);
        motor_paths.push(path);
    }
    // The toolhead follows the straight line p0 -> p1 with the profile:
    // forward kinematics of the evaluated motor paths, within the
    // microstep quantisation of the endpoints.
    for kk in (0..=ph.total()).step_by(97) {
        let m: Vec<f64> = motor_paths.iter().map(|p| p[kk as usize]).collect();
        let p = k.toolhead_from_motors(&m).unwrap();
        let s = ph.sigma(kk);
        for i in 0..3 {
            let want = p0[i] + (p1[i] - p0[i]) * s;
            assert!(
                (p[i] - want).abs() <= 1.5 / spm[0].min(spm[2]),
                "axis {i} at {kk}: {} vs {want}",
                p[i]
            );
        }
    }
    (worst, worst_bound)
}

#[test]
fn trapezoids_map_exactly_cartesian_and_corexy() {
    let spm = [80.0, 80.0, 400.0, 400.0];
    let moves = [
        ([0.0, 0.0, 0.0], [100.0, 0.0, 0.0], 200.0, 3000.0),
        ([10.0, 10.0, 1.0], [150.0, 60.0, 5.0], 300.0, 5000.0),
        ([0.0, 0.0, 0.0], [0.3, 0.1, 0.0], 100.0, 2000.0), // triangle
        ([50.0, 50.0, 0.0], [50.0, 50.0, 12.0], 15.0, 200.0), // Z only
        ([0.0, 300.0, 0.0], [300.0, 0.0, 0.0], 250.0, 1000.0), // CoreXY: B only
    ];
    for kind in [KinematicsKind::Cartesian, KinematicsKind::CoreXy] {
        let k = kin(kind);
        let mut worst = (0.0f64, 0.0f64);
        for &(p0, p1, v, a) in &moves {
            for f in [20_000.0, 10_000.0, 5_000.0 * (1.0 + 75e-6)] {
                let w = check_move(&k, p0, p1, v, a, f, spm);
                worst = (worst.0.max(w.0), worst.1.max(w.1));
            }
        }
        println!(
            "{kind:?}: worst segment fit error {:.3e} usteps (bound {:.3e})",
            worst.0, worst.1
        );
        assert!(worst.0 < 1e-3);
    }
}

#[test]
fn wire_limit_is_refused() {
    let ph = Phases {
        n1: 1,
        nc: 0,
        n3: 1,
    };
    assert!(motor_segments(300.0, &ph, 127.0, 1000).is_err());
    assert!(motor_segments(200.0, &ph, 127.0, 1000).is_ok());
}
