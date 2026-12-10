// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The [`KinematicsModel`] contract, written once over `K:
//! KinematicsModel` (`docs/kinematics-trait-proposal.md` section 8) and
//! run for the linear kinematics of the repo's cartesian, CoreXY 3-Z and
//! CoreXY 4-Z configs and an explicit cartesian with two Z motors, both
//! through the [`Kinematics`] enum and on its [`Linear`] variant directly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_config::kinematics::{
    HomeKind, Kinematics, KinematicsModel, Linear, LinearMap, NEEDS_FITTED_SEGMENTS, Point, Share,
    Unreachable, exact_map, motors_homing_refusal, per_axis_homing_shares,
};
use kiseki_config::*;
use std::path::Path;

fn config(path: &str) -> PrinterConfig {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    PrinterConfig::load(
        root.join(path),
        &LoadOptions {
            board_dirs: vec![root.join("configs/boards")],
            ..Default::default()
        },
    )
    .unwrap()
}

const POINTS: [Point; 5] = [
    [0.0, 0.0, 0.0],
    [10.0, 20.0, 5.0],
    [117.5, 117.5, 2.5],
    [-3.25, 299.875, 0.2],
    [123.456_789, 98.765_432_1, 1.234_567_8],
];

const DIRS: [[f64; 3]; 5] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [0.6, -0.8, 0.0],
    [0.48, 0.6, 0.64],
];

