# Motion representation

Code: `crates/kiseki-motion-eval/src/lib.rs` (canonical, no_std, shared by
host and device; its crate docs hold the full error analysis). Host helpers:
`crates/kiseki-host/src/motion.rs` (`segment_from_poly`, `decel_to_rest`,
`Mirror`, `Streamer`).

## Decisions

- Host sends per-motor trajectory segments, polynomial order <= 3, fixed
  point, in microsteps over device motion ticks. Kinematics stay on the host.
- Step generation happens in firmware. Two generators planned: fixed-rate
  forward-differencing sampling (implemented; works on a Cortex-M0 without
  FPU) and per-step timing on larger chips (not implemented). Closed-loop /
  servo: nice-to-have.
- Position is continuous and never sent per segment. Consequences: reliable
  ordered link; sequence gap = fault; host absorbs rounding by running the
  bit-exact shared evaluator; periodic position-at-tick check; re-anchor
  after halt.
- Canonical position is integer. Float is allowed only inside a step-timing
  generator (and on the host before quantising to the wire grid).

## Model

Forward differences, one sample per motion tick:

```
position += d1;  d1 += d2;  d2 += d3;
```

Additions only. Each segment supplies fresh `d1, d2, d3`; position carries
over from the previous segment.

## Fixed point

- Internal: one scale, `FRAC_BITS = 55` fractional bits for all terms.
  `d1, d2, d3` are `i64`. Position needs 86 bits; the sample loop keeps it as
  an `i64` whole-step count plus a 55-bit fraction (three 64-bit adds, carry
  add, shift, mask; no 128-bit per tick). The carry out of the fraction is
  the number of steps to emit. API exposes position as `i128` Q.55
  (`RawPosition`).
- Wire (`WireSegment { duration, d1, d2, d3 }`): each term carries only the
  fractional bits its duration needs, `b = bitlen(duration)`:
  `f1 = clamp(b+12, 16, 32)`, `f2 = clamp(2b+12, 16, 55)`,
  `f3 = clamp(3b+12, 16, 55)` (`d1_frac_bits` etc.). Postcard zig-zag
  varints keep small terms short. `Segment::internal` shifts up exactly;
  `Segment::from_internal` rounds to the grid.
- Rejected: 128-bit accumulators (every per-tick add would be 128-bit on a
  Cortex-M0); single Q.32 scale for all terms (0.5 µstep error already for
  cubic segments over ~2,900 ticks).

## Limits

| constant | value |
|---|---|
| `POSITION_LIMIT` | ±2^30 microsteps |
| `D1_LIMIT` | 127 µstep per motion tick (bounds steps per sample to 128) |
| `D2_LIMIT` | 2^62 raw |
| `MAX_DURATION` (order <= 2) | 2^24 motion ticks |
| `MAX_CUBIC_DURATION` | 2^18 motion ticks |
| `MIN_WIRE_FRAC_BITS` | 16 |
| `END_D1_TOLERANCE` | 2^-12 µstep/tick |

`validate` / `Evaluator::load` reject any segment whose conservative
intermediate bound could exceed these; inside them nothing overflows and the
sample loop equals the closed form. The loop uses wrapping arithmetic anyway
(cannot panic).

## Error bounds

Evaluator is exact; the only error is host rounding of ideal coefficients to
the wire grid. After `n` samples:
`n·2^-(f1+1) + C(n,2)·2^-(f2+1) + C(n,3)·2^-(f3+1)` µstep.
Worst case over durations <= N: 2^8: 2.0e-4; 2^12: 2.0e-4; 2^16: 8.3e-4;
2^18 (cubic max): 0.042; 2^24 (order <= 2): 0.0039 µstep.

The resonance excitation hands the segment generator exact cubics
(`MotorGen::add_cubic`) within the limits and bounds above; its figure is in
[resonance-measurement-proposal.md](resonance-measurement-proposal.md)
"As built: slice 4".

## Ending at rest

Last segment must leave |next delta| <= 2^-12 µstep/tick (`ends_at_rest`).
Exact zero is often unreachable on the wire grid. Naive rounding leaves at
most 2^-14.75 (6.7x margin); `decel_to_rest` leaves at most 2^-17. The device
drops the residual at stop (`Evaluator::stop`); position is untouched, so the
mirror stays bit-exact.

## Planner: trapezoid to segments (implemented, PROPOSED)

Code: `crates/kiseki-machine/src/planner.rs`, tests
`crates/kiseki-machine/tests/integration/planner.rs`.

* One straight toolhead move from rest to rest: continuous symmetric
  trapezoid (or triangle) in host seconds within the toolhead limits, each
  axis's limit over its share of the direction, and each moving motor's
  device step limit (`Capabilities::max_steps_per_tick` minus 0.05; at most
  120, below `D1_LIMIT`). A move that would still exceed it is refused.
* Per device the phases become whole motion ticks of that device's clock:
  `n1 = n3 = ceil(ta f)`, `nc = round(tc f)` (`f` = fitted motion ticks
  per host second). The normalised distance advances per tick by `v(k+1)/n1`
  (accel), `v` (cruise), `v(n3-k)/n3` (decel, `decel_to_rest`, ends at
  rest), `v = 1/((n1+n3)/2 + 1 + nc)`. Speed and acceleration never exceed
  the continuous plan's.
* Cartesian and CoreXY are linear (the seam for non-linear kinematics:
  [kinematics-trait-proposal.md](kinematics-trait-proposal.md); the type
  and trait are built in `kiseki_config::kinematics`, and every caller,
  homing and config validation included, asks the trait; config load and
  bring-up refuse a kinematics without `linear()`, so segments are never
  fitted, and the machine builds each motor's map from that linear map,
  once),
  so every motor's trajectory is its
  travel times the same normalised profile: piecewise quadratic, **one
  order-2 segment per phase, exactly** (a cruise longer than
  `MAX_DURATION` is split). The only error is coefficient rounding to the
  wire grid; the test checks every sample of cartesian and CoreXY moves
  (incl. a triangle, Z only, CoreXY single motor) against the ideal
  discrete profile: worst 2.7e-4 µstep, inside the per-stream bound
  `Σ n 2^-(f1+1) + C(n,2) 2^-(f2+1)` (`rounding_bound`, 4.0e-4 there).
* Targets are whole microsteps aimed at the middle of the microstep
  (`n + 1/2`), so rounding can never land on the neighbour; the device's
  whole microsteps (what it emits) then equal the kinematic target exactly.
  See host-architecture.md, "Position convention" (motors aligned mid-step
  at enable).
* Still used for single moves (`Machine::move_to`, CLI `move`) and inside
  homing; G-code and the print-time queue use the continuous planner below.

## Continuous motion and lookahead (implemented, PROPOSED)

Code: `crates/kiseki-machine/src/{lookahead,trajectory,queue}.rs`; tests
`crates/kiseki-machine/tests/{lookahead,continuous,extruder}.rs`. Queue,
horizon and threads: [host-architecture.md](host-architecture.md),
"Print-time queue".

* **Pose and moves.** The pose is `(x, y, z, e)` (mm; `e` filament; the
  extruder stepper(s) are role `e` in `kinematics`, any number per role as
  for the other roles). A move
  is a straight line in pose space parametrised by the XYZ path length `s`
  (by the filament length for an extrude-only move). Its limits along its
  direction: feed, toolhead `max-velocity`/`max-accel`, each axis's limits
  over its share `|u_i|`, the extruder's limits over `|de/ds|` (extrude-only
  moves: `max-extrude-only-*`), and each motor's device step limit (step
  cap of `motion.md` minus 0.5 %).
