// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The [`KinematicsModel`] contract, written once over `K:
//! KinematicsModel` and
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

const NEAR: fn(f64, f64, f64) -> bool = |a, b, tol| (a - b).abs() <= tol * (1.0 + b.abs());

/// What every implementation must satisfy, linear or not, checked where
/// its answers exist (an unreachable point, an unknown position): the maps
/// agree with each other and with `linear()` where both answer; what
/// `check_move` accepts the forward map reaches; the structure, constant
/// shares, worst shares and `share_along` bounds agree with the Jacobian,
/// and the Jacobian with finite differences of the forward map; the
/// conventions. Points and directions are the module's; the stretch of
/// `share_along` is sampled.
fn contract_any<K: KinematicsModel>(name: &str, k: &K, kind: KinematicsKind) {
    contract_any_lines(name, k, kind, &[]);
}

/// [`contract_any`] with `lines` checked as well as the lines between the
/// sample points: "an accepted line is reachable" sampled along each
/// (lines that graze a region's edge, which the sample points miss).
fn contract_any_lines<K: KinematicsModel>(
    name: &str,
    k: &K,
    kind: KinematicsKind,
    lines: &[(Point, Point)],
) {
    assert_eq!(k.kind(), kind, "{name}");
    let n = k.motors();
    assert!(n >= 3, "{name}");
    let fwd = |p: Point| k.motors_from_toolhead(p, None).ok();
    for p in POINTS {
        let Some(m) = fwd(p) else { continue };
        assert_eq!(m.len(), n, "{name}");
        // Round trip where both maps answer.
        if let Some(back) = k.toolhead_from_motors(&m) {
            for a in 0..3 {
                assert!(
                    NEAR(back[a], p[a], 1e-9),
                    "{name}: {p:?} -> {m:?} -> {back:?}"
                );
            }
        }
        // The exact map, when offered, is the map: the forward map equals
        // it bit for bit, the inverse (where it answers) to rounding.
        if let Some(map) = k.linear() {
            assert_eq!(map.motors(), n, "{name}");
            let e = map.motors_from_toolhead(p);
            assert_eq!(
                m.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                e.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "{name}: forward map and linear() disagree at {p:?}"
            );
            if let Some(q) = k.toolhead_from_motors(&e) {
                let l = map.toolhead_from_motors(&e);
                for a in 0..3 {
                    assert!(
                        NEAR(q[a], l[a], 1e-12),
                        "{name}: inverse and linear() at {p:?}"
                    );
                }
            }
        }
        // Which axes a motor determines: a change of the motor that moves
        // the toolhead along `a` needs `motor_axes(i)[a]`.
        if let Some(p0) = k.toolhead_from_motors(&m) {
            for i in 0..n {
                let mut mi = m.clone();
                mi[i] += 1e-3;
                if let Some(q) = k.toolhead_from_motors(&mi) {
                    for a in 0..3 {
                        if (q[a] - p0[a]).abs() > 1e-9 {
                            assert!(k.motor_axes(i)[a], "{name}: motor {i} moves axis {a}");
                        }
                    }
                }
            }
        }
    }
    // What `check_move` accepts the forward map reaches, along the line.
    let pairs = POINTS
        .iter()
        .flat_map(|&a| POINTS.iter().map(move |&b| (a, b)))
        .chain(lines.iter().copied());
    for (a, b) in pairs {
        if k.check_move(a, b).is_ok() {
            for j in 0..=10 {
                let t = j as f64 / 10.0;
                let q = [0, 1, 2].map(|x| a[x] + t * (b[x] - a[x]));
                assert!(
                    fwd(q).is_some(),
                    "{name}: {a:?} -> {b:?} accepted, {q:?} unreachable"
                );
            }
        }
    }
    for p in POINTS {
        for i in 0..n {
            let jr = k.jacobian(i, p);
            for axis in Axis::ALL {
                let ai = axis.index();
                // The structure covers every non-zero Jacobian entry.
                if jr[ai] != 0.0 {
                    assert!(
                        k.axis_motors(axis).contains(&i),
                        "{name}: motor {i} {axis:?}"
                    );
                }
                // A constant share is the Jacobian entry everywhere.
                if let Some(c) = k.const_share(i, axis) {
                    assert!(
                        NEAR(jr[ai], c, 1e-12),
                        "{name}: motor {i} {axis:?} at {p:?}"
                    );
                }
                assert!(
                    k.worst_axis_share(i, axis) >= jr[ai].abs() - 1e-12,
                    "{name}"
                );
                // The Jacobian is the forward map's derivative.
                let h = 1e-3;
                let (mut lo, mut hi) = (p, p);
                lo[ai] -= h;
                hi[ai] += h;
                if let (Some(ml), Some(mh)) = (fwd(lo), fwd(hi)) {
                    let d = (mh[i] - ml[i]) / (2.0 * h);
                    assert!(
                        (d - jr[ai]).abs() < 1e-6,
                        "{name}: motor {i} axis {ai} at {p:?}"
                    );
                }
            }
        }
    }
    for axis in Axis::ALL {
        let am = k.axis_motors(axis);
        assert!(
            am.windows(2).all(|w| w[0] < w[1]) && am.iter().all(|&i| i < n),
            "{name}"
        );
        if let HomeKind::Motors { motors, axes } = k.homing(axis) {
            assert!(
                axes[axis.index()] && motors.iter().all(|&i| i < n),
                "{name}"
            );
        }
    }
    // `share_along` contains the rate `jacobian · u` along the stretch,
    // and `curv` bounds the second derivative of the forward map.
    for i in 0..n {
        for p in POINTS {
            for u in DIRS.into_iter().chain([DIRS[4].map(|x| 0.6 * x)]) {
                let len = 10.0;
                let s = k.share_along(i, p, u, len);
                assert!(s.lo <= s.hi && s.curv >= 0.0, "{name}");
                let at = |t: f64| [0, 1, 2].map(|x| p[x] + t * u[x]);
                let rate = |t: f64| {
                    let j = k.jacobian(i, at(t));
                    j[0] * u[0] + j[1] * u[1] + j[2] * u[2]
                };
                for j in 0..=20 {
                    let r = rate(len * j as f64 / 20.0);
                    assert!(
                        s.lo - 1e-12 <= r && r <= s.hi + 1e-12,
                        "{name}: {r} not in {s:?}"
                    );
                    let h = 0.05;
                    let t = len * j as f64 / 20.0;
                    if let (Some(a), Some(b), Some(c)) =
                        (fwd(at(t - h)), fwd(at(t)), fwd(at(t + h)))
                    {
                        let d2 = (a[i] - 2.0 * b[i] + c[i]) / (h * h);
                        assert!(d2.abs() <= s.curv + 1e-6, "{name}: curvature {d2} > {s:?}");
                    }
                }
                let s0 = k.share_along(i, p, u, 0.0);
                assert!(
                    s0.lo - 1e-12 <= rate(0.0) && rate(0.0) <= s0.hi + 1e-12,
                    "{name}"
                );
                // Homogeneous in `u`; a zero `u` gives a zero share.
                let c = 0.6;
                let sc = k.share_along(i, p, u.map(|x| c * x), len / c);
                assert!(NEAR(sc.lo, c * s.lo, 1e-12), "{name} {i} {u:?}");
                assert!(NEAR(sc.hi, c * s.hi, 1e-12), "{name} {i} {u:?}");
                assert!(NEAR(sc.curv, c * c * s.curv, 1e-12), "{name} {i} {u:?}");
            }
            let z = k.share_along(i, p, [0.0; 3], 10.0);
            assert_eq!((z.lo, z.hi, z.curv), (0.0, 0.0, 0.0), "{name} {i}");
        }
    }
    // Conventions: a wrong-length motor slice has no toolhead.
    assert_eq!(k.toolhead_from_motors(&[]), None, "{name}");
    assert_eq!(k.toolhead_from_motors(&vec![0.0; n - 1]), None, "{name}");
    assert_eq!(k.toolhead_from_motors(&vec![0.0; n + 1]), None, "{name}");
    // An index past the motors answers as for a motor nothing moves.
    for i in [n, n + 5, usize::MAX] {
        assert_eq!(k.motor_axes(i), [false; 3], "{name} {i}");
        for axis in Axis::ALL {
            assert_eq!(
                k.const_share(i, axis).map(f64::to_bits),
                Some(0.0f64.to_bits())
            );
            assert_eq!(k.worst_axis_share(i, axis).to_bits(), 0.0f64.to_bits());
        }
        for p in POINTS {
            assert_eq!(k.jacobian(i, p), [0.0; 3], "{name} {i}");
            let s = k.share_along(i, p, DIRS[4], 10.0);
            assert_eq!((s.lo, s.hi, s.curv), (0.0, 0.0, 0.0), "{name} {i}");
        }
    }
    // `split`: strictly increasing, in (0, 1], ending at 1.0.
    let f = k.split([1.0, 2.0, 3.0], [100.0, 90.0, 5.0]);
    assert_eq!(f.last().copied(), Some(1.0), "{name}");
    assert!(f.windows(2).all(|w| w[0] < w[1]) && f[0] > 0.0, "{name}");
}

