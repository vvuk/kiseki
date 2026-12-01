---
# ksk-afus
title: Step-limit bench profile c fails at once with System/Late (4 motors x 25 steps/tick)
status: in-progress
type: bug
priority: high
created_at: 2026-11-29T21:51:48Z
updated_at: 2026-12-01T05:07:33Z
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

## Burst limit from the cost model (2026-11-30, user decision: set from the model, then confirm on the bench)

- [x] cost model `step::G0_BURST_COST` (other 92, motor 48 measured; dir 10, slot 10 estimated; budget 7/8 of 400)
- [x] SKR 5 steps/tick (100 000 steps/s per motor, all four running), EBB36 20; build refuses > 4 driven motors on a G0
- [x] `KISEKI_BURST_LIMIT` (bench images), `bench stream --steps N`, profile `s` (sweep with verdicts)
- [x] simulator takes the firmware's limit per board (`kiseki_sim::firmware_step_limit`)
- [x] docs, decisions rows, hardware test #73/#164 commands
- [ ] hardware: #73 sweep and refit (superseded numbers: see the fix round below)

## Summary of Changes (cost-model round)

`fw/kiseki-fw-support/src/step.rs`: `BurstCost`, `G0_BURST_COST`, `max_steps_per_tick(h7, ports, motors)` (G0 from the model with every driven motor at the limit; compile-time asserts). `fw/kiseki-fw-stm32/build.rs`: passes the driven motor count, refuses a zero limit, `KISEKI_BURST_LIMIT` for bench images. `kiseki-cli bench stream`: `--steps N` for profile c, profile `s` (sweep, `--from`), `verdict`. `kiseki-sim::firmware_step_limit` and its use in `kiseki-machine` sim. Tests: `g0_burst_limit_from_the_cost_model`, `step_limits_per_chip_and_ports`, `firmware_step_limit_per_board`, `profile_c_steps_and_sweep_on_the_simulated_bench`, `sweep_verdict_fails_on_fault_loss_overrun_or_budget`, `simulator_enforces_its_step_limit` (now 5). Bean stays in progress until the bench confirms.

## Review fix round (2026-11-30)

The first model could not carry the number (review findings 1-2): its two fitted terms came from profiles stepping on a minority of ticks, it had no term for `emit`'s fixed cost, and a catch-up tick was five `emit`s, not two bursts. Rebuilt from the code's structure (`docs/motion.md` "Burst cost model"): FIT `other` 92, `motor` 48; ESTIMATE `emit` 84, `plan` 9, `run` 27, `dir` 10, `slot` 10 (cycle counts), +25 % on estimates; single tick <= 350, catch-up tick <= 600.

- [x] burst `step` merges a motor's second sample of a catch-up tick into the same burst when the direction is the same (`step::merges`; test `catch_up_tick_is_one_emit_when_directions_agree`)
- [x] limits: EBB36 6 (120 000 steps/s); 2..=4 G0 motors fit no step: floor 1 (SKR 20 000 steps/s per motor); PROPOSED pending #73
- [x] `KISEKI_BURST_LIMIT` enters the build hash (`step::burst_limit_hash`; bring-up refuses: `burst_limit_bench_image_is_refused`)
- [x] sweep: steady 1/2/4 motors and reversing 4, verdict by firmware faults only (single overruns are data), retry once, table for the refit; #73 rewritten with the refit procedure; #69/#70/#14/#164 and docs updated
- [ ] hardware: #73 sweep and refit (sets the final numbers; if steady 4 motors fails at 1, ksk-l9ro)

Related beans: ksk-l9ro (cheaper `emit`), ksk-e9cn (forcing catch-up ticks on a bench image), ksk-74xx (flaky real-time pty test seen in the review).
