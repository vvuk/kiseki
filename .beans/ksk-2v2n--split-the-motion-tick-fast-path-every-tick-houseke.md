---
# ksk-2v2n
title: 'Split the motion tick: fast path every tick, housekeeping in rotation; find the 2.3 ms SysTick blackout'
status: in-progress
type: task
priority: high
created_at: 2026-11-29T00:22:30Z
updated_at: 2026-11-29T00:23:44Z
---

From ksk-2823 / ksk-sta8. Measured on the SKR Mini (G0B1, 64 MHz, opt-level 2, prefetch on): idle tick typical 183, max 255 of 400 device ticks. Too much: target idle under 10-15 % and four motors moving under 50 %.

- [x] Only motion, groups (triggers) and scheduled pins run every tick; host watch, thermal, sensors, probe flush, reports/credits and statistics run one per tick in rotation (or at their own lower rate). Keep every safety bound in docs/thermal.md and docs/triggered-stops.md true and restate them with the new rates.
- [x] Find and remove what delays SysTick entry by up to 2.3 ms (max entry lateness 18846 ticks on hardware; suspect a long thread-mode critical section, e.g. logging).
- [x] Host-loss action costs one tick of 2117 ticks (5.3 periods): shorten or spread.
- [x] Revisit the guard budget (7/8) with the measured moving cost; delta reviewer: if test 150 shows max above about 330, lower the step limit, not the budget.
- [x] Delta-review minors (scratchpad review-tickcost-delta.md): window trips on one 38-period tick near budget (test + doc), InputConfig accepted after a trip (refuse or reword), fw/README H723 stack room wording, thread share is about 11 % not 1/8, host test does not check fan/set was ignored, identify exits with error on a link error in its extra read.
- [ ] Measure on hardware with tick-profile before and after.

## Progress (builder, bookmark ticksplit)

Split, hints, O(1) ring clear (host-loss action), lazy outbox, defmt non-blocking, lateness sites and lock holds, guard docs/tests, minors done. Lateness cause: hypothesis (defmt-rtt blocking mode), instrumentation for #151. Hardware measurement (#151, #152) open.
