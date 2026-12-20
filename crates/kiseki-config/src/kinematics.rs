// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kinematics: toolhead position (X, Y, Z in mm, motor frame: the bed mesh
//! already applied) to motor positions (mm of travel along each motor, one
//! per stepper in config order) and back, and what callers need beyond the
//! two maps.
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
//!   `docs/decisions.md` "Motion"); nothing of it reaches a device. In
//!   test builds (this crate's tests and the `test-kinematics` feature,
//!   which only dev-dependencies turn on) it has a second variant, the
//!   test-only kinematics of `testing`.
//! - [`Linear`] implements it for cartesian and CoreXY: every motor's
//!   travel is a fixed linear combination of the toolhead coordinates,
//!   `m = M p` (one row per stepper), held as a [`LinearMap`]. That is what
//!   makes a straight toolhead move with a trapezoidal velocity profile map
//!   to exactly the same profile, scaled, on every motor (the machine's
//!   `planner`), and the shaped motor the same mix of the shaped channels.
//!
//! Rows (from what each stepper drives, [`crate::Drives`]: its role in
//! the `kinematics` node): cartesian `x` = (1, 0, 0), `y` = (0, 1, 0), `z`
//! = (0, 0, 1); CoreXY `a` = (1, 1, 0), `b` = (1, -1, 0), `z` = (0, 0, 1);
//! a toolhead's extruder stepper the zero
//! row (the extruder is outside the kinematics: the machine adds it as the
//! pose's fourth coordinate). The toolhead from motor positions is the
//! least-squares solution `p = (MᵀM)⁻¹ Mᵀ m`, exact when the motors agree
//! (several Z motors at the same height).
//!
//! These rows are written once, in [`Linear::from_roles`]; nothing else
//! knows them. Config validation builds the same [`Kinematics`] from the
//! resolved roles and asks it (which motors move an axis, the stall
//! stepper's share, [`exact_map`], [`per_axis_homing_shares`]), so the
//! machine and the loader cannot disagree.
//!
//! # The seam as built
//!
//! The host holds one [`Kinematics`]; every caller asks the trait. What
//! needs an affine map (segment generation, shaping, the step-rate proof
//! of mixed shapers, the resonance excitation) takes [`KinematicsModel::linear`]
//! once at bring-up; config validation refuses a kinematics without it
//! ([`NEEDS_FITTED_SEGMENTS`]). Homing asks [`KinematicsModel::homing`]:
//! [`HomeKind::PerAxis`] homes along the axis with each motor's
//! [`KinematicsModel::const_share`] (the back-offs, the triggered
//! approach, the reference, the retracts, the sensorless sampler's
//! speed). An axis whose motors move only it needs no toolhead position at
//! any stage (apart from Z's move to its `xy-position` and the eddy
//! probe's coil check, which need X and Y): its coordinate is read on its
//! own motors (before the reference as travel, after it as the position
//! the reference gave them), and the retracts after the reference send
//! each of them to its own target; a motor that also moves another axis
//! (CoreXY) needs one at the trigger.
//! [`HomeKind::Motors`] is refused before anything moves
//! ([`motors_homing_refusal`]).
//!
//! # Adding a kinematics
//!
//! 1. A [`KinematicsKind`] value and its roles ([`Role::of`]); the parser
//!    and validation take them from there.
//! 2. A type implementing [`KinematicsModel`] by the trait's "Conventions",
//!    and a variant of [`Kinematics`] delegating to it (the `match`es are
//!    exhaustive, so the compiler lists every place).
//! 3. What each method must answer: the structure (`axis_motors`,
//!    `motor_axes`, `const_share` wherever a share is the same over the
//!    workspace, `Some(0.0)` for a motor an axis does not move), both maps
//!    (`toolhead_from_motors` may be `None` before homing: status shows no
//!    position and moves are refused; a `PerAxis` axis whose motors move
//!    only it still homes, one with a coupled motor needs a position at
//!    its trigger, and Z homing at an `xy-position` or with the eddy probe
//!    needs X/Y), the shares (`jacobian`,
//!    `share_along`, `worst_axis_share`, `f64::INFINITY` where unbounded;
//!    an infinite `worst_axis_share` fails bring-up's step-rate check),
//!    `linear()`, `homing(axis)`, `check_move` and `split`.
//! 4. What stays refused until built: a kinematics whose `linear()` is
//!    `None` fails at config load (no fitted segments); a `Motors` homing
//!    axis is refused at `home` (no motor-space homing); a `PerAxis`
//!    homing axis with a motor lacking `const_share` fails at config load.
//!
//! The machine crate re-exports this module as `kiseki_machine::kinematics`.

