---
# ksk-rnol
title: 'Host stall margin: device queue time vs short segments'
status: todo
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-27T18:19:40Z
parent: ksk-ppoi
---

Simulator (queue 16) with 1.5 ms moves tolerates a 10 ms motion-thread stall, 20 ms underruns (test host_stall_is_harmless_within_the_device_buffer_and_a_fault_beyond). Options: SCHED_FIFO for the motion thread on real machines, deeper device queues (RAM permitting), minimum buffered time in the planner. Real-time measurement needs ksk-7q0o or the pty tests.

## Note (2026-11-27)

Queue-time guarantee (100 ms, merging + speed limit), credit every quarter queue, depth 64, motion-thread RT priority landed; 80 ms stalls survived on both examples. A real-time measurement still needs ksk-7q0o or hardware.
