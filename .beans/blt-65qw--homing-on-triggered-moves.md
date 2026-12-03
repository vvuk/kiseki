---
# blt-65qw
title: Homing on triggered moves
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:09Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-qxvy
---

Per-axis fast/retract/slow homing, cross-device relay, multi-Z, CoreXY, outcomes, position tracking and limits.
- [x] homing sequence
- [x] outcomes/retries
- [x] tests incl. 4-Z relayed accuracy

## Summary of Changes
homing.rs: fast/retract/slow/final retract per axis on trigger::run (group 1, seq per approach), CoreXY both motors, all Z motors in one group, relayed sensor, back-off on AlreadyTriggered, ClockQuality retries, NotTriggered/stuck as Homing errors, Fault/StopUnconfirmed/StoppedAtDeadline as machine faults; reference = whole microstep at the trigger tick, per motor for pure-axis motors. Measured on sim: local endstops 0 usteps error; relayed 4-Z with 1.0/1.5 ms links: latency 2.7-2.8 ms, stated uncertainty 0.10-0.13 um, error +0.5 ustep (sim gantry quantisation) within bound. Hardware check: #39.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 038 (ksk-u7ed, todo)
- hwtest 039 (ksk-hs6h, todo)
