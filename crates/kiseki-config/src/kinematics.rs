// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kinematics: toolhead position (X, Y, Z in mm, motor frame: the bed mesh
//! already applied) to motor positions (mm of travel along each motor, one
//! per stepper in config order) and back, and what callers need beyond the
//! two maps (`docs/kinematics-trait-proposal.md` section 3).
//!
//! - [`KinematicsModel`] is the contract: structure (which motors an axis
//!   moves, which axes a motor determines, constant shares), the two
//!   position maps, the differential (a Jacobian row, the per-motor share
//!   along a straight stretch, the worst share over the workspace), whether
//!   segments map exactly ([`KinematicsModel::linear`]), how an axis homes
//!   and which moves the workspace refuses beyond the configured box.
//! - [`Kinematics`] is the one type the host holds: an enum of the
//!   implementations, chosen once by [`Kinematics::from_config`] from the
//!   config's kind, implementing the trait by delegating to its variant.
//!   No trait object and no type parameter (user decision 2026-12-09,
//!   `docs/decisions.md` "Motion"); nothing of it reaches a device.
//! - [`Linear`] implements it for cartesian and CoreXY: every motor's
//!   travel is a fixed linear combination of the toolhead coordinates,
//!   `m = M p` (one row per stepper), held as a [`LinearMap`]. That is what
//!   makes a straight toolhead move with a trapezoidal velocity profile map
//!   to exactly the same profile, scaled, on every motor (the machine's
//!   `planner`), and the shaped motor the same mix of the shaped channels.
//!
//! Rows (from each stepper's [`crate::Role`] in the `kinematics` node):
//! cartesian `x` = (1, 0, 0), `y` = (0, 1, 0), `z` = (0, 0, 1); CoreXY `a`
//! = (1, 1, 0), `b` = (1, -1, 0), `z` = (0, 0, 1); the extruder `e` the zero
//! row (the extruder is outside the kinematics: the machine adds it as the
//! pose's fourth coordinate). The toolhead from motor positions is the
//! least-squares solution `p = (MᵀM)⁻¹ Mᵀ m`, exact when the motors agree
//! (several Z motors at the same height).
//!
//! The machine crate re-exports this module as `kiseki_machine::kinematics`.

use crate::{Axis, KinematicsKind, PrinterConfig};

/// X, Y, Z in mm, motor frame.
pub type Point = [f64; 3];

/// A toolhead position the kinematics cannot reach (outside the arms,
/// through a singularity), with a message for the refusal. The linear
/// kinematics reach every point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreachable(pub String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the kinematics cannot reach it: {}", self.0)
    }
}

impl std::error::Error for Unreachable {}

/// Per-motor rate bounds over a straight stretch `p(s) = from + s u`, `s`
/// in `0..=len`, per unit of the path parameter `s` (`u` need not be a
/// unit vector, see [`KinematicsModel`] "Conventions"): `dm/ds` lies in
/// `lo..=hi`; `curv` bounds |d²m/ds²|.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Share {
    /// Least `dm/ds` over the stretch (motor mm per unit of `s`).
    pub lo: f64,
    /// Greatest `dm/ds` over the stretch (motor mm per unit of `s`).
    pub hi: f64,
    /// Bound on |d²m/ds²| over the stretch (motor mm per unit of `s`
    /// squared).
    pub curv: f64,
}

/// How a toolhead axis establishes its position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeKind {
    /// The axis homes on its own: `axis_motors(axis)` move along it, each
    /// with `const_share`; the trigger shifts motor offsets (the machine's
    /// homing code).
    PerAxis,
    /// The axis is established together with others by motors homing in
    /// motor space, each to its own endstop (delta towers, a polar angle).
    /// Declared for a later kinematics; no implementation returns it and
    /// the machine does not build it.
    Motors {
        /// The motors that home, each to its own endstop.
        motors: Vec<usize>,
        /// The toolhead axes their homing establishes.
        axes: [bool; 3],
    },
}

