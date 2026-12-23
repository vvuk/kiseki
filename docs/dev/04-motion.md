# 4. Motion

This chapter follows a move from the G-code layer to the step pins. The
host plans motion and sends each motor a stream of short polynomial
pieces, the *segments*. The device evaluates them with integer arithmetic
once per motion tick and turns the result into steps. Host and device run
the same arithmetic, so the host always knows the device's position
exactly without asking for it.

Read [chapter 1](01-overview.md) for the timing domains and
[chapter 3](03-wire-protocol.md) for streams and credit first. The
reference for the segment format, its limits, its error bounds and the
planner is [`docs/motion.md`](../motion.md). What happens to the steps
after the evaluator is in [chapter 6](06-step-output-and-drivers.md).

## The pipeline

```mermaid
flowchart TB
    A["Host: moves (pose, speed)"]:::host
    B["Host: lookahead sets junction speeds"]:::host
    C["Host: pieces of constant acceleration"]:::host
    D["Host: segments per motor"]:::host
    E["Stream under credit"]:::wire
    F["Device: queue per motor"]:::device
    G["Device: evaluator, 5 to 20 kHz"]:::device
    H["Device: step output"]:::device
    A --> B --> C --> D --> E --> F --> G --> H
```

The host turns G-code into straight moves in pose space, decides how fast
each may be entered and left, and cuts the result into pieces of constant
acceleration. For each motor it fits those pieces with segments, which go
to the device as a stream. The device keeps a queue of segments per motor
and samples the front one once per motion tick. The motion tick runs at
5, 10 or 20 kHz, depending on the chip and the step output
([chapter 6](06-step-output-and-drivers.md)).

## Segments and the evaluator

A *segment* is a polynomial in time, of order at most 3, for one motor.
It is sampled once per motion tick. It is stored as forward differences,
so each sample needs additions only:

```text
position += d1;   d1 += d2;   d2 += d3;
```

A segment carries fresh `d1`, `d2`, `d3` and a duration in motion ticks.
It carries no position. Position carries over from the previous segment,
so the trajectory is continuous by construction.

**Fixed point.** Every internal quantity uses one scale with 55
fractional bits (`FRAC_BITS`). `d1`, `d2` and `d3` are `i64`. Position is
a whole microstep count plus a 55-bit fraction, so a sample costs a few
64-bit additions, a shift and a mask, with no 128-bit arithmetic. The
carry out of the fraction is the number of whole microsteps to emit in
that tick: the evaluator produces the steps as a by-product.

**Wire format.** A `WireSegment` carries only as many fractional bits per
term as its duration needs (`d1_frac_bits`, `d2_frac_bits`,
`d3_frac_bits`). A typical enqueue request is 14 to 19 bytes with its
header, three CAN frames; the worst case is 40 bytes ("Message size" in
`docs/protocol.md`).
`Segment::internal` shifts the wire terms up to the internal scale
exactly. From there on host and device run the same integer arithmetic.

**Limits.** `validate` refuses a segment whose intermediate values could
leave these ranges:

| limit | value | constant |
|---|---|---|
| position | ±2^30 microsteps | `POSITION_LIMIT` |
| change per tick | 127 microsteps | `D1_LIMIT` |
| duration | 2^24 motion ticks | `MAX_DURATION` |
| duration of a cubic | 2^18 motion ticks | `MAX_CUBIC_DURATION` |

Inside these ranges nothing can overflow. The sample loop uses wrapping
arithmetic all the same, so it cannot panic on any input.

**Error.** The evaluator is exact, so no error accumulates from tick to
tick. The only error is the host's rounding of ideal coefficients to the
wire grid, which "Error bounds" in `docs/motion.md` bounds. The host also
anchors every segment on the ideal position of its last sample, so
rounding does not accumulate from segment to segment either.

The evaluator is `crates/kiseki-motion-eval`: `Segment`, `validate`,
`prepare`, `Prepared`, `end_state`, and `Evaluator` with `load`,
`load_prepared`, `tick`, `advance` and `stop`.

## Bit-exactness

For identical segments, host and device compute identical positions, bit
for bit. Three things make that hold:

* The device runs the sample loop, `Evaluator::advance`.
* The host keeps one `Mirror` per motor (`kiseki_host::motion::Mirror`)
  and advances it with the closed form, `end_state` and `state_after`.
  The property tests in `crates/kiseki-motion-eval/tests/prop.rs` prove
  the closed form equal to the loop.
* The host reads the device's position (`kiseki/motion/pos`)
  periodically and at the end of every run, and compares it with the
  mirror. Any difference is `HostError::PositionMismatch`, which faults
  the machine.

Two things follow. The host can turn a trigger tick reported by a device
into an exact motor position, and the device keeps no step history to
make that possible ([chapter 8](08-triggered-stops.md)). And a move that
ends anywhere but at the mirror's position is caught.

Any change to the evaluator is a change to the protocol. The schema hash
covers the wire types but cannot see arithmetic, so an evaluator change
also bumps `SEMANTIC_REVISION`, which changes `SCHEMA_HASH`. A frozen copy
of the earlier evaluator, the test-only `reference` module of
`kiseki-motion-eval`, is compared against the current one over random,
extreme and boundary cases.

## Host side: from moves to segments

The code is in [`crates/kiseki-machine/src/`](../../crates/kiseki-machine/src/):
`lookahead.rs`, `trajectory.rs`, `queue.rs` and `planner.rs`, with the
kinematics in `kiseki-config`.

### Pose and kinematics

The *pose* is `(x, y, z, e)` in millimetres, `e` being the filament
position. The kinematics maps a pose to motor positions. Two models
exist, cartesian and CoreXY (`a = x + y`, `b = x - y` in belt travel).
Both are linear, and the segment generator relies on that. A role such
as `x`, `a`, `z` or `e` can drive several steppers.

The kinematics lives in
[`crates/kiseki-config/src/kinematics.rs`](../../crates/kiseki-config/src/kinematics.rs),
re-exported as `kiseki_machine::kinematics`. The `KinematicsModel` trait
says what a kinematics answers: the forward and inverse maps, each
motor's share of a direction, `linear()`, how each axis homes, and
whether a move stays in the workspace. The `Kinematics` enum holds the
implementations; its one variant, `Linear`, is built from the rows of a
`LinearMap`, which `Linear::from_roles` writes from the config's roles.
`Kinematics::from_config` picks the variant.

Kiseki generates only *exact* segments, whose samples lie on the ideal
trajectory, and that needs a kinematics with a linear map (`linear()`).
A kinematics without one is refused when the config loads, with "this
kinematics needs fitted segments", and nothing is opened. The check is
`kinematics::exact_map`, called by config validation and again at
bring-up as a backstop (`exact_map` in `machine.rs`). Bring-up keeps the
map as `Inner::lin`, and every path that generates segments builds its
`MotorMap`s from it: the queue's `motor_map`, the step-rate proof of
input shaping and the resonance excitation.

Per-motor limits come from the motor's share of a move's direction. The
trait offers three ways to ask:

| method | used for |
|---|---|
| `share_along` | moves whose start is known: the print-time queue's `move_spec`, `move_toolhead`, the guarded travel |
| `const_share` | moves planned without a position: homing, `force_move`, Z tilt corrections |
| `worst_axis_share` | the bring-up step-rate check, the TMC2209's TCOOLTHRS, the excitation's `max-accel` |

Every queued move (`move_spec`) and every single toolhead move
(`move_toolhead`, the guarded travel) passes `check_move` and the forward
map before anything is queued or sent. For the linear kinematics the
check always passes. Homing, `force_move`, Z tilt corrections, probe
descents and the resonance excitation are not checked.

Homing asks `homing(axis)`, which answers a `HomeKind`:

* `PerAxis` is the answer for every axis of both linear kinematics. The
  machine moves the axis and sets its reference through each motor's
  `const_share`. No toolhead position is needed before the reference is
  set: `Inner::homing_coord` in `homing.rs` uses the kinematics'
  coordinate where it has one, and otherwise the axis's travel on its own
  motors. None is needed afterwards either, when the axis's motors move
  only that axis (`Inner::retract_axis_to`).
* `Motors`, as towers or a polar angle would need, is refused before
  anything moves.

