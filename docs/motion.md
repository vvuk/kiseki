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

## Ending at rest

Last segment must leave |next delta| <= 2^-12 µstep/tick (`ends_at_rest`).
Exact zero is often unreachable on the wire grid. Naive rounding leaves at
most 2^-14.75 (6.7x margin); `decel_to_rest` leaves at most 2^-17. The device
drops the residual at stop (`Evaluator::stop`); position is untouched, so the
mirror stays bit-exact.

## Planner: trapezoid to segments (implemented, PROPOSED)

Code: `crates/kiseki-machine/src/planner.rs`, tests
`crates/kiseki-machine/tests/planner.rs`.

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
* Cartesian and CoreXY are linear, so every motor's trajectory is its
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
* Limit: `MAX_STEPS_PER_TICK` = 25 (PROPOSED) for one STEP port:
  500 000 steps/s per motor at 20 kHz, for any number of motors. A
  build's own limit is `step::max_steps_per_tick(chip, STEP ports)`,
  generated as `board::MAX_STEPS_PER_TICK` and reported as
  `Capabilities::max_steps_per_tick`; the simulator takes the firmware's
  value for the device's board (`kiseki_sim::firmware_step_limit`: G0 25,
  H7 from the slot estimate; other chips and the simulator-only boards
  keep `SIM_MAX_STEPS_PER_TICK` = 25) unless a test sets one, so a limit
  set from the bench later reaches it with no further change; the host
  planner stays 0.05 below the device's value. **25 is KNOWN TOO HIGH
  for several motors stepping together on the G0**: four motors at 25 steps
  per tick latch `System/Late` on the SKR (#164; the device raises a
  defined `StopMotion` fault, nothing is energised by it), and the model
  below says three or four motors fit no step at all. The advertised
  limit is deliberately left at 25 until hardware test #73 measures the
  real one (user-visible: it sets the maximum step rate and, through the
  planner, the maximum speed); the model below is an UNVALIDATED estimate
  that the sweep will fit, not the source of the number. Candidate
  remedies, none chosen: measure and set a lower per-motor limit
  (`KISEKI_BURST_LIMIT` bench images find it); lower the burst tick rate
  on the G0; a cheaper `emit` (bean ksk-l9ro); a total per-tick step
  budget over the motors (needs a wire change: bean ksk-ga4u). The
  timed build's limit is separate (`step_interval::g0_timed`, 2 on the
  SKR at 5 kHz, DECIDED); the simulator's timed output does not model it
  yet (bean ksk-sj09).
