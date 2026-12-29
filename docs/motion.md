# Motion representation

The reference for segments, the evaluator, the planners and step output.
[dev/04-motion.md](dev/04-motion.md) explains the pipeline and
[dev/06-step-output-and-drivers.md](dev/06-step-output-and-drivers.md)
the step output; this doc holds the formats, limits, bounds and rules.
Code: `crates/kiseki-motion-eval/src/lib.rs` (canonical, no_std, shared by
host and device; its crate docs hold the full error analysis); host
helpers in `crates/kiseki-host/src/motion.rs` (`segment_from_poly`,
`decel_to_rest`, `Mirror`, `Streamer`).

## Decisions

- The host sends per-motor trajectory segments, polynomial order <= 3,
  fixed point, in microsteps over device motion ticks. Kinematics stay on
  the host.
- Steps are generated in firmware by fixed-rate forward-differencing
  sampling (works on a Cortex-M0 without FPU); the precisely timed outputs
  below place the sampled steps inside the tick.
- Position is continuous and never sent per segment. So: the device
  takes segments only in sequence and the host sends a lost one again
  ([protocol.md](protocol.md) "Lost segments"); the host absorbs
  rounding by running the bit-exact shared evaluator; position is checked
  periodically; the host re-anchors after a halt.
- Canonical position is integer. Float only inside a step-timing
  generator and on the host before quantising to the wire grid.

## Model

Forward differences, one sample per motion tick:

```
position += d1;  d1 += d2;  d2 += d3;
```

Additions only. Each segment supplies fresh `d1, d2, d3`; position
carries over from the previous segment.

## Fixed point

- Internal: one scale, `FRAC_BITS = 55` fractional bits for all terms;
  `d1, d2, d3` are `i64`. Position needs 86 bits; the sample loop keeps it
  as an `i64` whole-step count plus a 55-bit fraction (three 64-bit adds,
  carry, shift, mask; no 128-bit per tick). The carry out of the fraction
  is the number of steps to emit. The API exposes position as `i128` Q.55
  (`RawPosition`).
- Wire (`WireSegment { duration, d1, d2, d3 }`): each term carries only
  the fractional bits its duration needs, `b = bitlen(duration)`:
  `f1 = clamp(b+12, 16, 32)`, `f2 = clamp(2b+12, 16, 55)`,
  `f3 = clamp(3b+12, 16, 55)`. Postcard zig-zag varints keep small terms
  short. `Segment::internal` shifts up exactly; `Segment::from_internal`
  rounds to the grid.
- Rejected: 128-bit accumulators (every per-tick add 128-bit on a
  Cortex-M0); a single Q.32 scale (0.5 µstep error already for cubics over
  ~2,900 ticks).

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
intermediate bound could exceed these; inside them nothing overflows and
the sample loop equals the closed form. The loop uses wrapping arithmetic
anyway (cannot panic).

## Error bounds

The evaluator is exact; the only error is the host's rounding of ideal
coefficients to the wire grid. After `n` samples:
`n·2^-(f1+1) + C(n,2)·2^-(f2+1) + C(n,3)·2^-(f3+1)` µstep. Worst case over
durations <= N: 2^8: 2.0e-4; 2^12: 2.0e-4; 2^16: 8.3e-4; 2^18 (cubic max):
0.042; 2^24 (order <= 2): 0.0039 µstep.

## Ending at rest

The last segment must leave |next delta| <= 2^-12 µstep/tick
(`ends_at_rest`). Exact zero is often unreachable on the wire grid. Naive
rounding leaves at most 2^-14.75 (6.7x margin); `decel_to_rest` leaves at
most 2^-17. The device drops the residual at the stop (`Evaluator::stop`);
position is untouched, so the mirror stays bit-exact.

## Planner: trapezoid to segments

`crates/kiseki-machine/src/planner.rs`. Used for single moves
(`Machine::move_to`, CLI `move`) and inside homing; G-code and the
print-time queue use the continuous planner below.

- One straight toolhead move from rest to rest: a symmetric trapezoid (or
  triangle) in host seconds within the toolhead limits, each axis's limit
  over its share of the direction, and each moving motor's device step
  limit (`max_steps_per_tick` minus 0.05). A move that would still exceed
  it is refused.
- Per device the phases become whole motion ticks of that device's clock:
  `n1 = n3 = ceil(ta f)`, `nc = round(tc f)` (`f` = fitted motion ticks per
  host second). The normalised distance advances per tick by `v(k+1)/n1`
  (accel), `v` (cruise), `v(n3-k)/n3` (decel), `v = 1/((n1+n3)/2 + 1 +
  nc)`. Speed and acceleration never exceed the continuous plan's.
- Kinematics must be linear (`Kinematics::linear()`; config load and
  bring-up refuse others), so every motor's trajectory is its travel times
  the same normalised profile: **one order-2 segment per phase, exactly**
  (a cruise longer than `MAX_DURATION` is split). The only error is wire
  rounding, inside the per-stream bound `Σ n 2^-(f1+1) + C(n,2) 2^-(f2+1)`
  (`rounding_bound`).
- Targets are whole microsteps aimed at the middle of the microstep
  (`n + 1/2`), so rounding never lands on the neighbour and the device's
  whole microsteps equal the kinematic target exactly
  ([host-architecture.md](host-architecture.md) "Position convention").

## Continuous motion and lookahead

`crates/kiseki-machine/src/{lookahead,trajectory,queue}.rs`. Queue,
horizon and threads: [host-architecture.md](host-architecture.md)
"Print-time queue".

- **Pose and moves.** The pose is `(x, y, z, e)` (mm; `e` filament). A
  move is a straight line in pose space parametrised by the XYZ path length
  `s` (by the filament length for an extrude-only move). Its limits along
  its direction: feed, toolhead `max-velocity`/`max-accel`, each axis's
  limits over its share `|u_i|`, the extruder's over `|de/ds|`
  (`max-extrude-only-*` for extrude-only moves), and each motor's device
  step limit minus 0.5 %.
