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
  at most (`v |r_b - r_a| <= e_jump`); a reversal, a dwell or an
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

## Bit-exactness requirement

Host and device must produce identical positions for identical segments.
Any change to the evaluator is a protocol change (bump `PROTOCOL_VERSION`)
and must keep the property tests in `crates/kiseki-motion-eval/tests/prop.rs`
(loop vs closed form) and the e2e mirror checks passing.

## OPEN

- Per-step-timing generator design.
- Device motion tick rate on real hardware (sim uses 20 kHz: 10 MHz / 500).
  The STM32 firmware uses 20 kHz too (8 MHz / 400, SysTick), PROPOSED; with
  its 8-steps-per-tick burst limit that is 160 k steps/s per motor
  (`fw/README.md`).
  The Embassy time driver tick (1 MHz on the SKR firmware) is not the
  protocol device tick; that choice is separate and open.