* **Burst cost model (G0, `step::G0_BURST_COST`): UNVALIDATED
  ESTIMATE, not the source of any advertised limit.** The bench has never
  run two or more motors stepping in every tick (profiles a, b and d step
  on a minority of ticks; profile c at 4 x 25 faulted at once), so the
  model's multi-motor predictions are untested; hardware test #73's sweep
  measures them. Each term below is marked FIT (to a measurement) or
  ESTIMATE (counted from the code). From the code's structure: a burst
  tick runs: SysTick entry, fw-core's fast path
  (per moving motor: evaluate the sample, hand its steps to the board's
  `step`, which buffers them), then `flush_steps`, which calls
  `BoardHal::emit_pending` once if any motor has steps: copy the pin and
  DIR tables, `plan` each motor (count, DIR change), build the slot words,
  write every changed DIR and wait the setup, then one run of parallel
  slots per distinct count (`pulse_run_one`, one BSRR store per edge for
  all motors), then the tick's chore and the statistics. Serial per motor:
  the evaluation and `plan`; per tick: entry, chore, statistics and one
  `emit` setup; per slot: the slot loop, shared by every motor (`max(count)`,
  not the sum); per extra run: the run bookkeeping.

  A **catch-up tick** (entry a whole period late or more: fw-core runs
  `CATCH_UP` = 2 samples per motor, both samples of motor 0, then motor 1,
  ...): before this fix round the burst `step` emitted what was buffered
  whenever a motor got its second sample, so four motors cost five `emit`
  calls of up to `n` slots each (m0 alone; m0 + m1; m1 + m2; m2 + m3; m3
  at the flush), about 3x a normal tick. Now a second sample in the same
  direction joins the buffered count (`step::StepBuffer::push`, called by
  the burst `step`; `impl`: it changes only when steps are emitted inside
  a late tick, not their number or per-motor order): one `emit` of up to
  `2n` slots; a motor reversing between its samples still emits first
  (one more `emit`; a reversal passes through zero speed, so its counts are
  small). Tests `catch_up_tick_merges_on_the_shipped_logic` and
  `merged_count_at_the_emit_cap_is_conserved` run the shipped
  `StepBuffer` and the real `emit`.

  Single tick: `other + m*motor + est(emit + m*plan + (r-1)*run + dir +
  n*slot)` with `r = min(m, n)` runs of slots (motors with the same count
  share a run and the counts are at most `n`, so at most `n` differ).
  Catch-up tick: `other + 2m*motor + est(emit + m*plan + (r-1)*run + dir +
  2n*slot)` with `r = min(m, 2n)`. `est` adds 25 % to the ESTIMATE terms.
  (The first fix round charged `(m-1)*run` also at one step per tick,
  where there is one run; the delta review caught it: two motors at one
  step are 341, not 375.)

  | term | device ticks | label | source |
  |---|---|---|---|
  | `other` (entry/exit, fast-path fixed part, chore, statistics) | 92 | FIT to MEASURED | SKR burst bench image 2026-11-30 (main 5f031b8, #164): highest running-mean tick 140 with one motor (profile a; d 138) and 284 with four (profile b); `other + motor = 140`, `other + 4 motor = 284`. Two points, two unknowns, no check. 49 of it is the chore and statistics (tick less fast path, a/b/d: MEASURED) |
  | `motor` (evaluation, staging, per moving motor and sample) | 48 | FIT to MEASURED | same fit. Profiles a and b step at most about 0.2 steps per tick, so the fit holds part of `emit` and of segment starts, counted again below (conservative). The medians (136, 235) would give 33 |
  | `emit` (one `emit_pending`: table copies, slot words, one run, the slot-loop call, exit) | 84 | ESTIMATE | cycle count of the release build (code in SRAM, 8 cycles per device tick): entry and table copies 113 instructions with 76 loads/stores, about 190 cycles; slot words about 165; run setup about 55; one run about 215; exit about 25: about 670 cycles. Consistent with profile a's longest fast path without a segment start, 196 against a typical 88 (one `emit` of one step on one motor: 108 = emit + plan + slot + 5) |
  | `plan` (per motor with steps in an `emit`) | 9 | ESTIMATE | the per-motor loop body on its path with steps, about 50 instructions, 70 cycles |
  | `run` (per run of slots beyond the first: counts that differ) | 27 | ESTIMATE | one more pass of the run loop, about 135 instructions with 45 loads/stores, 215 cycles |
  | `dir` (DIR stores, 250 ns setup) | 10 | ESTIMATE | 3 device ticks of wait from a read after the stores, plus the stores |
  | `slot` (one parallel step slot) | 10 | ESTIMATE | two waits of at least 3 device ticks (each ends at the first read past 3: 3-4) plus about 14 cycles per edge (`pulse_run_one`); the analyser saw STEP high 417-542 ns = 3.3-4.3 device ticks (#164 profile a), the low time is not measured |

  Budgets: a single tick within the overrun guard's window rule, 7/8 of
  the 400-tick period (350; the last eighth, 6.25 us per tick, is left
  for USB, the link and thread mode, as for the timed build); a catch-up
  tick within 3/2 of the period (600), so that an entry up to one whole
  period late (lateness below 800: one missed SysTick) is worked off in at
  most two catch-up ticks: each catch-up tick that costs `C` takes
  `800 - C` off the lateness, and `Late` needs three overrunning ticks in
  a row.

  What it predicts (device ticks, budgets 350 and 600): **one motor 6
  steps per tick** (single 344, catch-up 467; 7 would be 357); **two
  motors 1** (341 and 483; at 2 steps two runs, 387); **three motors at
  one step 400 and four 459, both over the 350 budget** (four also over
  the 400-tick period): three or more motors stepping in the same tick fit
  no step, and neither does the advertised 25 on any G0 board. Sustained,
  four motors could step on only about 37 % of the ticks at one step each
  (the other ticks cost `other + 4 motor` = 284; mean held to 350:
  `BurstCost::sustained_pct`, about 7 500 steps/s per motor). The model
  leans pessimistic: the fitted `motor` already contains part of `emit`
  (and of segment starts) and the 25 % margin comes on top; without
  both, four motors at one step are about 424. It could also be too
  optimistic where an ESTIMATE term is low. **No bench run has stepped
  two or more motors in every tick**; the sweep's steady 3 and 4 motor
  series at N = 1 decide (a pass means the model is pessimistic; a fail
  means four motors cannot step every tick at any limit, and the fix
  is cheaper `emit`, ksk-l9ro, a lower tick rate or a total budget,
  ksk-ga4u). Terms are refitted from the sweep table (#73 "Refit").

  **What the model does not explain.** Profile c at 25 steps per tick on
  four motors latched `System/Late`; the detail (own cost of the third
  overrunning tick in a row) was 1832 device ticks on 2026-11-30 (main
  5f031b8) and 4236 and 6172 on 2026-11-29 (older images). A single tick
  at 4 x 25 models 664 (equal counts, no margin), the old five-`emit`
  catch-up tick about 2300 (no margin). 1832 lies between: it fits a
  catch-up tick if the per-motor or `emit` terms are smaller than modelled
  (one equation, two unknowns), which the data cannot settle. 4236 and
  6172 are above any tick the model gives at 4 x 25; something the model
  leaves out contributed (in a burst image the tick's own cost is wall
  time, so a preempting interrupt of higher priority counts in it; the
  older images also differ in code). The model is therefore not
  validated by any of the three; #73 is what validates or replaces it.

  The maximum ticks (as opposed to the running mean) are higher than the
  model (profile b 519: a segment start, the thermal chore at up to 194,
  a USB preemption); the guard's window rule and the three-in-a-row rule
  tolerate single long ticks. Hardware test #73 measures every term but
  `run` (steady sweeps on 1, 2, 3 and 4 motors, then reversing on 4:
  `bench stream --profile s` on a bench image built with
  `KISEKI_BURST_LIMIT=25`) and gives the refit procedure.
* **Whole-interrupt budget** (the limits rest on this; only the slot-loop
  lines come from the disassembly, the rest are estimates, none measured):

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
* Unused motors: `KISEKI_UNUSED_MOTORS=MOTOR7,...` makes the listed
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
  `KISEKI_UNUSED_MOTORS`. Only motors 0..7 can be unused (8-bit mask;
  8 motors is also the stop-group and enable mask limit). The Octopus's MOTOR7
  DIR is PA14 = SWCLK (board file `shared`): an image that drives MOTOR7
  has no SWD after init (build warning); `KISEKI_UNUSED_MOTORS=MOTOR7`
  plus `KISEKI_STATUS_PIN=<free pin>` (the LED is on SWDIO PA13) keeps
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

## Timed step output (G0, interval mechanism, behind `KISEKI_STEP_OUTPUT=timed`; EXPERIMENTAL)

**Experimental; the default is burst.** Bench-tested on the SKR without
driven motors (`docs/hardware-test-queue.md` #172, 2026-11-30, at the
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
(`docs/hardware-test-queue.md` #173): handler 69.9 device ticks (about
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

**Tick rate 5 kHz** (timed builds only; burst builds stay at 20 kHz, the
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
counter), `crates/kiseki-gcode/tests/timed.rs` (end to end).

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
section (DECIDED, `docs/decisions.md`).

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
- Device motion tick rate on real hardware (sim uses 20 kHz: 10 MHz / 500).
  The STM32 firmware uses 20 kHz too (8 MHz / 400, SysTick), PROPOSED; with
  its 25-steps-per-tick parallel step limit (known too high for several
  motors, "Step output" above) that is 500 k steps/s per motor.
  The Embassy time driver tick (1 MHz on the SKR firmware) is not the
  protocol device tick; that choice is separate and open.