/// What every implementation must satisfy, plus what the linear ones add
/// (constant shares equal to the rows, exact segments).
fn contract<K: KinematicsModel>(name: &str, k: &K, kind: KinematicsKind) {
    assert_eq!(k.kind(), kind, "{name}");
    let n = k.motors();
    assert!(n >= 3, "{name}");
    // Linear: the map is there, and its rows are the reference below.
    let map = k.linear().expect("linear kinematics");
    assert_eq!(map.motors(), n, "{name}");

    // The maps round-trip (least squares, the motors agreeing).
    for p in POINTS {
        let m = k.motors_from_toolhead(p, None).unwrap();
        assert_eq!(m.len(), n, "{name}");
        // `near` does not change a linear map, whatever it holds.
        let far: Vec<f64> = m.iter().map(|v| v + 1000.0).collect();
        assert_ne!(far, m, "{name}");
        assert_eq!(k.motors_from_toolhead(p, Some(&far)).unwrap(), m, "{name}");
        assert_eq!(
            k.motors_from_toolhead(p, Some(&[1.0])).unwrap(),
            m,
            "{name}"
        );
        assert_eq!(k.motors_from_toolhead(p, Some(&m)).unwrap(), m, "{name}");
        let back = k.toolhead_from_motors(&m).unwrap();
        for a in 0..3 {
            assert!(
                (back[a] - p[a]).abs() <= 1e-9 * (1.0 + p[a].abs()),
                "{name}: {p:?} -> {m:?} -> {back:?}"
            );
        }
        assert!(k.check_move([0.0; 3], p).is_ok(), "{name}");
        assert_eq!(k.split([0.0; 3], p), vec![1.0], "{name}");
    }

    for axis in Axis::ALL {
        let ai = axis.index();
        // `axis_motors` is the rows' non-zero pattern, ascending.
        let want: Vec<usize> = (0..n).filter(|&i| map.row(i)[ai] != 0.0).collect();
        assert_eq!(k.axis_motors(axis), want.as_slice(), "{name} {axis:?}");
        assert_eq!(k.homing(axis), HomeKind::PerAxis, "{name}");
        for i in 0..n {
            let r = map.row(i);
            // `motor_axes` agrees with the rows (both linear kinds).
            assert_eq!(k.motor_axes(i)[ai], r[ai] != 0.0, "{name} motor {i}");
            assert_eq!(
                k.motor_axes(i)[ai],
                k.axis_motors(axis).contains(&i),
                "{name}"
            );
            assert_eq!(
                k.const_share(i, axis).map(f64::to_bits),
                Some(r[ai].to_bits()),
                "{name} motor {i} {axis:?}"
            );
            assert_eq!(
                k.worst_axis_share(i, axis).to_bits(),
                r[ai].abs().to_bits(),
                "{name}"
            );
        }
    }

    // Conventions: a wrong-length motor slice has no toolhead.
    let ok = vec![0.0; n];
    assert!(k.toolhead_from_motors(&ok).is_some(), "{name}");
    assert_eq!(k.toolhead_from_motors(&[]), None, "{name}");
    assert_eq!(k.toolhead_from_motors(&ok[1..]), None, "{name}");
    let long = vec![0.0; n + 1];
    assert_eq!(k.toolhead_from_motors(&long), None, "{name}");
    // An index past the motors answers as for a motor nothing moves.
    for i in [n, n + 5, usize::MAX] {
        assert_eq!(k.motor_axes(i), [false; 3], "{name} {i}");
        for axis in Axis::ALL {
            assert_eq!(
                k.const_share(i, axis).map(f64::to_bits),
                Some(0.0f64.to_bits()),
                "{name} {i}"
            );
            assert_eq!(k.worst_axis_share(i, axis).to_bits(), 0.0f64.to_bits());
        }
        for p in POINTS {
            assert_eq!(k.jacobian(i, p), [0.0; 3], "{name} {i}");
            let s = k.share_along(i, p, DIRS[4], 10.0);
            assert_eq!((s.lo, s.hi, s.curv), (0.0, 0.0, 0.0), "{name} {i}");
        }
    }
    // `len == 0` gives the rate at `from`; `lo <= hi`.
    for i in 0..n {
        for u in DIRS {
            let s0 = k.share_along(i, POINTS[1], u, 0.0);
            let s1 = k.share_along(i, POINTS[1], u, 10.0);
            assert_eq!(s0, s1, "{name}");
            assert!(s0.lo <= s0.hi, "{name}");
        }
    }
    // `u` is dp/ds, `|u| <= 1`: shorter than unit (the path also counts
    // the extruder) scales `lo`, `hi` by `c` and `curv` by `c²` over the
    // same points; a zero `u` (no toolhead motion) gives a zero share.
    for i in 0..n {
        for p in POINTS {
            let z = k.share_along(i, p, [0.0; 3], 10.0);
            assert_eq!((z.lo, z.hi, z.curv), (0.0, 0.0, 0.0), "{name} {i}");
            for u in DIRS {
                let c = 0.6;
                let s = k.share_along(i, p, u, 10.0);
                let sc = k.share_along(i, p, u.map(|x| c * x), 10.0 / c);
                let near = |a: f64, b: f64| (a - b).abs() <= 1e-12 * (1.0 + b.abs());
                assert!(near(sc.lo, c * s.lo), "{name} {i} {u:?}");
                assert!(near(sc.hi, c * s.hi), "{name} {i} {u:?}");
                assert!(near(sc.curv, c * c * s.curv), "{name} {i} {u:?}");
                assert!(sc.lo <= sc.hi, "{name}");
            }
        }
    }
    // `split`: strictly increasing, in (0, 1], ending at 1.0.
    let f = k.split([1.0, 2.0, 3.0], [100.0, 90.0, 5.0]);
    assert_eq!(f.last().copied(), Some(1.0), "{name}");
    assert!(f.windows(2).all(|w| w[0] < w[1]) && f[0] > 0.0, "{name}");

    for i in 0..n {
        let r = map.row(i);
        for p in POINTS {
            // The Jacobian row is the row, everywhere.
            assert_eq!(k.jacobian(i, p).map(f64::to_bits), r.map(f64::to_bits));
            // And matches finite differences of the forward map.
            for (a, &ra) in r.iter().enumerate() {
                let mut q = p;
                q[a] += 1.0;
                let d = k.motors_from_toolhead(q, None).unwrap()[i]
                    - k.motors_from_toolhead(p, None).unwrap()[i];
                assert!((d - ra).abs() < 1e-9, "{name} motor {i} axis {a}");
            }
            for u in DIRS.into_iter().chain([DIRS[4].map(|x| 0.6 * x), [0.0; 3]]) {
                // `lo = hi = row · u` in the limit code's summation order,
                // bit for bit; no curvature.
                let s = k.share_along(i, p, u, 10.0);
                let dot = r[0] * u[0] + r[1] * u[1] + r[2] * u[2];
                assert_eq!(s.lo.to_bits(), dot.to_bits(), "{name}");
                assert_eq!(s.hi.to_bits(), dot.to_bits(), "{name}");
                assert_eq!(s.curv.to_bits(), 0.0f64.to_bits(), "{name}");
            }
        }
    }
}