- **Cornering model** (own derivation). At a junction the path is not
  rounded; the speed is that of uniform circular motion on the arc tangent
  to both lines whose closest point lies `δ` (junction deviation) from the
  corner. With `s = cos(φ/2) = sqrt((1 + u_a·u_b)/2)`, `R = δ s / (1 - s)`,
  and centripetal acceleration `v²/R` within `A = min(accel_a, accel_b)`
  gives **`v_j = sqrt(A δ s / (1 - s))`**, capped by both cruise limits.
  `δ` comes from `square-corner-velocity` `v_sc` (default 5 mm/s) at the
  toolhead `max-accel`: `δ = v_sc² (1 - √½) / (A √½)` (0.0035 mm for
  5 mm/s at 3000 mm/s²). For small angles the per-axis velocity step is at
  most `sqrt(8Aδ)`. Further caps: the extruder's speed may step by at most
  `instantaneous-velocity` (default 1 mm/s), and that of an axis whose own
  `max-accel` `a_i` is below the toolhead's `a` by at most
  `axis_jump = sqrt(8 a_i δ)`, which is `1.82 v_sc sqrt(a_i / a)`: the same
  small-angle bound at the axis' own acceleration. It limits the Z steps at
  bed-mesh kinks, and the Y step at a slight bend in a line along X, where
  neither move's acceleration says what Y can take. A reversal, a dwell or
  an extrude-only move on either side is a stop. Test
  `junction_speed_follows_the_circular_arc_model`.
- **Passes.** Backward from rest at the end of the window
  (`entry_max = min(v_junction, v_max, sqrt(exit² + 2aL))`), forward from
  the fixed entry speed (the exit of the last committed move). Profile per
  move: asymmetric trapezoid `v0 -> vp -> v1` (`Trapezoid`). Appending moves
  only raises backward limits, so a committed prefix stays feasible
  (`appending_moves_keeps_a_committed_prefix_feasible`).
- **Pieces to samples.** Each phase is a `Piece` of constant acceleration
  in print time. A device samples at print times `t(k)` from its clock
  model (`SampleGrid`, recomputed per commit batch, so drift is tracked).
  The motor's ideal positions at the samples inside one piece are exactly a
  quadratic in `k`.
- **Anchoring.** `d2` is the ideal second difference on the wire grid;
  `d1` is chosen from the exact mirrored position before the segment so the
  segment ends on the ideal position of its last sample (`n 2^-(f1+1)`,
  below 2^-12 µstep). Errors never accumulate.
- **Corners.** A motor's velocity steps at a junction; when the step falls
  between samples, a 1-sample segment takes it if the position offset
  exceeds the corner tolerance `max(merge tolerance, KINK_TOLERANCE)`
  (`KINK_TOLERANCE` 0.01 µstep; tied to the merge tolerance by user
  decision 2026-11-30, `FitOptions::tie_kinks`), else the offset is spread
  over the segment.
- **Merging** (user decision 2026-11-27). A motor's open segment takes the
  next piece when one quadratic through the ideal one sample before the
  segment, at its middle and at its new last sample stays within the
  tolerance of every piece it would cover (exact check per piece). Open
  segments are emitted half a horizon (125 ms) before their first sample.
  A motor whose motion depends only on path distance (extruder at a
  constant ratio, Z in vase mode, a standing motor) gets one segment per
  constant-acceleration stretch with zero error beyond wire rounding.
  `merge-tolerance` per device: default 0.25 µstep on CAN, 0.1 on other
  links (`QueueOptions::merge_tolerance` overrides).
- **Cubic fit of dense stretches** (user decision 2026-11-30,
  `FitOptions::cubic`, host only). Where no quadratic covers the open
  segment and the next piece, one cubic through the ideal one sample
  before, at one third, two thirds and the new last sample is tried under
  the same exact check. It is bounded like any open segment
  (`max_segment_ticks`, 256 pieces) and by `FIT_CUBIC_MAX` = 2^15 samples
  (the device allows 2^18, but the d3 rounding grows as n^3: about 3e-5
  µstep at 2^15, 0.016 at 2^18); the candidate must keep the evaluator's
  cubic delta bound below 100 µstep/tick and its per-tick step 0.01 below
  the device cap, else it is not taken.
- **Error bound of the fit.** The merge check is on what is emitted: the
  candidate plus the anchoring line `(P - A_0)(1 - j/n)` from the exact
  start `P`, against `tolerance + min(|P - A_0|, KINK_TOLERANCE)`. So every
  sample is within `tolerance + KINK_TOLERANCE` of the ideal plus wire
  rounding (about 1e-3 µstep): 0.11 µstep on USB, 0.26 on CAN; per tick
  the step differs from the ideal by at most twice that. Asserted at
  generator level on every tick of every emitted segment
  (`sampled_segments_follow_the_ideal_trajectory`,
  `fuzzed_polylines_stay_valid_within_the_bound_and_the_cap`) and on the
  simulator against the exact stream
  (`fitted_stream_stays_within_the_bound_of_the_exact_one`).
- **End.** The last piece of a run is a linear decel-to-rest segment onto
  each motor's whole-microstep target (`n + 1/2`), carrying the end flag.
- **Limits.** Segment length at most `max_segment_ticks` (default
  `MAX_DURATION`), at least 1 sample; per segment the generator checks the
  step cap, `D1_LIMIT` and the evaluator's ranges (an error there is a
  planning bug and faults the machine). Very short moves are planned as
  they are (no merging of moves, no deviation beyond the tolerances).
- **Exactness.** Final positions and the mirror are bit-exact; every run
  ends with a device position check.

The resonance excitation hands the segment generator exact cubics
(`MotorGen::add_cubic`) within the same limits.

## Step output and the step-rate limit

