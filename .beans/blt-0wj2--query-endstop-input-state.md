---
# blt-0wj2
title: Query endstop / input state
status: todo
type: task
priority: low
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T03:32:42Z
---

No request reads a digital input's level; homing's AlreadyTriggered is the only check (hardware test 39 relies on it to find the active level). Add a read-inputs endpoint (protocol change) and a machine/CLI 'endstops' command.
