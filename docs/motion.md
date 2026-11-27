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
* Not built: lookahead and junction speeds, input shaping, pressure
  advance (seams in the module docs; bean blt-8pad).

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