/// What the host knows about how motors move the toolhead
/// (`docs/kinematics-trait-proposal.md` section 3.1). Motor indices are
/// the steppers in config order, extruder steppers included (never moved
/// by the kinematics).
///
/// # Conventions
///
/// - **Workspace**: the configured axis box intersected with what
///   [`check_move`](Self::check_move) accepts. [`worst_axis_share`]
///   (Self::worst_axis_share) and [`const_share`](Self::const_share) speak
///   of it.
/// - **Motor index**: callers pass `i < motors()`. An implementation never
///   panics on a larger index: it answers as for a motor the kinematics
///   does not move (a zero Jacobian row, `const_share` `Some(0.0)`,
///   `motor_axes` all false, a zero [`Share`], worst share `0.0`).
/// - **Motor slice**: `toolhead_from_motors` takes exactly `motors()`
///   entries; any other length gives `None`.
/// - **`share_along`**: the stretch is `p(s) = from + s u`, `s` in
///   `0..=len` (`len >= 0`), for any finite `u`. `u` is the derivative of
///   the toolhead position with respect to the path parameter `s`, with
///   `|u| <= 1`: a unit vector, shorter than unit when the path length
///   also counts other axes (the extruder), the zero vector for a move
///   with no toolhead motion. `lo` and `hi` bound the motor travel per
///   unit of `s` (`dm/ds`, signed, not magnitudes, `lo <= hi`); `curv`
///   bounds |d²m/ds²| per unit of `s` squared. So the shares are
///   homogeneous in `u`: `c u` (`c >= 0`) over the same points (`len /
///   c`) scales `lo` and `hi` by `c` and `curv` by `c²`, and a zero `u`
///   gives a zero [`Share`]. `len == 0` gives the rate at `from`. Where
///   a rate is unbounded on the stretch (a delta at the edge of its
///   reach, a polar angle at the centre) an implementation returns `f64::INFINITY` (`hi`, or
///   `lo` as `-INFINITY`; `curv` as `INFINITY`), never NaN: it is
///   [`check_move`](Self::check_move) that refuses such a move, and
///   callers ask `check_move` first. `jacobian` and `worst_axis_share` at
///   a singularity follow the same rule.
/// - **`split`**: strictly increasing fractions of the path in `(0, 1]`,
///   the last one exactly `1.0` (`[1.0]`: no break).
pub trait KinematicsModel {
    // A. Structure (fixed at construction).

    /// The configured kind.
    fn kind(&self) -> KinematicsKind;
    /// Number of motors.
    fn motors(&self) -> usize;
    /// Motors whose position changes when `axis` moves (somewhere in the
    /// workspace), ascending.
    fn axis_motors(&self, axis: Axis) -> &[usize];
    /// Toolhead axes whose value depends on motor `i`.
    fn motor_axes(&self, i: usize) -> [bool; 3];
    /// dm_i/dp_axis when it is the same everywhere in the workspace.
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64>;

    // B. Positions.

    /// Motor travel (mm) for toolhead position `p`. `near`: the motors'
    /// current positions, to pick a branch (polar angle turns); linear
    /// kinematics ignore it (whatever it holds, whatever its length).
    fn motors_from_toolhead(&self, p: Point, near: Option<&[f64]>)
    -> Result<Vec<f64>, Unreachable>;
    /// Toolhead position from motor travel (`m.len() == motors()`, else
    /// `None`); `None` also: no toolhead position for these motors.
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point>;

    // C. Differential.

    /// dm_i/dp at `p` (a Jacobian row).
    fn jacobian(&self, i: usize, p: Point) -> [f64; 3];
    /// Motor `i`'s travel per unit of the path parameter `s` over the
    /// stretch `from + s u`, `s` in `0..=len` ("Conventions").
    fn share_along(&self, i: usize, from: Point, u: [f64; 3], len: f64) -> Share;
    /// Largest |dm_i/dp_axis| over the workspace.
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64;

    // D. How segments map.

    /// `Some`: every motor is a linear function of the toolhead (exact
    /// segments). `None`: segments must be fitted.
    fn linear(&self) -> Option<&LinearMap>;