Config validation builds the same kinematics from the resolved roles
and asks it several questions: which motors move each axis, the share
that sets the sensorless homing speed, whether an exact map exists, and
whether every motor of a homing axis has a constant share
(`per_axis_homing_shares`). How to add a kinematics, and what stays
refused for one that is not linear, is in the module documentation of
`kinematics.rs`.

Bed-mesh compensation is applied in the machine layer (`mesh.rs`). It
adds a Z offset at each point and subdivides long moves.

### Lookahead

A *move* is a straight line in pose space. Its limits along its
direction are the feed rate, the toolhead's velocity and acceleration,
each axis's limits over its share of the direction, the extruder's
limits, and each motor's device step limit
(`Capabilities::max_steps_per_tick`). These limits are constant along a
move because a motor's share of a direction is the same everywhere under
a linear kinematics.

`lookahead::junction_speed` gives the speed at which two moves may join.
The path is not rounded. The speed is that of circular motion on an arc
tangent to both lines, deviating from the corner by a fixed distance
derived from the config's `square-corner-velocity`. Further rules limit
the change in extruder speed and in Z speed at a junction.

`lookahead::plan` then runs a backward pass from rest at the end of the
window and a forward pass from the current speed. Each move gets a
`Trapezoid` of entry, peak and exit speeds. `pieces` turns it into
`Piece`s of constant acceleration in print time.

### Segment generation

For each device a `SampleGrid` gives the print time of each of that
device's motion ticks, from its clock model. Within one piece, a motor's
ideal positions at those samples are exactly a quadratic in the sample
index. One order-2 segment per piece and motor therefore reproduces the
piece, up to wire rounding. `MotorGen` builds the segments:

* `d2` is the ideal second difference rounded to the wire grid. `d1` is
  then chosen from the mirror's exact position, so that the segment ends
  on the ideal position of its last sample.
* At a corner, a motor's velocity changes between two samples. If the
  position offset that causes would exceed the corner tolerance, a
  one-sample segment takes the change. Below the tolerance, the offset is
  spread over the segment. The corner tolerance is the merge tolerance,
  and at least `KINK_TOLERANCE` (0.01 microstep).