How a burst works, the pulse rules and the per-board limits:
[dev/06-step-output-and-drivers.md](dev/06-step-output-and-drivers.md).
Code: `fw/kiseki-fw-support/src/step.rs` (`emit`, `pulse_run_one`, the
cost models, `max_steps_per_tick`; host-tested), `fw/kiseki-fw-stm32/src/hal.rs`
(`emit_pending`), fw-core's `StepOutput::flush_steps`.

- **Burst.** Each tick's whole steps are emitted right after evaluation,
  all motors in parallel slots (one BSRR write per STEP port and edge), so
  a burst costs `max(count)` slots, not the sum. Steps are not spread
  across the tick: the position at each tick end is exact, between tick
  ends it is behind by up to one tick of travel.
- **Pulse timing** by construction: each wait is 3 TIM2 ticks from a
  counter read taken after the edge has reached the pins, so high, low,
  DIR setup and DIR hold are each >= 250 ns (2 full ticks at 8 MHz); the
  TMC2209 needs about 100 ns. One slot is about 1 us on the G0.
- **Tick rates**: G0 burst 10 kHz (`G0_BURST_PERIOD` 800 device ticks;
  user decision 2026-11-30, because four motors could not step on every
  tick at 20 kHz), H723 burst 20 kHz (`H7_BURST_PERIOD` 400), G0
  and F103 precise-ring 5 kHz, H7 and F4 precise-ring 10 kHz. The
  simulator takes the board's firmware tick
  (`kiseki_sim::firmware_burst_motion_tick_ticks`).
- **Limit**: each step output has a cap (`step::BURST_STEP_CAP` = 40,
  `step::PIO_STEP_CAP` = 25). A build's own
  limit is `step::max_steps_per_tick(chip, STEP ports, driven motors)`,
  generated as `board::MAX_STEPS_PER_TICK` and reported as
  `Capabilities::max_steps_per_tick`; a build that would advertise 0 is
  refused. Above it a sample is still emitted in full, then faults `Late`
  (`Motor(i)`, detail = step count). The host plans 0.05 below it.
- **Bit-exactness**: every sample's whole steps are emitted before the
  poll ends, so the pins always carry the evaluator's count.

### Pulse timing each output guarantees

| output | chips | STEP high | STEP low | DIR setup |
|---|---|---|---|---|
| `burst` | STM32G0, STM32F103, STM32F4 and GD32F425, STM32H7 | more than 250 ns | more than 250 ns | more than 250 ns |
| `burst` | RP2040 | at least 256 ns | at least 256 ns | at least 256 ns |
| `precise-ring` | STM32G0, STM32F103, STM32F4 and GD32F425, STM32H7 | more than 250 ns | more than 250 ns | more than 750 ns |
| `precise-dma` | STM32H7 | 1 us (one slot) | at least 1 us | at least 1 us |
| `precise-pio` | RP2040 | 512 ns | at least 1.488 us | at least 1 us |

- **STM32 `burst` and `precise-ring`** time each wait on the 8 MHz device
  tick from a counter read taken after the write (after its settle, where
  the bus posts writes: `chip::settle_gpio`). A wait of `n` ticks ends at
  the first read `n` or more ticks after that read, so more than `n - 1`
  ticks pass. `burst` waits 3 ticks for each of high, low and DIR setup
  (`step::StepTiming::for_tick`; on the F103 on TIM2's low 16 bits, never
  shorter). `precise-ring` waits 3 for high and low and puts a motor's
  first STEP at least 8 ticks (1 us) after its DIR write
  (`step_event_ring::RingTiming`, the same rules on every family): more
  than 7 ticks after the read that follows the DIR write, which on the
  H7, F4 and F103 is posted and not read back (a few tens of
  nanoseconds). On the F103 the waits inside a run count on TIM2's low
  16 bits and never end early ("Counter width").
- **RP2040 `burst`** waits 11 passes of a two-instruction loop from SRAM,
  at least 32 cycles at 125 MHz by the Cortex-M0+ cycle counts
  ("Pulse rules" in `docs/dev/06-step-output-and-drivers.md`).
- **`precise-dma`** writes a STEP's set and reset in consecutive 1 us
  slots of the pacing timer (with a step on both edges one edge per slot at
  most, so each level lasts at least 1 us); DIR on another port than STEP gets
  `step_ring::SKEW` slots more setup.
- **`precise-pio`**: the PIO program holds STEP high 64 cycles at
  125 MHz; the encoder keeps 2 us between rising edges and 1 us between
  a DIR write and the next rising edge (`pio_run::Rules`).

The drivers need much less. TMC2209 datasheet Rev 1.09, p. 63, and
TMC5160A datasheet Rev 1.17, p. 94: STEP low and high time at least
max(tFILTSD, tCLK + 20 ns), 100 ns typical (103 ns at the 12 MHz
internal clock; tFILTSD at most 30 ns); DIR to STEP setup tDSU and DIR
hold tDSH at least 20 ns. Every output above keeps more than twice the
STEP minimum and more than ten times the DIR setup.

### Burst cost model (G0, F103)

`step::G0_BURST_COST`, fitted to a bench sweep on the SKR (hardware test
73); the STM32F103 takes the same terms but `slot_port`
(`step::F1_BURST_COST`, all of them estimates on the F103 until a
tick-bench sweep there refits them).
A burst tick runs SysTick entry, fw-core's fast path (per moving
motor: evaluate, hand the steps to the board's buffer), then
`emit_pending` once: plan each motor, build the slot words, write changed
DIR pins and wait the setup, then one run of parallel slots per distinct
count, then the tick's chore.

- Typical tick: `other + m*motor + emit + n*slot + est(m*plan + (r-1)*run
  + dir)`, `r = min(m, n)` runs, `m` moving motors, `n` steps per motor.
- Catch-up tick (two samples per motor): `other + 2m*motor + emit +
  2n*slot + est(...)`, `r = min(m, 2n)`.