    // E. Homing.

    /// How `axis` establishes its position.
    fn homing(&self, axis: Axis) -> HomeKind;

    // F. Workspace beyond the configured box.

    /// Whether the straight move `from` -> `to` stays in the workspace
    /// (after the configured box check).
    fn check_move(&self, from: Point, to: Point) -> Result<(), Unreachable>;
    /// Path fractions where a move is broken so per-piece limits stay
    /// tight (`[1.0]`: no break).
    fn split(&self, from: Point, to: Point) -> Vec<f64>;
}

/// The refusal of a kinematics whose motors are not linear functions of
/// the toolhead (`docs/kinematics-trait-proposal.md` section 4): segments
/// would have to be fitted, which this version does not do.
pub const NEEDS_FITTED_SEGMENTS: &str =
    "this kinematics needs fitted segments, which this version does not have";

/// The linear map the exact-segment path runs on, or the refusal
/// [`NEEDS_FITTED_SEGMENTS`]. Config validation calls it on the kinematics
/// it builds, so a printer that needs fitted segments fails at load
/// (`kiseki-printer check`, the daemon's `config-error`), before anything
/// is opened; the machine's bring-up keeps the same check as a backstop.
pub fn exact_map<K: KinematicsModel + ?Sized>(k: &K) -> Result<&LinearMap, String> {
    k.linear().ok_or_else(|| NEEDS_FITTED_SEGMENTS.to_string())
}

/// The kinematics of a printer: one variant per implementation.
#[derive(Debug, Clone, PartialEq)]
pub enum Kinematics {
    /// Cartesian and CoreXY.
    Linear(Linear),
}

impl Kinematics {
    /// From the config's kind and steppers.
    pub fn from_config(cfg: &PrinterConfig) -> Result<Self, String> {
        match cfg.kinematics.kind {
            KinematicsKind::Cartesian | KinematicsKind::CoreXy => {
                Linear::from_config(cfg).map(Self::Linear)
            }
        }
    }

    /// Linear kinematics from explicit rows (tests, other layouts).
    pub fn new(kind: KinematicsKind, rows: Vec<[f64; 3]>) -> Result<Self, String> {
        // Exhaustive: a new kind must say here which implementation it is.
        match kind {
            KinematicsKind::Cartesian | KinematicsKind::CoreXy => {
                Linear::new(kind, rows).map(Self::Linear)
            }
        }
    }

    /// TEMPORARY (kinematics seam slice 1, K-589): the linear map, for the
    /// machine call sites not yet moved onto the trait (slices 2 and 3,
    /// K-590 and K-591, move theirs; slice 4, K-592, the rest and removes
    /// this method). Infallible while [`Kinematics::Linear`]
    /// is the only variant.
    pub fn linear_map(&self) -> &LinearMap {
        match self {
            Kinematics::Linear(l) => &l.map,
        }
    }
}

