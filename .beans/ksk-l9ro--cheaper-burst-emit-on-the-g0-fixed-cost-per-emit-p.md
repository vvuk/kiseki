---
# ksk-l9ro
title: Cheaper burst emit on the G0 (fixed cost per emit_pending)
status: todo
type: task
priority: normal
created_at: 2026-12-01T05:43:26Z
updated_at: 2026-12-02T12:00:00Z
---

The burst cost model (docs/motion.md "Burst cost model", step::G0_BURST_COST) estimates one BoardHal::emit_pending at about 84 device ticks (670 cycles: table copies of every motor's pin and DIR state, slot words, run setup and bookkeeping) plus 9 per motor, independent of the step count. With the fitted per-tick terms that puts a tick with two or more motors stepping over the 7/8 budget at any count, so the SKR limit is the floor 1 (PROPOSED). If hardware test #73 confirms the model (steady sweep on 4 motors fails or sits near 350 at N=1), make emit cheaper: keep the slot words and pin tables precomputed per configuration instead of copying them every call, plan only motors with steps, skip the run loop when all counts are equal. Measure with the #73 sweep before and after.

- [ ] wait for #73's steady sweep numbers
- [ ] if needed: precomputed words/tables, measured with the sweep

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 073 (ksk-f1hy, scrapped)
- hwtest 186 (ksk-cgxj, todo)