use crate::{Axis, Drives, KinematicsKind, PrinterConfig, Role};

#[cfg(any(test, feature = "test-kinematics"))]
pub mod testing;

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
///. Motor indices are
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
/// - **The maps agree** wherever both answer (the round trip), and with
///   [`linear`](Self::linear) when it is offered: its map *is* the
///   forward map, and the inverse where that answers. A line
///   `check_move` accepts is one the forward map reaches at every point.
/// - **Conservative answers, and what each costs.** Bounds may be wider
///   than the truth, never narrower; what the machine does with each
///   answer decides whether "wider" is harmless (the test kinematics,
///   `testing`, answers each way on request):
///   - `share_along` bounds wider than the rates (`len == 0` included:
///     they contain the rate at `from`): the machine limits speed and
///     acceleration on the larger magnitude, so a move runs slower.
///     Narrower bounds would let a motor exceed its limits.
///   - `worst_axis_share` above the largest: bring-up's step-rate check
///     and the resonance test's stepper acceleration use it, so the
///     printer may be refused at bring-up or run slower. An infinite one
///     fails the step-rate check at bring-up for that motor: a kinematics
///     that cannot bound it cannot start. It sets no driver threshold:
///     the sensorless StallGuard threshold (TCOOLTHRS) takes the stall
///     stepper's exact `const_share` along its homing axis, because a
///     share stated too large there turns stall detection off.
///   - `const_share` `None` for a share that happens to be constant:
///     config load refuses it for a `PerAxis` homing axis's motors; else
///     a move planned in motor space (homing, `force_move`, Z tilt
///     corrections) is refused (speed 0), and a stall stepper gets
///     TCOOLTHRS 0 (DIAG off) at bring-up, recorded there: its sensorless
///     homing and `STALLGUARD_TUNE` are refused on that record. It costs
///     availability.
///   - `toolhead_from_motors` `None`: before a move it refuses the move
///     (status shows no position). After a triggered stop (a probe or the
///     travel guard) the machine faults: every device halted, every axis
///     unhomed (`docs/decisions.md`, 2026-12-09). After a homing trigger
///     of a coupled motor, or Z tilt's re-homing, the axis is left not
///     homed. So `None` for motors the kinematics could place is not
///     free: it turns a probe trigger into a fault.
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
/// the toolhead: segments
/// would have to be fitted, which this version does not do.
pub const NEEDS_FITTED_SEGMENTS: &str =
    "this kinematics needs fitted segments, which this version does not have";

/// The linear map the exact-segment path runs on, or the refusal
/// [`NEEDS_FITTED_SEGMENTS`]. Config validation calls it on the kinematics
/// it builds, so a printer that needs fitted segments fails at load
/// (`ks-printer check`, the daemon's `config-error`), before anything
/// is opened; the machine's bring-up keeps the same check as a backstop.
pub fn exact_map<K: KinematicsModel + ?Sized>(k: &K) -> Result<&LinearMap, String> {
    k.linear().ok_or_else(|| NEEDS_FITTED_SEGMENTS.to_string())
}

