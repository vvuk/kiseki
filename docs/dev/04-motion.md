# 4. Motion

The host plans motion and sends each motor a stream of short polynomial
pieces. The device evaluates them with integer arithmetic at a fixed rate
and emits the resulting steps. Host and device run the same arithmetic, so
the host always knows the device's position exactly without asking.

The reference is [`docs/motion.md`](../motion.md): the format, limits,
error bounds and the planner.

## The pipeline

```mermaid
flowchart TB
    A["Host: moves (pose, speed)"]:::host
    B["Host: lookahead sets junction speeds"]:::host
    C["Host: pieces of constant acceleration"]:::host
    D["Host: segments per motor"]:::host
    E["Stream under credit"]:::wire
    F["Device: queue per motor"]:::device
    G["Device: evaluator at 10-20 kHz"]:::device
    H["Device: step pulses"]:::device
    A --> B --> C --> D --> E --> F --> G --> H
```

## Segments and the evaluator

A **segment** is a polynomial of order at most 3 in time, for one motor,
sampled once per motion tick. It is stored as forward differences, so
evaluating a sample needs additions only:

```text
position += d1;   d1 += d2;   d2 += d3;
```

Position carries over from the previous segment, so the trajectory is
continuous by construction, and position is never sent on the wire. Each
segment supplies fresh `d1`, `d2`, `d3` and a duration in motion ticks.

**Fixed point.** All internal quantities use one scale with 55 fractional
bits (`FRAC_BITS`). `d1`, `d2`, `d3` are `i64`. Position is kept as a whole
microstep count plus a 55-bit fraction, so one sample costs a few 64-bit
additions, a shift and a mask, with no 128-bit arithmetic on the per-tick
path. The carry out of the fraction is the number of whole microsteps to
emit in that tick, so the evaluator generates the steps as a by-product.

**Wire format.** `WireSegment` carries only as many fractional bits per term
as its duration needs (`d1_frac_bits`, `d2_frac_bits`, `d3_frac_bits`), so a
typical segment is 14 to 19 bytes with its header. `Segment::internal` shifts
the wire terms up to the internal scale exactly; everything after that is the
same integer arithmetic on both sides.

**Limits.** `validate` rejects any segment whose intermediate values could
leave the documented ranges: position within ±2^30 microsteps
(`POSITION_LIMIT`), per-tick delta at most 127 microsteps (`D1_LIMIT`),
duration at most 2^24 ticks (`MAX_DURATION`), cubic segments at most 2^18
ticks (`MAX_CUBIC_DURATION`). Inside those ranges nothing can overflow. The
sample loop uses wrapping arithmetic regardless, so it cannot panic on any
input.

**Error.** The evaluator is exact; nothing accumulates per tick. The only
error is the host rounding ideal coefficients to the wire grid, which
`docs/motion.md` bounds ("Error bounds"). The host's generator also anchors
every segment on the ideal position of its last sample, so errors do not
accumulate across segments either.

Code: `Segment`, `validate`, `prepare`, `Prepared`, `end_state`,
`Evaluator::{load, load_prepared, tick, advance, stop}`.

## Bit-exactness

The requirement: for identical segments, host and device produce identical
positions, bit for bit.

* The device runs the sample loop (`Evaluator::advance`).
* The host keeps a `Mirror` per motor (`kiseki_host::motion::Mirror`) and
  advances it with the closed form (`end_state`, `state_after`), which is
  proven equal to the loop by the property tests in
  `crates/kiseki-motion-eval/tests/prop.rs`.
* The host checks periodically and at the end of every run that the position
  the device reports (`kiseki/motion/pos`) equals the mirror exactly. A
  difference is `HostError::PositionMismatch` and faults the machine.

This has two consequences. The host can turn a trigger tick reported by a
device into an exact motor position, without the device keeping any step
history ([chapter 8](08-triggered-stops.md)). And a move that ends
anywhere but at the mirror's position is detected.