/// Runs the contract through the enum and on the variant, and checks that
/// the enum delegates (both give the same answers).
fn both(name: &str, k: &Kinematics, kind: KinematicsKind) {
    contract(name, k, kind);
    let Kinematics::Linear(l) = k;
    contract::<Linear>(name, l, kind);
    assert_eq!(k.linear(), l.linear());
    for a in Axis::ALL {
        assert_eq!(k.axis_motors(a), l.axis_motors(a));
    }
}

#[test]
fn cartesian_from_config() {
    let cfg = config("configs/printers/ender3-skr-mini-test-fixture.kdl");
    let k = Kinematics::from_config(&cfg).unwrap();
    assert_eq!(k.motors(), cfg.steppers.len());
    both("ender3", &k, KinematicsKind::Cartesian);
    // The extruder stepper: no axis moves it, it determines none.
    let e = cfg.steppers.iter().position(|s| s.role == Role::E).unwrap();
    assert_eq!(k.motor_axes(e), [false; 3]);
    assert_eq!(k.jacobian(e, [1.0, 2.0, 3.0]), [0.0; 3]);
}

#[test]
fn corexy_three_z_from_config() {
    let cfg = config("configs/printers/trident-manta-ebb36.kdl");
    let k = Kinematics::from_config(&cfg).unwrap();
    both("trident", &k, KinematicsKind::CoreXy);
    assert_eq!(k.axis_motors(Axis::X), k.axis_motors(Axis::Y));
    assert_eq!(k.axis_motors(Axis::Z).len(), 3);
}

#[test]
fn corexy_four_z_from_config() {
    let cfg = config("configs/sim/corexy-4z-ebb36.kdl");
    let k = Kinematics::from_config(&cfg).unwrap();
    both("corexy4z", &k, KinematicsKind::CoreXy);
    assert_eq!(k.axis_motors(Axis::Z).len(), 4);
}

