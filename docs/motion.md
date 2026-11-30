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
  offset exceeds `KINK_TOLERANCE` = 0.01 µstep (PROPOSED), so every sample
  is within 0.01 µstep of the ideal (test
  `sampled_segments_follow_the_ideal_trajectory`: worst 9.7e-3 µstep over
  four motors incl. E on a drifting 20 kHz grid; 160 corner segments for
  727 others).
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
    on CAN, 0 on USB; `QueueOptions::merge_tolerance` overrides): error vs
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
  `Capabilities::max_steps_per_tick`; the simulator
  (`SIM_MAX_STEPS_PER_TICK`) enforces 25 unless told otherwise; the host
  planner stays 0.05 below the device's value.
* **Whole-interrupt budget** (the limits rest on this; only the slot-loop
  lines come from the disassembly, the rest are estimates, none measured):

  | part | G0B1, 64 MHz, 1 port, 4 motors x 25 | H723, 400 MHz, 4 ports, 8 motors x 16 | basis |
  |---|---|---|---|
  | slot loop | 19..29 us | 12..34 us (16 slots of 0.75..2.10 us) | G0: cycle count of the release loop, 48..73 cycles per slot; H7: the cost model below |
  | DIR setup wait | 0.25 us | 0.25..0.75 us | by construction (+ read-back, DSB and timer reads on the H7) |
  | `emit` setup (per-motor plan, slot words, run bookkeeping) | about 5..9 us | about 1..3 us | estimate: 300..600 cycles on the M0+; on the M7 fewer cycles, but stack loads from AXI SRAM with the D-cache off |
  | `Device::poll`: evaluating the motors | about 4..12 us (1..3 us per motor, no 64-bit multiply) | about 2..6 us (8 motors, single-cycle 32x32->64 multiply) | estimate |
  | thermal sample, Credit/Fault encoding, stop groups, watchdog | about 2..5 us | about 1..2 us | estimate, not every tick |
  | total at the limit | about 30..55 us | about 16..46 us | against the 50 us period |

  These are estimates and the G0 ones were too low: before ksk-2823 the
  idle tick alone measured 443 device ticks max (hardware test 17,
  ksk-sta8), above the 400-tick period; after ksk-2823's idle early-outs
  and flash prefetch it is unmeasured (hardware tests 148 and 150).
  The G0 top does not fit, so 25 is a claim to verify, not a fact:
  hardware test #73 must show a worst-case motion-interrupt time
  (`tick_cost_max`, and a toggled spare pin on a scope) of at most 40 us
  (320 device ticks) at 4 motors x 25 steps. If it is more, the limit is
  lowered until it is (`MAX_STEPS_PER_TICK`, then the planner follows
  through the capability). The H7 column's 40 us rule is the Octopus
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
  a catch-up poll that emits two bursts, only delays the next tick and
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

## Timed step placement (round A: placement, simulator; round B: G0 event interrupt behind a build option; not on hardware)