- Reversal catch-up tick (every motor reversing between its two samples at
  a segment boundary): `other + 2m*motor + m*segment + 2 (emit + n*slot +
  est(...))`.
- `est` adds 25 % to the estimated terms only.
- On `p` STEP ports (`p` at least 2) a slot costs `max(slot,
  slot_ports) + est(slot_port * (p - 1))` (`BurstCost::at_ports`); one
  port is the single-port loop's `slot`.

| term | device ticks | basis |
|---|---|---|
| `other` (entry, exit, fixed fast path, chore) | 110 | measured |
| `motor` (evaluate and stage, per motor and sample) | 33 | measured |
| `emit` (one `emit_pending`) | 80 | measured |
| `slot` (one parallel step slot) | 8 | measured |
| `plan` (per motor in an `emit`) | 9 | estimate |
| `run` (per run of slots beyond the first) | 27 | estimate |
| `dir` (DIR stores and setup) | 10 | estimate |
| `segment` (segment end and start in a reversal tick) | 37 | derived from one measurement |
| `slot_port` (per slot and STEP port beyond the first) | G0 10, F103 2 | estimate (below) |
| `slot_ports` (the several-port loop's slot before its per-port part, where above `slot`) | none on either | estimate (below) |

On the F103 every term is an estimate: the G0's figures for `other`,
`motor`, `emit`, `plan`, `run`, `dir` and `segment`, and its own `slot`
(12) and `slot_port` (2) from instruction counts of its slot loops
(below).

Budgets at 800 device ticks: a typical tick within the overrun guard's
window rule, 7/8 of the period (700, leaving 12.5 us per tick for USB and
thread mode); a catch-up tick within 3/2 of the period (1200), so an
entry up to one period late is worked off in at most two catch-up ticks,
below the `Late` rule's three overrunning ticks. The **advertised** limit
(`BurstCost::advertised`) keeps the modelled typical tick at or below 3/4
of the period (600) and both catch-up ticks within 1200: SKR (four motors)
12 steps per tick (the reversal tick decides), EBB36 (one motor) 40, the
cap. The F103 toolheads (one motor, one port) 29. Limits above 25 are
estimates: the bench sweep went to 25 steps per tick. The model predicts running
means; single ticks carrying the thermal chore run about 190 device
ticks longer, which the guard's window and three-in-a-row rules
tolerate.

### Catch-up and the due rule

- A **catch-up tick** plays two samples per motor (fw-core runs at most
  `CATCH_UP` = 2). A second sample in the same direction merges into the
  buffered count (`step::StepBuffer::push`); second samples that reverse
  go to a second bank emitted after the first: **at most two `emit` calls
  per tick** however many motors reverse. Per motor the order is kept and
  each DIR change precedes its steps.
- **Due rule.** fw-core decides which samples are due against the tick's
  scheduled time (`Clock::tick_time`), not `now` after the intake: the
  firmware reports the tick's place on the SysTick grid
  (`kiseki_fw_support::tick_grid`, from `BoardHal::note_tick_entry`),
  anchored once at the first trigger and moved by whole periods only, so
  entry jitter never shifts it. Each sample plays at the first tick at or
  after its time: a tick that loses no trigger plays exactly one sample
  per moving motor. Timed outputs evaluate `tick_time + lead`.
- **Catch-up cap.** A tick entered more than one period late leaves
  samples unevaluated at the cap: the motor's steps trail the device
  clock, and the fast path counts it (`catch_up_capped`). A trigger seen in
  such a tick is stamped with the tick of the position stepped out, and
  each device reports its arming's largest lag in the disarm ack
  ([triggered-stops.md](triggered-stops.md) "Late motion ticks"). Whether a
  lag should stop motion outside triggered moves is not decided.

### Several GPIO ports

The board's STEP ports are listed at build time (`board::STEP_PORTS`);
each motor's STEP pin is a port index and a bit, so a slot's per-port BSRR
words come from precomputed masks (`step::slot_words`). Per slot: one
set-store per port with a pulse in the run, a settle, a counter read and
the high wait; then the clear-stores, settle, read, low wait. One port is
a separate, faster path. "Reached the pins": on the G0 the GPIO is on the
single-cycle IOPORT; on the H7 stores to AHB4 are posted, so
`chip::settle_gpio` reads the last-written port's ODR back and executes a
DSB before the counter read that starts the wait. Port skew within an
edge shifts both edges of a port alike and shortens nothing.

The F103's slot loop differs in two ways (`StepIo::EVERY_PORT`,
`StepIo::now_short`). It stores every STEP port on every edge by constant
index, so each store's address is a constant and the words stay in
registers or the frame; a port without a pulse in the run gets a zero
word, which changes no pin (BSRR). And its waits inside a burst (DIR
setup, high and low times, on one port and on several) read TIM2 alone,
the device tick's low 16 bits, one APB1 load instead of the three loads
and retry rule of the whole cascaded tick (`TickTimer::now_raw`). A wait
of `n` ticks ends when the difference of two 16-bit readings is at least
`n` (`step::short_wait_over`). It is never early: that difference is the
elapsed count modulo 2^16, never more than the elapsed count. While less
than 2^16 ticks (8.19 ms) pass it ends exactly when the whole counter's
wait would. An interrupt of 8.19 ms or more inside a 3-tick wait can only
lengthen it, by at most the wait. So every STEP high time, low time and
DIR setup is at least its `StepTiming` wait, as with the whole counter.

