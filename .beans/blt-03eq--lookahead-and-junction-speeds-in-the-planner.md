---
# blt-03eq
title: Lookahead and junction speeds in the planner
status: completed
type: feature
priority: normal
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T18:21:58Z
---

Planner plans every move rest to rest. Lookahead: per-move entry/exit speeds from junction deviation, accel/decel across moves; segment construction stays exact with non-zero end speeds (crates/kiseki-machine/src/planner.rs seams). Related: blt-8pad (input shaping, pressure advance).

## Summary of Changes

Done in ksk-59s5: junction deviation cornering (square-corner-velocity), backward/forward passes over the window, exact segments with non-zero end speeds (sampled pieces, anchored), property tests.
