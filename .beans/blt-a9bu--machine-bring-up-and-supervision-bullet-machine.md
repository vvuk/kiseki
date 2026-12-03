---
# blt-a9bu
title: Machine bring-up and supervision (bullet-machine)
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:08Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-qxvy
---

Connect devices behind a hub, identify, board hash/link check, resource check, clock maintenance, driver setup, enable/disable, faults, shutdown, state machine.
- [x] bring-up + checks
- [x] clock service
- [x] fault policy + shutdown
- [x] tests

## Summary of Changes
crates/bullet-machine/src/machine.rs: Machine::connect (hub, identify, board hash/link kind/motor/input/queue/driver checks, typed MachineError), configure (release leftovers, tmc2209::setup from config), enable/disable, status/position, recover, shutdown; states Disconnected/Connected/Configured/Ready/Faulted/Shutdown; background clock service (100 ms, try_lock) plus servicing inside operations; fault policy: halt every reachable device, lose homing, refuse motion until recover. Tests: tests/bringup.rs (board-hash mismatch, missing device, driver not answering, state checks, clock service), tests/motion.rs (device vanishing mid-move). Hardware checks queued: hwtest 36, #37.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 036 (ksk-hbzd, completed)
- hwtest 037 (ksk-ieln, completed)