* **Cornering model (own derivation).** At a junction the path is not
  rounded; the speed there is that of uniform circular motion on the arc
  tangent to both lines whose closest point lies `δ` (junction deviation)
  from the corner. With `φ` the angle between the directions and
  `s = cos(φ/2) = sqrt((1 + u_a·u_b)/2)` (the sine of half the interior
  angle), the centre is `R/s` from the corner, so `δ = R/s - R` and
  `R = δ s / (1 - s)`. Centripetal acceleration `v²/R` (any mechanics
  textbook, e.g. Halliday, Resnick, Walker, *Fundamentals of Physics*,
  "uniform circular motion") within `A = min(accel_a, accel_b)` gives
  **`v_j = sqrt(A δ s / (1 - s))`**, capped by both cruise limits. `δ` comes
  from the config's `square-corner-velocity` `v_sc` (default 5 mm/s) at the
  toolhead `max-accel`: a 90° corner has `s = √½`, so
  `δ = v_sc² (1 - √½) / (A √½)` (0.0035 mm for 5 mm/s at 3000 mm/s²). Small
  angles: `R ≈ 8δ/φ²`, `v_j ≈ sqrt(8Aδ)/φ`, so the per-axis velocity step
  `v_j φ` is at most `sqrt(8Aδ)` (9 mm/s at 3000 mm/s², 5 mm/s). Further:
  the extruder's speed may step by `instantaneous-velocity` (default 1 mm/s)
  at most (`v |r_b - r_a| <= e_jump`), and the Z axis' by `z_jump = v_sc
  sqrt(a_z / A)` (the square-corner velocity of the same `δ` at the Z
  axis' acceleration: 1.7 mm/s on the Trident, 1.1 mm/s on the Ender 3;
  `v |u_z,b - u_z,a| <= z_jump`, bed-mesh kinks and Z hops); a reversal, a dwell or an
  extrude-only move on either side is a stop. Values: 1° 300 (cruise cap),
  5° 104, 20° 26, 45° 11.2, 90° 5.0, 150° 1.9 mm/s (test
  `junction_speed_follows_the_circular_arc_model`).
* **Passes.** Backward from rest at the end of the window
  (`entry_max = min(v_junction, v_max, sqrt(exit² + 2aL))`), forward from
  the fixed entry speed (the exit of the last committed move). Then every
  move reaches its exit from its entry within its length; profile per move:
  asymmetric trapezoid `v0 -> vp -> v1` (`Trapezoid`). Appending moves only
  raises backward limits, so a committed prefix stays feasible (property
  test `appending_moves_keeps_a_committed_prefix_feasible`).
* **Pieces to samples.** Each phase is a `Piece` of constant acceleration
  in print time. A device samples at print times `t(k)` from its clock
  model (`SampleGrid`, recomputed per commit batch, so drift over hours is
  tracked). The motor's ideal positions at the samples inside one piece are
  exactly a quadratic in `k`; one order-2 segment per piece per motor.
* **Anchoring.** `d2` is the ideal second difference on the wire grid,
  `d1` is chosen from the exact mirrored position before the segment so the
  segment ends on the ideal position of its last sample (`n 2^-(f1+1)`,
  below 2^-12 µstep). Errors never accumulate.
* **Corners.** A motor's velocity steps at a junction; when the step falls
  between samples, a 1-sample segment takes it if the resulting position
  offset exceeds the corner tolerance, else the offset is spread over the
  segment. The corner tolerance is `max(merge tolerance, KINK_TOLERANCE)`
  (`KINK_TOLERANCE` = 0.01 µstep; tied to the merge tolerance by user
  decision 2026-11-30, `FitOptions::tie_kinks`; before, the fixed 0.01
  cut a 1-tick segment at most corners of fine-chord arcs: 14 to 17 % of
  all segments of the Sovol-class dense job, 25 to 27 % where its queue ran
  short). Test `sampled_segments_follow_the_ideal_trajectory` (four motors
  incl. E on a drifting 20 kHz grid, 120 + 63 chords, a corner, a hop):
  236 corner segments before, 0 now at 0.1 µstep.
* **Merging** (user decision 2026-11-27). The open segment of a motor takes
  the next piece when one quadratic through the ideal one sample before the
  segment, the ideal at its middle and at its new last sample stays within
  the tolerance of every piece it would cover (exact check per piece). Open
  segments are emitted half a horizon (125 ms) before their first sample,
  not at the end of each commit batch. Consequences:
  - **Exact merging**: a motor whose motion depends only on the path
    distance (the extruder at a constant extrusion ratio, Z in vase mode, a
    standing motor) gets one segment per constant-acceleration stretch
    across move boundaries, with zero error beyond wire rounding (0.05 mm
    arcs at 150 mm/s, exact ratio: 0.01 E segments per move instead of 1).
  - **Tolerance merging**: `merge-tolerance` per device (default 0.25 µstep
    on CAN, 0.1 on USB and other links; `QueueOptions::merge_tolerance` overrides): error vs
    the ideal at most the tolerance plus the anchoring and rounding bounds,
    never accumulating (every segment ends on the ideal; the mirror
    evaluates exactly what is sent). Slicer-rounded E on the same arcs:
    0.01 segments per move.
  - **Why the earlier 0.25 µstep merge only removed 40 %**: segments were
    closed at the end of every commit batch, and with 1 ms motion-thread
    steps a batch held about three 0.05 mm moves; besides, the extension
    test compared later pieces with the first piece's polynomial, so the
    E ratio jitter of slicer rounding (about 1 % per chord from 3-decimal
    coordinates) accumulated. Junction speeds did not dip (the 1.4°
    corners are at the 150 mm/s cruise limit) and the maximum segment
    duration was not reached. Without a tolerance the rounded ratios still
    differ, so only an exactly constant ratio merges at 0.
* **Cubic fit of dense stretches** (user decision 2026-11-30, the half of
  the 2026-11-27 "hybrid" decision that was not built; `FitOptions::cubic`,
  host only, no wire change: the wire and the evaluator always carried an
  order-3 `d3`). Where no quadratic covers the open segment and the next
  piece within the limit, one cubic through the ideal one sample before,
  at one third, two thirds and the new last sample is tried under the same
  exact check. "Dense" is exactly that case (short or turning pieces:
  fine-chord arcs, polyline corners, a shaped corner's impulse steps);
  there is no separate threshold (PROPOSED). The cubic is bounded like any
  open segment (`max_segment_ticks`, 256 pieces, emitted half a horizon
  ahead) and by `FIT_CUBIC_MAX` = 2^15 samples (host cap; the device allows `MAX_CUBIC_DURATION` = 2^18, but the d3 rounding term grows as n^3: about 3e-5 µstep at 2^15, 0.016 at 2^18, and the merge check is on the unrounded candidate); its candidate must keep the
  evaluator's cubic delta bound below 100 µstep/tick and its per-tick step
  0.01 below the device's step cap, else it is not taken (never a fault).
  Measured on the simulator (`docs/host-architecture.md`, "Queue-time
  guarantee"): segments -18 to -31 % on the Sovol-class jobs without
  shaping, -15 to -26 % with `mzv`; the test above: 834 to 412 segments at
  0.1 µstep (199 of them cubic).
* **Error bound of the fit** (both rules above). The merge check is on
  what is emitted: the candidate plus the anchoring line `(P - A_0)(1 -
  j/n)` from the exact start position `P`, against `tolerance + min(|P -
  A_0|, KINK_TOLERANCE)`; a one-piece segment carries at most the corner
  tolerance. So every sample is within `tolerance + KINK_TOLERANCE` of the
  ideal trajectory plus the wire rounding (about 1e-3 µstep for durations up to the
  cubic cap; "Error bounds" above), the same bound as before (merge
  tolerance plus a carried-in corner offset of at most 0.01): 0.11 µstep =
  1.4 µm at 80 steps/mm on USB (0.1), 0.26 µstep = 3.3 µm on CAN (0.25);
  per tick the step differs from the ideal by at most twice that. Nothing
  accumulates (every segment ends on the ideal), the final whole-microstep
  positions are unchanged, and the test bound is
  `sampled_segments_follow_the_ideal_trajectory` (worst 0.103 µstep at
  0.1, 0.260 at 0.25) plus, on the simulator over the pinned job,
  `fitted_stream_stays_within_the_bound_of_the_exact_one` (every motor at
  every tick against the exact stream, merge tolerance 0: worst 0.101 µstep,
  bound 0.122). The bound is asserted at generator level (every tick of
  every emitted segment through the canonical evaluator, plus a seeded
  fuzz of random polylines, `fuzzed_polylines_stay_valid_within_the_bound_and_the_cap`),
  independent of the plan; the queue-level tests compare final positions,
  step caps and (without the segment-rate limiter, whose plan depends on
  the segmentation) the trajectory against the exact stream.
* **End.** The last piece of a run is a linear decel-to-rest segment onto
  each motor's whole-microstep target (`n + 1/2`), built like
  `decel_to_rest`; it carries the end flag.
* **Limits.** Segment length at most `max_segment_ticks` (default the
  wire's `MAX_DURATION`), at least 1 sample; per segment the generator
  checks the step cap, `D1_LIMIT` and the evaluator's ranges (an error there
  is a planning bug and faults the machine).
* **Very short moves** are planned as they are (no merging of moves, no
  path deviation beyond the tolerances above). Measured: 0.05 mm chords at
  150 mm/s (3000 moves/s) on the CoreXY example: about one segment per move
  per moving motor plus corner segments; E on the toolhead 1.0 segment per
  move at tolerance 0, 0.6 at 0.25 µstep. Link budget: host-architecture.md,
  "Segment rate and link budget".
* **Exactness.** Within a piece the device's samples equal the sampled
  continuous trajectory up to wire rounding; the corner and anchoring
  terms above are the only other differences. Final positions and the
  mirror are bit-exact (every run ends with a device position check).

## Step output and the step-rate limit (STM32, implemented, PROPOSED)

Code: `fw/kiseki-fw-support/src/step.rs` (pure, host-tested: `emit`,
`pulse_run`, the slot cost model and `max_steps_per_tick`),
`fw/kiseki-fw-stm32/src/hal.rs` (`emit_pending`, the `StepIo` board
glue), `chip::settle_gpio`, fw-core's `StepOutput::flush_steps`. Beans
ksk-puy1, ksk-kv0j (several ports).

**Where the old limit came from.** The 20 kHz SysTick motion tick
(50 us) evaluates each motor's sample and the step output emitted each
motor's whole-step delta as its own burst, motor after motor: DIR setup,
then pulses of 250 ns high and 250 ns low, each wait 3 TIM2 ticks
(250..375 ns at 8 MHz). At most 8 steps per motor per tick (160 k
steps/s) kept 4 motors at 8 steps to about 26 us by the wait-only
estimate. Per-step cost was set by the waits, not the driver: the
TMC2209 needs STEP high and low >= max(tFILTSD, tCLK + 20 ns), about
100 ns, and DIR setup/hold >= 20 ns (datasheet p. 63, `docs/tmc2209.md`).
Everything else in the tick (pin schedule, evaluation, stop groups,
watchdog, thermal checks, Credit/Fault messages) shares the same 50 us,
and thread mode (USB, driver bus, supervisor) gets what is left.

**Options considered** (rates per motor, 4 motors moving at once, 20 kHz
tick, 64 MHz Cortex-M0+):

| option | rate | evenness | CPU | pins / safety | verdict |
|---|---|---|---|---|---|
| (a) parallel bursts: all motors' pulses in shared slots, one BSRR write per port and edge | 25/tick = 500 k (slot about 1.2 us by cycle count, 30 us worst burst whatever the motor count) | as today: steps clumped at the start of each tick (jitter up to one tick) | same worst case as the old burst | any GPIO; exact position at tick end, same DIR/STEP timing rules | **chosen** |
| (b) a second, faster timer interrupt playing per-tick counts evenly spaced | 1 M+ with even spacing | good (spacing quantised to the play-out period) | interrupt entry per edge: about 30 % of the core at 500 k x 4 motors | needs an NVIC line unmasked and priorities set: both `unsafe` (crate forbids it; needs a user decision); the device lock (critical section) would delay it | bean |
| (c) hardware pulse trains (one-pulse/repetition counter, DMA to BSRR) | MHz | very good | almost none | SKR Mini E3 V3.0 STEP pins: PB13 TIM1_CH1N/TIM15_CH1N, PB10 TIM2_CH3 (TIM2 is the device clock), PB0 TIM1_CH2N/TIM3_CH3 (TIM3 is Embassy's time driver), PB3 TIM1_CH2/TIM2_CH2 (embassy-stm32 0.6 pin tables): no four independent timers; DMA to BSRR is board-independent but needs a timer-paced DMA stream and a sample-to-edge table | bean (with b) |
| (d) TMC2209 `dedge` (step on both edges) | 2x whatever the generator does | same | halves edges | needs the configured gate to know `dedge` per motor and the STEP level carried across faults and resets (forcing STEP to its safe level is then a step) | bean |
| (e) faster motion tick | scales with the tick | better (shorter clumps) | evaluation cost per tick times the rate; `D1_LIMIT` unchanged | protocol unchanged (`motion_tick_ticks`) | bean (needs tick cost measured first) |

**Chosen: (a).** The simplest change that reaches the 500 k target with
4 motors: the burst cost becomes `max(count)` slots instead of
`sum(count)`, so the old worst-case budget now carries 3x the per-motor
rate. fw-core hands each sample to `StepOutput::step`; the STM32 HAL
buffers it and `flush_steps` (once per tick, after evaluation, before
stop groups read inputs) sets every changed DIR, waits one setup time,
then runs slots: STEP of every motor with steps left goes active in one
BSRR write per GPIO port (one on the SKR: all four STEP pins are on
GPIOB), wait, inactive, wait. A motor is dropped when its count is
reached. A catch-up sample (a second sample for the same motor in one
poll) first emits what is buffered, so samples keep their order.

* Timing: each wait is read from TIM2 after the edge's write, so every
  high and low time is at least the wait: >= 250 ns (3 ticks, at least
  2 full ticks after the read), DIR setup >= 250 ns, and DIR hold before
  a later change >= 250 ns (each slot ends with a low wait). Unchanged
  margins over the datasheet's ~100 ns.
* Slot cost by cycle count of the single-port loop (release build,
  `objdump`): store, counter read, a 3-iteration wait of 8 cycles each
  (one TIM2 tick), store, read, wait, loop: about 73 core cycles, 1.1 us
  at 64 MHz, assuming no flash wait-state stalls in the loop. NOT
  MEASURED. History (same count method, waits identical): 78 before
  ksk-kv0j (the word reloaded from the stack once per slot, a 3-cycle
  loop test); 82 when the loop first moved into `step::emit` (inlined
  into `emit_pending`, the eight low registers ran out: word from the
  stack and BSRR address from the literal pool on every edge); 73 with
  the single-port loop out of line (`step::pulse_run_one`: words, BSRR
  address and counter address in registers, a count-down loop; 11
  cycles per slot besides the two waits, against 16 before ksk-kv0j and
  20 on the first version).
  Expected high time about 0.5 us, low about 0.6 us.
* **Tick rate (G0 burst: 10 kHz, DECIDED 2026-11-30 by the user).** A
  G0 burst image runs the motion tick at 10 kHz
  (`step::G0_BURST_PERIOD` = 800 device ticks of 125 ns, 100 us;
  `motion::MOTION_HZ`, reported as `motion_tick_ticks` 800), so that four
  motors fit: at 20 kHz (400 device ticks) hardware test #73 measured that
  four motors cannot step on every tick at all. The H723 stays at 20 kHz
  (400), a G0 timed image at 5 kHz (1600). The simulator takes the
  board's firmware tick (`kiseki_sim::firmware_burst_motion_tick_ticks`:
  G0 1000 of its 10 MHz clock, H7 500).
* **What a burst looks like.** Steps are NOT spread across the tick: the
  burst output emits a motor's steps for the tick back to back, at slot
  spacing, right after the tick's evaluation (one slot = high wait +
  low wait + the loop, measured 8 device ticks = 1.0 us per slot by
  #73's fit; at least 250 ns high and 250 ns low by construction, about
  4x the TMC2209's ~100 ns minima). At 10 kHz a motor at a given speed
  gets up to twice the steps per tick it got at 20 kHz, in a clump twice
  as long (14 steps: about 14 us), and its step timing granularity is the
  motion tick, 100 us (was 50 us). Example: 200 mm/s at 80 steps/mm is
  16 000 steps/s = 1.6 steps per tick: a clump of 1 or 2 steps every
  100 us (at 20 kHz: 0 or 1 every 50 us); the position at each tick end is exact, the position between
  tick ends is behind by up to one tick of travel, 20 um at 200 mm/s (was
  10 um). The precisely timed output (`step-output "precise-interrupt"`) is what
  spreads steps.
* Limit: `MAX_STEPS_PER_TICK` = 25 is the cap of every build (and of a
  bench image's `steps-per-tick-limit`). A build's own limit is
  `step::max_steps_per_tick(chip, STEP ports, driven motors)`, generated
  as `board::MAX_STEPS_PER_TICK` and reported as
  `Capabilities::max_steps_per_tick`: on the G0 the burst cost model's
  `BurstCost::advertised` (below; PROPOSED, hardware tests #188, #189):
  **SKR (four motors) 12 steps per tick = 120 000 steps/s per motor**
  (1500 mm/s at 80 steps/mm, far above any axis limit; the example
  Ender's E at 93 steps/mm: about 1290 mm/s of filament; 14 before
  ksk-dphk, lowered by the reversal catch-up tick), **EBB36 (one motor)
  25 = 250 000 steps/s**; a build that would advertise 0 is refused. H7
  from the slot estimate. The simulator takes the firmware's value for
  the device's board (`kiseki_sim::firmware_step_limit`; other chips and
  the simulator-only boards keep `SIM_MAX_STEPS_PER_TICK` = 25) unless a
  test sets one; the host planner stays 0.05 below the device's value.
  The timed build's limit is separate (`step_interval::g0_timed`, 2 on
  the SKR at 5 kHz, DECIDED); the simulator's precise-interrupt output does not
  model it yet (bean ksk-sj09). A total per-tick step budget over the
  motors (bean ksk-ga4u) is kept for future consideration, not built
  (user, 2026-11-30).
* **Burst cost model (G0, `step::G0_BURST_COST`): fitted to hardware
  test #73 (SKR, 2026-11-30, at 20 kHz, drivers off).** From the code's
  structure: a burst tick runs SysTick entry, fw-core's fast path (per
  moving motor: evaluate the sample, hand its steps to the board's
  `step`, which buffers them), then `flush_steps`, which calls
  `BoardHal::emit_pending` once if any motor has steps: copy the pin and
  DIR tables, `plan` each motor (count, DIR change), build the slot words,
  write every changed DIR and wait the setup, then one run of parallel
  slots per distinct count (`pulse_run_one`, one BSRR store per edge for
  all motors), then the tick's chore and the statistics. Per slot the
  loop is shared by every motor (`max(count)`, not the sum).

  A **catch-up tick** (two samples due per motor: an entry a whole period
  late, or a sample deferred by the due rule; fw-core runs at most
  `CATCH_UP` = 2) merges a motor's second sample in the same direction
  into its buffered count (`step::StepBuffer::push`): one `emit` of up to
  `2n` slots. Second samples that reverse go to a second bank, emitted
  after the first: **at most two `emit` calls per tick** however many
  motors reverse (ksk-dphk; the single buffer before it emitted the whole
  buffer at each reversing motor, so four motors reversing at +14/-14
  were five serial bursts of 14 slots, the 1738-tick overruns of #186).
  Per motor the order is kept and each DIR change precedes its steps.
  Tests `catch_up_tick_merges_on_the_shipped_logic`,
  `four_motor_reversal_catch_up_is_two_bursts`,
  `mixed_catch_up_ticks_stay_at_two_bursts` and
  `merged_count_at_the_emit_cap_is_conserved`.

  **Due rule (ksk-dphk).** fw-core decides which samples are due against
  the tick's scheduled time (`Clock::tick_time`), not against `now` read
  after the intake: the firmware reports the tick's place on the SysTick
  grid (`kiseki_fw_support::tick_grid` from `BoardHal::note_tick_entry`;
  the entry time on a `bench-lean` image). The grid is anchored once at
  the first SysTick trigger (entry time less the SysTick counter's
  elapsed count) and moves by whole periods only, so entry jitter never
  shifts it. The simulator's clock stands still during a tick so its
  `now` is that time; it models neither entry jitter nor intake length
  and so does not confirm the rule (hardware tests #188, #189). Before, a stream whose start phase fell inside the
  intake's jitter (up to about 250 device ticks) had some samples
  deferred a tick and played two in the next: the two-sample ticks behind
  #186, which varied with each run's start tick. Each sample now plays at
  the first tick at or after its time (test
  `due_samples_follow_the_scheduled_tick_time`; grid arithmetic:
  `tick_grid` tests). Every tick that loses no trigger plays exactly one
  sample per moving motor; a tick entered one or more whole periods late
  (an overrun, a masked section of a period) plays up to two. Timed
  output evaluates `tick_time + lead`: a sample is handed over at the
  same tick as before or one later, so its margin before its window
  shrinks by the entry lateness (one period less that lateness remains).

  **Catch-up cap and triggers (K-793).** A tick entered more than one
  whole period late leaves samples unevaluated at the cap: the motor's
  steps then trail the device clock, one sample less per tick, and the
  fast path counts it (`catch_up_capped`). The stop groups read their
  inputs at the tick's `now` right after the motion pass, so a trigger
  seen in such a tick is stamped with the tick of the position stepped
  out (`min(now, last_sample)` of the lagging members), not `now`, and
  every device reports the largest lag of an arming's motors in its
  disarm ack (taken at the tick's scheduled time); the host refuses a
  triggered move's reference when the lag on a device whose motors the
  trigger tick cannot account for is past
  two motion ticks ([triggered-stops.md](triggered-stops.md), "Late
  motion ticks"). Whether a lag past the lead should stop motion in
  general stays OPEN (`docs/decisions.md`).

  Typical tick (the model is fitted to the sweep's highest running mean, so its output is a running-mean tick, not the worst single tick): `other + m*motor + emit + n*slot + est(m*plan + (r-1)*run
  + dir)` with `r = min(m, n)` runs of slots. Catch-up tick: `other +
  2m*motor + emit + 2n*slot + est(m*plan + (r-1)*run + dir)` with `r =
  min(m, 2n)`. Reversal catch-up tick (every motor reversing between its
  two samples at a segment boundary): `other + 2m*motor + m*segment +
  2 (emit + n*slot + est(m*plan + (r-1)*run + dir))` with `r = min(m,
  n)`. `est` adds 25 % to the ESTIMATED terms only. Reversals do not pass
  through small counts: #186's profile c reverses +N to -N at full speed.

  | term | device ticks | label | source |
  |---|---|---|---|
  | `other` (entry/exit, fast-path fixed part, chore and statistics averaged over the rotation) | 110 | MEASURED | #73: profile a's highest running mean 143 (one motor) less `motor`; per tick, so unchanged by the tick rate |
  | `motor` (evaluation, staging, per moving motor and sample) | 33 | MEASURED | #73 sweep: slope over the motor count of the N = 0 intercepts, 41.9, less `plan` |
  | `emit` (one `emit_pending`) | 80 | MEASURED | #73 sweep: intercept over the motor count at 0 motors, 190, less `other` |
  | `slot` (one parallel step slot) | 8 | MEASURED | #73 sweep: slope over N, one motor 8.08, two motors 7.71-8.04 |
  | `plan` (per motor with steps in an `emit`) | 9 | ESTIMATE (inside the measured `motor + plan` = 42) | the per-motor loop body, about 50 instructions |
  | `run` (per run of slots beyond the first) | 27 | ESTIMATE (not separable in #73: every motor had the same count) | one more pass of the run loop, about 135 instructions |
  | `dir` (DIR stores, 250 ns setup) | 10 | ESTIMATE (not measured: reversing four motors tripped the guard at one step) | 3 device ticks of wait plus the stores |
  | `segment` (per motor in a reversal catch-up tick: segment end and start, out of line) | 37 | DERIVED | #186 (10 kHz): profile c at 14, longest tick 1738, less the model of that tick as then run (five `emit` calls of 14 slots: 1589), over four motors; no margin |

  Check against #73 (no margin, 400-tick period): four motors at one step
  376 = the fit's 366 + `dir` (observed: a guard trip, last tick 367);
  one motor at 15 steps 362 = 352 + `dir` (trip at 351). The steady sweep
  changed no DIR, so the model is 10 pessimistic for it.

  Budgets at 800 device ticks: a typical tick within the overrun guard's
  window rule, 7/8 of the period (700; the last eighth, 12.5 us per tick,
  is left for USB, the link and thread mode); a catch-up tick within 3/2
  of the period (1200), so that an entry up to one whole period late is
  worked off in at most two catch-up ticks, below the `Late` rule's three
  overrunning ticks in a row; both kinds of catch-up tick, merging and
  reversing, must fit it (a tick over two periods loses a SysTick
  trigger; 1200 leaves the next tick, entered at most half a period
  late, its whole typical cost). The **advertised** limit keeps the
  modelled typical tick at or below 3/4 of the period (600: a further
  100 device ticks, 12.5 us, of margin below the guard's budget for the
  #73 outliers and the unmeasured terms) and the catch-up ticks within
  1200 (PROPOSED).

  | motors | modelled tick (margin included) | fits the guard's 700 | advertised (<= 600) | steps/s per motor |
  |---|---|---|---|---|
  | 1 | 247 + 8 N (25: 447) | 25 | 25 | 250 000 |
  | 2 | 325 + 8 N (25: 525) | 25 | 25 | 250 000 |
  | 3 | 403 + 8 N (24: 595) | 25 (603) | 24 | 240 000 |
  | 4 | 481 + 8 N (12: 577; 14: 593; 25: 681) | 25 | 12 (reversal tick) | 120 000 |

  Reversal catch-up tick (two bursts): four motors 1000 + 16 N from N = 4
  (12: 1192; 14: 1224, over 1200), three 1207 at 25 (so three motors stay
  at 24), one motor 421 + 16 N. Merging catch-up tick of four motors at
  12: 805. Worst tick of four motors reversing at 14: 1589 modelled as
  the firmware ran it before ksk-dphk (1738 measured, #186), 1224 after.
  The `segment` term (37) is an estimate from that one measurement. The
  measured tick runs from the interrupt's entry to the end of its body
  (entry lateness not included) and includes that tick's housekeeping
  chore, which may have been the thermal one (about 186): the modelled
  reversal tick (1192 at 12) therefore already holds up to one chore and
  is compared with the 1600 lost-tick bound directly, never plus a chore.
  These are predictions; hardware tests #188 and #189 re-run profile c and
  the `rev4` series on the two-burst firmware.

  **H723 (not measured, not modelled).** The H723 burst tick (20 kHz, 400
  device ticks) runs the same fw-core and `StepBuffer`, so it gets both
  fixes; its limit (`H7_SLOT_COST`, 16 at four STEP ports) budgets one
  burst of 35 us in the 50 us tick. A two-sample reversal tick is now two
  such bursts plus two evaluations of every motor, roughly 80-90 us by
  that estimate: over one period, under two (before ksk-dphk up to nine
  bursts with eight motors reversing, several periods). Its catch-up tick
  is not in the H7 model at all; bean ksk-d6vv.

  **History.** Before #73 the model was an UNVALIDATED estimate (`other`
  92 and `motor` 48 fitted to two points, `emit` 84 and `slot` 10
  counted) and the advertised G0 limit was 25 for any motor count;
  profile c at 4 x 25 latched `System/Late` (#164; details 1832, 4236 and
  6172 device ticks, not explained by the model). At 20 kHz the measured
  limits were 14 (one motor), 7 (two), 2 (three) and none (four).

  The maximum ticks (as opposed to the running mean) are higher than the
  model (a segment start, the thermal chore at up to 186, a USB
  preemption); the guard's window rule and the three-in-a-row rule
  tolerate single long ticks. The tick that carries the thermal chore adds
  about 190 device ticks to the typical tick (idle max 255 against typical
  63, #73), so a four-motor tick at the advertised limit (modelled 593)
  lands around 750-785 in that slot, above the 700 budget and near the 800
  period; with an isolated #73-size spike (200-270 above the mean) it can
  overrun. That does not trip the guard (8 overruns in a row, or a 64-tick
  window mean over 700) and does not latch `Late` (3 consecutive
  overrunning ticks); hardware test #186 records the longest tick, the
  ticks over the period and `Late` for profile c at 14.
* **Whole-interrupt budget** (history: the first estimate at 20 kHz, 50 us
  period; superseded on the G0 by the measured burst cost model above;
  only the slot-loop lines come from the disassembly):

  | part | G0B1, 64 MHz, 1 port, 4 motors x 25 (estimates that proved too low, #164; see the burst cost model above) | H723, 400 MHz, 4 ports, 8 motors x 16 | basis |
  |---|---|---|---|
  | slot loop | 19..29 us | 12..34 us (16 slots of 0.75..2.10 us) | G0: cycle count of the release loop, 48..73 cycles per slot; H7: the cost model below |
  | DIR setup wait | 0.25 us | 0.25..0.75 us | by construction (+ read-back, DSB and timer reads on the H7) |
  | `emit` setup (per-motor plan, slot words, run bookkeeping) | about 5..9 us | about 1..3 us | estimate: 300..600 cycles on the M0+; on the M7 fewer cycles, but stack loads from AXI SRAM with the D-cache off |
  | `Device::poll`: evaluating the motors | about 4..12 us (1..3 us per motor, no 64-bit multiply) | about 2..6 us (8 motors, single-cycle 32x32->64 multiply) | estimate |
  | thermal sample, Credit/Fault encoding, stop groups, watchdog | about 2..5 us | about 1..2 us | estimate, not every tick |
  | total at the limit | about 30..55 us (too low: four motors at 25 latch `Late`, #164) | about 16..46 us | against the 50 us period |

  These are estimates and the G0 ones were too low: before ksk-2823 the
  idle tick alone measured 443 device ticks max (hardware test 17,
  ksk-sta8), above the 400-tick period; after ksk-2823's idle early-outs
  and flash prefetch it is unmeasured (hardware tests 148 and 150).
  The G0 column at 25 does not fit: four motors at 25 steps per tick
  latch `System/Late` within three ticks on the SKR (#164, ksk-afus).
  The advertised G0 limit stays 25 until hardware test #73 measures the
  real one with the sweep (the burst cost model above is the estimate it
  fits). The H7 column's 40 us rule is the Octopus
  test at 8 motors x 16 (hardware test queue, Octopus step output).
* **Several GPIO ports (ksk-kv0j, implemented, PROPOSED).** The board's
  STEP ports are listed at build time (`board::STEP_PORTS`, ascending,
  `tables::step_ports`); each motor's STEP pin is an index into that list
  and a bit, so the per-port BSRR words of a slot are built from
  precomputed masks (`step::slot_words`). Per slot: one set-store per
  port that has a pulse in the current run, a settle, a counter read and
  the high wait; then one clear-store per such port, settle, read, low
  wait. A port whose motors are all done in this run is not written. P =
  1 is a separate path (one store per edge, the SKR's and EBB36's loop).
  Timing by construction, not by instruction counting: each wait starts
  at a counter read taken after the edge's last store has reached the
  pins, so every pin's high and low time (whatever its port) is at least
  the wait; ports switch a few ns apart within an edge (skew, not width).
  "Reached the pins": on the G0 the GPIO is on the single-cycle IOPORT
  (nothing to do); on the H723 stores to AHB4 are posted, so
  `chip::settle_gpio` reads the last-written port's ODR back (same bus, in
  order: it returns only after the earlier stores are done) and then
  executes a DSB, so the counter read that starts the wait is not issued
  before the ODR read has completed (without it the M7 may issue that
  TIM2 read, on another bus, while the unused ODR load is outstanding,
  which would start the wait up to one AHB4 round trip, est. <= 125 ns,
  before the edge). Minimum widths guaranteed on the H723 at 8 MHz:
  each wait is 3 ticks from a read taken after the edge is on the pin,
  so it lasts at least 2 full ticks = 250 ns; the next edge is issued
  only after the wait, so high time >= 250 ns, low time >= 250 ns, DIR
  setup >= 250 ns (the DIR stores are settled the same way), DIR hold
  >= 250 ns; port skew within an edge (<= one store loop) shifts both
  edges of a port alike and shortens nothing. TMC2209 minima about 100
  ns. DIR: all changed DIR pins (any port,
  plain stores) are set, then a read-back, then one setup wait (>= 250 ns)
  before the first STEP edge; DIR hold is the low wait that ends every
  burst (>= 250 ns). ENABLE pins on any port are single writes outside
  the slot loop. Host tests (`step::tests`): every step exactly once per
  motor with the Octopus pin map, per-port masks, store order, a motor at
  the limit beside motors at 1, active-low STEP, DIR setup and hold
  across ports, no store for a port without a pulse.
* **Cost model and limits per chip.**
  `step::SlotCost`: slot <= high + low wait (each ends at most its tick
  count after its start read) + 2 x edge overhead, edge overhead = P x
  port store + settle + 2 timer reads + loop; limit = (budget - DIR
  setup) / slot, capped at 25.
  * G0B1 (64 MHz): one STEP port only, limit 25. A multi-port G0 board is
    refused at build time (PROPOSED): no G0 board here spans ports (SKR
    Mini E3 V3.0: PB13/PB10/PB0/PB3; EBB36: PD0), so a G0 multi-port
    limit would be unmeasurable and unused. Adding one: give the G0 a
    `SlotCost` from its disassembly (the loop is generic) and measure.
  * H723 (400 MHz, ESTIMATES, upper end). Rule: the worst-case estimate
    of the slot loop must fit the slot budget; until hardware test 118
    measures the loop the limits only go down. TIM2 read 40 cycles (APB1
    at 100 MHz behind AHB1), per port and edge 30 cycles (8 instructions
    of the release loop with 3 stack loads from AXI SRAM at 6..10 cycles
    each, D-cache off, and the posted store), settle 45 cycles (ODR read
    on AHB4, 30..50, taken as 40, plus the DSB), 24 cycles other loop
    work per edge, budget 35 us (8 motors' evaluation and the rest <= 10
    us, 5 us margin). Slot = 750 ns of waits + 2 x (107.5 + 75 P) ns;
    DIR setup 0.75 us: 1 port 1.65 us -> 20, 2 -> 19, 3 -> 17, **4
    (Octopus) 2.10 us -> 16 steps per tick = 320 000 steps/s per
    motor**, 8 -> 12 (was 22/20/19/17 before the DSB and the upper-end
    figures). The cycles per
    slot are far more than the waits need, but the GPIO and timer bus
    latencies, not the core, bound a slot; the TMC2209 minimum widths
    (about 100 ns, `docs/tmc2209.md`) are met by the 250 ns waits with the
    same margin as on the G0. Hardware test (Octopus step output) checks
    the widths per port on the analyser and the interrupt time at 8 x 16.
* Unused motors: `unused-motors "MOTOR7,..."` makes the listed
  board steppers inert slots (`tables::park_motors`). Motor indices
  always equal the board file's stepper order (what the host uses), so an
  unused motor keeps its index: its ENABLE pin is taken and held
  inactive, STEP stays at its safe level from before clock init and is
  never stepped, DIR is never configured, its STEP port does not count
  for the slot loop. The device reports it in
  `Capabilities::unavailable_motors` (bit per motor) and fw-core refuses
  every request to it (enable, stream, driver register, configured flag,
  position, stop-group join) with `Unavailable`; host bring-up refuses a
  config that puts a stepper on it, naming the socket and
  `unused-motors`. Only motors 0..7 can be unused (8-bit mask;
  8 motors is also the stop-group and enable mask limit). The Octopus's MOTOR7
  DIR is PA14 = SWCLK (board file `shared`): an image that drives MOTOR7
  has no SWD after init (build warning); `unused-motors "MOTOR7"`
  plus `status-pin "<free pin>"` (the LED is on SWDIO PA13) keeps
  the debug port.
* Bunching: per motor the steps are no more clumped than with the old
  sequential bursts (same slot length); all motors now start together at
  the tick start instead of up to ~20 us apart. The new regime only makes
  bursts longer (up to 25 steps at roughly 0.8..1.3 MHz instantaneous,
  then a gap). That instantaneous rate is below the TMC2209 maximum step
  frequency, `docs/tmc2209.md` "STEP rate limit". How the driver's
  MicroPlyer and the motor respond to bunched steps is unverified
  (hardware test #71).
* Bit-exactness: unchanged. Every sample's whole steps are emitted before
  the poll ends, so the position at tick boundaries is the evaluator's.
  An over-limit sample is still emitted in full, then faults (`Late`,
  `Motor(i)`, detail = step count).
* Tick overrun: new. The interrupt takes its start time as its first
  statement (so lock entry and the liveness/supervisor checks count) and
  compares the whole body's cost with the period. A single long tick, or
  a catch-up tick (two samples per motor, one `emit` when directions
  agree), only delays the next tick and
  keeps positions exact (fw-core catches up), so it is counted, not
  faulted (`OverrunMonitor`, saturating, logged with the cost line). When
  `OVERRUN_FAULT_TICKS` = 3 ticks in a row overrun while a motor is busy,
  thread mode is being starved and the tick raises `Late` `StopMotion`
  from `System` (detail = cost of the last, in device ticks). Idle
  overruns are not counted. Entry latency of a SysTick delayed by a
  long thread-mode critical section is not measured by this (the start is
  taken after entry); the counter is not in the status report (bean).
* Evenness: steps of a tick come as a clump at up to ~830 k steps/s
  then a gap. At 500 k steps/s that is 25 steps in the first ~30 us of
  each 50 us. Its effect on motor noise and torque is a hardware test;
  (b)/(c) are the fix if it matters.

What would go further: (d) doubles any generator; (b) or (c) give even
spacing and leave the CPU free; (e) shortens the clumps. Each is a bean.

## Precise-interrupt step output (G0, interval mechanism, behind `step-output "precise-interrupt"`; EXPERIMENTAL)

**Experimental; the default is burst.** Bench-tested on the SKR without
driven motors (hwtest 172, 2026-11-30, at the
then 10 kHz tick): bit-exact at the limit, but the handler cost about 630
cycles per step (limit SKR 1 step/tick, one motor 5), the tick at the
limit ran close to the overrun guard's window (typical 677 of 800; the
mirror bench image tripped it), and about 5 % of steps were late by fixed
amounts of about 2.7 to 4.3 us because the 1 us lead is shorter than
Embassy's interrupt-masked sections (time queue, USB). Since then (user
decision 2026-11-30, ksk-3380): the handler's hot path is hand-shaped
(about 385 cycles per step on the bench's count, target 200 not met, see
"Arming") and the G0 timed motion tick is **5 kHz** (1600 device ticks);
measured on the SKR without driven motors on 2026-11-30
(hwtest 173): handler 69.9 device ticks (about
560 cycles) per isolated step, 112.8 per entry when four motors share it
(28.2 per step); the target of 200 cycles is not met (the QEMU count of
385 undercounted the hardware). **Open finding:** on a single constant-rate
motor about 10 % of step intervals deviate by more than 1 us (up to +-4.5
us) in both timed and burst builds (burst +-7 us); attributed, not yet
proven, to interrupt-masked sections (Embassy's time queue, the USB
driver, our own PRIMASK sections). In the four-motor print mix the timed
build's interval-to-interval change is 3.6 us median / 11.5 us p90 against
45.5 / 52.3 us for burst. The EBB36 timed image is over its flash budget.
Still owed: `lead` calibration, driven motors, the default switch, EBB36,
H723.

**Tick rate 5 kHz** (timed builds only; G0 burst builds run at 10 kHz, the
H723 is unchanged). Reported as `motion_tick_ticks` = 1600; the step
lead is two ticks (400 us), so ordinary stops play out up to about 600
us. The chord error at the proposal's aggressive case (Trident, 20 000
mm/s^2, 1e6 mm/s^3) is a T^2 / 8 = 0.016 step plus 0.064 j T^3 = 8e-5
step: 1.0 us at 100 mm/s (16 000 steps/s), still near the 1 us
resolution the handler groups at (`docs/step-timing-proposal.md`
section 2). Housekeeping runs one chore per motion tick in eight slots,
so every chore runs at a quarter of the burst build's rate (PROPOSED,
accepted for now by the user decision): heater and fan PWM edge
resolution 800 us (fan at 100 Hz: 12.5 duty steps; heater 100 ms period:
125), Credit latency up to four ticks (800 us), minimum sensor interval
8 motion ticks = 1.6 ms (`SensorError::IntervalTooShort` below it),
probe batch flush and sensor sampling up to 1.6 ms later, supervisor
beat checked every 31 board slots (49.6 ms). All thermal safety bounds
are hundreds of milliseconds (`docs/thermal.md`).

Design: `docs/step-timing-proposal.md` (accepted 2026-11-29; mechanism
changed by user decision the same day: per-motor step intervals instead
of the slot table of rounds A and B). Code:
`fw/kiseki-fw-support/src/step_interval.rs` (filler, queues, the event
handler against a `StepIo` trait, the limit; host-tested),
`fw/kiseki-fw-stm32/src/step_events.rs` (TIM2 glue), fw-core's
`StepOutput::step_lead` / `step_timed` / `discard_steps`,
`crates/kiseki-sim/src/timed.rs` (the same handler on a simulated
counter), `crates/kiseki-gcode/tests/integration/timed.rs` (end to end).

**Entries.** fw-core evaluates every sample `LEAD_TICKS` = 2 motion
ticks ahead (`step_lead`); the evaluator's count is the truth. For a
sample with `n != 0` steps the board turns the chord (`Chord`: start
fraction and `d1` in Q.24) into one `Entry`: first step at `at + u_1 T`
(crossing convention below), interval `T / |d1|` in Q.16 device ticks
from the motor's incremental reciprocal (`Recip`: kept within 2^-16,
one Newton step within 2^-6, else a division; below `d1 = 2^-8` step per
tick a division per sample, one step there), count with direction,
window end `at + T`. O(1) per motor and sample; a motor without steps
costs a test. Crossing convention (pinned against `Evaluator`): forward
from `p = w + f`, step `i` at `u_i = (i - f) / d1`; backward `u_i = (i -
1 + f) / |d1|`, the first backward step from an integer position at `u =
0`. Error of the nominal times: below 0.25 device ticks over 20 000
random samples (reciprocal 2^-12 relative), plus the chord bound below.

**Handler.** Per motor the next action time; per event one pass collects
the motors due within 0.5 us (DIR writes first, at once; STEP bits into
one BSRR word), the pulse (low time since the last falling edge >= 3
ticks, high >= 3 ticks timed from a counter read after the set write),
each pulsed motor advanced by its interval (nominal times kept, the
actual one clamped to the least period 2 us after the last step), the
next entry taken at an entry's end, CCR1 armed for the earliest motor
(spin when within 2 us; at most 4 writes per run, then re-armed 3 us
later). DIR is its own action: >= 1 us after the motor's last STEP edge,
>= 1 us before its next. Every clamp adds the 0.5 us group window, so the
rules hold for a step fired early. A late handler fires what is due at
once, in order; nothing is dropped except by a lock-out
(`Player::drop_all`). A step after its window end plus 2.5 us counts in
`late_steps`.

**Idle time** (K-808). The remembered last step of a motor counts for
those clamps while it is within 2^30 device ticks (134 s) of the new
entry, and the motion tick ages it besides: `Filler::tick_end` runs on
every tick, idle ones too, and bumps a motor's quiet epoch at the first
checkpoint (every 2^29 ticks, 67 s) after a window in which it queued
nothing; the handler forgets the instant
when it starts that motor again. The handler cannot do it itself (it
does not run while the motor has nothing to play), and an idle of
2^32 - 2^30 to 2^32 ticks made the stale instant look up to 2^30 ticks
ahead: the next move was held that long, filled its queues and lost
steps. Whole board or one motor among moving ones, the same.

**Queues and lead.** Four entries per motor (load/store atomics; fill
writes, handler reads). With the lead of two ticks a punctual tick queues
entries one to two periods before their first step, so a motion tick up
to one period late still queues in time; steady state holds the playing
entry plus up to two queued. A full queue (handler stalled ~2 ticks
more) holds one entry back and merges later same-direction entries into
it (count exact, merged steps as a burst at the least period); a reversal
behind it takes a second held slot (review C); only a third direction
run while both are held is unrecoverable: the steps count as lost and
the board latches `InternalError` (`INTERNAL_STEPS_LOST`).

**Arming** (review C: one handler entry per step event). For a motor the
handler has idle the fill bumps the kick word and, at the tick's end,
arms CCR1 itself (`Queues::arm_idle` inside a PRIMASK section of about 20
instructions) at the entry's first action less `lead_kick` (2 us); the
handler arms `lead` (1 us) before its own next action. Either way it then
spins to the action's exact device tick before the BSRR write, so every
step is written at its planned time plus a constant few cycles, unless a
critical section delays the entry beyond the lead (module doc "Step time"
and "Arming").

**Handler cost** (hand-shaped, ksk-3380, 2026-11-30). QEMU
cycle-weighted counts (`fw/step-time-bench`: Cortex-M0+ cycle weights,
no wait states, I/O as volatile words like the firmware's registers;
normal image's statistics level; before -> after): a step inside an
entry 471 -> 295 cycles, a step ending its entry with the next taken
636 -> 385 (the path at one step per tick or more; the SKR measured 78.7
device ticks = 630 cycles on it before), an idle motor's first step
(kick) 666 -> 592, a DIR write 914 -> 867, two motors in one write 1092
-> 868, four 1564 -> 1228, four motors out of phase (one step) 755 ->
613. The target of about 200 cycles per step is not met. Where the
cycles went (disassembly of the timed SKR image and the bench's
per-address trace): the run loop hoisted every motor's queue and state
addresses into stack slots on each entry (about 30 instructions before
the first event); the next entry went through an `Option<Entry>` on the
stack into an out-of-line `start` that spilled again (about 80); hot
fields sat beyond the 124-byte immediate offset (three instructions per
access); the lowest set bit took 15 instructions; and the low-time check
and the loop re-read TIM2 CNT twice per event. Now: the hot words first
(`repr(C)`), the STEP word in the motor's own 32-byte state, the common
run (one event, the next armed) straight-line with one motor's state
behind one pointer, the next entry read from the queue into that state
(`take`, out of line so its addresses are not hoisted into every entry),
the multi-motor run and a continuing run out of line, the lowest set bit
by a de Bruijn multiply, the counter read that timed the falling edge
reused as the next `now`. What remains on the 385-cycle path is mostly
inherent to the design: exception entry, the kick word (an acquire), the
spin and pulse, the queue pop (two barriers), the entry's clamps
(staleness, DIR, spacing), the compare armed and checked, the idle word,
the armed instant and the busy total. Getting to 200 would need the
entry's preparation moved to the fill (the handler copying a ready
state) or assembly.

**Limit.** `step_interval::g0_timed(motors)`: worst case every step is its
own entry; `motors * L * entry <= share` (1/2 of the tick) and `other +
motors * fill + motors * L * entry <= budget` (7/8), `L * 2 us <= T`.
`G0_COST` (PROPOSED, the one block to update from hardware): entry 50
device ticks per step event (MEASURED, #173: 69.9 on profile a, 67.9 on
d, isolated steps; four motors sharing an entry 112.8 per entry; the
earlier estimate of 50 came from scaling the QEMU count and was wrong),
fill 40, other 190 (per tick, so unchanged at 5 kHz), period 1600
(`G0_TIMED_PERIOD`): SKR (four motors) 2 steps/tick = 10 000 steps/s per
motor (modelled tick 910 of the guard's 1 400, handler 560 of its share
800), one motor 11 = 55 000 steps/s (EBB36). Before (10 kHz, entry 79):
SKR 1 = 10 000 steps/s, one motor 5 = 50 000. Measured at the SKR limit
(profile c): tick median 543, max 1233, 0 overruns, bit-exact. A compile-time assert keeps
the modelled wall time at the limit (handler preemptions included) within
the overrun guard's window budget (`tick_guard::budget`, 7/8); the
measured tick at the limit (677 typical) leaves about 3 %, so a mirror
or USB burst can trip the guard there (the safe direction). (Round B values, superseded:) entry 65 device ticks
(327 instructions with four motors active; 285 for one), 18 per further
motor in the same write, fill 40 per sample (160 instructions at a kept
reciprocal, 280 after a Newton step), other 190 (hardware, round B). SKR
(four motors): 1 step per tick (10 000 steps/s per motor); one motor: 6.
Above it a sample still emits in full and raises `Late` StopMotion, as the
burst output.

**Stops.** Ordinary stops (halt, host stop, session end, `StopMotion`
faults, triggered stops) let queued entries play out (at most the lead,
two ticks); lock-outs and `Shutdown` faults drop them inside a critical
section (DECIDED, `docs/decisions.md`). The terminal paths and the stall
supervisor stop the event interrupt until reset; since the stall's
`MotionStalled` can be cleared, the first tick afterwards with steps
handed over or queued drops them and latches `InternalError` at once
(K-736 review finding 1, as precise-ring): a motion stall on a G0 timed
image now needs a reset before it moves again.

**Simulator and tests.** The simulator runs the firmware's filler and
handler on a counter that follows the device clock (`SimTimedSpec::
handler_late`: every entry that many ticks after its instant). Host
tests: counts exact per motor, monotone times, least period, pulse high
and low, DIR setup and hold, placement within the chord bound plus the
counter's tick and the group window (worst 4 ticks early, 9 late in
virtual time), across the counter's wrap, a handler late by 0-100 us
(nothing lost), coincident motors sharing writes, full queues (held,
merged, lost on a reversal), lock-out drop, busy <= entries x (run max +
overhead). End to end (Ender 3 example at 5 kHz since 2026-11-30): every
step within its window (its end included: a crossing at u = 1 plays at
the end instant), worst error 0.26 us at one step per tick or more and
7.0 us at the slowest steps checked (within the chord bound dp / v),
X cruise intervals within one device tick (0.1 us) of 125 us. (At 10
kHz: worst 0.86 us.)

## Precise-ring step output (G0 and H7, behind `step-output "precise-ring"`; EXPERIMENTAL, not run on hardware)

**Experimental; the default is burst. Never run on hardware** (its
hardware tests are filed for K-736 slice 3 on the G0 and as hwtests 394
to 396 on the Sovol Zero's H750). Design, decisions and the review
amendments: `docs/g0-precise-ring-proposal.md` (K-736) and
`docs/h7-precise-ring-proposal.md` (K-764, the STM32H7: a 10 kHz tick,
a word per STEP port). Code:
`kiseki-fw-support` `step_event_ring` (merger, ring, player, cost model;
host-tested and run by the simulator), the firmware glue
`fw/kiseki-fw-stm32/src/precise_ring.rs` (`fw/README.md` "Precise-ring
step output").

**Mechanism.** The motion tick (5 kHz, the evaluation two ticks ahead as
precise-interrupt) turns each motor sample with steps into one entry
(`Filler::entry`: the chord, the incremental reciprocal; at most two per
motor and tick, fw-core's catch-up) and, at the tick's end, merges every
motor's entries in time order into one ring of ready-to-write BSRR words
with their device tick (256 events). A STEP event is one write of the
STEP port: every motor whose step is due within the tick's group window
(0.5 us) and whose own least period and DIR setup have passed. A DIR
change is its own event on its port. The step event interrupt (TIM2
compare, the highest priority) only pops events: it is armed `lead`
before an event, waits for its tick, writes it (STEP: set word, 3 ticks =
375 ns high, reset word), and arms the next or plays it in the same run
when it is within 2 us (at most four STEP writes per run).

**STEP ports** (`docs/h7-precise-ring-proposal.md` section 3, K-765). An
event holds one BSRR set word per STEP port (`EventRing<N, W>`, slots of
2 + W words); the G0 is W = 1 (the same three-word slot and the same pin
writes). A motor puts its STEP bit, and any analyser STEP mirror bit, in
its ports' words (`Merger::with_ports`; the mirror may sit in another
STEP port's word, decision 7). A STEP event writes every non-zero set
word in port order, settles the writes (`StepIo::settle`: nothing on the
G0, an ODR read and a DSB on the H7), times the high from a counter read,
writes every reset word and settles again. So motors on different ports
share an event (the Sovol Zero has one motor per port) and coarsening
merges across ports. The player's I/O declares its STEP ports
(`StepIo::STEP_PORTS`); a player wider than its I/O does not compile.
The H7 plays with its own run cap (8 STEP writes per entry, the G0 4)
and entry overhead (`RingTiming::for_h7`). On the H7 the motion tick is
10 kHz (800 device ticks; the lead 200 us), the player runs from flash
through the I-cache with its ring and state in the DTCM, and an analyser
STEP mirror may sit in another STEP port's word (the Zero's bench image:
X STEP on PA10); `fw/README.md` "Precise-ring step output", "On the
STM32H7" (K-774).

**Rules** (`step_event_ring` module doc; property-tested on every pin
write): exact counts and directions per motor; STEP high and low at least
3 ticks; at least 2 us between two steps of one motor; DIR written at
least 1 us before the motor's next step and 1 us after its last falling
edge; the ring's due ticks never decrease (the merger clamps an event to
the last pushed one, counted). A player held off by an interrupt-masked
section catches up without compressing any gap below the smaller of the
planned gap and the least period, so every per-motor rule still holds on
the pins. Above the event budget (28 events per tick) the tick's group
window widens to `T / budget` (coarsening: different motors' steps share
events, up to 7 us early); one motor's steps are never merged, so the
per-motor limit below stays. With today's estimated costs the tick
budget, not the event budget, sets that limit at every motor count, so
coarsening acts only above the limit, in a tick that already raises
`Late`; whether it earns its keep (the user's decision 3 wanted travel to
degrade without `Late`) is decided from the costs hwtests 390 and 391
measure (K-739, K-740).

**Limit** (`step_event_ring::g0_ring`, from cost ESTIMATES until hwtest
390 measures them: an event 200 cycles in the interrupt, per merged step
40 cycles plus 16 per motor slot of the board (100 with four), 48 per
push; the whole tick within 7/8 of the period, a catch-up tick of two
samples per motor within 3/2): SKR (four motors) 5 steps per tick =
25 000 steps/s per motor, EBB36 (one motor) 26. On the STM32H7
(`step_event_ring::h7_ring(motors, tracks, STEP ports)`, a 10 kHz tick of
800 device ticks, `H7_RING_COST`, event and fill terms measured by hwtest 394): the Sovol
Zero (three motors, three ports) 14 per tick = 140 000 steps/s per motor
with an event budget of 14, the Octopus and Manta with all eight motors moving 1. Above the limit a sample
still plays in full and `Late` StopMotion is raised, as the other
outputs. Steps the merger cannot place (a full ring, a third sample of a
motor in one tick) latch `InternalError`.

**Stops.** Ordinary stops (halt, host stop, session end, `StopMotion`
faults, triggered stops) let the events in the ring play out (at most the
two-tick lead plus the current tick: about 1 ms on the G0, 300 us on the
H7). Lock-outs and `Shutdown` faults drop
every event and staged entry under PRIMASK (the ring's head moved to its
tail and the merger cleared: by reading 2-3 us) and count them afterwards;
every motor's next entry then writes DIR first. Lock-outs do not stop the
event interrupt (fw-core refuses motion afterwards). The terminal paths
(panic, hard fault, the overrun guard's trip, a refused tick, bootloader
entry, the stall supervisor) stop it before forcing the STEP pins
inactive, until reset. Because the stall supervisor's `MotionStalled` can
be cleared, a stopped interrupt is made loud: the first tick afterwards
with steps handed over or waiting drops them and latches `InternalError`
at once (the same in precise-interrupt): a motion stall on a G0 timed
image now needs a reset before it moves again. The boot's own safe levels
stop it before its start, which leaves it startable
(`step_interval::EventIrqStop`).

**Simulator and tests.** `SimStepOutput::PreciseRing` runs the same
merger and player on the simulated counter (STM32G0 devices at 5 kHz;
STM32H7 devices at 10 kHz with the H7 model and the board's STEP ports,
`SimTimedSpec::h7`); host tests and the end-to-end figures are in the
proposal's section 10 (worst error 0.4 us at one step per tick or more,
7.1 us at the slowest steps checked; X cruise within one device tick of
125 us) and, for the H7, in `docs/h7-precise-ring-proposal.md` "As
built".

## Validation at enqueue (fw-core, implemented, impl)

Code: `crates/kiseki-motion-eval/src/lib.rs` (`prepare`,
`prepared_end_state`, `Evaluator::load_prepared`, `Evaluator::advance`),
`crates/kiseki-fw-core/src/link.rs` (`SegmentWork`, `EnqueuePrep`,
`LinkCore::enqueue`), `Device::handle_prepared`. Bean ksk-t9n3.

* A segment is validated once, at enqueue, against the stream's tail
  position (where it will start): `prepare` gives the internal Q.55 terms
  (`Prepared`), `prepared_end_state` the closed-form end state (the next
  tail; also the end-at-rest check). Both are the wide (i128) arithmetic.
* The queue slot (`Queued`, 48 bytes) holds `Prepared` (three i64 terms
  and the duration: the same 28 bytes as the wire terms), the sequence
  number, the end flag, the stream start (a tick and a flag, not an
  `Option`, to keep the size), the stop epoch and `at`, a 32-bit check
  word of the tail position the segment was validated at. M's segment
  start copies the terms into the evaluator (`load_prepared`); the
  interrupt does no validation and no wide arithmetic (guarded by
  `fw/check-tick-code.sh`).
* Position check at segment start (defensive, review finding 1):
  `start_segment` compares `Evaluator::position_check` (low word of the
  fraction XOR low word of the whole microsteps, no 128-bit value) with
  the slot's `at`. On a mismatch it loads nothing and raises
  `FaultCode::PositionMismatch` (`Motor(i)`, `StopMotion`, detail = seq;
  [protocol.md](protocol.md) "Faults"). No known path leads there: only
  a stop (which bumps the epoch; older entries are dropped at pop) and a
  successful enqueue move the tail. It is a check word, not a full
  comparison (a change that flips the same bits in both halves would
  pass), and it replaces the old load-time re-validation, which was
  unreachable. `current_seq`/`current_end` are written only on a load.
  Cost: once per segment start (pending hardware run; the static count
  of `start_segment` went from 110 to 145 lines, about 6 more executed).
  Tests: `segment_prepared_elsewhere_faults_at_start`,
  `position_check_matches_pos_check`.
* The receiving task computes the work before taking the device lock
  (`EnqueuePrep::work`: decode, then `prepare` and `prepared_end_state`
  at its copy of the motor's tail position, learnt from the previous
  hand-over). Under the lock the enqueue runs every check in the same
  order as before and, at the validation point, uses the work only if
  motor, tail position and segment equal what it sees there; otherwise
  (first segment of a motor, a stop moved the tail) it computes the same
  inline. Replies, refusals and their order are identical either way
  (`tests_prepared.rs`: randomized streams with halts, gaps and bad
  segments, byte-identical output; mismatched work never used).
* Equivalence with the pre-change evaluator: `kiseki-motion-eval`'s
  test-only `reference` module is a frozen copy of `validate`,
  `state_after`, `end_state` and `Evaluator::load`/`tick` as they were
  before this work. Its tests compare the current path against it:
  accept/reject with the same error, every sample's steps and state, and
  the end state, over 200 000 random cases, every extreme coefficient
  combination at boundary durations and positions, and limit/limit+1 for
  each rejection class (BadDuration, TermRange, PositionRange,
  VelocityRange linear at k = 0 and k = n and cubic, AccelRange). No
  difference found.
* Left under the lock: header split and body decode, the checks against
  published words, the comparison (an i128 and the segment), the ring
  push, the epoch check and the credit bookkeeping, the reply encode.
  Estimate (pending hardware run): a few hundred device ticks, against
  855 / 3255 measured with validation inside. In the context split
  (`docs/firmware-contexts-proposal.md` step 3) L owns the tail itself, so
  the hand-over is the ring push and atomics and needs no lock.

## Bit-exactness requirement

Host and device must produce identical positions for identical segments.
Any change to the evaluator is a protocol change (bump `PROTOCOL_VERSION`)
and must keep the property tests in `crates/kiseki-motion-eval/tests/prop.rs`
(loop vs closed form) and the e2e mirror checks passing.

## OPEN

- Per-step-timing generator design.
- Device motion tick rate on real hardware: G0 burst 10 kHz (8 MHz / 800,
  SysTick; user decision 2026-11-30), G0 timed 5 kHz, H723 20 kHz
  (PROPOSED); the simulator follows the board's firmware (10 MHz / 1000,
  / 2000, / 500). Not yet confirmed on hardware at 10 kHz (#186).
  The Embassy time driver tick (1 MHz on the SKR firmware) is not the
  protocol device tick; that choice is separate and open.
