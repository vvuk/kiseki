---
# ksk-035d
title: Motion/thermal safety review fixes (M1, S1-S5)
status: completed
type: bug
created_at: 2026-11-27T20:03:17Z
updated_at: 2026-11-27T20:03:17Z
---

Fix round for the motion-on-thermal safety review.

- [x] M1 panics in host threads fault the machine; heater duty gated on thread health; no-progress watchdog
- [x] S1 commit-time cold-extrusion stop (clean decel), 1 s extruding pieces
- [x] S2 abort during M109/M190 faults (heaters off); timeout turns the heater off
- [x] S3 disarmed heater while driven faults at once
- [x] S4 fault generation read with the Ready check; faults and recover drop pending and window
- [x] S5 CLI sim uses the library guard
- [x] N3 doc: reset-to-main ~2.6 ms, hardware test #61 measures it

## Summary of Changes

health.rs (Health, ExitFlag, catch), thermal gate + disarm rule + lowered-from target rule, queue watchdog/commit guard/stop_window/cold_stop, push(g0), fault_lost drops pending, recover drops queue, wait_temperature abort/timeout, CLI guard override removed; tests crates/kiseki-gcode/tests/safety.rs and health unit tests; docs thermal, decisions, host-architecture, hardware-test-queue.
