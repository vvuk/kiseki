# Kinematics as a trait: the seam for non-linear kinematics

Lific K-383 (plan K-PLAN-14; slices 0 to 5 are K-588 to K-593). Status: **accepted 2026-12-09** (user: the
proposal, the plan and all seven decisions as recommended; record in
"Decisions" at the end). Slices 0 to 5 are built, on the simulator, and
the seam K-383 asked for is complete ("As built" at the end; slice 5 is
the test-only non-linear variant, K-593, and what it found, with the
four decisions (a) to (d) of the same day, is "Found by the test-only
variant"). Still refused until built: a kinematics without an exact
linear map (no fitted segments) and `Motors` homing (no motor-space
homing); one rule for homing on a workspace that is not a box is
PROPOSED (K-613). The decided points are marked DECIDED; the
rest of the design is the accepted plan, and the points still unresolved
are marked OPEN or PROPOSED.

## 1. What this is and is not

**Is.** One type that owns everything the host knows about how motors move
the toolhead, behind a trait whose methods say what a caller needs (a
position, a per-motor share of a direction, which motors an axis drives,
how homing establishes a position, whether segments map exactly), not how
the matrix is stored. Cartesian and CoreXY implement it as today's matrix;
their segment output stays bit-identical, proved by golden digests recorded
on `main` before the change. Afterwards a non-linear kinematics (delta,
polar) is a host-only change: a new implementation, the fitted-segment
path in the planner (section 5), config parsing for its geometry.

**Is not.** No delta or polar implementation, no fitted-segment path, no
wire, evaluator or `SCHEMA_HASH` change, no firmware change, no config
syntax change, no behaviour change on any existing printer.

**User direction (2026-12-09).** "No dyn Kinematics in the firmware. In
the host code it's okay, but ideally avoided, since a printer daemon
drives just one printer." Verified: the firmware has no kinematics at all
(`fw/`, `kiseki-fw-core`, `kiseki-proto`, `kiseki-motion-eval` contain no
kinematics type or toolhead model; devices execute per-motor segments).
The seam keeps it so: no kinematics type, trait object or wire field ever
reaches a device. Host dispatch: section 3.2.

## 2. Inventory: who uses the matrix and what they actually need

Needs, by code:

| code | need |
|---|---|
| **F** | forward map, toolhead -> motor positions |
| **I** | inverse map, motor positions -> toolhead |
| **S** | per-motor velocity/acceleration share of a toolhead direction (a Jacobian row times a direction) |
| **AM** | which motors move when a toolhead axis moves |
| **MA** | which toolhead axes a motor's position determines (a stopped motor unhomes them) |
| **H** | the position established by homing or by setting an axis "here" (motor offsets) |
| **R** | relative motor moves along one axis while the position is unknown |
| **L** | a limit or capability check over the whole workspace |
| **M** | the constant affine motor map the segment generator and shaping need (linearity itself) |

Sites (`crates/kiseki-machine/src/` unless named; line numbers at
`main` 2d3c2c31):

| # | site | uses | need | linearity assumed? |
|---|---|---|---|---|
| 1 | `kinematics.rs` `from_config` | `Role::row` | construction | rows |
| 2 | `kiseki-config/src/lib.rs:3623, 3639` sensorless homing speed check | `role.row()[ax]` | S at the homing direction (config time) | yes |
| 3 | `kiseki-config/src/lib.rs:3769`, `kiseki-config/src/stall.rs:79, 247` | `Role::moves` | AM (config time) | pattern only |
| 4 | `kiseki-config/src/ztilt.rs:426, 449` | `Role::Z` | Z motors that move Z only | yes (pure Z motors) |
| 5 | `machine.rs:1419` | `Role::E` -> `Motor.e` | extruder outside the kinematics | no |
| 6 | `machine.rs:1886, 1968, 3914`, `telemetry.rs:798` | `toolhead_from_motors` | I (status, position, telemetry) | no |
| 7 | `machine.rs:1994` `motor_targets`, `5068` `move_toolhead`, `guard.rs:519` | `motors_from_toolhead` | F | no |
| 8 | `machine.rs:3690` `driver_settings` | `role.row()[axis]` | S at the homing direction (TCOOLTHRS) | yes |
| 9 | `machine.rs:3749` `check_step_rates` | `row(i)[axis]` | L: worst share per axis | yes (constant share) |
| 10 | `machine.rs:3980-4000` `mixed_axis_caps` | `motor_map(i).c`, `row(i)` | M + S (the shaping step-rate proof) | yes (proof needs linearity) |
| 11 | `machine.rs:4251` `move_spec` stepper `max-accel` | `row(i)·u + e u_e` | S along the move | yes (constant over the move) |
| 12 | `machine.rs:4258` `move_spec` step cap | `motor_map(i).c · u` | S along the move | yes |
| 13 | `machine.rs:5033` `limits` (single moves) | `row(i)·u` | S along the move | yes |
| 13a | `machine.rs:4385` segment-rate density per move | `motor_map(i).c · dir` | S along the move (segments per mm) | yes |
| 13b | `machine.rs:4051` advance limits | `motor_map(i).c[3]` | extruder only, no kinematics | no |
| 14 | `queue.rs:906` `motor_map` | `row(i)` | M | yes |
| 15 | `trajectory.rs:280` `piece_quad`, `shaping.rs:568` `motor_taps` | `MotorMap.c` | M: exact quadratic per piece, shaped motor = Σ c_j shaped channel j | yes |
| 16 | `homing.rs:496` `axis_move` | `row(i)[axis] * d` | R | yes |
| 17 | `homing.rs:519` `force_move` | `row(i) · d` | R | yes |
| 18 | `homing.rs:771-778` `plan_triggered` | `axis_motors`, `row(i)[axis] * d` | AM + R (exact single-move segments) | yes |
| 19 | `homing.rs:833-847` `set_reference` | `toolhead_from_motors`, `row(i)` | I + H (pure motors referenced on their own microstep, coupled ones shifted) | yes |
| 20 | `stall.rs:116` | `role.moves(axis)` | AM (drivers to switch) | pattern only |
| 21 | `stall.rs:715` | `axis_motors` | AM (all on the DIAG's device) | no |
| 22 | `stall.rs:789` | `role.row()[ai]` | S at the homing direction (sampler TSTEP) | yes |
| 23 | `stall.rs:800-803` `axes_sharing_motors` | `axis_motors`, `row(i)[b]` | AM composed with AM | pattern only |
| 24 | `eddy_probe.rs:751` `set_axis_here` | `row(i)[axis]` | H (Z set where the motors stand) | yes |
| 25 | `eddy_probe.rs:1200`, `probe.rs:318` | `axis_motors(Z)`, `spm` | AM + resolution (mm of Z per microstep) | yes (share 1) |
| 26 | `eddy_probe.rs:1467` | `axis_motors` | AM (report order) | no |
| 27 | `guard.rs:607`, `probe.rs:688` | `toolhead_from_motors` | I at the trigger | no |
| 28 | `guard.rs:626` | `row(i)[a] != 0` | MA (the comment there already says it should be the pseudo-inverse column) | pattern only |
| 29 | `measure.rs:266-268, 640` resonance excitation | `row(i)[ai]`, `motor_map(i).c[ai]` | S + M (cubic pieces per motor, `add_cubic`) | yes |
| 30 | `ztilt.rs:283` | `offset_mm` of Z motors | H, in motor space, Z motors only | yes (pure Z) |
| 31 | `sim.rs:558, 587, 651` | both maps | F + I (physical model, bed gap, start position) | no |
| 32 | `sim.rs:576-596` `Bed::gap_at` | Z motor positions at pivots | Z-tilt physics, motor space | yes (pure Z) |
| 33 | `lookahead.rs`, `planner.rs` | none directly | a move is a straight line with constant limits along it | yes (limits constant per move) |
| 34 | tests `planner.rs`, `corexy_mapping.rs` | `Role::row`, both maps | test fixtures | n/a |

Outside the machine and config crates the kind appears only as config
text: `kiseki-config/src/parse.rs:1247` parses it, `PrinterConfig`'s
summary prints it. `kiseki-api/src/objects.rs` `KinematicsLimits`, the
printer's `model.rs` and the web fixture carry the limits (`max_velocity`,
`max_accel`, `square_corner_velocity`), not the kind or the rows: no
change there.

**The extruder** is not in the matrix in any meaningful sense today: its
stepper (role `e`) has the zero row, so `Kinematics` covers it as a motor
that no toolhead axis moves, and the pose's fourth coordinate reaches it
through `Motor.e` in `MotorMap.c[3]` (site 5, 14). This stays: the
kinematics owns X, Y, Z; E is added outside it (section 3.4).

**Three levels of use.** Sites 6, 7, 21, 26, 27, 31 need only the maps or a
membership pattern and work for any kinematics. Sites 2, 8, 9, 11-13a, 16-19,
22, 24, 25, 29 use a row entry as a *constant* share; a non-linear
kinematics has shares that depend on the position and on the direction.
Sites 10, 14, 15, 29 and the lookahead (33) need the map itself to be
affine; no method can hide that, and section 5 says what replaces them.

## 3. The trait

### 3.1 Surface

Toolhead coordinates are the **motor-frame** toolhead (bed mesh applied,
`mesh.rs` `to_motor`), X, Y, Z in mm. Motor positions are mm of motor
travel, one per stepper in config order, extruder steppers included
(always 0 / never moved by the kinematics). Signatures are sketches.

```rust
/// X, Y, Z in mm, motor frame.
pub type Point = [f64; 3];

/// A toolhead position the kinematics cannot reach (outside the arms,
/// through a singularity), with a message for the refusal.
pub struct Unreachable(pub String);

/// Per-motor rate bounds over a straight stretch `p(s) = from + s u`, `s`
/// in `0..=len`, per unit of the path parameter `s`: `u = dp/ds` with
/// `|u| <= 1` (a unit vector; shorter when the path length also counts
/// other axes, such as the extruder; zero for a move with no toolhead
/// motion). `dm/ds` lies in `lo..=hi` (motor travel per unit of `s`);
/// `curv` bounds |d²m/ds²| (per unit of `s` squared). The shares are
/// homogeneous in `u`: `c u` (`c >= 0`) over the same points scales `lo`
/// and `hi` by `c` and `curv` by `c²`; a zero `u` gives a zero `Share`.
pub struct Share { pub lo: f64, pub hi: f64, pub curv: f64 }

pub trait KinematicsModel {
    // A. Structure (fixed at construction).
    fn kind(&self) -> KinematicsKind;
    fn motors(&self) -> usize;
    /// Motors whose position changes when `axis` moves (somewhere in the
    /// workspace).
    fn axis_motors(&self, axis: Axis) -> &[usize];
    /// Toolhead axes whose value depends on motor `i`.
    fn motor_axes(&self, i: usize) -> [bool; 3];
    /// dm_i/dp_axis when it is the same everywhere in the workspace.
    fn const_share(&self, i: usize, axis: Axis) -> Option<f64>;

    // B. Positions.
    /// `near`: the motors' current positions, to pick a branch (polar
    /// angle turns); linear and delta ignore it.
    fn motors_from_toolhead(&self, p: Point, near: Option<&[f64]>)
        -> Result<Vec<f64>, Unreachable>;
    /// `None`: no toolhead position for these motors.
    fn toolhead_from_motors(&self, m: &[f64]) -> Option<Point>;

    // C. Differential.
    /// dm_i/dp at `p` (a Jacobian row).
    fn jacobian(&self, i: usize, p: Point) -> [f64; 3];
    fn share_along(&self, i: usize, from: Point, u: [f64; 3], len: f64) -> Share;
    /// Largest |dm_i/dp_axis| over the workspace.
    fn worst_axis_share(&self, i: usize, axis: Axis) -> f64;

    // D. How segments map.
    /// `Some`: every motor is an affine function of the toolhead (exact
    /// segments, the existing path). `None`: segments must be fitted.
    fn linear(&self) -> Option<&LinearMap>;

    // E. Homing.
    fn homing(&self, axis: Axis) -> HomeKind;

    // F. Workspace beyond the configured box.
    fn check_move(&self, from: Point, to: Point) -> Result<(), Unreachable>;
    /// Path fractions where a move is broken so per-piece limits stay
    /// tight (`[1.0]`: no break).
    fn split(&self, from: Point, to: Point) -> Vec<f64>;
}

pub enum HomeKind {
    /// The axis homes on its own: `axis_motors(axis)` move along it, each
    /// with `const_share`; the trigger shifts motor offsets (today's code).
    PerAxis,
    /// The axis is established together with others by motors homing in
    /// motor space, each to its own endstop (delta towers, a polar
    /// angle). Not built.
    Motors { motors: Vec<usize>, axes: [bool; 3] },
}
```

What each means for a non-linear kinematics (delta with linear rails;
polar with a turning bed and a radial arm):

| method | cartesian, CoreXY | delta | polar |
|---|---|---|---|
| `axis_motors(X)` | rows' non-zero pattern | the three towers | angle and radius |
| `motor_axes(i)` | pseudo-inverse column pattern (same as the rows' for both kinds) | X, Y, Z | X, Y |
| `const_share(i, Z)` | the row entry | 1 per tower (a pure Z move moves every carriage by the same amount) | Z motor 1 |
| `const_share(i, X)` | the row entry | `None` | `None` |
| `motors_from_toolhead` | `M p` | carriage height per tower; `Unreachable` outside the arms | radius, and the angle nearest `near` |
| `toolhead_from_motors` | least squares `(MᵀM)⁻¹Mᵀ m` | intersection of three spheres (not least squares) | from radius and angle; `None` never |
| `jacobian` | the row (p ignored) | depends on p, unbounded at the reach edge | unbounded at the centre |
| `share_along` | `lo = hi = row·u`, `curv = 0` | bounds over the stretch | same; a stretch through the centre is refused by `check_move` |
| `linear` | `Some` | `None` | `None` |
| `homing(Z)` | `PerAxis` | `Motors{towers, XYZ}` | `PerAxis` |
| `check_move` | `Ok` | inside the reach radius along the whole line | not within a minimum radius of the centre |

### 3.2 Dispatch (user direction 2026-12-09; DECIDED 2026-12-09, decision 1)

The kind is chosen at run time from the printer config by the one daemon
binary. Three ways to make the rest static or not:

| | generic `Machine<K>` | enum of implementations | `dyn KinematicsModel` |
|---|---|---|---|
| where the one selection happens | a `match` at `Machine::start` instantiating `Machine<Linear>` or `Machine<Delta>` | `Kinematics::from_config` builds the variant | `from_config` boxes the implementation |
| how far a type parameter spreads | `Inner`, `Machine`, the queue, homing, probing, `sim`, and every holder of a `Machine`: `kiseki-gcode` runner, `kiseki-printer` daemon, most of the machine crate's 48 integration test files; stopping it at the `Machine` handle needs a `dyn` or enum there anyway | none: `Inner.kin` stays a concrete `Kinematics`, as today | none: `Arc<dyn …>` field |
| code size, compile time | the machine crate's generic code (most of its ~33 k lines of source, incl. machine.rs 6.7 k, queue.rs 2.7 k) monomorphised once per kind; codegen time grows with it | each method once per variant plus a `match`; as today | as today plus a vtable |
| call cost | inlined | one predictable branch, inlinable; with one variant the `match` folds away | indirect call, not inlined: a few ns |
| set of kinds | open | closed: a new kind is a new variant (host-only, one crate) | open (a test can inject one) |

**Call rates on the planning path** (estimated from the code, not
measured): per queued move two or three calls per motor (sites 11-13a:
limits, step-cap and segment-density shares) plus the forward map for single moves; at the densest
measured G-code (about 3000 moves/s, `motion-shaping-proposal.md` fact 2)
and 6 motors that is about 50 k calls/s. At a few ns per indirect call
that is about 0.1 ms per second of motion, under 0.01 % of a core. Segment
generation for the linear kinematics makes **no** kinematics call per
segment or per sample: it uses `MotorMap` constants taken once per motor
per run (site 14). The future fitted path (section 5.1) maps every sample
but is entered once per piece and motor, so dispatch is per piece, not per
sample.

So `dyn` would cost nothing measurable, and a generic `Machine<K>` would
spread a type parameter through machine, queue, sim, gcode and printer for
no measurable gain. **DECIDED (user, 2026-12-09): an enum** `Kinematics {
Linear(Linear) }` that implements `KinematicsModel` by delegating to its
variant. It is the simplest form that meets the preference for static
dispatch: no type parameter anywhere, no vtable, the compiler sees through
it while there is one variant. The trait stays as the contract each
implementation is written and tested against; a hot loop that wants a
monomorphised body (the future fitter) takes `K: KinematicsModel` and is
entered by one `match` per batch. The closed set costs nothing real:
kinematics are host code in one crate. A test-only non-linear kinematics
(section 6, slice 5) is a variant behind the `sim` feature.

### 3.3 Where it lives (DECIDED 2026-12-09, decision 2: A)

Config validation needs the shares too (sites 2, 3, 4), and today answers
them from `Role::row()`, a second copy of the rows. Options:

* **A. Module `kiseki_config::kinematics` (DECIDED, user, 2026-12-09).** The type, the
  trait and the implementations next to the roles and the kind they are
  built from; validation builds the kinematics from the resolved roles and
  asks it; `kiseki-machine::kinematics` re-exports it, so machine call
  sites keep their paths. kiseki-config already holds host maths of this
  kind (`ztilt.rs`, `stall.rs`). One copy of the rows.
* B. New crate `kiseki-kinematics` below `kiseki-config`, with `Axis`,
  `Role` and `KinematicsKind` moved into it and re-exported by
  kiseki-config. Cleanest layering, one crate more, the types move.
* C. Stay in `kiseki-machine`; config keeps `Role::row` for its two checks.
  Two copies of the rows; a delta would need its validation written twice.

### 3.4 Kind, roles and coordinates

* `KinematicsKind` selects the implementation in `from_config`, and only
  there. A `Role` names what a stepper drives in the `kinematics` node; its
  meaning is per kind (`Role::of(kind)` stays). `Role::row()` and
  `Role::moves()` go: the linear implementation holds the rows
  (`match (kind, role)`), validation asks the kinematics. A delta's tower
  roles are new `Role` values (names OPEN, the delta proposal's choice).
* **Toolhead coordinates fixed at X, Y, Z (DECIDED 2026-12-09, decision 3).** E stays outside
  the kinematics as the pose's fourth coordinate (`Motor.e`), so pressure
  advance and every extruder limit are untouched. Extra axes (a second
  carriage's U, rotary A/B) are not in scope; `Point` as a named type keeps
  widening it a type change, not a redesign.

## 4. The linear/non-linear split, and bit-identity

**How code asks.** `kin.linear() -> Option<&LinearMap>`. `LinearMap` is
today's `Kinematics` struct moved verbatim (`rows`, `pinv`, `new`,
`invert3`, `row`, the two maps): the same code in the same order. Rows are
fixed at construction from the config (the motor count varies per config,
so not compile-time constants); nothing about the arithmetic changes.

**What callers do with the answer.**

| caller group | linear | non-linear |
|---|---|---|
| maps, patterns (sites 6, 7, 21, 23, 26-28, 31) | trait methods; the linear bodies are the current expressions | same methods |
| shares along a move (11-13a) | `share_along`: `lo = hi = r0 u0 + r1 u1 + r2 u2` (same summation order); site 11 adds `e u_e` to it exactly as now | bounds over the stretch, `curv` adds a `v²` term (5.2) |
| constant shares (2, 8, 9, 16-19, 22, 24, 25) | `const_share` / `worst_axis_share` return the row entry | `const_share` where it exists (delta Z), `worst_axis_share` over the workspace, otherwise the motor-space homing path |
| affine map (10, 14, 15, 29, 33) | `linear()?.row(i)` builds `MotorMap` as now | the fitted path (5.1); until it exists bring-up refuses a kinematics without `linear()` |

**Guarantee.** (1) `LinearMap` is moved, not rewritten; (2) every linear
method body is the current expression of the site it replaces, and where a
site combined a row with other terms (site 11's extruder term, site 12's
`MotorMap`) the method returns the same intermediate value
(`lo == hi ==` the signed dot product) so the site's expression is
unchanged; (3) the queue, shaping and trajectory code keep consuming
`MotorMap`, built from `linear().row(i)` as now.

**Proof (slice 0, before any change; DECIDED 2026-12-09, decision 7: the
full fixture set below).** Golden digests recorded on `main`,
FNV-1a over the debug text like `planner_golden.rs` and
`shaping.rs` `UNSHAPED_STREAM`:

* every wire segment each simulated device received (`segment_log`), per
  device, for fixed jobs on: the Ender 3 fixture (cartesian; homing, a
  short print, `move_to`, `force_move`), `trident-manta-ebb36.kdl`
  (CoreXY, 3 Z, extruder on a CAN toolhead: sensorless X/Y and switch Z
  homing, Z tilt, bed mesh, a print with different X and Y shapers and
  pressure advance under the mesh; `corexy-4z-ebb36.kdl` has none of Z
  tilt, mesh or sensorless homing; and the same printer with limits made
  to bind, a homing that backs off on both belts and a CoreXY
  `force_move`), `configs/sim/trident-eddy.kdl`
  (eddy Z homing, guarded probing travel, one guard stop),
  `configs/sim/corexy-accel-ebb36.kdl` (CoreXY, 4 Z: homing, a resonance
  excitation);
* the homing and probing reports and the final `Position` (motor
  microsteps, toolhead `to_bits()`) of each job;
* a unit table: both maps and every share for a fixed set of points on
  both kinds, compared bit for bit (`f64::to_bits`).

The existing `planner_golden` and `UNSHAPED_STREAM` digests stay as they
are and must not change either. Every later slice runs these unchanged;
a slice that needs to re-record one is wrong by definition.

## 5. What a non-linear kinematics needs (sketch, not built)

Delta and polar are the test cases. For each need: what carries it, what
is left for the implementation.

### 5.1 Segments: fitted within the existing format and bounds

The device evaluates a segment only at its samples (`docs/motion.md`,
segment format). So the exact requirement is per sample: the emitted
position within the error bound of the ideal **at every sample**. The
planner keeps planning straight toolhead lines (lookahead and junctions
unchanged); for each motor the ideal at sample `k` is
`f_i(pose(t_k))`, `f_i` the forward map.

* **DECIDED (user, 2026-12-09, decision 4): fit against the exact
  position at each device sample.**
* **Hook:** a second source for `MotorGen`: besides "one quadratic over
  these samples" (`add_with`) and "one cubic" (`add_cubic`), "these exact
  sample values". The open segment is extended while one polynomial
  (order 2, else the cubic fit already built) through the anchoring rule
  stays within the merge tolerance of every exact sample it covers; the
  check is exact at the samples, so the existing bound
  (`tolerance + KINK_TOLERANCE` plus rounding, `trajectory.rs` "Error
  bound") holds unchanged. No derivative bound is needed from the
  kinematics.
* Cost: one forward map per sample per motor (a square root for a delta:
  20 k samples/s x 3 towers, well under 1 ms of CPU per second of motion,
  estimated), computed in one call per piece and motor.
* Left for later: the generator change itself, segment rates on CAN (a
  fitted delta tower needs more segments than a linear axis on curves;
  unmeasured), and the queue's batch boundaries (the fitter must see whole
  pieces, as shaping does).

### 5.2 Per-motor limits that vary along a move

* **Hook:** `share_along` and `split`. A move is split (like the bed mesh's
  `compensated_specs`, which already turns one logical move into several
  `MoveSpec`s with their own limits) where the shares change much; each
  piece gets `v <= V_i / max(|lo|, |hi|)` and
  `a <= (A_i - v² curv) / max(|lo|, |hi|)`: the motor's acceleration is
  `J·a + uᵀ H u v²`, so at constant toolhead speed a delta carriage still
  accelerates. Collinear pieces join at full speed (junction speed of a
  straight continuation).
* Left for later: how finely to split (a delta-specific rule), whether the
  lookahead needs a per-piece `v²` coupling beyond this conservative split.

### 5.3 Homing that is not along a toolhead axis

* **DECIDED (user, 2026-12-09, decision 6): `homing(axis)` is declared
  now**, with `PerAxis` built and `Motors{..}` declared for later.
* **Hook:** `homing(axis)`. `PerAxis` is today's code, needing
  `const_share` for every motor of the axis (true for both linear kinds,
  and for the Z axis of a polar printer). `Motors{..}` hands the axes to a
  motor-space homing: each tower to its own endstop, the reference set per
  motor (`offset_mm` from the endstop's configured carriage position), the
  toolhead from `toolhead_from_motors`, all of X, Y, Z homed at once
  (`homed: [bool; 3]` already expresses that).
* **The seam cannot hide:** three towers stopping each on its own endstop
  at the same time needs three stop groups on one device; `kiseki-fw-core`
  has `MAX_GROUPS = 2` (`groups.rs:13`). Either home the towers one or two
  at a time (motor-space approach of one carriage while the others stand:
  host-only), or raise the device constant (a firmware RAM change; whether
  the group count is part of the schema is to be checked then). OPEN for
  the delta proposal.
* Delta eddy or switch Z probing is exact even so: a pure Z move moves all
  carriages equally (`const_share(Z) = 1`), so triggered Z descents keep
  the exact single-move planner (site 18).
* Left for later: the back-off and blind moves (`axis_move`, `force_move`)
  are `PerAxis` only; a motor-space homing needs its own (motor jog).

### 5.4 Workspace that is not a box

* **Hook:** `check_move(from, to)` after the configured box check. A delta
  refuses a line that leaves the reach radius anywhere along it (the line
  can leave and re-enter between two inside end points); a polar printer
  refuses (or a later version routes around) a line that passes within a
  minimum radius of the centre, where the angle rate is unbounded.
  The box stays the bounding box (axis `min`/`max` in config).
* Left for later: config syntax for the radius and the delta geometry.

### 5.5 Forward map that is not least squares

* **Hook:** `toolhead_from_motors` returns `Option<Point>`: a delta's is
  three-sphere intersection, `None` for carriage positions no effector
  satisfies (only before homing). Least squares is the linear
  implementation's business (it is what makes several Z motors agree).
  Callers that report a position (sites 6, 27) treat `None` as "unknown",
  which they already do for unhomed axes.

### 5.6 Input shaping and pressure advance

* **Shaping in toolhead space (DECIDED 2026-12-09, decision 5).** `shaping::Stage` already
  computes the shaped channel pose (`pose_at`); a non-linear motor's ideal
  is `f_i(shaped pose(t_k))`, fed to the fitter of 5.1. Linear kinematics
  keep the exact per-motor taps (`motor_taps`), which are the same thing
  for an affine `f_i`. Resonances are measured on the toolhead (the
  accelerometer), so shaping where they are measured is the natural model;
  a polar bed's rotary inertia might later want a motor-space shaper on
  the angle motor (OPEN, later).
* **Pressure advance** acts on E, outside the kinematics: unchanged.
* **The seam cannot hide:** the step-rate and acceleration proofs of
  `host-architecture.md` "Limits: the proofs" (site 10,
  `mixed_axis_caps`) rely on every motor being a fixed mix of axes. A
  non-linear kinematics under shaping needs its own bound (for example a
  margin on the shares plus the generator's existing cap check as the
  defence); left for the implementation, flagged here.

### 5.7 Other things the seam cannot hide

* Single moves (`move_to`, `move_toolhead`, homing XY travel) use the
  exact one-segment-per-phase planner (`planner.rs`, site 18). A
  non-linear XY single move needs the fitted path; the simplest is to send
  such moves through the print-time queue. Pure Z moves of a delta stay
  exact.
* Z tilt (sites 4, 30, 32) is defined on independent pure-Z motors; it
  stays a linear-kinematics feature, refused at config load for a kind
  without `Role::Z` motors (already the case).
* Resonance excitation (site 29) emits per-motor cubics from constant
  shares; a non-linear version linearises at the test position or uses
  the fitter. Linear only for now; refused otherwise.

## 6. Features layered on the kinematics

| feature | through the seam |
|---|---|
| sensorless homing and stall tuning | AM via `axis_motors`; motor speed at the homing speed via `const_share` (`PerAxis` only); config validation uses the same method |
| eddy travel guard | F/I via the maps; the axes a stopped motor unhomes via `motor_axes` (the guard's comment asking for the pseudo-inverse column is answered) |
| Z tilt, bed mesh | mesh: toolhead-space, before the kinematics: unchanged. Z tilt: pure Z motors, motor offsets: linear only |
| resonance excitation and measurement | `linear()` for the per-motor cubic shares; measurement analysis is in toolhead space: unchanged |
| bit-exact mirror | motor space (wire segments): unaffected |
| telemetry and status position | `toolhead_from_motors` |
| simulator physics | `SimPrinter` holds the same `Kinematics` value for its maps; the mechanical plant takes the commanded toolhead from them; the bed's Z pivots stay pure-Z motors |

## 7. Behaviour on fault, stop, host loss and restart

The kinematics has no state of its own: motor offsets stay in `Motor`,
homed flags in `Inner`. Nothing changes on any path: a fault halts devices
as now; a triggered stop reports motor positions and the toolhead follows
from `toolhead_from_motors`; on host loss devices end at rest on their
planned path; a restart starts unhomed. For a non-linear kinematics, the
one new case is `toolhead_from_motors` returning `None` (status shows no
position; every move is refused until homing), which only happens unhomed;
after a triggered stop the machine faults on it (decision (a) of "Found
by the test-only variant").

## 8. Testing on the simulator (virtual time)

* Slice 0's golden digests (section 4) run in every later slice, in
  virtual time like every machine test; each new golden test that takes
  10 s or more goes on the slow list (`docs/development.md`).
* Unit tests per implementation of the trait's contract: `toolhead ∘
  motors` round trip, `jacobian` against finite differences of the forward
  map, `share_along` containing `jacobian·u` at sampled points,
  `axis_motors`/`motor_axes` consistent with the Jacobian. Written once
  over `K: KinematicsModel`, run for `Linear` (both kinds) now and for each
  later implementation.
* Slice 5: a test-only non-linear variant (a cartesian with a small
  smooth warp of X along Y, and the other non-linear answers each behind
  its own option) behind a test-only feature, enough to run every failure
  path of the seam end to end; it is the first fixture of the later
  fitted path. As built: "As built", slice 5.

## 9. Costs

* Firmware: none (no device code changes; flash and RAM unchanged).
* Wire: none; `SCHEMA_HASH` unchanged.
* Host CPU: at most one predictable branch per kinematics call; about
  50 k calls/s at the densest G-code (estimated, section 3.2). Unmeasured;
  the golden digests and the existing timing tests cover regressions.
* Host RAM: the same rows and pseudo-inverse as now, plus the `axis_motors`
  lists precomputed (a few dozen bytes).
* Code: about 1,300 lines touched in total over the slices (section 10),
  most of it mechanical.

## 10. Staged build plan

Each slice lands alone, changes no behaviour, and runs slice 0's digests.

| slice | content | crates | rough size | test |
|---|---|---|---|---|
| 0 | golden digests recorded on `main`: per-device segment streams, reports and positions for the cartesian and three CoreXY fixture jobs; the unit table of maps and shares | kiseki-machine (tests) | 350 lines of tests | the tests themselves, on `main` |
| 1 | the type: `LinearMap` moved verbatim, `Linear`, the `KinematicsModel` trait, `enum Kinematics`, `from_config`; re-export in kiseki-machine; existing `row()` calls compile through a temporary `linear().row()` | kiseki-config (or the location of decision 2), kiseki-machine | 400 | contract tests over `K: KinematicsModel`; digests unchanged |
| 2 | maps and patterns moved: status, telemetry, sim, guard, probe, eddy, stall membership (sites 6, 7, 20, 21, 23, 25-28, 31) | kiseki-machine | 200 | digests; guard and stall tests |
| 3 | shares and limits: `limits`, `move_spec`, `check_step_rates`, `driver_settings`, `measure`; `mixed_axis_caps`, `motor_map`, segment density and excitation through `linear()`; bring-up refuses a kinematics without `linear()` (sites 8-15, 29) | kiseki-machine | 250 | digests; shaping-limit tests |
| 4 | homing through `homing()` and `const_share` (sites 16-19, 22, 24); config validation through the type (sites 2-4); `Role::row`/`Role::moves` removed; the `kinematics.rs` module docs, `motion.md`, `dev/04-motion.md` and `host-architecture.md` describe the seam | kiseki-config, kiseki-machine, docs | 250 | digests; config tests; homing tests |
| 5 (optional) | test-only non-linear variant behind `sim`; refusal paths | kiseki-config, kiseki-machine | 150 | refusal tests |

Slices 2 to 4 touch disjoint areas and may be merged into one branch if
the reviewer prefers; slice 0 must land first. No hardware test: nothing
hardware-dependent changes (every claim is "the same segments as before",
proved on the simulator).

## 11. Older text that this touches

* `crates/kiseki-machine/src/kinematics.rs` module docs: "a non-linear
  kinematics would implement the same three operations": three are not
  enough (section 2); slice 4 rewrites them.
* `docs/motion.md` "Planner" and `docs/dev/04-motion.md` "Pose and
  kinematics": correct for today; pointers to this proposal added.
* `guard.rs:626` comment: answered by `motor_axes` (slice 2).
* `docs/motion-shaping-proposal.md` option B ("non-linear kinematics would
  need the same step anyway"): this proposal's 5.1 fits against exact
  samples instead of fixed-length cubic Hermite pieces; no conflict for
  the linear kinds.

## Decisions (user, 2026-12-09)

The user accepted the proposal and the plan on 2026-12-09, with all seven
decisions as recommended. What constrains later work is also in
`docs/decisions.md` ("Motion").

1. **Dispatch on the host: an enum of implementations** (`Kinematics`,
   one variant `Linear` today) implementing `KinematicsModel`; not
   `dyn`, not a generic `Machine<K>`. Within the user direction of the
   same day: no kinematics on devices; host `dyn` allowed but avoided.
2. **Location: a module in `kiseki-config`** (`kiseki_config::kinematics`),
   re-exported by `kiseki-machine`; config validation uses it instead of
   `Role::row`.
3. **Toolhead coordinates fixed at X, Y, Z**, the extruder outside the
   kinematics (`Motor.e`).
4. **Non-linear segments are fitted against the exact position at each
   device sample** (section 5.1); the trait needs only the forward map
   for it.
5. **Input shaping for non-linear kinematics in toolhead space**, then the
   forward map (section 5.6).
6. **`homing(axis)` declared now**: `PerAxis` built, `Motors{..}` declared
   for a later motor-space homing.
7. **Slice 0 covers the full golden fixture set** of section 4 (Ender 3;
   CoreXY with Z tilt, mesh, shapers and pressure advance (on the Trident
   config, 3 Z: the 4-Z config has none of them; slice 0 as built); eddy
   Trident with the guard; the accelerometer CoreXY with an excitation).

Still OPEN (for the later delta or polar work, not for this seam): tower
role names (3.4); concurrent tower homing against the devices' two stop
groups (5.3); how finely to split non-linear moves and the `v²` coupling
in the lookahead (5.2); a step-rate bound for non-linear kinematics under
shaping (5.6); a motor-space shaper for a polar bed (5.6).

## As built

Each slice of section 10 adds its entry here (what was built, deviations
from this design, the golden digests unchanged).

**Slice 0 (K-588), built on the simulator.**
`crates/kiseki-machine/tests/integration/kin_golden.rs`: six jobs (Ender 3;
the Trident with Z tilt; the Trident with a bed mesh and a shaped print;
the Trident with limits made to bind, a Y homing that backs off on both
belts and a CoreXY `force_move`; the eddy Trident; the 4-Z CoreXY with a
resonance excitation) pin per device and motor every segment request
(with each stream's start tick and end flag), the TMC2209 writes, the
reports and the positions (machine, status and telemetry), plus a table of
both maps and the shares. Deviations from the text above: Z tilt, mesh,
sensorless homing and the print run on `trident-manta-ebb36.kdl` (3 Z),
not on `corexy-4z-ebb36.kdl`, which has none of them (the 4-Z config
keeps homing and the excitation); the Trident runs fewer probe touches and
a 3x3 mesh (run time). Needed one change in `kiseki-sim`: its output log
gained `stream_starts` (motor, start tick, end flag per stream start), as
the segment log drops those. Sites 11 and 13 (per-motor limits), 16 and
17 (coupled back-off, CoreXY `force_move`) are pinned only by the
`trident_bind` job; sites 6 (status, telemetry positions) by the `events`
entries. Not pinned by slice 0 but by existing tests the slices also
run: sites 2, 9, 10, 12, 13a, 22, 23, 29.

**Slice 1 (K-589), built on the simulator.** Module
`kiseki_config::kinematics` (`crates/kiseki-config/src/kinematics.rs`),
re-exported whole by `kiseki_machine::kinematics` (the old file there is
now only the re-export):

* `LinearMap`: the former `Kinematics` struct moved verbatim (`new`,
  `invert3`, `row`, `motors`, both maps, `axis_motors`: the same
  expressions in the same order). Only the `kind` field left it (it moved
  to `Linear`), so `LinearMap::new` takes the rows alone.
* `Linear` (kind, `LinearMap`, the `axis_motors` lists precomputed) and
  the `KinematicsModel` trait with the surface of 3.1, `Point`, `Share`,
  `Unreachable`, `HomeKind`; the linear bodies as the table of 3.1 gives
  them (`motor_axes` from the pseudo-inverse column, `share_along` the
  signed dot product in the limit code's order with `curv = 0`,
  `worst_axis_share` the row entry's magnitude, `homing` `PerAxis`,
  `check_move` `Ok`, `split` `[1.0]`).
* `enum Kinematics { Linear(Linear) }` implementing the trait by a `match`
  per method; `Kinematics::from_config` (by kind) and `Kinematics::new`
  (kind and explicit rows, for tests).
* Deviation: the machine's call sites (every row, both maps and
  `axis_motors`) compile through a temporary infallible
  `Kinematics::linear_map()` rather than through the trait. The trait's
  maps return `Result`/`Option`; what "unreachable" and "no position"
  mean at each site is slice 2's work (sites 6, 7, 27, 31), so slice 1
  leaves those sites on today's signatures. The golden table test and
  the planner test call the trait (test code may unwrap). The shim is
  removed by slice 4 (K-592): slices 2 and 3 (K-590, K-591) move their
  sites off it, and K-592's done criteria include deleting the method
  with no call site left.
* Conventions the trait doc states (the linear bodies already follow
  them, pinned by the contract tests): "workspace" is the configured box
  intersected with what `check_move` accepts; a motor index past
  `motors()` answers as for a motor nothing moves (zero Jacobian row,
  `const_share` `Some(0.0)`, `motor_axes` all false, a zero `Share`),
  never a panic; `toolhead_from_motors` wants exactly `motors()` entries
  (else `None`); `share_along` has a unit `u`, `len >= 0`, signed
  `lo <= hi`, `len == 0` the rate at `from`, an unbounded rate
  `f64::INFINITY` (never NaN) with `check_move` the one that refuses such
  a move (5.4); `split` is strictly increasing in `(0, 1]` ending at
  `1.0`. `Kinematics::new` matches the kind exhaustively, so a new kind
  cannot silently build a linear map. Not done: `Display` for
  `Unreachable` (slice 2 needs it first).
* Contract tests over `K: KinematicsModel` (`crates/kiseki-config/tests/kinematics.rs`),
  run through the enum and on `Linear` for the Ender 3 fixture, the
  Trident (3 Z), the 4-Z CoreXY and an explicit two-Z cartesian. Slice 0's
  digests, `planner_golden` and `UNSHAPED_STREAM` unchanged.

**Slice 2 (K-590), built on the simulator.** The map and membership sites
(6, 7, 20, 21, 23, 25-28, 31) call the trait; none of them uses the shim
any more. `Unreachable` has a `Display`. What a failed map does:

* **Forward map, commanded moves** (`move_toolhead`, the guarded travel's
  plan; `near` = where the motors stand): `Unreachable` refuses the move
  before anything is sent, as `MachineError::Refused("X.. Y.. Z..: the
  kinematics cannot reach it: ..")`. `Machine::motor_targets` returns that
  refusal too (it now returns a `Result`). Queued moves are not mapped
  here (segment generation, slice 3); `check_move` is not called yet.
* **Inverse map, internal** (`Inner::toolhead`, so `pose`, `queued_pose`
  and the ~50 homing, probing, Z tilt, mesh and stall readers): a `None`
  is the new `MachineError::NoPosition` ("no toolhead position for the
  current motor positions; home first"), returned with `?`. Every such
  reader runs before a move is sent or after one has ended (motors at
  rest); stall homing and tuning restore their drivers on every exit
  (`with_stall_drive`); a failure after motion goes to the handling the
  operation already has (homing unhomes the axis, the probes lift back,
  the eddy calibration unhomes Z). Z tilt's eddy re-homing after
  corrections reads the toolhead to shift the Z reference: without one,
  Z is left not homed and the error is the usual Z tilt one (corrections
  applied, Z not homed). The queue's stop (`stop_window`, nothing
  committed yet) cannot plan a stop without a pose: it faults the machine
  through the queue's existing `Lost` path. Best-effort readers
  (`probe_safe_lift`, `mesh_readout`, the coil check after X/Y homing)
  answer "unknown" instead.
* **Inverse map at a trigger**: the switch probe's descent returns
  `NoPosition` (motors stopped); the travel guard's stop handling faults
  the machine (it cannot unhome, lift or report honestly without the
  trigger and stop positions; no guard stop record is kept for clients,
  and the switch probe and the guard differ on the same condition: both
  left to K-593); its lift report takes the lifted Z as
  unknown when there is none.
* **Reports** (status, `Machine::position`, telemetry): no position on
  every axis, as for an unhomed axis (`None`), and no mesh readout.
* **Simulator** (`Phys`): no toolhead for the simulated motors panics
  with a message (test infrastructure); an unreachable start position is
  `SimPrinter::spawn`'s error.
* Membership: `axis_motors` for the eddy and switch probe resolution, the
  eddy overshoot report, the stall DIAG device check and the drivers
  switched for sensorless homing (site 20, was `Role::moves`);
  `axes_sharing_motors` composes `axis_motors` with `axis_motors`; the
  guard's unhoming uses `motor_axes` (section 11's comment answered).

None of these failures can happen with `Linear`; the error paths are
covered by unit tests of the refusal and its text, and wait for the
test-only non-linear variant (slice 5, K-593) to run end to end. Slice
0's digests, `planner_golden` and `UNSHAPED_STREAM` unchanged.

**Slice 3 (K-591), built on the simulator.** The share, limit and
affine-map sites (8-15, 29) no longer use the shim; every expression keeps
its operations and order, so the linear values are the same bits:

* **A kinematics without `linear()` is refused at config load**
  (`kiseki-config` `kinematics::exact_map`, called by validation on the
  kinematics it builds from the resolved roles): "this kinematics needs
  fitted segments, which this version does not have", at the
  `kinematics` node. So `kiseki-printer check` fails, the daemon shows
  `config-error` (no retry), and no one-shot mode or `--sim` opens
  anything. Bring-up keeps the same check (`machine.rs` `exact_map`,
  right after `Kinematics::from_config`) as a backstop for a machine
  built another way: there the links are already open, but no device
  has been identified, configured or energised. The map is cloned once into `Inner::lin`; `motor_map`
  (site 14, so 12, 13a, 15 and the excitation's `c`), and the
  per-motor `max-accel` of `mixed_axis_caps` (site 10) read it. No later
  `None` arm exists: the exact path cannot be reached without the map.
* **Shares.** `move_spec`'s `max-accel` (site 11): `share_along` with the
  pose direction's X, Y, Z part, then `+ e u_e`, the larger magnitude of
  `lo` and `hi` (`lo == hi` for the linear map, so `|r·u + e u_e|`
  exactly). `limits` (site 13) takes `at: Option<(start, length)>`:
  `share_along` where the start is known (`move_toolhead`, the guarded
  travel), else (homing approaches and back-offs, `force_move`, Z tilt's
  motor corrections, stall tuning) the dot product of the
  `const_share`s, a missing one along the move an infinite share (speed
  0, refused by the planner). `check_step_rates` (site 9),
  `driver_settings`' TCOOLTHRS (site 8, was `Role::row`; it now takes the
  kinematics) and the excitation's `max-accel` share (site 29):
  `worst_axis_share`.
* **Deviation: sites 12 and 13a stay on `MotorMap`.** Their expression is
  `Σ_j c_j u_j` with `c_j = r_j · spm · sign` (the extruder term
  included), which no share method reproduces bit for bit (`(r·u) k`
  rounds differently). They are the linear fast path through `linear()`
  that section 4 allows; a fitted kinematics will need its own step cap
  and segment density per piece.
* **Queued and commanded moves are checked** before anything is queued
  or sent: `move_spec`, through which every print-time queue move passes
  (bed-mesh pieces included), calls `check_move` and the forward map on
  its motor-frame line and refuses with the existing `Refused` (nothing
  queued, `last_dir` restored by `compensated_specs`); `move_toolhead`
  and the guarded travel gained `check_move` next to slice 2's forward
  map. Nothing of the check enters the move's arithmetic. The trait's
  `share_along` contract is stated on the path parameter `s`: `u =
  dp/ds`, `|u| <= 1`, shorter than unit when the path also counts the
  extruder (`move_spec` passes the pose direction's X, Y, Z part and the
  4-D length, so normalising there would round differently), zero for
  an extrude-only move (a zero `Share`); the contract tests cover both.
* **Tests that make the moved sites bind** (`kin_limits` in the
  machine's integration tests, plain assertions, no digest): `force_move`
  on CoreXY diagonals at the belt step cap (`limits` with no position),
  the mixed-shaper `max-accel` caps, the excitation's belt `max-accel`
  share, and an extruder `max-accel` on an extrude-only move. A Z
  motor's term in the no-position `limits` cannot bind on a linear
  config (bring-up's step-rate check keeps it above the Z limit), so
  no test pins it.
* `split` is not called (non-linear moves are refused at bring-up).
  Moves without a toolhead position (homing, `force_move`, Z tilt
  corrections, the resonance excitation) are not checked against the
  workspace: homing is slice 4's, the excitation is linear only.
* Left on the shim for slice 4 (K-592): homing.rs (7 sites) and
  `eddy_probe.rs` `set_axis_here`; `Role::row` in `stall.rs` (sampler
  TSTEP). The refusal and the unreachable-move paths wait for the
  test-only variant (K-593) to run end to end; unit tests cover the
  refusal texts, the validation check on a kinematics without
  `linear()` (a stand-in model in the contract tests) and the linear
  map's exactness. Slice 0's digests,
  `planner_golden` and `UNSHAPED_STREAM` unchanged.

**Slice 4 (K-592), built on the simulator.** Homing and config
validation ask the trait; `Kinematics::linear_map()`, `Role::row()` and
`Role::moves()` are gone. The rows are written once, in
`Linear::from_roles` (`match role`: validation lets only a kind's own
roles and `e` through, so the role alone picks the row);
`Kinematics::from_roles` builds the kinematics from a kind and the
steppers' roles, and `from_config` calls it.

* **Homing** (sites 16-19, 22, 24). `home` (every named axis, before the
  first moves), `home_axis` and `STALLGUARD_TUNE` refuse an axis whose
  `homing(axis)` is `Motors` (`motors_homing_refusal`, a `Refused`:
  nothing armed, energised or moved); Z tilt, which ends by homing Z
  again, asks the same for Z up front and refuses with its Z tilt error
  before anything moves (bed mesh and the eddy calibration do not
  home). `PerAxis` is the old code with each row entry read as
  `const_share` (`Inner::axis_share`): `axis_move`,
  `force_move` (an axis with `d = 0` needs no share), `plan_triggered`
  (members from `axis_motors`), `set_reference` (pure motors: the other
  two shares `Some(0.0)`), `set_axis_here`, the sensorless sampler's
  TSTEP. Same operations in the same order, so the same bits.
* **No position needed before the reference** (the K-590 review's
  finding 3). `Inner::homing_coord` gives an axis's coordinate for motor
  travel: the toolhead's when `toolhead_from_motors` answers (always for
  the linear kinds, the value the old `toolhead()?[axis]` read), else the
  axis travel on its first motor with a non-zero constant share, whose
  origin is arbitrary. The travel, progress and report numbers (the
  approach's travel, the eddy approach's `ran` and steps, the stall
  helper's `moved`) are differences of it; a shift or correction against
  a coordinate without a position is reported as 0. `set_reference`
  without a position references the motors that move only the axis on
  their own and is a homing error for a coupled motor (nothing changed).
  The bounded back-off and the eddy approach's floor need the axis's
  position; without one they count the axis as unknown (blind back-off,
  unhomed approach bound). The stages that need X/Y (Z's move to
  `xy-position`, the eddy coil's in-place check and its travel) are
  refused before motion when there is no position, and their reads after
  validation are homing errors (`NO_POSITION_FOR_HOMING`), never
  `NoPosition`'s "home first". After the reference (fix round of the
  K-592 review, finding 1) the retracts go through
  `Inner::retract_axis_to`: a toolhead move where the kinematics gives a
  position (the old arithmetic, unchanged), else a move of the axis's own
  motors from `Inner::referenced_coord` (the coordinate the reference
  left on the motors that move only this axis; a coupled motor without a
  position is a homing error). The bounded back-off of a homed axis and
  `STALLGUARD_TUNE`'s limit check read `referenced_coord` too. So an axis
  whose motors move only it homes completely without a position; the
  stages that need X/Y stay refused (an eddy Z behind X and Y that only
  give a position once all three are homed cannot home).
* **Constant shares checked at load** (the K-591 review's note 4):
  validation runs `per_axis_homing_shares` for every axis with `homing`
  next to `exact_map`: a `PerAxis` axis with a motor lacking a
  `const_share` fails at the `kinematics` node ("axis X: stepper `..`
  moves X by different amounts at different places ..."), so homing never
  reaches a speed-0 plan at homing current.
* **Config validation** (sites 2-3). Built once from the resolved roles
  before the axes are read: `resolve_stall` and the homing current check
  take the axis's `axis_motors`, the sensorless speed check the stall
  stepper's `const_share`, the "no `axis`" check whether `axis_motors` is
  empty. Same numbers and messages for every config that loaded before.
  Deviation: when the roles make no kinematics (a role missing, already
  an error; or motors that do not determine X, Y and Z, refused at the
  end as before) those checks are skipped, so a config that already fails
  can lose a secondary message. Site 4 (`ztilt.rs`, `role == Role::Z`) is
  unchanged: it compares roles, it does not use the rows.
* **Error exits added**, each leaving what its function promises:
  `set_reference` (after the trigger, motors at rest: the axis is unhomed
  by `home_axis`, sensorless drivers restored by `with_stall_drive`),
  `axis_move`/`force_move`/`plan_triggered` (refused before anything is
  sent; `force_move` before it unhomes), `set_axis_here` (refused before
  any offset changes; Z tilt's eddy re-homing unhomes Z and returns its
  usual Z tilt error, the eddy calibration sweep unhomes Z, eddy homing
  unhomes Z through `home_axis`), the `Motors` refusals (before
  anything), `retract_axis_to` without a position (a coupled motor, or a
  target outside the limits: after the reference, motors at rest; the
  axis is unhomed by `home_axis`, drivers restored by
  `with_stall_drive`), Z tilt's `Motors` check (before anything). None
  can happen with `Linear`.
* Tests: the contract tests gained the constant-share check (a stand-in
  model without a share along X is refused with the stepper's name; a
  `Motors` axis is not asked) and the refusal texts; a unit test pins
  that homing's texts never say "home first"; a config test pins the
  "no `axis`" check next to another error. The end-to-end runs of the
  refusals and of homing without a position wait for the test-only
  variant (K-593); the fix round ran them once with a local hack (no
  position until every axis is homed), removed again (slice 5 runs them
  for good). Test code that used `Role::moves` has its own fixture
  (`role_moves`). Slice 0's digests, `planner_golden` and
  `UNSHAPED_STREAM` unchanged.

**Slice 5 (K-593), built on the simulator.** The test-only kinematics
and the end-to-end runs of every failure path slices 2 to 4 added.

* **The variant.** `kiseki_config::kinematics::testing::TestKin`, the
  `Kinematics::Test` variant and `KinematicsKind::Test(TestPreset)`. It is
  the exact linear map of the config's steppers (cartesian or CoreXY
  rows) with each non-linear answer behind its own option of
  `TestOptions`: `warp` (X warped along Y, `x' = x + a sin(y / 20)`: a
  genuinely non-linear map, `linear()` `None`), `reach` (a disc in X/Y it
  reaches, or one it does not; `check_move` refuses a line that leaves or
  crosses it), `blind` (no position while a motor's travel is in a band)
  and `no_position` (a switch the test sets at any moment), `varying` (no
  `const_share` along an axis), `spread` and `worst_extra` (wider
  `share_along` bounds, a larger `worst_axis_share`), `motors_homing`
  (`HomeKind::Motors`) and `gate` (a switch turning `varying` and
  `motors_homing` on after the printer homed). Options are per instance
  (a config field, `PrinterConfig::test_kinematics`, set by
  `testing::install`), not global state; the switches are shared by the
  clones of one config, so the machine and its simulator see the same.
* **Invariant.** Without `warp` every answer other than the linear one is
  a conservative statement about that same map, so the forward map equals
  `linear()`'s wherever it answers and the inverse wherever it answers;
  the simulator's physics now runs on `linear()` where the kinematics
  offers it (for the linear kinds the same expression as before, so no
  golden digest moved), so host and simulated mechanism agree. With
  `warp` both maps are the warped ones. The contract tests gained a
  general part, `contract_any` (round trip where both answer, agreement
  with `linear()`, what `check_move` accepts reachable, structure and
  constant, worst and along-the-line shares against the Jacobian, the
  Jacobian against finite differences, `curv` against second
  differences), run on every option alone, all together, and on the
  linear kinds, with lines that graze a region's edge added to the
  sampled lines (`edge_lines`: a `check_move` that accepts a line 0.1 %
  inside a keep-out disc is caught); the trait's "Conventions" now state
  what the contract was silent on (the maps agree with `linear()`; an
  accepted line is reachable; which answers may be conservative, in
  which direction, and what each costs on today's machine: wider
  `share_along` bounds and a larger `worst_axis_share` cost speed or
  bring-up, a missing `const_share` costs availability, and a missing
  position after a triggered stop is a fault, not an inconvenience).
  The review found the first wording ("each costs speed or
  availability, never safety") false on two counts, both fixed: a missing
  position after a probe trigger left the machine Ready and homed with
  the nozzle in the bed (now a fault, decision (a)), and the sensorless
  TCOOLTHRS came from `worst_axis_share`, so a worst share stated over
  twice the true one turned StallGuard off at the homing speed (now the
  stall stepper's exact `const_share` along its homing axis; for the
  linear kinds the same number, the golden TMC writes unchanged).
* **Absent from real builds.** The variant, its kind and its config names
  (`kinematics "test-warp"`: no exact map; `"test-varying-x"`: X without
  a constant share) are compiled only with `cfg(test)` in `kiseki-config`
  or its `test-kinematics` feature, which only the dev-dependencies of
  `kiseki-config`, `kiseki-machine`, `kiseki-gcode` and `kiseki-printer`
  enable (resolver 3: dev-dependency features do not reach a normal
  build). Deviation from 3.2: not the `sim` feature, which the daemon
  always builds (`kiseki-printer` depends on `kiseki-machine/sim` for
  `--sim`), so `sim` would have put the variant in the release daemon.
  A release `kiseki-printer check` on a config naming `test-warp` fails
  like any misspelt kind (`unknown value "test-warp"`, expected
  `"cartesian"`, `"corexy"`); so does the binary a workspace test build
  links (another member depends on `kiseki-printer` normally), so the
  daemon's refusal is tested in process.
* **Tests** (`kin_nonlinear` in the machine's, G-code's and the
  daemon's integration tests, the contract tests):
  bring-up's backstop and the step-rate check on the worst share; config
  load (what `check` prints) and the daemon's `config-error` (no
  machine, no simulated printer, no retry); unreachable single, guarded and queued moves (a
  bed-mesh piece included) with nothing sent or queued; print jobs
  refusing a G1, an arc, a macro and an exclude-object rejoin; no
  position in status, `position`, telemetry, the mesh readout and the
  object model, in moves, the guard stop (faults), the switch probe, the
  queue's stop and Z tilt's eddy re-homing (the switch probe and the guard
  fault); a refused mesh piece restoring the last queued direction; the
  eddy calibration sweep refused with Z left unhomed; motor-space homing refused up
  front (`G28`, `STALLGUARD_TUNE`, Z tilt); homing with no position
  (switch and sensorless pure axes as on the linear kinematics, CoreXY
  belts a homing error, eddy Z the documented limit); moves without a
  constant share refused before they move; wider and worst shares in the
  limits; the stall threshold independent of the worst share (X homes by
  its stall with the worst share stated 4 x); the daemon refusing the
  file again on `config.reload` through its own loader; the simulator's
  panic and unreachable start; and, pinned as a known defect, homing
  refused on unhomed coordinates (K-613).
* **Fixed** (failures of slices 2 to 4's handling the variant showed):
  the probe travel lowered Z to its travel height before an X/Y travel
  the kinematics refused, and then said "nothing was sent, machine
  unchanged": both legs are now checked before the first moves
  (`probe_travel`). A retract without a position moved every motor of the
  axis by the first motor's distance, so motors that stood apart after
  the reference stayed apart: each now goes to its own target (slice 4
  delta review, note 1; the test fails on the old code). The homing texts
  without a position named the axis twice ("homing Z: homing z: ...") and
  blamed motor-space homing; `STALLGUARD_TUNE`'s said "homing" (note 3).
  After the review: the switch probe's stop without a position faults
  (decision (a)); TCOOLTHRS from `const_share`; a print job's refusal
  text says "refused; the job stops (motion already sent is not undone)"
  instead of "machine unchanged", since the job's failure stops the
  queue and a refusal is of one move, not of the line (an arc's earlier
  chords and a macro's earlier moves may have run; `Job::fail`; for every
  kinematics, text only; the unknown-command text no longer repeats "the
  job stops"). After the delta review: bring-up records per stepper
  whether it wrote stall detection on (`Inner::stall_detect`: TCOOLTHRS
  not 0, which a computed value never is, `tmc2209::tstep` being at least
  1), and sensorless homing (in its validation, before anything moves)
  and `STALLGUARD_TUNE` (where the drivers are switched,
  `with_stall_drive`) are refused on that record, so a share that appears
  after bring-up (the variant's `gate`) cannot run an approach with DIAG
  off (`sensorless_homing_refused_when_bring_up_left_detection_off`).
* Not covered, and why: `stop_window`'s branch with nothing committed (a
  run is opened and its first piece committed in one engine step, so no
  stop request lands between them: the branch is a backstop, the test
  shows the stop without a position running on the planned path
  instead); the retract between the fast and slow approaches leaving the
  limits (homing's validation checks the same target before anything
  moves, so the mid-retract check is a backstop; the test pins the
  validation refusal, note 2); a resume after a pause (a pause stops in
  place and a resume sends no move of its own).

## Found by the test-only variant

Fixed, no decision needed (K-593 delta review, finding 1):

* **A stall motor's detection can disagree with the kinematics asked
  later.** TCOOLTHRS is written at bring-up; a kinematics whose
  `const_share` changes after construction (breaking the contract, as
  the variant's `gate` does) let a sensorless approach run its full
  length with DIAG off. Fixed by construction: the homing-time check reads
  what bring-up wrote, not the kinematics (As built, slice 5). No
  cartesian or CoreXY printer could reach it (`Linear::const_share` is
  always `Some`).

Decisions (a) to (d), DECIDED 2026-12-09 (the user agreed with the
recommendations); each is pinned by a test:

* **(a) A triggered stop with no toolhead position faults the machine,
  in the switch probe as in the travel guard (DECIDED 2026-12-09).** The
  stop has already happened on the device; then, if the kinematics gives
  no toolhead position for where the motors stand (or, triggered, where
  they were at the trigger), the machine faults through the normal fault
  path: heaters off, every device halted, every axis unhomed, the queue
  dropped. The message says that the descent stopped and where the
  nozzle is is unknown, never "home first". Before this the switch probe
  left the machine Ready with every axis homed and the nozzle in the
  bed, and a `G28` from there drove it another 1 mm in (the review's
  experiment, now `switch_probe_trigger_without_a_position_faults`).
  Homing triggers are not of this shape: homing unhomes its axis first
  and a failed homing leaves the axes unhomed (a coupled motor without a
  position is a homing error). Also in `docs/decisions.md`. A possible
  later refinement, not built: before faulting, lift Z on its own motors
  where only they move Z (their `const_share`, the motor-space move a
  retract without a position makes).
* **(b) The guard's no-position fault keeps no guard stop record
  (DECIDED 2026-12-09).** The fault text says what happened; no
  `kiseki-api` change.
* **(c) Eddy Z (or `xy-position` Z) behind X and Y that give a position
  only once Z is homed is refused after X and Y have homed, as now
  (DECIDED 2026-12-09).** `G28` homes X and Y, then Z's validation
  refuses and every axis ends unhomed; Z never moves. Refusing up front
  would need to know whether the kinematics will give a position after X
  and Y home, which the trait cannot say; such a kinematics homes
  `Motors`, all axes at once.
* **(d) An exclude-object rejoin across an unreachable region fails the
  job cleanly, as now (DECIDED 2026-12-09).** On a workspace that is not
  convex the rejoin goes straight from where the last printed object
  ended to where the next starts, and the kinematics refuses a line the
  sliced path went around: the job fails like any refused line (heaters
  off, Ready, homed), the text naming the line and the segment. Rejoining
  along the excluded object's travel or routing around waits for a
  kinematics with such a workspace (a polar printer's centre).

PROPOSED, not decided (the user decides; Lific K-613):

* **Reach checks only on fully homed positions; `PerAxis` homing stages
  in motor space until then.** Evidence: with a reach disc of radius 150
  around the bed centre and the toolhead at the centre, `G28` fails with
  `Homing X: move X0 Y0 Z0 -> X5 Y0 Z0: the kinematics cannot reach it:
  the line X0 Y0 -> X5 Y0 leaves the ... disc (after the axis had moved:
  the axis is not homed)`: Y 0 and Z 0 are the motor counters' start
  values, never where the toolhead was; the same fictitious coordinates
  can as well accept a line the mechanism cannot make. The rule: the
  machine asks `check_move` and `motors_from_toolhead` only about
  positions whose three coordinates are homed (or set by
  `set_axis_here`); until then a `PerAxis` axis's homing stages are
  motor-space moves along `const_share` (the per-motor path
  `retract_axis_to` takes without a position) whenever another axis is
  unhomed; Z's move to its `xy-position`, with X and Y homed and Z
  unknown, needs a Z-free check or the Z of the previous reference.
  Today's behaviour is pinned by
  `homing_reach_check_on_unhomed_coordinates_known_defect`. Needed before
  any non-box kinematics, not for cartesian or CoreXY.

Limits of the seam (not fixed):

* **The workspace is asked about unhomed coordinates** during homing: a
  defect in how slices 2 to 4 call the seam, not only a limit of it; the
  rule that would fix it is PROPOSED above (K-613).
* **Straight lines are assumed between reachable points** by the
  exclude-object rejoin (above) and by every caller that composes a move
  from two points; each such line is checked (now including the probe
  travel's two legs), so the result is a refusal, never an unchecked
  move.
* **Texts past validation.** A homing or stall move along an axis
  without a constant share fails as "bad move: ... speed 0" and a switch
  probe descent's refusal is prefixed "homing Z:"; validation refuses the
  configs that reach them, so only an installed test kinematics sees them.
