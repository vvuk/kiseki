---
# ksk-mstu
title: 'Job runner: interruptible homing and better ETA'
status: todo
type: task
created_at: 2026-11-27T20:50:11Z
updated_at: 2026-11-27T20:50:11Z
---

Pause/cancel are not seen during G28 or while queue_move blocks on a full queue; ETA is a byte-fraction extrapolation (pre-scan time estimate, slicer M73 or ;TIME comments would be better); total layer count unknown.