impl KinematicsModel for Kinematics {
    fn kind(&self) -> KinematicsKind {
        match self {
            Kinematics::Linear(k) => k.kind(),
        }
    }
    fn motors(&self) -> usize {
        match self {
            Kinematics::Linear(k) => k.motors(),
        }
    }
    fn axis_motors(&self, axis: Axis) -> &[usize] {
        match self {
            Kinematics::Linear(k) => k.axis_motors(axis),
        }
    }
    fn motor_axes(&self, i: usize) -> [bool; 3] {
        match self {
            Kinematics::Linear(k) => k.motor_axes(i),
        }
    }
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64> {
        match self {
            Kinematics::Linear(k) => k.const_share(i, axis),
        }
    }
    fn motors_from_toolhead(
        &self,
        p: Point,
        near: Option<&[f64]>,
    ) -> Result<Vec<f64>, Unreachable> {
        match self {
            Kinematics::Linear(k) => k.motors_from_toolhead(p, near),
        }
    }
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point> {
        match self {
            Kinematics::Linear(k) => k.toolhead_from_motors(m),
        }
    }
    fn jacobian(&self, i: usize, p: Point) -> [f64; 3] {
        match self {
            Kinematics::Linear(k) => k.jacobian(i, p),
        }
    }
    fn share_along(&self, i: usize, from: Point, u: [f64; 3], len: f64) -> Share {
        match self {
            Kinematics::Linear(k) => k.share_along(i, from, u, len),
        }
    }
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64 {
        match self {
            Kinematics::Linear(k) => k.worst_axis_share(i, axis),
        }
    }
    fn linear(&self) -> Option<&LinearMap> {
        match self {
            Kinematics::Linear(k) => k.linear(),
        }
    }
    fn homing(&self, axis: Axis) -> HomeKind {
        match self {
            Kinematics::Linear(k) => k.homing(axis),
        }
    }
    fn check_move(&self, from: Point, to: Point) -> Result<(), Unreachable> {
        match self {
            Kinematics::Linear(k) => k.check_move(from, to),
        }
    }
    fn split(&self, from: Point, to: Point) -> Vec<f64> {
        match self {
            Kinematics::Linear(k) => k.split(from, to),
        }
    }
}

/// Cartesian and CoreXY: a constant matrix of rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Linear {
    kind: KinematicsKind,
    map: LinearMap,
    /// `axis_motors` per axis, from the rows' non-zero pattern.
    axis_motors: [Vec<usize>; 3],
}

impl Linear {
    /// From the config's steppers (each stepper's role's row).
    pub fn from_config(cfg: &PrinterConfig) -> Result<Self, String> {
        let rows = cfg.steppers.iter().map(|s| s.role.row()).collect();
        Self::new(cfg.kinematics.kind, rows)
    }

    /// From explicit rows.
    pub fn new(kind: KinematicsKind, rows: Vec<[f64; 3]>) -> Result<Self, String> {
        let map = LinearMap::new(rows)?;
        let axis_motors = Axis::ALL.map(|a| map.axis_motors(a));
        Ok(Self {
            kind,
            map,
            axis_motors,
        })
    }
}

impl KinematicsModel for Linear {
    fn kind(&self) -> KinematicsKind {
        self.kind
    }
    fn motors(&self) -> usize {
        self.map.motors()
    }
    fn axis_motors(&self, axis: Axis) -> &[usize] {
        &self.axis_motors[axis.index()]
    }
    fn motor_axes(&self, i: usize) -> [bool; 3] {
        // The pseudo-inverse's column: which toolhead coordinates motor
        // `i`'s travel enters.
        let c = self.map.pinv.get(i).copied().unwrap_or([0.0; 3]);
        c.map(|v| v != 0.0)
    }
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64> {
        Some(self.map.row(i)[axis.index()])
    }
    fn motors_from_toolhead(
        &self,
        p: Point,
        _near: Option<&[f64]>,
    ) -> Result<Vec<f64>, Unreachable> {
        Ok(self.map.motors_from_toolhead(p))
    }
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point> {
        (m.len() == self.map.motors()).then(|| self.map.toolhead_from_motors(m))
    }
    fn jacobian(&self, i: usize, _p: Point) -> [f64; 3] {
        self.map.row(i)
    }
    fn share_along(&self, i: usize, _from: Point, u: [f64; 3], _len: f64) -> Share {
        // The signed dot product in the order the machine's limit code
        // forms it, so a caller's expression keeps its value bit for bit.
        let r = self.map.row(i);
        let s = r[0] * u[0] + r[1] * u[1] + r[2] * u[2];
        Share {
            lo: s,
            hi: s,
            curv: 0.0,
        }
    }
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64 {
        self.map.row(i)[axis.index()].abs()
    }
    fn linear(&self) -> Option<&LinearMap> {
        Some(&self.map)
    }
    fn homing(&self, _axis: Axis) -> HomeKind {
        HomeKind::PerAxis
    }
    fn check_move(&self, _from: Point, _to: Point) -> Result<(), Unreachable> {
        Ok(())
    }
    fn split(&self, _from: Point, _to: Point) -> Vec<f64> {
        vec![1.0]
    }
}

