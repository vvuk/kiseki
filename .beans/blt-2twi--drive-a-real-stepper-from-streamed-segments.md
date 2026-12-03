---
# blt-2twi
title: Drive a real stepper from streamed segments
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
blocked_by:
    - blt-8ygf
    - blt-dram
---

Fixed-rate forward-differencing step generator on the board's stepper drivers (TMC2209 UART config as needed). kiseki-cli stream moves an axis, and the position check stays bit-exact against the host mirror.

- [x] StepOutput impl (step/dir/enable)
- [ ] Driver configuration minimal path (moved to blt-7gto, TMC2209 UART clean-room)
- [ ] Stream a move on the Ender 3; position check passes — hardware check: see hwtest 15
- [ ] Step timing captured on logic analyser — hardware check: see hwtest 13

## Summary of Changes (firmware; hardware verification pending)

- New fw/kiseki-fw-support crate (host-testable): `step` (no_std): TMC2209
  timing constants (250 ns high/low/DIR setup, ~2.5x datasheet minima),
  busy-wait lengths on the device tick, burst planning, MAX_STEPS_PER_TICK = 8
  (160 k steps/s per motor at 20 kHz); `gen` (feature build): board -> motors
  (stepper order) and exposed pins (leds, then KISEKI_SPARE_PINS), rendered
  into board.rs. 9 host tests incl. the SKR board file.
- build.rs generates MOTOR_COUNT/NAMES, PIN_COUNT/NAMES, motor_pins!/out_pins!.
- hal.rs: MotorPins/OutPin with active levels; StepOutput emits DIR + burst
  inside the tick, timed on TIM2; bursts above the limit are emitted in full
  and recorded as an overrun (-> fault in motion.rs).
- Identify now reports motors 4, queue_depth 32, pins 1, pin_schedule_depth 8.
- Enable pins active while the motor has a stream (no protocol concept:
  blt-p0ew).

## Review fixes (2026-11-26)

- Heaters and fans held inactive from boot, `output`s hi-Z (PS-ON: new bean),
  panic handler forces enables/STEP/heaters/fans inactive (no IWDG: would
  survive into the bootloader). Overrun fault detail is the step magnitude
  (`step::overrun_detail`, tested). KISEKI_STATUS_PIN checked against on-board
  pins (tested). Removed unused `StepTiming::burst_ticks`; kept the
  `count.min(256)` clamp: unreachable only by the evaluator's D1_LIMIT
  contract, which the firmware cannot check locally.
- [ ] hardware check: see hwtest 20, #21, #22



## Summary of Changes (stale-beans audit 2026-11-30)

Streaming to the firmware, motor enable, and the pin/step output are built. Driver configuration moved to blt-7gto (built). Hardware checks owed: #13 (step timing on the analyser), #15 (a motor moves), #20-#22 (gates, PS-ON, panic).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 013 (ksk-7ig9, todo)
- hwtest 015 (ksk-usa1, scrapped)
- hwtest 031 (ksk-ful0, completed)
