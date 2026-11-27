---
# blt-3dhw
title: 'Relay: CAN stop waits behind one multi-frame message'
status: todo
type: task
priority: low
created_at: 2026-11-27T00:37:03Z
updated_at: 2026-11-27T00:37:03Z
---

Optimisation (from blt-c2gb). On CAN a stop waits behind the message being written on that link, up to 255 bytes = 37 frames, about 4.7 ms at 1 Mbit/s. Options: cap bulk message size on links that are stop targets while a group is armed, or a separate CAN id for priority messages so a stop can go out between the frames of a bulk message (reassembly is per id). Only relevant when a CAN device carries motors of a spanning group; measure first (hardware-test-queue #32).