The G0 and the F103 build the several-port loop for up to `step::PORTS`
STEP ports (a board whose limit comes out 0 is refused); its cost per
slot is `slot_port` per port beyond the first. On the F103 the one-port
`slot` is 12 and `slot_port` 2, estimates from instruction counts. The
one-port loop (`pulse_run_one`) is about 110 cycles per slot, 12 device
ticks. In the SV08 main image (STM32F103VE, four ports, opt-level 2) the
several-port loop's edge is the four BSRR stores with their addresses
(about 19 cycles), the ODR read and DSB (6), the TIM2 load that starts
the wait (6), and the wait itself: it ends at the first poll at least 3
ticks (27 cycles) later, polls being about 10 cycles apart, so at most
about 41 cycles with the exit. That is about 72 cycles per edge and a
slot of about 145 cycles, 16 device ticks; by the same count a slot on
`p` ports is about 2 x (53 + 5 p) cycles. The line through the one-port
`slot` (12) and 16 at four ports gives 2 per port; with the margin a
slot costs 15, 17 and 20 device ticks on two, three and four ports, at
or above the count on each. The G0 takes 10, a line through its own
one-port `slot` (8) and the count of the F103's earlier loop (three-load
counter reads, the port's GPIO base loaded from a table in flash per
store: about 37 device ticks per slot at four ports), above its own
count (its loop runs from RAM on the single-cycle IOPORT with a one-load
counter read: a second port adds about 5 device ticks per slot; no G0
board here has STEP on several ports). With `tick-in-ram` the
several-port loop is inlined into `emit_pending` in RAM; there is no
`pulse_run_one` (`__kiseki_burst_ports` tells `fw/check-tick-code.sh`,
which bounds `emit_pending` on these images and fails it if it calls
anything).

F103 limits, one to six motors: one port 29, 22, 16, 8, 3, 2 (the
toolheads' one motor 29, the SV08 port D image's three 16); two ports 23,
18, 13, 6, 3, 2; four ports 17, 13, 9, 5, 3, 2. The SV08 main board's
six motors get 2 steps per tick (20 000 steps/s per motor, 250 mm/s at
80 steps/mm). The reversal catch-up tick decides at 1 196 of its 1 200
budget: 4 device ticks of headroom on `other`, `motor`, `emit` and
`segment`, G0 measurements that carry no margin and are estimates on
the F103 (1 % more on them gives 1 step per tick). The figure is an
estimate. The H7 limit comes from
`step::H7_SLOT_COST`
(estimates, upper end: a TIM2 read 40 cycles, 30 per port and edge, settle
45; budget 35 us of the 50 us tick): 1 port 20, 2 19, 3 17, 4 (Octopus)
16 steps per tick, 8 ports 12; the F4's (`step::F4_SLOT_COST`) is an
estimate too, with a cap of 25, its limit on one to four ports. Until the
loop is measured these limits only go down. The catch-up tick of the H7 and
the reversal catch-up tick of the F4 are not modelled.

### A step on both STEP edges

An image built with `step-edges "both"` steps the motor on every edge of
STEP. A step is then one write and one wait, where a pulse needs two of
each. The option applies to `burst` and `precise-dma`, and every driven motor must have
a TMC2209 or TMC5160 on a register bus, whose `CHOPCONF.dedge` makes the
driver count both edges.

