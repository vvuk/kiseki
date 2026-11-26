---
# blt-dhku
title: Error table understates worst case; wire-size wording
status: completed
type: bug
priority: normal
created_at: 2026-11-26T03:21:23Z
updated_at: 2026-11-26T03:30:08Z
parent: blt-dxq9
---

From review of the protocol v1 commit.

## Summary of Changes
- Error tables in the motion-eval crate docs and in blt-0gvp now give the true worst case over all durations <= N: 0.011 (2^12), 0.026 (2^16), cubic max 0.0573 (2^18-1), order <= 2 max 0.0176 (2^24-1).
- The README and blt-mxsa now say that 17.65 B / 3.00 frames are averages for the synthetic planner. Worst case is 40 B / 6 frames.
- New `wire_size_realistic` e2e measurement. Assumptions: 10 kHz motion tick, 1280 µsteps/mm, up to 300 mm/s (±38.4 µstep/tick), 10..200-tick segments, cubic blends, decel end. Result: avg 20.20 B / 3.88 frames, max 21 B / 4 frames.

## Proposals (not implemented)
- A: give all terms fractional bits scaled to the duration (f1 = clamp(b+12, 16, 32), f2 = clamp(2b+12, 16, current), f3 = clamp(3b+12, 16, current), b = bitlen(n); each term's rounding stays below about 2^-13 µstep). Printer-like profile: 17.17 B / 3.00 frames (max 18 B / 3 frames). e2e planner: 13.96 B. Cost: velocity quantum at short durations is coarser (2^-16 µstep/tick at n < 16).
- B: delta-code d1 against the previous segment's end delta. No gain with these planners (20.26 B): the forward-difference end delta differs from the next segment's d1 by about a/2. It would only pay with a planner that matches boundaries exactly on the grid.
- PositionReport: currently 26 B (4 frames) typical, 29 B (5 frames) at the limit. Splitting into an i64 whole + u64 frac varint gives 27 B typical (frac is a 55-bit varint, 8 bytes) and 19 B only when the fraction is 0. A 7-byte fixed fraction gives 26 / 28 B. Neither is worth a format change. A real saving would need a non-exact report (e.g. whole steps + 16 high fraction bits as a check, about 15 B), which weakens the bit-exact check. Recommendation: keep i128.