Design: `docs/step-timing-proposal.md` (accepted 2026-11-29). Code:
`fw/kiseki-fw-support/src/step_time.rs` (placement, reciprocal, event
frames, player; host-tested), fw-core's `StepOutput::step_lead` /
`step_timed` / `discard_steps`, `crates/kiseki-sim/src/timed.rs` (the
simulator's timed back end), `fw/kiseki-fw-support/src/step_play.rs`
(the event interrupt's body, host-tested against a simulated counter) and
`fw/kiseki-fw-stm32/src/step_events.rs` (round B: the G0's TIM2 compare
interrupt and the filler side, built only with `KISEKI_STEP_OUTPUT=timed`,
`fw/README.md` "Timed step output"). The default images still use the
burst output above.

**What stays bit-exact.** The evaluator, every sample and its step
count, every position reported to the host, the mirror, the periodic
position check and the trigger computations. A timed back end changes
only *when* fw-core evaluates a sample (`lead` = 2 motion ticks before
its instant, `StepOutput::step_lead`; 0 for the burst output, an
inlined constant, so the burst image's tick is unchanged: SysTick 3 338
instructions before and after, SKR image 16 bytes smaller) and *where
inside the sample's window* `[at, at + T)` each step lands. That is
device-local.

**Crossing convention** (pinned by tests against `Evaluator`): forward
from `p = w + f`, step `i` at `u_i = (i - f) / d1`; backward, step `i`
as soon as the chord drops below `w - (i - 1)`: `u_i = (i - 1 + f) /
|d1|` (from an integer position the first backward step is at `u = 0`).
Slot `floor(u * S)`, i.e. a step is placed up to one slot early, never
late (except where a clamp below moves it).

**Arithmetic (32-bit, round A fixes).** Fraction and `d1` in Q.24.
The reciprocal is 32-bit: `d1 = md 2^e` with a rounded 16-bit mantissa
and `r ~ 2^32 / md` (17 bits), kept while `|r md - 2^32|` is below 2^-16,
one Newton step below 2^-6, a 32-bit division otherwise (rounded up, so an
exact slot edge stays on its slot); a small change across an octave only
shifts `r`. Increment `inc = S r 2^(8-e)` (Q.16 slots per step) and the
first crossing `(x1 r) S / 2^(16+e)` take one or two 32-bit multiplies, no
64-bit arithmetic; both are recomputed only when `|d1|` changes (never at
constant speed). Relative error at most about 2^-15 (0.003 slot at the
window end); a crossing within `S 2^-14` of a slot edge may floor to the
neighbouring slot (placement change against round A, within the bound).
Below `d1 = 2^-8` steps per tick one division per sample.

**Fast path.** Same direction, not late, `inc >= gap` slots and the first
step at least `gap` after the motor's last one, the last inside the window
and the ring: then every clamp is a no-op and each step is one add, one OR
(plus bitmap bit and event count for a new event). Output identical to the
general path. Tracks keep absolute slot numbers, so sealing a frame touches
no track.

**Clamps.** Two slots between steps of one motor (`Grid::gap`, also across
tick boundaries) on the precise path; more steps than fit pack one slot
apart (coarse path); more than the window holds go to the frame's burst
tail, after the rounds it already holds (one motor never twice in a
round); a full tail counts the step as lost and latches `InternalError`
(`INTERNAL_STEPS_LOST`). DIR changes at a frame start: a reversing
motor's first new step is in the first frame after its last old step, at
slot 1 or later; the player also holds every event of a frame at least
one slot after its actual DIR write (`Event::due`), so DIR setup holds
when the event interrupt runs late. Spacing `>= gap` holds on the precise
path only; late relocation and tail rounds are one slot apart (tail
rounds: back to back at the pulse rules, 6 device ticks per pulse).

**Tail size.** A frame overlaps two sample windows of one motor: at a
smooth speed at most `L + 2` of its steps fall into one frame, in a
transient (a reversal at speed, a late fill sending a window to the tail)
up to `2L + 2`; the event budget can send all of them to the tail. The
firmware checks `2L + 2 <= T` at compile time (`step_events.rs`: T = 64,
`L` = `MAX_STEPS_PER_TICK`).

**Ring.** Eight frames (`R = 8`): on time the fill writes frames
`playing+1 .. playing+3`; up to four frames of player lag leave windows
uncut. A lag that cuts a window is counted (`Stats::clamped`, counts
exact); a seal into a ring slot the player still owns waits
(`seal_waits`); a full ring refuses the fill and latches (`lost`).
`clear` (lock-outs only) empties every frame but leaves sealed ones
sealed (the player passes through them) and forgets each motor's DIR.

**Budget (fix round B).** Applied as steps are placed, O(1) per step: a
step that would open a new event in a frame already holding
`Grid::budget` events goes to that frame's burst tail (rounds shared by
every motor; a per-motor round hint keeps it O(1)). The tail plays back
to back after the slot events, never before the frame start: timing
degrades toward a burst as the rate rises, counts stay exact, and a frame
costs the event interrupt at most `budget` events plus as many tail rounds
as its busiest motor has steps there, whatever the motor count.

**Advertised limit (timed G0, PROPOSED).** `step_play::TimedLimits::derive`
turns the event interrupt's cost (`G0_COST`, estimated: 36 device ticks per
entry with one pulse, 24 per further pulse in the same run; QEMU
instruction counts x 2 cycles per instruction for SRAM code on the M0+,
plus the pulse widths and the exception entry and exit) and its share of
the frame (3/8 of 800 ticks = 300) into the event budget (3), the tail
rounds within the share (6, in runs of 2) and `max_steps_per_tick` = 6 - 2
= **4, i.e. 40 000 steps/s per motor, for one motor as for four**. A
stream within it never loses a step (host test
`limit_stream_keeps_budget_cost_and_counts`: 4 and 6 motors, reversals at
speed, player lags 0-2); one above it gets the per-sample `Late`
StopMotion. The estimate is pessimistic on purpose; hardware #169 measures
the cost and the limit is re-derived from it.
**The tick bound (fix round B2).** The handler's limit alone is not enough:
the motion tick places every motor's steps, and with four motors at 4
steps/tick the whole tick (own work, placement, the handler's preemptions)
is about 905 device ticks of an 800-tick period (`step_play::tick_cost`
with `G0_FILL`), so every tick overruns, the catch-up of a late tick
costs more than a tick (two samples per motor, late fills) and three
overruns in a row raise `System/Late` StopMotion: bench profile c's
failure (ksk-afus; the same mechanism at 25 steps/tick on burst images at
20 kHz). `TimedLimits::with_tick` lowers the limit until the tick fits:
`step_play::g0_timed(motors)` is what build.rs advertises (2 for the SKR's
four motors, 4 for one motor).
Late fill: no step is placed before `now` + 1 slot; a frame sealed after
it began has its past steps moved to the first future slots (count exact,
counted).

**Stops (DECIDED 2026-11-29).** Ordinary halt, host stop, session end,
`StopMotion` faults and triggered stops let placed steps play out (at most
3 ticks); only lock-outs and `Shutdown` faults drop them.

**Measured (host property tests, 470 000 steps, four motors, the
proposal's aggressive acceleration and jerk, 10 kHz G0 grid):** every
count exact, every step in its window, worst |error| against the ideal
cubic 1.41 slots at 1 step/tick or faster (15 slots near rest, inside the
bound there), never above `a T^2/8 + 0.064 j T^3` over the speed (+5 %
for the first-order conversion) plus one slot plus `S x 2^-12`.
End to end (`crates/kiseki-gcode/tests/timed.rs`, Ender 3 example at
10 kHz, homing, a 150 mm move, a print layer): 167 000 steps, worst
1.43 slots (1.01 at >= 1 step/tick); X at 100 mm/s: intervals within
10 device ticks (one slot) of the ideal 1 250, against 750 with the
burst output.

**Cost on the Cortex-M0+** (instructions executed, thumbv6m release
build under QEMU's Cortex-M0 model, `fw/step-time-bench/run.sh`; not
cycles, not on hardware). Fill + seal per motion tick, round A -> after
the round A fixes: no motor steps 254 -> 111; one motor one step 1 340 ->
445; each further motor about 600 -> 248; each further step about 75 ->
about 40 (35 in the multi-step loop); typical (3 motors x 2 steps) 2 763
-> 1 230 (accelerating 2 865 -> 1 557); over the budget 4 x 10 steps
24 931 -> 6 189, 4 x 30 steps 60 586 -> 13 934. Player: `begin` + one
event + `end` 185, + 16 events 363. The typical tick is about 19 % of the
10 kHz budget counted as instructions (more in cycles); per motor and the
over-budget path stay above the round's targets, bound by register
pressure on the M0+'s eight low registers (spills in every loop) and by
the regrid's per-event cost (bean ksk-3380).

**Event interrupt (round B, instructions under QEMU as above, the
normal image's body without statistics).** One entry at an event's
instant that plays it (set word, the 3-tick high time polled on the
counter, reset word) and arms the next: 127-135 instructions; a late
entry playing 16 events back to back and ending the frame 1 520 (about 85
per event, most of it the polled high and low times). In the firmware
add the exception entry and exit (about 16 cycles each, ARM's figure for
the Cortex-M0+) and the TIM2/GPIO accesses; the handler runs from SRAM
(`tick-in-ram`). Measured cycles: hardware test #169.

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
  its 25-steps-per-tick parallel step limit that is 500 k steps/s per
  motor ("Step output" above).
  The Embassy time driver tick (1 MHz on the SKR firmware) is not the
  protocol device tick; that choice is separate and open.