/// Lines that graze a region's edge: chords and tangents at a distance
/// of the radius times (1 +- 1e-4) from its centre, in four directions,
/// each with its closest point to the centre at its middle (a sample of
/// [`contract_any_lines`]). A `check_move` that accepts a line just
/// inside a keep-out disc fails "an accepted line is reachable" there.
fn edge_lines(r: &Region) -> Vec<(Point, Point)> {
    let mut v = Vec::new();
    for f in [1.0 - 1e-4, 1.0 + 1e-4] {
        let d = r.radius * f;
        for (ux, uy) in [(1.0, 0.0), (0.0, 1.0), (0.6, 0.8), (0.8, -0.6)] {
            // Along (ux, uy), offset by d along its normal (-uy, ux); half
            // a radius long each way: inside a disc when its middle is.
            let (mx, my) = (r.centre[0] - uy * d, r.centre[1] + ux * d);
            let h = 0.5 * r.radius.min(20.0);
            v.push((
                [mx - ux * h, my - uy * h, 5.0],
                [mx + ux * h, my + uy * h, 5.0],
            ));
        }
    }
    v
}

/// What every implementation must satisfy ([`contract_any`]), plus what
/// the linear ones add (constant shares equal to the rows, exact
/// segments, every point reachable, the position always known).
fn contract<K: KinematicsModel>(name: &str, k: &K, kind: KinematicsKind) {
    contract_any(name, k, kind);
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
    let Kinematics::Linear(l) = k else {
        panic!("{name}: not the linear variant")
    };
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
    let e = cfg
        .steppers
        .iter()
        .position(|s| s.drives == Drives::Extruder { toolhead: 0 })
        .unwrap();
    assert_eq!(k.motor_axes(e), [false; 3]);
    assert_eq!(k.jacobian(e, [1.0, 2.0, 3.0]), [0.0; 3]);
}

