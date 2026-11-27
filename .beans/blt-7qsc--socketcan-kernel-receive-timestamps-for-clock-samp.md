---
# blt-7qsc
title: SocketCAN kernel receive timestamps for clock samples
status: todo
type: task
priority: low
created_at: 2026-11-27T00:37:03Z
updated_at: 2026-11-27T00:37:03Z
---

Optimisation (from blt-c2gb). Clock samples over SocketCAN take the receive instant in the hub reader after the read; the socket can report the kernel arrival time (SO_TIMESTAMP, socketcan read_frame_with_timestamp), which removes reader wake-up jitter from the round trip. Measure first (hardware-test-queue #34): only worth it if the reader jitter is visible next to the USB-CAN adapter's own delays.
