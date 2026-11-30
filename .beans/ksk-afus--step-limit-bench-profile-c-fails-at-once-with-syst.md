---
# ksk-afus
title: Step-limit bench profile c fails at once with System/Late (4 motors x 25 steps/tick)
status: todo
type: bug
priority: high
created_at: 2026-11-29T21:51:48Z
updated_at: 2026-11-29T21:51:48Z
---

Hardware 2026-11-29 (SKR, bench images at e52ca555, RAM and flash): profile c ends immediately with System/Late, detail 4236 / 6172 device ticks (10-15 periods), zero samples. Builder diagnosis: tick cost at the step limit at or above the 400-tick period, but the reported cost is more than the cost model explains. Next: tick-profile bench run on profile c; decide whether the advertised 25 steps/tick limit holds on the G0 at 20 kHz. Related: step-timing proposal (ksk-anuh).

## Diagnosis (ksk-3kkc fix round B2, 2026-11-29)

What raises it: `motion.rs` `note_overrun` (`step::OverrunMonitor`): three motion ticks in a row whose whole body (wall, the event interrupt's preemptions included) exceeds the 800-tick period while a motor is active; `detail` = the last body's cost. 5966 = one tick body of 7.5 periods: a catch-up tick (fw-core's `motion_pass` evaluates every overdue sample of every motor in one tick; with timed output an overdue sample is also a late fill), which feeds itself once a tick at the limit costs about the period.

Not the host start margin: a stream start in the past is refused (`EnqueueError::StartInPast`), the 300 ms margin held (all four queues full before the start), and the motors are active from the enqueue (motion_hint), so nothing catches up at the start itself.

Cause: the steady tick cost at the advertised limit. QEMU counts (`fw/step-time-bench`, new scenarios 15-18) at the 1.86 cycles/instruction measured on hardware run 9 (one motor x one step: 104 device ticks median vs 447 instructions): fill + seal of 4 motors x 4 steps at budget 3 = 2 516 instructions = 585 device ticks; a reversal frame (4 x 10) 4 542 = 1 056. Plus the tick's other work (~190, print mix typical 290 minus its placement 104) and the handler's preemptions (~230 at the limit): ~905 > 800 every tick. The four-motor print mix (b) already sits at the edge (370 overruns, never three in a row). The simulator cannot reproduce it: it measures no tick costs (bench images answer zero costs), whatever `SimTx` models.

Fix (PROPOSED): `step_play::TimedLimits::with_tick` / `g0_timed(motors)` lowers the advertised limit until the tick with every available motor at the limit fits the period (`G0_FILL` cost model); SKR: 2 steps/tick (model 765 device ticks), one motor: 4. Compile-time assert `tick_cost <= period`. Profile c then runs at 2. Test: `step_play_tests::g0_limit_from_the_tick_cost`.

- [ ] hardware: profile c at the new limit completes bit-exact without overruns; tick max under 800

## Segment starts staged (2026-11-29, interval round)

Confirmed from code: a segment boundary runs `segment_done` (170
instructions) and `start_segment` (146, a ring pop of a 48-byte entry),
both out of line in flash, per motor; four motors in one tick at 10 kHz
need ~4 x 150-240 device ticks, above the 800-tick period at any step
rate, and fw-core's catch-up evaluated every overdue sample of every
motor in the next tick, so the overrun fed itself. Fix (burst and timed):
`MotionCore::stage_one` pops one active motor's next segment per tick
into `MMotor::staged` (the boundary tick only copies terms; the staged
slot counts free in credits), and `CATCH_UP` = 2 samples per motor per
tick. Tests: `four_motors_switch_segments_in_the_same_tick` (only the
four stream starts pop in their own tick), `late_tick_catch_up_is_bounded`.

- [ ] hardware #171: profile c completes on both outputs
