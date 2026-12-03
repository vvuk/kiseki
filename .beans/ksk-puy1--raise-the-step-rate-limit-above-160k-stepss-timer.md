---
# ksk-puy1
title: Raise the step-rate limit above 160k steps/s (timer-driven pulse generation)
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-12-02T12:00:00Z
---

User decision 2026-11-26: the 20 kHz motion tick with max 8 steps per motor per tick (160,000 steps/s) is accepted as the first implementation, but raise the limit soon: high-microstep setups hit it (1280 steps/mm -> 125 mm/s). Likely approach: hardware-timer pulse trains per tick instead of busy-waited bursts in the SysTick handler. Report the new limit via Capabilities::max_steps_per_tick.

## Summary of Changes (builder round 1, awaiting review)

- Design in `docs/motion.md` "Step output and the step-rate limit": options (a)-(e) evaluated; chosen (a) parallel step slots. Timer pulse trains ruled out on the SKR (STEP pins lack four independent timers); a second interrupt needs `unsafe` NVIC access.
- fw-core: `StepOutput::flush_steps` (default no-op), called once per poll after evaluation, before stop groups. Test mock buffers steps so every fw-core test checks the flush.
- STM32 HAL: buffers samples per motor, sets changed DIRs + one 250 ns setup, then all motors pulse in shared slots, one BSRR write per GPIO port and edge (`pulse_run`, single-port fast path); waits >= 250 ns timed from a TIM2 read after each write. Catch-up samples flush first (order kept).
- `MAX_STEPS_PER_TICK` 8 -> 25 (500 k steps/s per motor at 20 kHz, any motor count); slot ~1.2 us / burst ~31 us by cycle count (not measured). Sim `SIM_MAX_STEPS_PER_TICK` 25.
- New tick-overrun fault: body > period on 3 consecutive ticks while a motor is busy -> `Late` StopMotion from `System`, detail = cost.
- Docs: motion.md, fw/README.md, protocol.md, tmc2209.md, decisions.md (PROPOSED rows), hardware-test-queue.md (#13/#14 updated, #69-#73 new).
- Deferred beans: ksk-dsb9 (even spacing: second interrupt / DMA), ksk-85xo (dedge), ksk-tqoy (measure tick cost; raise limit or tick rate).
- Firmware size: flash 89 396 -> 90 260 B, RAM 28 288 -> 28 376 B.

## Hardware checks
- [ ] #69 slot timing, #70 four motors, #71 noise, #72 tick overrun, #73 CPU headroom (pass: <= 40 us worst interrupt at 4 x 25, else lower the limit)

## Fix round 1 (review findings)

- Whole-interrupt budget table (estimates labelled) in docs/motion.md; limit stays 25; test #73 pass rule <= 40 us at 4 x 25 else lower it.
- Overrun: start time is the first statement of the tick handler (`TickTimer::now_raw`), fault after 3 consecutive overruns (`step::OverrunMonitor`, unit-tested), single overruns counted and logged. Not in the status report (no cheap field): follow-up bean.
- Multi-port STEP boards refused in `fw/kiseki-fw-stm32/build.rs` until measured.
- TMC2209 fSTEP max = 1/2 fCLK (about 6 MHz), Rev. 1.05 section 13.1 table, printed p. 61; our bursts 0.8..1.3 MHz are below it; no slot change. MicroPlyer with bunched steps unverified (#71).
- Hardware tests renumbered 66-70 -> 69-73.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 014 (ksk-d4q2, todo)
- hwtest 069 (ksk-ydiy, todo)
- hwtest 070 (ksk-8715, todo)
- hwtest 071 (ksk-n3a7, todo)
- hwtest 072 (ksk-jilo, todo)
