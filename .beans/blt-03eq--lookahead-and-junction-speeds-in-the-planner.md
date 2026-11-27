---
# blt-03eq
title: Lookahead and junction speeds in the planner
status: in-progress
type: feature
priority: normal
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T08:45:56Z
---

Planner plans every move rest to rest. Lookahead: per-move entry/exit speeds from junction deviation, accel/decel across moves; segment construction stays exact with non-zero end speeds (crates/kiseki-machine/src/planner.rs seams). Related: blt-8pad (input shaping, pressure advance).
