---
# blt-fy93
title: 'Design: device-side condition-stopped moves for homing/probing'
status: todo
type: task
priority: low
created_at: 2026-11-26T07:42:49Z
updated_at: 2026-11-26T07:42:49Z
---

Prior art (docs/prior-art.md, Prunt 'loop moves'): device runs motion until a pin/sensor condition, stops locally, reports position at trigger. Bullet's protocol has no trigger-stop; decide wire shape (stream ended by an input edge, position-at-trigger report) before the protocol firms up.
