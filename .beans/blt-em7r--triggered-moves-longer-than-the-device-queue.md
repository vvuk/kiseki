---
# blt-em7r
title: Triggered moves longer than the device queue
status: todo
type: task
priority: low
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-26T19:17:10Z
---

trigger::run queues the whole move up front (at most queue_depth segments; a homing move is 3). Longer triggered moves (probing patterns) need streaming under credit for several motors on several devices concurrently while waiting for the trigger.
