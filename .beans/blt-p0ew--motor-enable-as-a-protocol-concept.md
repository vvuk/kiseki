---
# blt-p0ew
title: Motor enable as a protocol concept
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T19:09:17Z
updated_at: 2026-11-26T23:54:59Z
parent: blt-ekw6
---

The protocol has no motor-enable message. The STM32 firmware drives a stepper's ENABLE pin active while fw-core reports the motor busy (stream running or queued; Device::motor_busy) and releases it when the stream ends, halts or faults. Consequences: no holding torque between moves (axes can be pushed, microstep position can slip), and drivers are energised only after the StartStream reply, so the host must leave lead time before the start tick.

Needs a design decision: explicit enable/disable endpoint (per motor, with idle-timeout policy on the host), interaction with faults (release or hold on StopMotion?), and TMC2209 enable timing (time from ENN low to accepting steps, from the datasheet). Changing this is a wire change (SCHEMA_HASH).

## Enable timing (2026-11-26)

The firmware inserts no enable-to-first-step delay: ENABLE goes active when
the stream is queued (after the StartStream reply), and the first step comes
at the stream's start tick, so the gap is the host's lead time. The TMC2209's
required time from ENN active to accepting STEP is **to be checked against
the datasheet** (not cited here). Whether ENN is pulled up while the MCU pins
are hi-Z (reset, bootloader) is unverified. Hardware checks:
docs/hardware-test-queue.md #20, #26.
- [ ] hardware check: see docs/hardware-test-queue.md #20, #26
