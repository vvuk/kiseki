---
# blt-abfb
title: Duration-scaled fractional bits for all segment terms
status: draft
type: task
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T03:38:54Z
parent: blt-dxq9
---

Measured (wire_size_realistic test, 10 kHz tick, up to 300 mm/s): current encoding averages 20.20 B / 3.88 classic CAN frames per segment; scaling d1's wire fractional bits to duration like d2/d3 gives 17.17 B / 3.00 frames, max 18 B. Cost: coarser velocity step on very short segments (rounding about 2^-13 ustep per term for n <= 200). Awaiting user decision.
