---
# blt-p0ew
title: Motor enable as a protocol concept
status: todo
type: task
created_at: 2026-11-26T19:09:17Z
updated_at: 2026-11-26T19:09:17Z
parent: blt-ekw6
---

The protocol has no motor-enable message. The STM32 firmware drives a stepper's ENABLE pin active while fw-core reports the motor busy (stream running or queued; Device::motor_busy) and releases it when the stream ends, halts or faults. Consequences: no holding torque between moves (axes can be pushed, microstep position can slip), and drivers are energised only after the StartStream reply, so the host must leave lead time before the start tick.

Needs a design decision: explicit enable/disable endpoint (per motor, with idle-timeout policy on the host), interaction with faults (release or hold on StopMotion?), and TMC2209 enable timing (time from ENN low to accepting steps, from the datasheet). Changing this is a wire change (SCHEMA_HASH).