#[test]
fn corexy_three_z_from_config() {
    let cfg = config("configs/printers/trident-manta-ebb36.kdl");
    let k = Kinematics::from_config(&cfg).unwrap();
    both("trident", &k, KinematicsKind::CoreXy);
    assert_eq!(k.axis_motors(Axis::X), k.axis_motors(Axis::Y));
    let z = cfg
        .steppers
        .iter()
        .filter(|s| s.drives == Drives::Axis(Role::Z))
        .count();
    assert_eq!(k.axis_motors(Axis::Z).len(), z);
}

#[test]
fn corexy_four_z_from_config() {
    let cfg = config("configs/sim/corexy-4z-ebb36.kdl");
    let k = Kinematics::from_config(&cfg).unwrap();
    both("corexy4z", &k, KinematicsKind::CoreXy);
    let z = cfg
        .steppers
        .iter()
        .filter(|s| s.drives == Drives::Axis(Role::Z))
        .count();
    assert_eq!(k.axis_motors(Axis::Z).len(), z);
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
    let Kinematics::Linear(l) = k else { panic!() };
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
    let Kinematics::Linear(l) = k else { panic!() };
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

// ------------------------------------------------- the test-only variant

use kiseki_config::kinematics::testing::{
    Region, Switch, TestKin, TestOptions, TestPreset, WARP_PERIOD, install,
};

/// The test kinematics on a config's steppers with `opts`, through the
/// enum (as the machine builds it).
fn test_kin(path: &str, opts: TestOptions) -> (PrinterConfig, Kinematics) {
    let mut cfg = config(path);
    install(&mut cfg, opts);
    let k = Kinematics::from_config(&cfg).unwrap();
    assert!(matches!(k, Kinematics::Test(_)));
    (cfg, k)
}

const CUSTOM: KinematicsKind = KinematicsKind::Test(TestPreset::Custom);

/// Each behaviour of the variant on its own, and all together, meets the
/// general contract, on cartesian and CoreXY rows.
#[test]
fn test_variant_meets_the_contract() {
    let disc = Region {
        centre: [117.5, 117.5],
        radius: 100.0,
        keep_out: false,
    };
    let hole = Region {
        centre: [60.0, 60.0],
        radius: 15.0,
        keep_out: true,
    };
    let flavours: Vec<(&str, TestOptions)> = vec![
        ("plain", TestOptions::default()),
        ("warp", TestPreset::Warp.options()),
        ("varying-x", TestPreset::VaryingX.options()),
        (
            "reach",
            TestOptions {
                reach: Some(disc),
                ..Default::default()
            },
        ),
        (
            "hole",
            TestOptions {
                reach: Some(hole),
                ..Default::default()
            },
        ),
        (
            "blind",
            TestOptions {
                blind: vec![(0, f64::NEG_INFINITY, 1.0), (2, 3.0, 4.0)],
                ..Default::default()
            },
        ),
        (
            "spread",
            TestOptions {
                spread: 0.25,
                worst_extra: 0.5,
                ..Default::default()
            },
        ),
        (
            "motors",
            TestOptions {
                motors_homing: [false, false, true],
                ..Default::default()
            },
        ),
        (
            "all",
            TestOptions {
                warp: Some(0.5),
                reach: Some(disc),
                blind: vec![(1, f64::NEG_INFINITY, 1.0)],
                varying: [true, true, true],
                spread: 0.1,
                worst_extra: 0.2,
                motors_homing: [true, true, true],
                ..Default::default()
            },
        ),
    ];
    for path in [
        "configs/printers/ender3-skr-mini-test-fixture.kdl",
        "configs/printers/trident-manta-ebb36.kdl",
    ] {
        for (name, o) in &flavours {
            let (_, k) = test_kin(path, o.clone());
            let lines = o.reach.map_or(Vec::new(), |r| edge_lines(&r));
            contract_any_lines(&format!("{path} {name}"), &k, CUSTOM, &lines);
            let Kinematics::Test(t) = &k else { panic!() };
            contract_any_lines::<TestKin>(name, t, CUSTOM, &lines);
        }
    }
}

/// With every behaviour off the variant answers as the linear kinematics
/// of the same steppers, bit for bit, apart from its kind.
#[test]
fn plain_test_variant_is_the_linear_map() {
    let path = "configs/printers/trident-manta-ebb36.kdl";
    let l = Kinematics::from_config(&config(path)).unwrap();
    let (_, k) = test_kin(path, TestOptions::default());
    assert_eq!(k.linear(), l.linear());
    for p in POINTS {
        assert_eq!(
            k.motors_from_toolhead(p, None),
            l.motors_from_toolhead(p, None)
        );
        let m = l.motors_from_toolhead(p, None).unwrap();
        assert_eq!(k.toolhead_from_motors(&m), l.toolhead_from_motors(&m));
        for i in 0..k.motors() {
            assert_eq!(k.jacobian(i, p), l.jacobian(i, p));
            for u in DIRS {
                assert_eq!(k.share_along(i, p, u, 5.0), l.share_along(i, p, u, 5.0));
            }
        }
    }
    for a in Axis::ALL {
        assert_eq!(k.axis_motors(a), l.axis_motors(a));
        assert_eq!(k.homing(a), l.homing(a));
        for i in 0..k.motors() {
            assert_eq!(k.const_share(i, a), l.const_share(i, a));
            assert_eq!(k.worst_axis_share(i, a), l.worst_axis_share(i, a));
            assert_eq!(k.motor_axes(i), l.motor_axes(i));
        }
    }
}

/// Each behaviour answers what it claims.
#[test]
fn test_variant_behaviours() {
    let ender = "configs/printers/ender3-skr-mini-test-fixture.kdl";
    // Warp: no exact map; X follows Y; the X motor has no constant share
    // along Y; validation's check refuses it.
    let (_, k) = test_kin(ender, TestPreset::Warp.options());
    assert_eq!(k.linear(), None);
    assert_eq!(exact_map(&k), Err(NEEDS_FITTED_SEGMENTS.to_string()));
    let m = k
        .motors_from_toolhead([10.0, 10.0 * WARP_PERIOD, 0.0], None)
        .unwrap();
    assert!((m[0] - (10.0 + 0.5 * 10f64.sin())).abs() < 1e-12);
    assert_eq!(k.const_share(0, Axis::X), Some(1.0));
    assert_eq!(k.const_share(0, Axis::Y), None);
    assert_eq!(k.axis_motors(Axis::Y), &[0, 1]);
    assert_eq!(k.motor_axes(1), [true, true, false]);
    // Reach: in-box points outside the disc are unreachable, and a line
    // between two reachable points through the keep-out disc is refused.
    let (_, k) = test_kin(
        ender,
        TestOptions {
            reach: Some(Region {
                centre: [100.0, 100.0],
                radius: 10.0,
                keep_out: true,
            }),
            ..Default::default()
        },
    );
    assert!(k.motors_from_toolhead([100.0, 105.0, 5.0], None).is_err());
    assert!(k.motors_from_toolhead([80.0, 100.0, 5.0], None).is_ok());
    let e = k
        .check_move([80.0, 100.0, 5.0], [120.0, 100.0, 5.0])
        .unwrap_err();
    assert!(
        e.to_string()
            .contains("crosses the test kinematics' reach disc"),
        "{e}"
    );
    assert!(k.check_move([80.0, 80.0, 5.0], [120.0, 80.0, 5.0]).is_ok());
    // No position: below a motor travel, or while the switch is set.
    let sw = Switch::new();
    let (_, k) = test_kin(
        ender,
        TestOptions {
            blind: vec![(2, f64::NEG_INFINITY, 0.5)],
            no_position: Some(sw.clone()),
            ..Default::default()
        },
    );
    let m = k.motors_from_toolhead([10.0, 20.0, 5.0], None).unwrap();
    assert!(k.toolhead_from_motors(&m).is_some());
    sw.set(true);
    assert_eq!(k.toolhead_from_motors(&m), None);
    sw.set(false);
    let low = k.motors_from_toolhead([10.0, 20.0, 0.25], None).unwrap();
    assert_eq!(k.toolhead_from_motors(&low), None);
    // Shares and homing.
    let (_, k) = test_kin(
        ender,
        TestOptions {
            varying: [false, false, true],
            spread: 0.5,
            worst_extra: 1.0,
            motors_homing: [false, true, false],
            ..Default::default()
        },
    );
    assert_eq!(k.const_share(2, Axis::Z), None);
    assert_eq!(k.const_share(2, Axis::X), Some(0.0));
    let s = k.share_along(0, [10.0; 3], [1.0, 0.0, 0.0], 5.0);
    assert_eq!((s.lo, s.hi), (0.5, 1.5));
    assert_eq!(k.worst_axis_share(0, Axis::X), 2.0);
    assert!(matches!(k.homing(Axis::Y), HomeKind::Motors { .. }));
    assert_eq!(k.homing(Axis::X), HomeKind::PerAxis);
}

/// Config text naming a test kinematics: the warp is refused at the
/// `kinematics` node for needing fitted segments, `test-varying-x` for X
/// homing without a constant share.
#[test]
fn test_kinematics_from_config_text_are_refused_at_load() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text =
        std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    assert!(text.contains("kinematics \"cartesian\""));
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("config-test-kinematics");
    std::fs::create_dir_all(&dir).unwrap();
    for (kind, want) in [
        ("test-warp", NEEDS_FITTED_SEGMENTS.to_string()),
        (
            "test-varying-x",
            "axis X: stepper `stepper-x` moves X by different amounts at different places in this kinematics".to_string(),
        ),
    ] {
        let f = dir.join(format!("{kind}.kdl"));
        std::fs::write(&f, text.replace("kinematics \"cartesian\"", &format!("kinematics \"{kind}\""))).unwrap();
        let e = PrinterConfig::load(
            &f,
            &LoadOptions {
                board_dirs: vec![root.join("configs/boards")],
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains(&want), "{kind}: {e}");
        assert!(e.contains(":34:"), "{kind}: at the kinematics node: {e}");
    }
}
