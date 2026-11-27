---
# blt-ii22
title: Faster detection of a device lost during a move
status: todo
type: task
priority: low
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T03:32:42Z
---

Machine notices a silent device only by a clock-sample/request timeout (about 1 s after it vanished, measured on the sim); the other devices are halted then. Options: a move keepalive like triggered moves, shorter request timeout for clock samples, hub-level liveness.
