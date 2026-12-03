---
# blt-p0ew
title: Motor enable as a protocol concept
status: completed
type: task
priority: normal
created_at: 2026-11-26T19:09:17Z
updated_at: 2026-12-02T12:00:00Z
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
hwtest 20, #26.
- [x] Explicit enable endpoint, stream start refused on a released motor
- [ ] hardware check: see hwtest 20, #26, #31

## Summary of Changes (2026-11-26, in progress until the hardware checks)

- Protocol 7: `kiseki/motor/enable` (`MotorEnable` -> `EnableAck { since, enabled }`
  / `EnableError::{NoSuchMotor, Busy, Faulted}`), `PositionReport::enabled`,
  `EnqueueError::MotorDisabled`.
- Drivers start released; the device never enables on its own. Halt and
  StopMotion faults keep drivers enabled (Z must not drop); Shutdown releases
  all. Release of a busy motor is refused.
- Enable timing: host-side. The datasheet states no ENN-to-STEP time; the
  host waits `tmc2209::ENABLE_SETTLE` = 130 ms (StealthChop AT#1 figure,
  Rev. 1.08 p. 38) after `EnableAck::since`. To be measured (#26).
- Firmware: enables follow `StepOutput::set_enabled`; the old
  'enabled while a stream exists' rule (`motion::update_enables`) is gone.
- Idle release policy: OPEN, separate bean.

Hardware check: see hwtest 20, #26, #31.



## Summary of Changes (stale-beans audit 2026-11-30)

Motor enable as a protocol concept is built (protocol, fw-core, firmware, simulator, host). Hardware checks owed: #20, #26, #31.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 020 (ksk-h1ip, todo)
- hwtest 026 (ksk-6zxa, todo)
- hwtest 031 (ksk-ful0, completed)
