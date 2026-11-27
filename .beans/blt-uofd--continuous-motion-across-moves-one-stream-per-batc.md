---
# blt-uofd
title: 'Continuous motion across moves: one stream per batch, command queue'
status: completed
type: feature
priority: normal
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T18:21:58Z
---

kiseki-machine runs each move as its own stream after the previous ended (pause of about lead = 100 ms between moves; a G-code file pauses at every line). Needs a command queue (command time vs print time), streaming several moves as one stream under credit with the end flag on the last released move (planned to rest), per-device streamers running concurrently. Goes with lookahead.

## Summary of Changes

Done in ksk-59s5: print-time queue with one stream per motor per run, credit streaming of several devices concurrently, end flag on the stop that ends the committed path, new run with a lead after an input pause.
