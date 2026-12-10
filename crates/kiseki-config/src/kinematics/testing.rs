// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A test-only kinematics ([`TestKin`], the `Kinematics::Test` variant):
//! the seam's failure paths run end to end on the simulator with it
//! (`docs/kinematics-trait-proposal.md` "Slice 5", Lific K-593).
//!
//! Compiled only for this crate's tests and with the `test-kinematics`
//! feature, which only dev-dependencies turn on: a normal build has no
//! such variant, no such [`crate::KinematicsKind`] and no config text that
//! names it (the daemon builds with the machine's `sim` feature, so `sim`
//! cannot be the gate).
//!
//! It is a linear map (cartesian or CoreXY rows from the steppers' roles)
//! that answers every other question as a non-linear kinematics may, each
//! behaviour switched on by its own field of [`TestOptions`]:
//!
//! - `warp`: X is warped along Y, `x' = x + a sin(y / P)` before the rows
//!   (P = [`WARP_PERIOD`]): a genuinely non-linear map, so `linear()` is
//!   `None` and the shares vary. Config validation and bring-up refuse it.
//! - `reach`: a disc in X/Y the forward map reaches (or, `keep_out`, one it
//!   does not); `check_move` refuses a line that leaves it.
//! - `blind`, `no_position`: `toolhead_from_motors` is `None` while a
//!   motor's travel is in a band (a region of motor space, so a trigger,
//!   a stop or "until homed" can fall in it), or while the test's switch
//!   is set (any chosen moment).
//! - `varying`: no `const_share` along an axis for the motors moving it.
//! - `spread`, `worst_extra`: `share_along` bounds with `lo < hi`, a
//!   `worst_axis_share` above the row entry.
//! - `motors_homing`: `homing(axis)` is `HomeKind::Motors`.
//! - `gate`: `varying` and `motors_homing` hold only while a switch is set
//!   (breaks the contract on purpose, for machine backstops).
//!
//! **Invariant.** Without `warp` the map is the exact linear one and
//! `linear()` offers it; every other answer is a conservative statement
//! about that same map (an unknown position, a refused point, a missing
//! constant share, wider share bounds, a larger worst share). So wherever
//! the forward map answers it equals `linear()`'s, wherever the inverse
//! answers it equals `linear()`'s, and the simulator's physics (which runs
//! on `linear()` when there is one) agrees with the host. With `warp` both
//! maps are the warped ones and agree with each other.

use super::{HomeKind, KinematicsModel, Linear, LinearMap, Point, Share, Unreachable};
use crate::{Axis, KinematicsKind, Role};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Wavelength scale of the warp, mm: `x' = x + a sin(y / WARP_PERIOD)`.
pub const WARP_PERIOD: f64 = 20.0;

/// Which test kinematics a config text names (`kinematics "test-warp"`,
/// `kinematics "test-varying-x"`), or one a test installed
/// ([`install`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestPreset {
    /// `test-warp`: X warped along Y, no exact map (refused at load).
    Warp,
    /// `test-varying-x`: the exact map, but no constant share along X
    /// (refused at load when X homes).
    VaryingX,
    /// Options set by a test ([`install`]).
    Custom,
}

impl TestPreset {
    /// The name in config text.
    pub fn name(self) -> &'static str {
        match self {
            TestPreset::Warp => "test-warp",
            TestPreset::VaryingX => "test-varying-x",
            TestPreset::Custom => "test-custom",
        }
    }

    /// The options a config naming the preset gets.
    pub fn options(self) -> TestOptions {
        match self {
            TestPreset::Warp => TestOptions {
                warp: Some(0.5),
                ..TestOptions::default()
            },
            TestPreset::VaryingX => TestOptions {
                varying: [true, false, false],
                ..TestOptions::default()
            },
            TestPreset::Custom => TestOptions::default(),
        }
    }
}

/// A disc in toolhead X/Y.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    /// Centre X, Y, mm.
    pub centre: [f64; 2],
    /// Radius, mm.
    pub radius: f64,
    /// `false`: the kinematics reaches the disc only; `true`: everything
    /// but the disc.
    pub keep_out: bool,
}

impl Region {
    fn inside(&self, p: Point) -> bool {
        let (dx, dy) = (p[0] - self.centre[0], p[1] - self.centre[1]);
        dx * dx + dy * dy <= self.radius * self.radius
    }

    fn reaches(&self, p: Point) -> bool {
        self.inside(p) != self.keep_out
    }