#[test]
fn cartesian_two_z_explicit_rows() {
    let k = Kinematics::new(
        KinematicsKind::Cartesian,
        vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
        ],
    )
    .unwrap();
    both("cartesian2z", &k, KinematicsKind::Cartesian);
    // Z motors that disagree: the least-squares toolhead is their mean.
    let p = k.toolhead_from_motors(&[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert_eq!(p, [1.0, 2.0, 3.5]);
}

/// A kinematics without exact segments: a linear one that does not say so
/// (`linear()` is `None`), standing in for the first non-linear variant.
/// `varying`: an axis along which no motor has a constant share (as a
/// polar printer's X); `motors`: an axis it homes in motor space.
struct Fitted(Linear, Option<Axis>, Option<Axis>);

impl KinematicsModel for Fitted {
    fn kind(&self) -> KinematicsKind {
        self.0.kind()
    }
    fn motors(&self) -> usize {
        self.0.motors()
    }
    fn axis_motors(&self, axis: Axis) -> &[usize] {
        self.0.axis_motors(axis)
    }
    fn motor_axes(&self, i: usize) -> [bool; 3] {
        self.0.motor_axes(i)
    }
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64> {
        if self.1 == Some(axis) {
            return None;
        }
        self.0.const_share(i, axis)
    }
    fn motors_from_toolhead(
        &self,
        p: Point,
        near: Option<&[f64]>,
    ) -> Result<Vec<f64>, Unreachable> {
        self.0.motors_from_toolhead(p, near)
    }
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point> {
        self.0.toolhead_from_motors(m)
    }
    fn jacobian(&self, i: usize, p: Point) -> [f64; 3] {
        self.0.jacobian(i, p)
    }
    fn share_along(&self, i: usize, from: Point, u: [f64; 3], len: f64) -> Share {
        self.0.share_along(i, from, u, len)
    }
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64 {
        self.0.worst_axis_share(i, axis)
    }
    fn linear(&self) -> Option<&LinearMap> {
        None
    }
    fn homing(&self, axis: Axis) -> HomeKind {
        if self.2 == Some(axis) {
            return HomeKind::Motors {
                motors: self.0.axis_motors(axis).to_vec(),
                axes: [true; 3],
            };
        }
        self.0.homing(axis)
    }
    fn check_move(&self, from: Point, to: Point) -> Result<(), Unreachable> {
        self.0.check_move(from, to)
    }
    fn split(&self, from: Point, to: Point) -> Vec<f64> {
        self.0.split(from, to)
    }
}

/// Config validation's check (`exact_map`): a kinematics without exact
/// segments is refused with the fitted-segments text; the linear ones pass
/// and give their own map.
#[test]
fn validation_refuses_a_kinematics_that_needs_fitted_segments() {
    let cfg = config("configs/printers/trident-manta-ebb36.kdl");
    let k = Kinematics::from_config(&cfg).unwrap();
    assert_eq!(exact_map(&k), Ok(k.linear().unwrap()));
    let Kinematics::Linear(l) = k;
    let f = Fitted(l, None, None);
    assert_eq!(exact_map(&f), Err(NEEDS_FITTED_SEGMENTS.to_string()));
    assert_eq!(
        NEEDS_FITTED_SEGMENTS,
        "this kinematics needs fitted segments, which this version does not have"
    );
}

/// The constant-share check config validation runs for every axis with
/// `homing` (proposal 5.3): the linear kinds pass on every axis; a
/// `PerAxis` axis with a motor lacking a constant share is refused with
/// the motor's name; a `Motors` axis is not asked (its homing is refused
/// when asked for, [`motors_homing_refusal`]).
#[test]
fn per_axis_homing_needs_a_constant_share_for_every_motor() {
    let cfg = config("configs/printers/trident-manta-ebb36.kdl");
    let name = |i: usize| cfg.steppers[i].name.clone();
    let k = Kinematics::from_config(&cfg).unwrap();
    for a in Axis::ALL {
        assert_eq!(per_axis_homing_shares(&k, a, &name), Ok(()));
    }
    let Kinematics::Linear(l) = k;
    let first_x = name(l.axis_motors(Axis::X)[0]);
    let f = Fitted(l.clone(), Some(Axis::X), None);
    assert_eq!(
        per_axis_homing_shares(&f, Axis::X, &name),
        Err(format!(
            "axis X: stepper `{first_x}` moves X by different amounts at different places in this kinematics, so X cannot home along the axis (its homing needs a constant motor share for every motor of the axis)"
        ))
    );
    assert_eq!(per_axis_homing_shares(&f, Axis::Y, &name), Ok(()));
    let m = Fitted(l, Some(Axis::X), Some(Axis::X));
    assert_eq!(per_axis_homing_shares(&m, Axis::X, &name), Ok(()));
    let r = motors_homing_refusal(Axis::Y);
    assert!(
        r.starts_with("homing Y: ") && r.contains("motor space"),
        "{r}"
    );
    assert!(!r.contains("home first"), "{r}");
}