/// The kinematics of a printer: one variant per implementation.
#[derive(Debug, Clone, PartialEq)]
pub enum Kinematics {
    /// Cartesian and CoreXY.
    Linear(Linear),
    /// The test-only kinematics (`testing`): never in a normal build.
    #[cfg(any(test, feature = "test-kinematics"))]
    Test(testing::TestKin),
}

impl Kinematics {
    /// From the config's kind and steppers.
    pub fn from_config(cfg: &PrinterConfig) -> Result<Self, String> {
        let roles = cfg.steppers.iter().map(|s| s.drives);
        #[cfg(any(test, feature = "test-kinematics"))]
        if let KinematicsKind::Test(p) = cfg.kinematics.kind {
            let opts = cfg.test_kinematics.clone().unwrap_or_else(|| p.options());
            return testing::TestKin::from_roles(cfg.kinematics.kind, roles, opts).map(Self::Test);
        }
        Self::from_roles(cfg.kinematics.kind, roles)
    }

    /// From a kind and what each stepper drives, in config order (config
    /// validation builds it before the [`PrinterConfig`] exists).
    pub fn from_roles(
        kind: KinematicsKind,
        roles: impl IntoIterator<Item = Drives>,
    ) -> Result<Self, String> {
        // Exhaustive: a new kind must say here which implementation it is.
        match kind {
            KinematicsKind::Cartesian | KinematicsKind::CoreXy => {
                Linear::from_roles(kind, roles).map(Self::Linear)
            }
            #[cfg(any(test, feature = "test-kinematics"))]
            KinematicsKind::Test(p) => {
                testing::TestKin::from_roles(kind, roles, p.options()).map(Self::Test)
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
            #[cfg(any(test, feature = "test-kinematics"))]
            KinematicsKind::Test(p) => {
                testing::TestKin::new(kind, rows, p.options()).map(Self::Test)
            }
        }
    }
}

/// What homing an axis `PerAxis` needs of the kinematics
///: every motor of the
/// axis has a [`KinematicsModel::const_share`] along it, since the homing
/// moves, the triggered approach's segments and the sensorless sampler's
/// speed are the axis distance times that share. `name(i)` names motor
/// `i` for the message. A `Motors` axis needs nothing here (its homing is
/// refused when asked for, this version does not build it). Config
/// validation calls it for every axis with `homing`, so a kinematics that
/// lacks a share is refused at load, never in the middle of a homing with
/// the drivers at homing current.
pub fn per_axis_homing_shares<K: KinematicsModel + ?Sized>(
    k: &K,
    axis: Axis,
    name: &dyn Fn(usize) -> String,
) -> Result<(), String> {
    if k.homing(axis) != HomeKind::PerAxis {
        return Ok(());
    }
    match k
        .axis_motors(axis)
        .iter()
        .find(|&&i| k.const_share(i, axis).is_none())
    {
        None => Ok(()),
        Some(&i) => Err(format!(
            "axis {axis}: stepper `{}` moves {axis} by different amounts at different places in this kinematics, so {axis} cannot home along the axis (its homing needs a constant motor share for every motor of the axis)",
            name(i)
        )),
    }
}

/// The refusal of homing an axis the kinematics homes in motor space
/// ([`HomeKind::Motors`]: delta towers, a polar angle), which this
/// version does not build. Asked before anything is armed or moved.
pub fn motors_homing_refusal(axis: Axis) -> String {
    format!(
        "homing {axis}: this kinematics establishes {axis} by homing its motors in motor space (each to its own endstop), which this version does not do"
    )
}

impl KinematicsModel for Kinematics {
    fn kind(&self) -> KinematicsKind {
        match self {
            Kinematics::Linear(k) => k.kind(),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.kind(),
        }
    }
    fn motors(&self) -> usize {
        match self {
            Kinematics::Linear(k) => k.motors(),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.motors(),
        }
    }
    fn axis_motors(&self, axis: Axis) -> &[usize] {
        match self {
            Kinematics::Linear(k) => k.axis_motors(axis),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.axis_motors(axis),
        }
    }
    fn motor_axes(&self, i: usize) -> [bool; 3] {
        match self {
            Kinematics::Linear(k) => k.motor_axes(i),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.motor_axes(i),
        }
    }
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64> {
        match self {
            Kinematics::Linear(k) => k.const_share(i, axis),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.const_share(i, axis),
        }
    }
    fn motors_from_toolhead(
        &self,
        p: Point,
        near: Option<&[f64]>,
    ) -> Result<Vec<f64>, Unreachable> {
        match self {
            Kinematics::Linear(k) => k.motors_from_toolhead(p, near),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.motors_from_toolhead(p, near),
        }
    }
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point> {
        match self {
            Kinematics::Linear(k) => k.toolhead_from_motors(m),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.toolhead_from_motors(m),
        }
    }
    fn jacobian(&self, i: usize, p: Point) -> [f64; 3] {
        match self {
            Kinematics::Linear(k) => k.jacobian(i, p),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.jacobian(i, p),
        }
    }
    fn share_along(&self, i: usize, from: Point, u: [f64; 3], len: f64) -> Share {
        match self {
            Kinematics::Linear(k) => k.share_along(i, from, u, len),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.share_along(i, from, u, len),
        }
    }
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64 {
        match self {
            Kinematics::Linear(k) => k.worst_axis_share(i, axis),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.worst_axis_share(i, axis),
        }
    }
    fn linear(&self) -> Option<&LinearMap> {
        match self {
            Kinematics::Linear(k) => k.linear(),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.linear(),
        }
    }
    fn homing(&self, axis: Axis) -> HomeKind {
        match self {
            Kinematics::Linear(k) => k.homing(axis),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.homing(axis),
        }
    }
    fn check_move(&self, from: Point, to: Point) -> Result<(), Unreachable> {
        match self {
            Kinematics::Linear(k) => k.check_move(from, to),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.check_move(from, to),
        }
    }
    fn split(&self, from: Point, to: Point) -> Vec<f64> {
        match self {
            Kinematics::Linear(k) => k.split(from, to),
            #[cfg(any(test, feature = "test-kinematics"))]
            Kinematics::Test(k) => k.split(from, to),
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
        Self::from_roles(cfg.kinematics.kind, cfg.steppers.iter().map(|s| s.drives))
    }

    /// From what each stepper drives, in config order: the one place the
    /// rows of the linear kinds are written down.
    pub fn from_roles(
        kind: KinematicsKind,
        roles: impl IntoIterator<Item = Drives>,
    ) -> Result<Self, String> {
        Self::new(kind, roles.into_iter().map(Self::row).collect())
    }

    /// Motor travel (mm) per mm of toolhead X, Y, Z for a stepper that
    /// drives `d` (the module docs' table; an extruder stepper: the zero
    /// row). A role's meaning is per kind, but validation only lets a
    /// kind's own roles through ([`Role::of`]), so the role alone picks
    /// the row.
    fn row(d: Drives) -> [f64; 3] {
        match d {
            Drives::Axis(Role::X) => [1.0, 0.0, 0.0],
            Drives::Axis(Role::Y) => [0.0, 1.0, 0.0],
            Drives::Axis(Role::Z) => [0.0, 0.0, 1.0],
            Drives::Axis(Role::A) => [1.0, 1.0, 0.0],
            Drives::Axis(Role::B) => [1.0, -1.0, 0.0],
            Drives::Extruder { .. } => [0.0, 0.0, 0.0],
        }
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

    #[test]
    fn corexy_round_trip() {
        let k = Kinematics::from_roles(
            KinematicsKind::CoreXy,
            [Role::A, Role::B, Role::Z, Role::Z, Role::Z, Role::Z].map(Drives::Axis),
        )
        .unwrap();
        assert_eq!(k.jacobian(0, [0.0; 3]), [1.0, 1.0, 0.0]);
        assert_eq!(k.jacobian(1, [0.0; 3]), [1.0, -1.0, 0.0]);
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
