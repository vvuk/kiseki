---
# ksk-3380
title: 'Timed step fill: cut M0+ cost to the proposal''s estimate'
status: todo
type: task
priority: normal
created_at: 2026-11-30T03:16:38Z
updated_at: 2026-11-30T03:16:38Z
---

Round A's fill (fw-support step_time) costs about 620 instructions per moving motor and 70 per step on thumbv6m (QEMU instruction count, docs/motion.md 'Timed step placement'), against the proposal's ~30 cycles per motor and 15..20 per step; an over-budget fill (two counting passes) about 24 000. Ideas: a non-generic fill for the common case with the frame pointer hoisted (register pressure: the loop spills), events counted per frame by the fill instead of popcount, the per-motor prologue (slot offset, window, clamps) folded, the budget passes reusing placements. Measure on the SKR with the bench profiles of round B first.