Any change to the evaluator is a protocol change. The schema hash covers the
wire types but cannot see arithmetic, so evaluator changes also keep a frozen
reference copy (`kiseki-motion-eval`'s test-only `reference` module) to
compare against.

## Host side: from moves to segments

Code: [`crates/kiseki-machine/src/`](../../crates/kiseki-machine/src/)
`lookahead.rs`, `trajectory.rs`, `queue.rs`, `planner.rs`.

### Pose and kinematics

The pose is `(x, y, z, e)` in millimetres, with `e` the filament position.
`Kinematics` maps a pose to motor positions. Two models exist, cartesian and
CoreXY (`a = x + y`, `b = x - y` in belt travel); both are linear, which the
generator relies on. The type lives in `kiseki-config`
([`kinematics.rs`](../../crates/kiseki-config/src/kinematics.rs), re-exported
as `kiseki_machine::kinematics`): the `KinematicsModel` trait (maps, shares,
`linear()`, homing kind, workspace checks), the `Kinematics` enum of
implementations the machine holds (one variant, `Linear`, built from the
rows of a `LinearMap`), chosen by `Kinematics::from_config`. Config validation
refuses a kinematics without `linear()` ("needs fitted segments",
`kinematics::exact_map`), so such a config fails to load and nothing is
opened; bring-up takes `linear()` once (`machine.rs` `exact_map`, the
same check as a backstop, stored as `Inner::lin`); the exact-segment path (`motor_map`, the shaping
step-rate proof, the resonance excitation) builds its `MotorMap`s from it.
Per-motor limits ask the trait: `share_along` for a move whose start is
known (the print-time queue's `move_spec`, `move_toolhead`, the guarded
travel), `const_share` for moves planned without a position (homing,
`force_move`, Z tilt corrections), `worst_axis_share` for the bring-up
step-rate check, the TMC2209 TCOOLTHRS and the excitation's `max-accel`.
Every queued move (`move_spec`) and every single toolhead move
(`move_toolhead`, the guarded travel) is checked against the kinematics
before anything is queued or sent (`check_move` and the forward map;
always `Ok` for the linear kinematics); homing, `force_move`, Z tilt
corrections, probe descents and the resonance excitation are not. Homing
asks `homing(axis)`: `PerAxis` (both linear kinds, every axis) moves and
references the axis through each motor's `const_share` and needs no
toolhead position before its reference is set (`Inner::homing_coord`:
the toolhead's coordinate when the kinematics gives one, else the axis's
travel on its own motors) nor after it when the axis's motors move only
it (`Inner::retract_axis_to`); `Motors` (towers, a polar angle) is refused
before anything moves. Config validation asks the same kinematics, built
from the resolved roles: which motors move an axis, the sensorless homing
speed's share, `exact_map`, and that every motor of a homing axis has a
constant share (`per_axis_homing_shares`). The rows are written once, in
`Linear::from_roles`. Adding a kinematics (a kind and its roles, a type
implementing the trait, a variant of the enum, what each method answers,
what stays refused) is described in the module docs of
[`kinematics.rs`](../../crates/kiseki-config/src/kinematics.rs) and in
[kinematics-trait-proposal.md](../kinematics-trait-proposal.md) section 5. A role
(`x`, `a`, `z`, `e`, ...) can drive several steppers. Bed-mesh compensation is applied in the machine layer by adding a
Z offset per point and subdividing long moves (`mesh.rs`).

### Lookahead

A move is a straight line in pose space with its own limits along its
direction: feed rate, toolhead velocity and acceleration, each axis's limits
over its share of the direction, the extruder's limits, and each motor's
device step limit (`Capabilities::max_steps_per_tick`). The limits are
constant along a move, which holds for the linear kinematics (a motor's
share of a direction is the same everywhere); a non-linear one would split
moves where shares change (proposal section 5.2, not built).

`lookahead::junction_speed` gives the speed at which two moves may join. The
path is not rounded; the speed is that of circular motion on an arc tangent
to both lines that deviates from the corner by a fixed distance, derived from
the config's `square-corner-velocity`. Extra rules limit the step in
extruder speed and in Z speed at a junction.

`lookahead::plan` then runs a backward pass from rest at the end of the
window and a forward pass from the current speed. Each move gets a
`Trapezoid` (entry, peak and exit speeds), which `pieces` turns into `Piece`s
of constant acceleration in print time.

### Segment generation

For each device, a `SampleGrid` gives the print time of each of that
device's motion ticks, from its clock model. Within one piece a motor's ideal
positions at those samples are exactly a quadratic in the sample index, so
one order-2 segment per piece per motor reproduces the piece, up to wire
rounding. `MotorGen` builds them:

* `d2` is the ideal second difference rounded to the wire grid; `d1` is then
  chosen from the mirror's exact position so the segment ends on the ideal
  position of its last sample.
* At a corner a motor's velocity steps between two samples. If the resulting
  position offset would exceed the corner tolerance (the merge tolerance, at
  least `KINK_TOLERANCE` = 0.01 microstep) a one-sample segment takes the
  step; below it the offset is spread over the segment.
* Adjacent pieces merge into one segment when one quadratic stays within the
  device's merge tolerance of all of them (0.25 microstep on CAN, 0.1
  otherwise by default). Where no quadratic does (fine-chord arcs, polyline
  corners, shaped corners), one cubic (order 3, the wire's `d3`) is tried
  under the same check. This is what keeps the segment rate inside a CAN
  bus's capacity and the device queues holding their 100 ms. Every sample
  stays within the merge tolerance plus 0.01 microstep of the ideal
  (`docs/motion.md`, "Error bound of the fit").
* The last piece of a run is a deceleration onto each motor's whole-microstep
  target and carries the end flag.

Targets are aimed at the middle of a microstep (`n + 1/2`), so rounding can
never tip a motor onto the neighbouring step.

### The print-time queue

`queue.rs` runs on the machine's motion thread and owns the stream to every
motor. Its central invariant is that **the planned window always ends at
rest**, so whatever has been committed can always be completed without new
input. Chapter 9 describes the queue (window, horizon, runs, flush points,
queue-time guarantee) as part of the host.

### The single-move planner

`planner.rs` plans one straight move from rest to rest as a symmetric
trapezoid, with one order-2 segment per phase. `Machine::move_to` and
homing use it, because their moves must run alone.

## Device side: from queue to steps

Code: [`crates/kiseki-fw-core/src/link.rs`](../../crates/kiseki-fw-core/src/link.rs)
(`LinkCore::enqueue`, `EnqueuePrep`), `motion.rs` (`MotionCore::fast_path`,
`start_segment`, `segment_done`, `step_out`), `ring.rs`, `shared.rs`.

```mermaid
flowchart LR
    R["request<br/>motion/enq"]:::wire --> V["L: decode, checks,<br/>prepare at queue tail"]:::device
    V --> Q["segment ring<br/>per motor, 64 slots"]:::device
    Q --> S["M: start_segment<br/>(copy terms)"]:::device
    S --> E["M: advance<br/>one sample per tick"]:::device
    E --> P["board: step pulses"]:::device
```

1. **Validation at enqueue.** The link core (L) checks the sequence number,
   the stream state, credit, the driver gate and stop-group rules, then
   validates the segment against the position at the tail of the queue, which
   is where the segment will start. `prepare` returns the internal-scale terms
   and `prepared_end_state` the next tail position. This is the only place
   wide (128-bit) arithmetic runs.
2. **Queue slot.** A `Queued` entry holds the prepared terms, sequence number,
   end flag, start tick, the *stop epoch* and a 32-bit check word of the tail
   position. The ring is single-producer (L), single-consumer (M).
3. **Segment start.** The motion core (M) copies the terms into the evaluator
   (`Evaluator::load_prepared`). It compares the check word with its own
   position first; a mismatch raises `PositionMismatch`. No known path leads
   there; it is a defensive check.
4. **Sampling.** Every motion tick M advances each active motor by the
   samples that are due. Work is decided from the device tick counter, not
   from the interrupt count, so a late tick catches up and loses nothing.
5. **Steps.** The whole-microstep delta of a sample goes to
   `StepOutput::step`; the board code emits the pulses (chapter 6).
6. **Completion.** `segment_done` advances the completed count that the host
   sees in replies and `Credit` topics.

**Stops and epochs.** A stop (halt, fault, trigger, host loss) bumps the
motor's stop epoch. Entries queued under an older epoch are dropped when
popped, so a stop that races an enqueue cannot let a stale segment run. M
publishes the stop position for L, which resets the stream's tail to it.

**No wide arithmetic in the tick.** Validation runs outside the motion
interrupt because of its cost. `fw/check-tick-code.sh` disassembles the firmware and
fails the build check if the tick's functions call a wide-arithmetic helper
(chapter 10).

## Step-rate limit

A sample may ask for many steps. The board code can emit a bounded number
per motion tick; it reports that bound as `Capabilities::max_steps_per_tick`
(12 on the SKR Mini E3, 25 on the EBB36, 16 on the H723 boards;
[chapter 6](06-step-output-and-drivers.md) explains how it is derived). The host plans every motor just below its device's limit. A sample
that still exceeds it is emitted in full, so position stays right, and then
raises a `Late` fault on that motor.

## Invariants

| invariant | why |
|---|---|
| host and device evaluators are bit-identical | the host derives positions, trigger references and end checks from its mirror |
| position is never sent per segment | it would be redundant and could disagree; continuity is by construction |
| a segment is validated once, at enqueue, against the queue tail | keeps wide arithmetic out of the interrupt; the check word guards the assumption |
| the planned window always ends at rest | a healthy host can never be forced into an underrun by lack of input |
| every run ends with an end segment at rest | an empty queue without it is a fault, because devices are synchronised |
| the motion tick works from device time | a late or lost tick delays work but never loses steps |

## Shaping, advance and step timing

Input shaping and pressure advance are a transform stage on the host,
between the planner's pieces and the segment generators
(`crates/kiseki-machine/src/shaping.rs`). The stage turns each motor's
trajectory into a sum of time-shifted copies. Such a sum is still exactly
piecewise quadratic, so the wire format and the evaluator are unchanged.
See "Input shaping and pressure advance" in
[`docs/host-architecture.md`](../host-architecture.md).

Steps are emitted in a burst at the start of each motion tick.
[Chapter 6](06-step-output-and-drivers.md) describes this and the timed
step output that is in progress.