* Adjacent pieces merge into one segment when a single quadratic stays
  within the device's merge tolerance of all of them. The tolerance is
  the device's `merge-tolerance`: by default 0.25 microstep on CAN and
  0.1 otherwise. Where no quadratic fits, as with fine-chord arcs,
  polyline corners and shaped corners, one cubic is tried under the same
  check. Merging keeps the segment rate within a CAN bus's capacity, and
  lets each device's queue hold the 100 ms of motion the planner
  guarantees (`QueueOptions::min_queue_time`,
  [chapter 9](09-host.md#the-print-time-queue)).
  Every sample stays within the merge tolerance plus 0.01 microstep of
  the ideal ("Error bound of the fit" in `docs/motion.md`).
* The last piece of a run decelerates onto each motor's whole-microstep
  target and carries the end flag.

Targets are aimed at the middle of a microstep (`n + 1/2`), so rounding
can never tip a motor onto the neighbouring step.

### The print-time queue

`queue.rs` runs on the machine's motion thread and owns the stream to
every motor. Its central invariant is that **the planned window always
ends at rest**: whatever has been committed can always be completed
without new input. [Chapter 9](09-host.md) describes the queue's window,
horizon, runs, flush points and queue-time guarantee.

### The single-move planner

`planner.rs` plans one straight move from rest to rest as a symmetric
trapezoid, with one order-2 segment per phase. `Machine::move_to` and
homing use it, because their moves run alone.

### Shaping and pressure advance

Input shaping and pressure advance are a transform stage on the host,
between the planner's pieces and the segment generators
(`crates/kiseki-machine/src/shaping.rs`). The stage turns each motor's
trajectory into a sum of time-shifted copies of itself. Such a sum is
still exactly piecewise quadratic, so neither the wire format nor the
evaluator changes. "Input shaping and pressure advance" in
[`docs/host-architecture.md`](../host-architecture.md) has the detail.

### Motor groups

Motors that always take identical steps, such as the three Z motors of a
gantry, can form a *motor group*, with every step output. While a group is
joined, the host streams only its leader. The device derives each follower's
position from the leader's with a fixed offset, and the host derives it the
same way (`crates/kiseki-machine/src/motor_groups.rs`), so the mirrors stay
bit-exact. Every stream start compares the device's positions of the moving
motors and their followers with the host's. "Motor groups" in
[`docs/host-architecture.md`](../host-architecture.md) has the host's
side, and the section of the same name in
[`docs/protocol.md`](../protocol.md) the requests and the arithmetic.

## Device side: from queue to steps

The code is in `crates/kiseki-fw-core/src/`: `link.rs`
(`LinkCore::enqueue`, `EnqueuePrep`), `motion.rs` (`MotionCore::fast_path`,
`start_segment`, `segment_done`, `step_out`), `ring.rs` and `shared.rs`.
In the diagram, L is the link core and M the motion core of
[chapter 5](05-firmware-architecture.md).

```mermaid
flowchart LR
    R["request<br/>motion/enq"]:::wire --> V["L: decode, checks,<br/>prepare at queue tail"]:::device
    V --> Q["segment ring<br/>per motor, 64 slots"]:::device
    Q --> S["M: start_segment<br/>(copy terms)"]:::device
    S --> E["M: advance<br/>one sample per tick"]:::device
    E --> P["step output"]:::device
```

1. **Validation at enqueue.** The link core checks the sequence number,
   the stream state, credit, the driver gate and the stop-group rules.
   It then validates the segment against the position at the tail of the
   queue, which is where the segment will start. `prepare` returns the
   terms at the internal scale, and `prepared_end_state` gives the next
   tail position. This is the only place where 128-bit arithmetic runs.
2. **Queue slot.** A `Queued` entry holds the prepared terms, the
   sequence number, the end flag, the stream start, the *stop epoch* and
   `at`, a 32-bit check word of the tail position it was validated at.
   The ring has one producer (L) and one consumer (M).
3. **Segment start.** The motion core copies the terms into the
   evaluator (`Evaluator::load_prepared`). It first compares the check
   word with its own position (`Evaluator::position_check`). A mismatch
   loads nothing and raises `PositionMismatch`. No known path leads
   there; the check is defensive.
4. **Sampling.** Every motion tick, M advances each active motor by the
   samples that are due. What is due is decided from the device tick
   counter, not from a count of interrupts, so a late tick catches up and
   loses nothing.
5. **Steps.** The whole-microstep change of each sample goes to the
   board's step output ([chapter 6](06-step-output-and-drivers.md)).
6. **Completion.** `segment_done` advances the completed count, which the
   host sees in replies and in `Credit` topics.

**Stops and epochs.** A stop, whether a halt, a fault, a trigger or the
loss of the host, bumps the motor's stop epoch. Entries queued under an
older epoch are dropped when popped, so a stop that races an enqueue
cannot let a stale segment run. M publishes the stop position, and L
resets the stream's tail to it.

**No wide arithmetic in the tick.** Validation is kept out of the motion
interrupt because of its cost. `fw/check-tick-code.sh` disassembles the
firmware and fails if a function of the tick calls a wide-arithmetic
helper ([chapter 10](10-simulator-and-tests.md)).

## The step limit

One sample may ask for many steps. The step output can emit only a
bounded number per motor in one motion tick, and the device reports that
bound as `Capabilities::max_steps_per_tick`. The host plans every motor
0.05 steps per tick below its device's limit. A sample that still
exceeds the limit is emitted in full, so the position stays right, and
then raises the fault `Late` on that motor. The limits of each board and
step output, and how they are derived, are in
[chapter 6](06-step-output-and-drivers.md).

## Invariants

| invariant | why |
|---|---|
| host and device evaluators are bit-identical | the host derives positions, trigger references and end checks from its mirror |
| no segment carries a position | it would be redundant and could disagree; continuity holds by construction |
| a segment is validated once, at enqueue, against the queue tail | keeps wide arithmetic out of the interrupt; the check word guards the assumption |
| the planned window always ends at rest | a healthy host can never be forced into an underrun by lack of input |
| every run ends with an end segment at rest | devices are synchronised, so an empty queue without one is a fault |
| the motion tick works from device time | a late or lost tick delays work but never loses steps |
