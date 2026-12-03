---
# ksk-afus
title: Step-limit bench profile c fails at once with System/Late (4 motors x 25 steps/tick)
status: completed
type: bug
priority: high
created_at: 2026-11-29T21:51:48Z
updated_at: 2026-12-02T12:00:00Z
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



## Diagnosis, burst build (stale-beans audit 2026-11-30)

Profile c is not a bench-profile or host stream-start bug: `profile_c` takes the device's advertised `max_steps_per_tick` and the existing simulator test `profiles_a_and_c_stream_on_the_simulated_bench` streams it bit-exact at 25 steps/tick; start margins and StartInPast are covered above. On the burst build the cause is the advertised limit itself: `kiseki_fw_support::step::MAX_STEPS_PER_TICK = 25` is a PROPOSED estimate (slot loop about 29 us of the 50 us tick, not measured) that was always gated on hardware test #73 (worst tick at 4 motors x 25 steps <= 40 us, else lower the limit). The measured costs (#164: profile b alone typical 176, max 730 of 400 device ticks) show four motors at 25 steps/tick cannot fit, so the overrun monitor latches System/Late within three ticks of the start. The timed build already lowered its limit from the cost model (ksk-3kkc). No device-side change made: lowering the burst limit for the SKR is user-visible (max step rate 500 k to something lower) and is left as a decision. Hardware rerun noted under #164 in docs/hardware-test-queue.md.

## Burst limit: held at 25, tooling landed (2026-11-30, after the delta reviews)

Situation. The advertised G0 burst limit is UNCHANGED at 25 steps per motor per tick (SKR, EBB36; Octopus H723 16) and is KNOWN TOO HIGH for several motors stepping together: four motors at 25 latch `System/Late` (#164), a defined `StopMotion` fault. The user decided to set the limit from a cost model and confirm on the bench; the review of the model (two rounds) found its multi-motor predictions untested (the bench has never run two or more motors stepping in every tick) and one term wrong, so the coordinator held the limits and keeps only the tooling. The model (`step::G0_BURST_COST`, `docs/motion.md` "Burst cost model") stays in the tree as an UNVALIDATED estimate, each term marked FITTED or ESTIMATED; it predicts one motor fits 6 steps per tick, two motors 1 (341 of 350), three 0 (400) and four 0 (459 of 400, over the period); it leans pessimistic (the fitted per-motor term already holds part of `emit`). The numbers the branch proposed before (SKR 5, then 1; EBB36 20, then 6; build refusal above four G0 motors) are removed.

Open until hardware test #73 (sweep, refit) sets the real limit. Candidate remedies, none chosen: measure and set a lower per-motor limit; lower the burst tick rate on the G0; a cheaper `emit` (ksk-l9ro); a total per-tick step budget over the motors (wire change, ksk-ga4u).

- [x] cost model with FITTED/ESTIMATED labels; the `emit_raw` error (runs `min(m, n)`, not `m`) fixed; test asserts 341 / 400 / 459
- [x] burst `step` merge of catch-up samples now in fw-support (`step::StepBuffer`), tested with the real `emit` (same direction, reversal, zero sample, cap 256)
- [x] `KISEKI_BURST_LIMIT` (bench images) in the build hash; bench `--steps`, sweep profile `s` (steady 1, 2, 3, 4 motors and reversing 4, two step counts per series, clean pass vs passed on retry)
- [x] simulator takes the firmware's limit per board (`kiseki_sim::firmware_step_limit`), today's values: G0 25, Octopus 16
- [x] docs, decisions row OPEN pending #73, hardware tests #73 (and its catch-up burst check)
- [x] hardware: #73 sweep and refit (2026-11-30, at 20 kHz: one motor 14, two 7, three 2, four none)
- [x] user decision 2026-11-30: G0 burst motion tick 10 kHz; built on branch tick10k (G0_BURST_PERIOD 800, model refitted with MEASURED terms, advertised limit from the model for the driven motors at 3/4 of the period: SKR 14, EBB36 25, PROPOSED; simulator follows the board's tick; sweep `--series` and trip handling)
- [ ] hardware: #186 (10 kHz bench: profile all incl. c at 14, sweep per series, idle) and #187 (X/Y motion and homing on the printer, needs the user); then refit and confirm the limits
- [ ] timed simulated printers use the timed firmware's limit: ksk-sj09

Related beans: ksk-l9ro (cheaper `emit`), ksk-e9cn (forcing catch-up ticks on a bench image), ksk-ga4u (total step budget), ksk-sj09 (simulator timed limit), ksk-74xx (flaky real-time pty test seen in the review).



## Note 2026-11-30 (coordinator)

The hardware session of 2026-11-30 measured the IDLE motion tick on the normal image at max 352 of 400 device ticks, typical 63 (bean ksk-t4b7, unexplained). The cost model's budget is 350, so something already reaches the budget with nothing moving. The #73 sweep must also record and explain the idle maximum (what runs in that tick: housekeeping chore, thermal, USB), because it sets the real headroom for steps.


## Update 2026-11-30 (branch tick10k)

#73 ran at 20 kHz (results in hwtest 73). The user decided to run G0 burst images at 10 kHz (800 device ticks). The cost model now carries the MEASURED terms (other 110, motor 33, emit 80, slot 8; plan 9, run 27, dir 10 estimated with +25 %), period 800, budget 700; the advertised limit is `BurstCost::advertised(driven motors)` (modelled tick <= 600): SKR 14, EBB36 25 (PROPOSED). Stays open until #186 confirms on the bench.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 073 (ksk-f1hy, scrapped)
- hwtest 171 (ksk-3uzb, todo)
- hwtest 186 (ksk-cgxj, todo)