/// A constant linear map, motors from toolhead, for the steppers of a
/// config in config order: the rows `M` and the pseudo-inverse.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearMap {
    rows: Vec<[f64; 3]>,
    /// (MᵀM)⁻¹ Mᵀ, 3 rows of `rows.len()` columns.
    pinv: Vec<[f64; 3]>,
}

impl LinearMap {
    /// From the rows; refused when the motors do not determine X, Y and Z.
    pub fn new(rows: Vec<[f64; 3]>) -> Result<Self, String> {
        // N = MᵀM.
        let mut n = [[0.0f64; 3]; 3];
        for r in &rows {
            for i in 0..3 {
                for j in 0..3 {
                    n[i][j] += r[i] * r[j];
                }
            }
        }
        let inv = invert3(&n).ok_or("kinematics: the motors do not determine X, Y and Z")?;
        let pinv = rows
            .iter()
            .map(|r| {
                let mut c = [0.0; 3];
                for (i, ci) in c.iter_mut().enumerate() {
                    *ci = (0..3).map(|j| inv[i][j] * r[j]).sum();
                }
                c
            })
            .collect();
        Ok(Self { rows, pinv })
    }

    /// Number of motors.
    pub fn motors(&self) -> usize {
        self.rows.len()
    }

    /// Row of motor `i`: its travel per mm of X, Y, Z.
    pub fn row(&self, i: usize) -> [f64; 3] {
        self.rows.get(i).copied().unwrap_or([0.0; 3])
    }

    /// Motor travel (mm) for toolhead position `p`.
    pub fn motors_from_toolhead(&self, p: [f64; 3]) -> Vec<f64> {
        self.rows
            .iter()
            .map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2])
            .collect()
    }

    /// Toolhead position from motor travel (least squares).
    pub fn toolhead_from_motors(&self, m: &[f64]) -> [f64; 3] {
        let mut p = [0.0; 3];
        for (c, v) in self.pinv.iter().zip(m) {
            for i in 0..3 {
                p[i] += c[i] * v;
            }
        }
        p
    }

    /// Motors that move when `axis` moves.
    pub fn axis_motors(&self, axis: Axis) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|&i| self.rows[i][axis.index()] != 0.0)
            .collect()
    }
}

fn invert3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    let adj = [
        [c(1, 1, 2, 2), -c(0, 1, 2, 2), c(0, 1, 1, 2)],
        [-c(1, 0, 2, 2), c(0, 0, 2, 2), -c(0, 0, 1, 2)],
        [c(1, 0, 2, 1), -c(0, 0, 2, 1), c(0, 0, 1, 1)],
    ];
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = adj[i][j] / det;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Role;

    #[test]
    fn corexy_round_trip() {
        let k = Kinematics::new(
            KinematicsKind::CoreXy,
            vec![
                Role::A.row(),
                Role::B.row(),
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
            ],
        )
        .unwrap();
        let p = [12.5, -3.25, 7.0];
        let m = k.motors_from_toolhead(p, None).unwrap();
        assert_eq!(&m[..3], &[9.25, 15.75, 7.0]);
        let q = k.toolhead_from_motors(&m).unwrap();
        for i in 0..3 {
            assert!((q[i] - p[i]).abs() < 1e-12);
        }
        assert_eq!(k.axis_motors(Axis::X), &[0, 1]);
        assert_eq!(k.axis_motors(Axis::Z), &[2, 3, 4, 5]);
    }

    #[test]
    fn unreachable_displays_its_reason() {
        let e = Unreachable("beyond the reach radius".into());
        assert_eq!(
            e.to_string(),
            "the kinematics cannot reach it: beyond the reach radius"
        );
    }

    #[test]
    fn missing_axis_is_refused() {
        assert!(Kinematics::new(KinematicsKind::Cartesian, vec![[1.0, 0.0, 0.0]]).is_err());
    }
}
