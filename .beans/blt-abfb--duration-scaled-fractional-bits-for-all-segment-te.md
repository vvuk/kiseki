---
# blt-abfb
title: Duration-scaled fractional bits for all segment terms
status: completed
type: task
priority: normal
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T06:55:21Z
parent: blt-dxq9
---

Measured (wire_size_realistic test, 10 kHz tick, up to 300 mm/s): current encoding averages 20.20 B / 3.88 classic CAN frames per segment; scaling d1's wire fractional bits to duration like d2/d3 gives 17.17 B / 3.00 frames, max 18 B. Cost: coarser velocity step on very short segments (rounding about 2^-13 ustep per term for n <= 200). Awaiting user decision.

User approved 2026-11-25.

## Summary of Changes
- motion-eval: `d1_frac_bits` = clamp(b+12, 16, 32), `d2_frac_bits` = clamp(2b+12, 16, 55), `d3_frac_bits` = clamp(3b+12, 16, 55), with b = bitlen(duration). Each term's rounding stays at about 2^-13 µstep or less until a cap applies. This is only a wire scaling: `Segment::internal` shifts the terms up exactly, so the evaluator, the closed form and the host/device bit-exactness are unchanged. New `Segment::from_internal` rounds internal values to the grid. `WIRE_ONE` and `WIRE_D1_FRAC_BITS` are gone.
- Worst-case position error over durations <= N: 2.0e-4 (2^8 to 2^14), 8.3e-4 (2^16), 0.042 (2^18, cubic), 0.0039 (2^24, order <= 2). It was 0.011 to 0.057. Tables are updated in the crate doc.
- END_D1_TOLERANCE raised from 2^-16 to 2^-12 µstep/tick: naive rounding of all terms can now leave an end-delta residual of up to 2^-14.75 (at the 16-bit floor), so the margin is 6.7x. `decel_to_rest` leaves at most 2^-17.
- Wire size (`wire_size_realistic`):
  - e2e planner: 13.96 B / 2.98 frames (was 17.72 B / 3.00).
  - Printer-like profile: 17.32 B / 3.00 frames, max 19 B / 3 frames (was 20.20 B / 3.88, max 21 B / 4).
  - Worst case is still 40 B / 6 frames.
- Property tests generate internal values and round them to the grid. The README figures are updated.