    /// Least distance from the centre to the X/Y segment `a`-`b`.
    fn distance(&self, a: Point, b: Point) -> f64 {
        let (ax, ay) = (a[0] - self.centre[0], a[1] - self.centre[1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 {
            (-(ax * dx + ay * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (x, y) = (ax + t * dx, ay + t * dy);
        (x * x + y * y).sqrt()
    }
}

/// A switch a test holds to change an answer at a chosen moment
/// ([`TestOptions::no_position`], [`TestOptions::gate`]).
/// Clones share it; two switches are equal when they are the same switch.
#[derive(Clone, Debug, Default)]
pub struct Switch(Arc<AtomicBool>);

impl Switch {
    /// A new switch, position available.
    pub fn new() -> Self {
        Self::default()
    }
    /// Set (`true`) or clear it.
    pub fn set(&self, on: bool) {
        self.0.store(on, Ordering::SeqCst);
    }
    /// Whether it is set.
    pub fn on(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl PartialEq for Switch {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The behaviours of a [`TestKin`], each off by default (the default is
/// the linear map that only reports another kind).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TestOptions {
    /// Amplitude `a` (mm) of the X warp along Y; `Some`: no exact map.
    pub warp: Option<f64>,
    /// Where the forward map reaches and `check_move` accepts.
    pub reach: Option<Region>,
    /// (motor, from, to): no toolhead position while that motor's travel
    /// is in `from..to`. The machine's motor travel starts at 0 and homing
    /// sets it, so `(i, -inf, 1.0)` on every X/Y/Z motor of a printer
    /// homing to 0 at the minimum gives no position until every axis is
    /// homed.
    pub blind: Vec<(usize, f64, f64)>,
    /// No toolhead position while this switch is set.
    pub no_position: Option<Switch>,
    /// Per axis: no `const_share` for the motors that move the axis.
    pub varying: [bool; 3],
    /// `share_along` widened by `spread` times `Σ|r_j u_j|` on each side.
    pub spread: f64,
    /// `worst_axis_share` is the row entry's magnitude times `1 +
    /// worst_extra`.
    pub worst_extra: f64,
    /// Per axis: `homing` is [`HomeKind::Motors`].
    pub motors_homing: [bool; 3],
    /// With a switch: `varying` and `motors_homing` hold only while it is
    /// set (an axis homed first, then asked again). This deliberately
    /// breaks the trait's contract (structure answers are fixed at
    /// construction): it reaches machine backstops no conforming
    /// kinematics can reach. The contract tests never set it.
    pub gate: Option<Switch>,
}

/// The test kinematics ([module docs](self)).
#[derive(Clone, Debug, PartialEq)]
pub struct TestKin {
    kind: KinematicsKind,
    lin: Linear,
    opts: TestOptions,
    axis_motors: [Vec<usize>; 3],
}

impl TestKin {
    /// From the steppers' roles (cartesian or CoreXY rows by role).
    pub fn from_roles(
        kind: KinematicsKind,
        roles: impl IntoIterator<Item = Role>,
        opts: TestOptions,
    ) -> Result<Self, String> {
        let lin = Linear::from_roles(kind, roles)?;
        Ok(Self::with(kind, lin, opts))
    }

    /// From explicit rows.
    pub fn new(
        kind: KinematicsKind,
        rows: Vec<[f64; 3]>,
        opts: TestOptions,
    ) -> Result<Self, String> {
        let lin = Linear::new(kind, rows)?;
        Ok(Self::with(kind, lin, opts))
    }

    fn with(kind: KinematicsKind, lin: Linear, opts: TestOptions) -> Self {
        let rows: Vec<[f64; 3]> = (0..lin.map.motors()).map(|i| lin.map.row(i)).collect();
        let warp = opts.warp.is_some();
        let pick = |f: &dyn Fn(&[f64; 3]) -> bool| -> Vec<usize> {
            (0..rows.len()).filter(|&i| f(&rows[i])).collect()
        };
        let axis_motors = [
            pick(&|r| r[0] != 0.0),
            pick(&|r| r[1] != 0.0 || (warp && r[0] != 0.0)),
            pick(&|r| r[2] != 0.0),
        ];
        Self {
            kind,
            lin,
            opts,
            axis_motors,
        }
    }

    /// Whether `varying` and `motors_homing` hold now.
    fn gated(&self) -> bool {
        self.opts.gate.as_ref().is_none_or(Switch::on)
    }

    /// The options it was built with.
    pub fn options(&self) -> &TestOptions {
        &self.opts
    }

    fn map(&self) -> &LinearMap {
        &self.lin.map
    }

    fn row(&self, i: usize) -> [f64; 3] {
        self.map().row(i)
    }

    /// `x' = x + a sin(y / P)`.
    fn warp(&self, p: Point) -> Point {
        match self.opts.warp {
            Some(a) => [p[0] + a * (p[1] / WARP_PERIOD).sin(), p[1], p[2]],
            None => p,
        }
    }

    fn unwarp(&self, q: Point) -> Point {
        match self.opts.warp {
            Some(a) => [q[0] - a * (q[1] / WARP_PERIOD).sin(), q[1], q[2]],
            None => q,
        }
    }

    /// d x'/dy at `y`.
    fn warp_slope(&self, y: f64) -> f64 {
        self.opts
            .warp
            .map_or(0.0, |a| a / WARP_PERIOD * (y / WARP_PERIOD).cos())
    }
}

impl KinematicsModel for TestKin {
    fn kind(&self) -> KinematicsKind {
        self.kind
    }
    fn motors(&self) -> usize {
        self.lin.motors()
    }
    fn axis_motors(&self, axis: Axis) -> &[usize] {
        &self.axis_motors[axis.index()]
    }
    fn motor_axes(&self, i: usize) -> [bool; 3] {
        let c = self.lin.motor_axes(i);
        if self.opts.warp.is_some() {
            // x = x' - a sin(y' / P): X also follows what determines Y.
            [c[0] || c[1], c[1], c[2]]
        } else {
            c
        }
    }
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64> {
        if i >= self.motors() {
            return Some(0.0);
        }
        let r = self.row(i);
        let ai = axis.index();
        if self.gated() && self.opts.varying[ai] && self.axis_motors(axis).contains(&i) {
            return None;
        }
        if axis == Axis::Y && self.opts.warp.is_some() && r[0] != 0.0 {
            return None;
        }
        Some(r[ai])
    }
    fn motors_from_toolhead(
        &self,
        p: Point,
        _near: Option<&[f64]>,
    ) -> Result<Vec<f64>, Unreachable> {
        if let Some(r) = self.opts.reach
            && !r.reaches(p)
        {
            return Err(Unreachable(format!(
                "X{} Y{} is {} the test kinematics' reach disc (centre {:?}, radius {})",
                p[0],
                p[1],
                if r.keep_out { "inside" } else { "outside" },
                r.centre,
                r.radius
            )));
        }
        Ok(self.map().motors_from_toolhead(self.warp(p)))
    }
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point> {
        if m.len() != self.motors() {
            return None;
        }
        if self.opts.no_position.as_ref().is_some_and(Switch::on) {
            return None;
        }
        if self
            .opts
            .blind
            .iter()
            .any(|&(i, lo, hi)| m.get(i).is_some_and(|&x| lo <= x && x < hi))
        {
            return None;
        }
        Some(self.unwarp(self.map().toolhead_from_motors(m)))
    }
    fn jacobian(&self, i: usize, p: Point) -> [f64; 3] {
        let r = self.row(i);
        [r[0], r[1] + r[0] * self.warp_slope(p[1]), r[2]]
    }
    fn share_along(&self, i: usize, from: Point, u: [f64; 3], len: f64) -> Share {
        let r = self.row(i);
        let s = r[0] * u[0] + r[1] * u[1] + r[2] * u[2];
        let w = (r[0] * u[0]).abs() + (r[1] * u[1]).abs() + (r[2] * u[2]).abs();
        let widen = self.opts.spread * w;
        let (mut lo, mut hi, mut curv) = (s - widen, s + widen, 0.0);
        if let Some(a) = self.opts.warp {
            let k = r[0] * u[1];
            if len == 0.0 {
                let d = k * self.warp_slope(from[1]);
                lo += d;
                hi += d;
            } else {
                // |d(sin)/ds| <= |u_y| / P over any stretch.
                let b = (k * a / WARP_PERIOD).abs();
                lo -= b;
                hi += b;
            }
            curv = (r[0] * a).abs() * u[1] * u[1] / (WARP_PERIOD * WARP_PERIOD);
        }
        Share { lo, hi, curv }
    }
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64 {
        let r = self.row(i);
        let mut w = r[axis.index()].abs();
        if axis == Axis::Y
            && let Some(a) = self.opts.warp
        {
            w += r[0].abs() * a / WARP_PERIOD;
        }
        w * (1.0 + self.opts.worst_extra)
    }
    fn linear(&self) -> Option<&LinearMap> {
        if self.opts.warp.is_some() {
            None
        } else {
            Some(self.map())
        }
    }
    fn homing(&self, axis: Axis) -> HomeKind {
        if self.gated() && self.opts.motors_homing[axis.index()] {
            let mut axes = [false; 3];
            axes[axis.index()] = true;
            HomeKind::Motors {
                motors: self.axis_motors(axis).to_vec(),
                axes,
            }
        } else {
            HomeKind::PerAxis
        }
    }
    fn check_move(&self, from: Point, to: Point) -> Result<(), Unreachable> {
        let Some(r) = self.opts.reach else {
            return Ok(());
        };
        let ok = if r.keep_out {
            r.distance(from, to) > r.radius
        } else {
            // A disc is convex: the line stays in it when both ends do.
            r.inside(from) && r.inside(to)
        };
        if ok {
            Ok(())
        } else {
            Err(Unreachable(format!(
                "the line X{} Y{} -> X{} Y{} {} the test kinematics' reach disc (centre {:?}, radius {})",
                from[0],
                from[1],
                to[0],
                to[1],
                if r.keep_out { "crosses" } else { "leaves" },
                r.centre,
                r.radius
            )))
        }
    }
    fn split(&self, _from: Point, _to: Point) -> Vec<f64> {
        vec![1.0]
    }
}

/// Put the test kinematics with `opts` on a loaded config (its steppers'
/// roles give the rows). The config skipped validation for it: the
/// machine's own checks are what a test built this way meets.
pub fn install(cfg: &mut crate::PrinterConfig, opts: TestOptions) {
    cfg.kinematics.kind = KinematicsKind::Test(TestPreset::Custom);
    cfg.test_kinematics = Some(opts);
}
