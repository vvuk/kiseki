---
# ksk-dphk
title: 'G0 burst at 10 kHz: segment-start ticks under reversal run over two periods (motion ticks lost at 14 steps/tick)'
status: completed
type: bug
priority: high
created_at: 2026-12-01T17:30:02Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware test #186 (2026-12-01, SKR, drivers off): profile c at 14 steps/tick with four reversing motors lost 18 motion ticks; 2101 ticks over the period; longest tick 1738 of 800; no guard trip, no Late, positions bit-exact. Reversing-4 sweep: first failure at N=8 (1 tick lost, longest 1513), N=15 fails twice. Steady series clean to 25 on 1-4 motors (typical 552 at 4 motors, N=25). The long ticks are segment-start ticks (fast path 1637, lock holds about 5465); cause not found. The average cost model is not the limiter. Blocks deciding the SKR/EBB36 burst limits (ksk-afus). Results: ~/.cache/kiseki-bench-checkpoint/RESULTS-bench186-2026-12-01.md, bench186/.

## Summary of Changes

Cause (code reading, diagnosis confirmed): the long ticks are ticks with two
samples per motor across a reversal; the burst `StepBuffer` emitted the
whole buffer at each motor whose second sample reversed (four motors: five
serial bursts of N), and fw-core decided due samples against `now` read
after the intake, so the stream's start phase decided whether samples
doubled up (run-to-run variation in #186).

- `fw-support::step::StepBuffer`: two banks; second samples that reverse go
  to the second, `take` yields at most two bursts (a third direction, never
  produced by fw-core, flushes the first). `BoardHal::flush_steps` loops
  over `take`. Tests: `four_motor_reversal_catch_up_is_two_bursts`,
  `mixed_catch_up_ticks_stay_at_two_bursts` (all 256 sign patterns), the
  existing catch-up tests updated.
- fw-core `Clock::tick_time` (default `now`): the motion pass decides due
  samples against it; the firmware returns the tick's SysTick grid time
  (`BoardHal::tick_at`, from `note_tick_entry`; entry time on bench-lean).
  The simulator's clock stands still in a tick, so its default is the same
  rule; no stream digest changed. Test
  `due_samples_follow_the_scheduled_tick_time`.
- `G0_BURST_COST`: `segment` 37 (derived from #186's 1738), `reversal_cost`
  (two bursts), `worst_catch_up_cost` in `fits`/`advertised`; wrong note on
  small reversal counts removed. SKR limit 14 -> 12 (PROPOSED), three
  motors 24, EBB36 25 unchanged. Simulator and machine tests follow.
- Bench: `bench-stream` 10 s log line `burst ticks:` (most emits in one
  tick, ticks with a motor stepping twice; nothing in the normal image);
  `bench stream --repeat K`.
- Docs: motion.md (catch-up, due rule, model, H723 note), decisions rows,
  hardware tests #188, #189, fw/README, dev guide, AGENTS.md; OPEN row on
  reporting lost ticks. H723 follow-up bean ksk-d6vv. EBB36 image 80 bytes
  under the budget (was 292).

## Fix round (review of 7856a1b2)

- Grid arithmetic moved to `kiseki_fw_support::tick_grid` (pure, tested: on time, jitter, early, late by 1/2/3 periods, wrap, first tick, one sample per tick under jitter).
- The grid is anchored once on the first SysTick trigger (entry minus the SysTick counter's elapsed count) and never moved by entry jitter (the first build re-anchored on each earlier entry).
- Docs: timed build effect, simulator does not model entry jitter, `segment` is an estimate that may include a chore (#188/#189 criteria no longer add one), tick guard bounds tight.
- Lag reporting: user decision 2026-12-01 recorded (no stop, counters read by the host; bean ksk-445a).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 188 (ksk-nnix, completed)
- hwtest 189 (ksk-1ddv, completed)
