---
# blt-0gvp
title: More fractional bits for acceleration and jerk terms
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:11:00Z
parent: blt-dxq9
---

All of pos/d1/d2/d3 are Q32.32 (provisional). d2 and d3 are tiny per tick, so they need more fractional bits to avoid drift over long segments. Proposed: separate, wider fractional scaling for d2/d3. Awaiting user decision; needs an error analysis.

- [x] User confirms direction
- [x] Error analysis: worst-case position error vs. duration for candidate formats
- [x] Change bullet-motion-eval and wire types
- [x] Update property tests and limits

## Error analysis

The evaluator is exact integer arithmetic, so nothing accumulates per tick. The only error is the host rounding the ideal coefficients to the wire grid. Worst case after n samples: n*2^-(f1+1) + C(n,2)*2^-(f2+1) + C(n,3)*2^-(f3+1) µsteps (f = fractional bits per term). Motion tick = 50 µs in the sim (20 kHz).

Worst case over all durations <= N (corrected: the error peaks just below each power of two, before the extra bits step up):

| durations <= N | old Q32 for all | chosen | fixed Q55 on the wire |
|--:|--:|--:|--:|
| 2^8 | 3.3e-4 | 3.3e-4 | 3e-8 |
| 2^10 | 0.021 | 0.010 | 1.2e-7 |
| 2^12 | 1.3 | 0.011 | 6.4e-7 |
| 2^14 | 85 | 0.026 | 1.2e-5 |
| 2^16 | 5 500 | 0.026 | 6.6e-4 |
| 2^18 (cubic max) | 350 000 | 0.057 (at 2^18-1) | 0.042 |
| 2^24, order <= 2 | 16 000 | 0.018 (at 2^24-1) | 0.0039 |

With the old format, cubic segments longer than about 2 900 ticks (0.15 s) were off by 0.5 µstep or more, and quadratics longer than about 65k ticks were too.

Candidates:
- (a) 128-bit accumulators: exact, but every per-tick add becomes 128-bit on M0. Rejected.
- (b) Common Q.55 on the wire: +2-3 varint bytes per term on every segment. Rejected because of the wire size.
- (c) Separate scales with shifts in the loop: no exact closed form. Rejected.
- (d) **Chosen.** One internal scale, Q.55 (|d1| <= 127 needs 8 integer bits). d1/d2/d3 are i64. The position is split in the per-tick loop into an i64 whole-step count plus a 55-bit fraction: t = frac + d1; whole += t >> 55; frac = t & mask. That is all 64-bit work, and the carry is the step count. The API exposes the position as i128 Q.55.
  - On the wire, d1 is Q.32. d2 is Q.(32 + clamp(2*bitlen(n) - 28, 0, 23)) and d3 is Q.(32 + clamp(3*bitlen(n) - 29, 0, 23)). Short segments (< 512 ticks) cost no extra bytes; the e2e plan is unchanged in size.
  - Cubic segments are capped at MAX_CUBIC_DURATION = 2^18 ticks (13 s), where error is <= 0.0573 µstep. Beyond that, i64 terms cannot represent the cubic accurately with any scale. Order <= 2 keeps 2^24.
  - Limits: POSITION_LIMIT = 2^30 µsteps (2^85 raw), D1_LIMIT = 127 µsteps/tick, D2_LIMIT = 2^62 raw.
  - `validate`, `state_after` and `end_state` stay checked closed form in i128/u128, off the per-tick path.

The doc comment in crates/bullet-motion-eval/src/lib.rs has the same table.

## Summary of Changes

- bullet-motion-eval: Q.55 internal scale with a split-position per-tick loop; `d2_frac_bits`/`d3_frac_bits`; `Segment::internal`; `RawPosition` = i128; `MAX_CUBIC_DURATION`; `EvalError::TermRange`.
- Proto: `PositionReport.position` is now i128 Q.55. The WireSegment docs give the scales.
- Host: `segment_from_poly` rounds to the per-duration grid. The Mirror works in i128. Dynamic JSON carries integers wider than 64 bits as strings.
- Property tests were updated to the new scales (see blt-g7g0). New unit tests: `long_cubic_uses_fine_grid`, `frac_bits_schedule`, `negative_position_split_roundtrips`.