`precise-dma` writes one word per step into its rings and has rules of its
own ([chapter 6a](dev/06a-dma-step-output.md#a-step-on-both-step-edges)).
The rest of this section is about `burst`, except for the drivers' mode and
the fault levels, which are the same for both.

At the start of each burst `step::emit` reads the level each moving motor's
STEP pin drives now (`StepIo::step_levels`: the port's output register)
and makes two sets of edge words. The first flips every pin and the second
flips it back. The two are written alternately, one per step. A run of
equal counts with an odd number of steps ends with a single edge, after
which the two sets change places. STEP rests at either level between
bursts, and a pin's active level has no effect. No variable remembers the
level, so a fault or a restart cannot leave a wrong one behind.

Each wait is the pulse's: every edge is at least 250 ns (256 ns on the
RP2040) from the next one and from a DIR change on either side.

A driver in the wrong mode would move twice as far or half as far. The
device therefore reports its mode, and refuses a CHOPCONF write with the
other `dedge` ([protocol.md](protocol.md) "Register access").

A fault releases the drivers as in every image and leaves STEP at its
level, because an edge would be a step. At boot STEP is driven to its
inactive level with the drivers released.

The step limits come from the same cost models
(`BurstCost::with_edges`, `SlotCost::step_ns`). A step costs half a slot
rounded up, and on the G0, F103 and RP2040 one unit more. Reading the
levels adds 2 to each of `emit`, `plan` and `run`. All of these are
estimates on the slow side.
In the table every limit with both edges is an estimate, and so is every
limit above 25 with pulses.

| chip and STEP ports | pulses | both edges |
|---|---|---|
| G0, one port, one to four motors | 40, 34, 24, 12 | 40, 40, 36, 16 |
| F103, one port, one to four motors | 29, 22, 16, 8 | 40, 37, 25, 11 |
| F103, four ports, six motors; the SV08's Z joined | 2; 8 | 2; 12 |
| H7, one to four ports | 20, 19, 17, 16 | 40, 38, 35, 32 |
| F4, one to four ports | 25 | 40 |
| RP2040, one to four motors | 40 | 40 |

### Motor groups on burst

A burst image built with `motor-groups` (`docs/config.md` "Motor
groups") runs a joined group as one schedule. Code:
`kiseki-fw-support` `burst_group` (host-tested, run by the simulator),
`fw/kiseki-fw-stm32/src/hal.rs` under `cfg(burst_groups)`, and on the
RP2040 `fw/kiseki-fw-rp/src/stepper.rs` under `cfg(motor_groups)` (the
same fan-out before its SIO bank's `emit_sio`, the same switch rule; the
table from `RP2040_BURST_COST`, 40 for every grouping of the SKR Pico's
four motors).

- **Fan-out at the flush.** fw-core evaluates a joined group's stream
  once and hands the sample to the step output under the leader's index;
  the followers get no sample of their own. The step buffer holds the
  leader's count like any motor's; when a burst is taken for `emit`,
  `BurstGroups::fan_out` copies the leader's count into every joined
  member's slot, negated for a member inverted relative to the leader.
  `emit` and the slot loop are unchanged: each member's STEP bit rides in
  its own port's words (members on different ports included) and its DIR
  pin follows its own count's sign, set before the first pulse with the
  usual setup wait. The members share the leader's count, so they add no
  run of slots.
- **Switching.** The grouping is the joined mask and the inversion mask.
  A join or split runs in the motion intake with every motor idle
  (fw-core's `Busy`) and nothing buffered (the board's own `Busy`).
  Burst has nothing in flight between ticks, so a switch, a stop or a
  lock-out never splits a sample across members.
- **Cost.** A grouping of `s` schedules driving `d` motors costs, in the
  typical tick, `other + s*motor + emit + n*slot + est(d*plan + (r-1)*run
  + dir)`, `r = min(s, n)`: evaluation per schedule, planning per driven
  motor. The catch-up ticks take two samples per schedule, the reversal
  tick a segment end and start per schedule. Copying a count to each
  member is a few cycles per member inside `emit`'s planning and is not a
  separate term.
- **Limits.** `burst_group::burst_grouping_limits` writes a table at
  build time, entry `j` the limit with the groups of mask `j` joined:
  `BurstCost::grouped_advertised` of that grouping's schedules and every
  driven motor, every schedule assumed to move at the limit (no credit
  for idle schedules). Entry 0 (every group split) is the image's
  `Capabilities::max_steps_per_tick`; the build refuses a table whose
  entry 0 is not `MAX_STEPS_PER_TICK` or with any entry 0. The `Late`
  check compares a sample with the entry of the grouping in force. The
  H7 and F4 burst limits come from the slot cost per STEP port alone, so
  every entry is the same. ESTIMATES (the cost terms they use are
  estimates on the F103): SV08 main board (F103, four ports, six motors,
  Z1 to Z4 a group) 2 split, 8 joined; a G0 with four motors in two
  pairs: 12 split, 23 with one pair joined, 31 with both; the Manta
  (H723, three ports) 17 for every grouping.

### Tick overrun

The interrupt takes its start time first and compares the whole body's
cost with the period. A single long tick or a catch-up tick only delays
the next and keeps positions exact, so it is counted (`OverrunMonitor`),
not faulted. When `OVERRUN_FAULT_TICKS` = 3 ticks in a row overrun while a
motor is busy, thread mode is being starved and the tick raises `Late`
`StopMotion` from `System` (detail = cost). The separate overrun guard
(8 overruns in a row, or a 64-tick window mean over 7/8 of the period)
locks the device out with `TickOverrun`. Entry latency is not measured
(the start is taken after entry).

### Unused motors

`unused-motors "MOTOR7,..."` makes the listed board steppers inert
(`tables::park_motors`): the motor keeps its index, ENABLE is held
inactive, STEP stays at its safe level, DIR is never configured, and its
STEP port does not count for the slot loop. Only motors 0..7 (8-bit
mask). The Octopus's MOTOR7 DIR is PA14 = SWCLK: an image that drives
MOTOR7 has no SWD after init (build warning); `unused-motors "MOTOR7"`
plus a `status-pin` off SWDIO keeps the debug port.

## Precise-ring step output

Every STM32 family (G0, H7, the F4 family with the GD32F425, F103),
behind `firmware { step-output "precise-ring" }`; experimental.
Code: `kiseki-fw-support` `step_event_ring` (merger, ring,
player, cost model; host-tested, run by the simulator), firmware glue
`fw/kiseki-fw-stm32/src/precise_ring.rs` ([fw/README.md](../fw/README.md)
"Precise-ring step output").

- **Tick** (G0 5 kHz, 1600 device ticks, user decision 2026-11-30; H7
  10 kHz; F4 10 kHz and F103 5 kHz, user decisions 2026-12-20). The step lead is two ticks, so ordinary stops play out within
  the lead plus the current tick. On the G0 housekeeping runs one chore
  per tick in eight slots, so every chore runs at a quarter of the burst
  build's rate: PWM edge resolution 800 us, Credit latency up to 800 us,
  minimum sensor interval 1.6 ms; all thermal bounds are hundreds of
  milliseconds.
- **Entries.** fw-core evaluates every sample `LEAD_TICKS` = 2 ticks ahead
  (`step_lead`); the evaluator's count is the truth. A sample with `n != 0`
  steps becomes one entry (`step_interval::Filler`): first step at `at +
  u_1 T`, interval `T / |d1|` in Q.16 device ticks from the motor's
  incremental reciprocal (`Recip`), count with direction, window end `at +
  T`. O(1) per motor and sample. Crossing convention (pinned against
  `Evaluator`): forward from `p = w + f`, step `i` at `u_i = (i - f) /
  d1`; backward `u_i = (i - 1 + f) / |d1|`. Nominal times are within 0.25
  device ticks plus the chord bound (a T² / 8).
- **Mechanism.** The motion tick turns each motor sample with steps into
  one entry (at most
  two per motor and tick) and at the tick's end merges every motor's
  entries in time order into one ring of ready-to-write BSRR words with
  their device tick (256 events; 128 on the F103). A STEP event is one write per STEP port
  for every motor due within the group window (0.5 us) whose least period
  and DIR setup have passed; a DIR change is its own event. The step event
  interrupt (TIM2 compare, highest priority) only pops events: armed
  `lead` before, waits for its tick, writes set words, times the high
  (3 ticks), writes reset words, and plays the next in the same run when
  within 2 us (at most 4 STEP writes per run on the G0 and the F103, 8
  on the H7 and the F4).
- **Counter width.** The G0, H7 and F4 play on TIM2, their 32-bit device
  clock. The F103's device clock is TIM2 cascaded into TIM3, so its
  player reads the whole clock once per entry and inside a run only
  TIM2's 16 bits, each reading extended from the run's previous one
  (`step_event_ring::extend_short`: never above the true tick, exact
  below 2^16 ticks between reads); its waits compare 16-bit differences,
  never shorter than asked. The compare (CCR1) is 16 bits: armed at most
  three motion ticks ahead, it matches the instant itself; a compare
  armed 2^16 ticks or more ahead would match early, which only enters the
  player, which finds nothing due and arms again.
- **Family model.** Each chip family has one `step_event_ring::RingFamily`
  (`G0_RING`, `H7_RING`, `F4_RING`, `F1_RING`): its cost terms (`RingCostTerms`: an
  event and a cost per STEP port, a step, a step per track, a push, the
  fill, a fixed rest and one per motor), motion tick, run cap, entry
  overhead, the group merger's extra costs, the counter width and the
  ring's capacity. The firmware's limits, the
  simulator's model and the host's tests all read it.
- **STEP ports.** An event holds one set word per STEP port
  (`EventRing<N, W>`, at most 5 ports on every family). Writes are
  settled per edge (`StepIo::settle`: nothing on the G0's single-cycle
  port, an ODR read and DSB on the H7, the F4 and the F103).
  Motors on different ports share an event.
- **Rules** (property-tested on every pin write): exact counts and
  directions per motor; STEP high and low >= 3 ticks; >= 2 us between two
  steps of one motor; DIR >= 1 us before the motor's next step and after
  its last falling edge; due ticks never decrease. A player held off by a
  masked section catches up without compressing any gap below the smaller
  of the planned gap and the least period. Above the event budget (28 per
  tick on the G0) the group window widens to `T / budget` (coarsening:
  different motors share events, up to 7 us early; one motor's steps are
  never merged).
- **Limits**: `step_event_ring::g0_ring` (cost estimates): SKR (four
  motors) 5 steps per tick, one motor 26. `h7_ring(motors, tracks, STEP
  ports)` (`H7_RING_COST`, event and fill terms measured): Sovol Zero
  (three motors, three ports) 14 per tick, event budget 14; eight motors 1.
  `f4_ring(motors, tracks, STEP ports)` (`F4_RING_COST`, every term an
  ESTIMATE): Octopus F446 (eight motors, four ports) 1,
  SV06 ACE main (four motors, two ports) 4, 6 with its Z group joined.
  `f1_ring(motors, tracks, STEP ports)` (`F1_RING_COST`, every term an
  ESTIMATE): Sovol SV08 main (six motors, four ports)
  2, 6 with its Z group joined; one motor 16.
  Above the limit a sample still plays in full and raises `Late`. Steps the
  merger cannot place (a full ring, a third sample in one tick) latch
  `InternalError`.
- **Stops.** Ordinary stops let the ring play out (at most the lead plus
  the current tick: about 1 ms on the G0 and the F103, 300 us on the H7
  and the F4). Lock-outs and
  `Shutdown` faults drop every event and staged entry under PRIMASK and
  count them; every motor's next entry then writes DIR first. The terminal
  paths stop the event interrupt before forcing STEP inactive, until
  reset; since `MotionStalled` can be cleared, the first tick afterwards
  with steps to play drops them and latches `InternalError`, so a motion
  stall needs a reset before the next move. The output has no hardware
  dead-man and needs none: the ring holds only what the motion tick
  pushed, at most about three ticks ahead, so when the tick stops the
  player runs dry within that time.
- **Simulator.** `SimStepOutput::PreciseRing` runs the same merger and
  player on the simulated counter with the device's family model
  (`SimTimedSpec::family`, from its chip: G0 and F103 at 5 kHz, H7 and
  F4 at 10 kHz; the F103's player through a 16-bit view of the counter)
  and the board's STEP ports. Its ring holds 256 events on every family.
  A board whose ring image does not fit its RAM (the Sovol Zero
  toolhead, `kiseki_sim::firmware_step_output`) runs burst, as its
  firmware must.

The H7's DMA playback (`step-output "precise-dma"`) is in
[dev/06a-dma-step-output.md](dev/06a-dma-step-output.md).

### Motor groups on precise-ring

An image built with `motor-groups` merges with
`kiseki_fw_support::motor_group::GroupMerger` in place of
`step_event_ring::Merger`. With every group split the two push the same
ring events. The host's side and the arithmetic of a join are in
[host-architecture.md](host-architecture.md) and
[protocol.md](protocol.md), both under "Motor groups".

- **One schedule per joined group.** The merger has a track for each
  *schedule*: a joined group, or a motor of its own. A joined group's
  STEP word holds every member's bit. Its DIR list has one item per DIR
  port of the group, with the two levels swapped for a member inverted
  relative to the leader. A change of direction pushes one DIR event per
  item, all due together, and the first step waits the DIR setup after
  the last of them.
- **DIR is unknown after a join or a split.** A track remembers the DIR
  level it planned last and writes DIR only when the level changes. A
  split correction can leave the members' DIR pins at different levels, so
  a track carried over unchanged would skip a needed DIR write. The motor
  would turn the wrong way while host and device both counted it as right.
  Every join and split therefore marks the DIR of the tracks it touches as
  unknown, and their next entry writes every DIR port first. The same
  holds after a lock-out, and after a ring that filled in the middle of a
  DIR list.
- **Step spacing is carried over.** A join takes the latest of the
  members' last steps and earliest next steps; a split copies the group's
  to every member. So the least period and the DIR hold also hold across
  the switch.
- **When a switch is refused.** The merger refuses `Busy` while a track of
  the group has anything staged or loaded, and `BadInvert` for a mask that
  would set and reset one DIR pin in the same word (the other cases are in
  [protocol.md](protocol.md) "Motor groups"). Events already in the
  ring carry finished port words and play unchanged across a switch.
- **Counts.** The ring and its statistics count a joined group's step
  once. A dropped count applies to every member.
- **Limits.** The image holds a step limit for each grouping, and the
  `Late` check uses the entry in force. A group costs one schedule plus
  `motor_group::group_extra`, both of whose terms are estimates: the DIR
  events beyond one at each reversal and, on the G0, the reset of every
  track. The H7's joined limit is sensitive to the first. At the
  Trident's shape (three schedules, 13 steps per tick) an extra DIR event
  that costs more than 4 device ticks, where 2 are assumed, lowers the
  limit to 5, below what the belts need. Measure it before
  printing at the joined limit.
- **Two mergers.** Images without groups keep `Merger`, whose cost counts
  every motor slot of the board. Moving them to `GroupMerger` would raise
  their limits on boards with undriven slots; measure its tick at such a
  shape first.

## Precise-pio step output (RP2040)

On an RP2040 (the SKR Pico), behind `firmware { step-output
"precise-pio"; }`; `burst` is the default. Each of the board's steppers
(at most four) has a PIO0 state machine that plays its STEP and DIR pins from run words:
core 1's motion tick encodes each sample handed over into a few words
(`kiseki_fw_support::pio_run`) and writes them into the machine's FIFO
about two ticks ahead, so each step comes at its own time within the
sample (8 ns resolution, at most 100 ns rounding at 25 steps per sample)
with no per-step CPU work. STEP is high 512 ns; rising edges at least
2 us apart; DIR changes at least 1 us after the last falling edge and
before the next rising edge. The tick costs about the same at any step
count (about 41 us median at four moving motors); the limit is the cap,
25 steps per tick.

- **Late ticks.** A machine that runs out of words stops at its `pull`
  with STEP low (no runt, no extra step). The next write restarts it
  from the device clock (a slip, counted): the steps after it come late
  by the stall, and the delay is shed at sample boundaries or at once by
  a gap. A carried delay past 400 us raises `Late` from the motor (an
  ordinary stop: every step handed over plays, the position stays exact).
- **Dead-man.** No run is written whose last step would come more than
  500 us after the tick's newest window's end, so once core 1 stops the
  last step comes at most 800 us after the last tick's scheduled time.
- **Stops.** Ordinary and triggered stops let the placed steps play (the
  lead plus the current window, more with a carried delay). Lock-outs
  and `Shutdown` faults halt the machines exactly: every handed-over
  step is counted as played or dropped, and the position stays exact.
  After a real force (a stalled motion tick) the output stays off until
  reset, where `burst` resumes after a cleared `MotionStalled`.
- **Motor groups.** An image built with `motor-groups` encodes a
  joined group's sample once, on the leader's encoder track, and writes
  every word into each member's FIFO as well (one state machine per
  motor stays), the DIR bit of an R word flipped for a member whose DIR
  level is the leader's opposite (inverted, or its DIR pin active the
  other way). The members' tracks then copy the leader's (cursor, holds,
  room, the record of the words), so every member's machine plays the
  leader's runs on the same cycles, its dead-man and late handling are
  the leader's, and the exact halt counts each machine from its own
  record. A join first pads every member onto one cursor with runs
  without steps, the last at the member's DIR level for the group (DIR
  hold and setup kept); `Busy` if a FIFO lacks room or a sample waits.
  Not armed, the next arm pads them. A split writes nothing. The limit
  table is `PioCost::grouped_advertised` per grouping (a per-member
  ESTIMATE for the extra FIFO writes); 25 for every grouping of the SKR
  Pico. Code: `kiseki_fw_support::pio_group`, `pio_run::Encoder`
  (`mirror`, `align`, `group_room`), `fw/kiseki-fw-rp/src/pio_step.rs`.
- **Simulator.** A `precise-pio` device runs as `burst` under
  `kiseki-sim` (same positions and limit, groups by burst's fan-out,
  whose table equals the precise-pio image's for the SKR Pico); its step
  timing is not modelled.

Details, faults and costs: [rp2040.md](rp2040.md) "Precise step output".

## Validation at enqueue

`kiseki-motion-eval` (`prepare`, `prepared_end_state`,
`Evaluator::load_prepared`), fw-core `link.rs` (`SegmentWork`,
`EnqueuePrep`, `LinkCore::enqueue`), `Device::handle_prepared`.

- A segment is validated once, at enqueue, against the stream's tail
  position (where it will start): `prepare` gives the internal Q.55 terms
  (`Prepared`), `prepared_end_state` the closed-form end state (the next
  tail, and the end-at-rest check). Both use the wide (i128) arithmetic.
- The queue slot (`Queued`, 48 bytes) holds `Prepared`, the sequence
  number, the end flag, the stream start, the stop epoch and `at`, a
  32-bit check word of the tail position it was validated at. A segment
  start copies the terms into the evaluator; the interrupt does no
  validation and no wide arithmetic (guarded by `fw/check-tick-code.sh`).
- At segment start `Evaluator::position_check` (low word of the fraction
  XOR low word of the whole microsteps) is compared with `at`; a mismatch
  loads nothing and raises `PositionMismatch`
  ([protocol.md](protocol.md) "Faults, halt, clear"). Defensive: only a
  stop (which bumps the epoch) and a successful enqueue move the tail. A
  check word, not a full comparison.
- The receiving task computes the work before taking the device lock, at
  its copy of the tail position. Under the lock the enqueue runs every
  check in the same order and uses the work only if motor, tail position
  and segment match; otherwise (first segment, a stop moved the tail) it
  computes the same inline. Replies and refusals are identical either way
  (`tests_prepared.rs`).
- A test-only `reference` module in `kiseki-motion-eval` is a frozen copy
  of the earlier `validate` / `load` / `tick` path; its tests compare the
  current path against it over random, extreme and boundary cases.

## Bit-exactness requirement

Host and device must produce identical positions for identical segments.
Any change to the evaluator is a wire change: bump `SEMANTIC_REVISION`
so `SCHEMA_HASH` changes (`PROTOCOL_VERSION` stays until a test version
is tagged) and must keep
the property tests in `crates/kiseki-motion-eval/tests/prop.rs` (loop vs
closed form) and the e2e mirror checks passing.

The Embassy time driver tick (1 MHz on the STM32 firmware) is not the
protocol's device tick.
