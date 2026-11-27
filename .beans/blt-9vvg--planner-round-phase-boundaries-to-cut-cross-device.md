---
# blt-9vvg
title: 'Planner: round phase boundaries to cut cross-device end skew'
status: todo
type: task
priority: low
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T03:32:42Z
---

Phases::new uses ceil(ta f) and round(tc f) per device; devices end up to one motion tick apart (sim: up to 74 us at 10 kHz motion ticks). Rounding the absolute phase boundaries instead would bound every boundary to half a tick. Optimisation, not needed now.
