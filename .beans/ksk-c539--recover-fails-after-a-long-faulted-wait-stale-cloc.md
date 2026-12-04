---
# ksk-c539
title: 'recover fails after a long Faulted wait: stale clock model mis-extends the wrapped device tick'
status: completed
type: bug
priority: high
created_at: 2026-12-04T02:57:34Z
updated_at: 2026-12-04T03:00:22Z
---

Hardware, 2026-12-03, Ender 3 (SKR Mini + Eddy USB), first real print: estop near the end of the job, then about 6 minutes later every `recover` failed with 'could not send the move before its start time' (the alignment move at the end of `Inner::recover`, device answer StartInPast on all four tries).

## Cause (confirmed on the running daemon)

`kiseki-cli status --verbose` in that state: device main clock -1526344.3 ppm, 64 samples (eddy +33.8 ppm, fine).

- While Faulted, `Inner::service` runs liveness only: clock replies are discarded, no sample enters `ClockModel`.
- `TickExtender` is right only when consecutive samples are less than 2^31 ticks apart: 268 s at the G0's 8 MHz tick (36 min on the 1 MHz RP2040).
- `recover` adds 8 samples (`sync_clock(8, 2 ms)`) to the old model. After more than 268 s they are extended 2^32 ticks wrong, and the least-squares fit over old and new samples gives a garbage rate (a slope of -4.2 MHz matches a gap of about 352 s). `tick_at(now + lead)` is then far off and the device refuses the start.
- Each further `recover` adds 8 more samples to the same 64-sample window, so it keeps failing until the old samples are pushed out (and a gap of more than 268 s between attempts breaks it again).
- Second flaw, same place: `fit` keeps the lower-RTT half of the window, so when the old samples have the lower RTT (the simulator: constant RTT, stable sort) the 8 new samples are ignored and recover runs on a pure extrapolation of the pre-fault model. This is why a plain simulator repro (abort, sleep 250/600/3000 s virtual, recover) passes.

## Todo

- [x] recover (and any other re-sync after a period without samples) starts from a fresh clock model, or the model is kept sampled while Faulted; decide and record in docs/decisions.md
- [x] regression test that fails before the fix (ClockModel level and/or machine level with new samples that are kept)
- [x] check the other places that re-sync an old model (homing.rs:671, machine.rs:4148) and the Connected/idle paths for the same gap
- [x] hwtest bean: estop, wait more than 5 minutes, recover on the SKR

Workaround until fixed: `reconnect` (or restart the daemon), then `recover`.

## Summary of Changes

- `crates/kiseki-host/src/clock.rs`: `ClockModel::add` drops its older samples when a sample comes more than a quarter of 2^31 ticks after the newest (67 s at 8 MHz, 54 s at the simulator's 10 MHz, 537 s at 1 MHz) and starts over from it; that sample's tick is extended to the wrap nearest the old model's estimate, so extended ticks stay continuous. A one-sample fit now records its sample time (age is right). Guarded in the model, so every re-sync site is covered: `Inner::recover`, `ensure_clock` (machine.rs), triggered moves' pre/post syncs (trigger.rs, via homing.rs), the service loop's `sample` and the queue's background samples. Each of these feeds the same `ClockModel::add`; none needed its own change. Gaps outside Faulted: the service loop and the queue sample about every second in every other state, so only Faulted (liveness only) left a long gap; a blocked long host operation would now also be covered.
- Tests: `clock::tests::resync_after_long_gap_ignores_stale_samples` (8 MHz, 352 s gap, rate drift 50 ppm, new RTT lower and higher; before the fix -1.43e6 ppm / 537 s error, and 17.6 ms stale extrapolation); `faulted_release::recover_after_a_long_faulted_wait_resyncs_from_scratch` (300 s Faulted in virtual time, recover with drivers enabled, model has 8 to 15 samples; before the fix 50 stale samples kept).
- Docs: protocol.md "Time", dev/09-host.md, decisions.md (impl row).
- Hardware: hwtest 256 (ksk-86ix).

## Fix round (review ksk-c539)

- `recover` samples 8 x 50 ms apart (was 2 ms): uncertainty 100 ms ahead of a restarted fit, RTT 300-700 us jittering, 2476 us at 2 ms, 450 us at 20 ms, 314 us at 50 ms (`clock::tests::restarted_model_uncertainty_by_sample_spacing`).
- Machine test also asserts the ppm against the simulator's drift and the uncertainty after recover.
- Docs: protocol.md says gaps below the threshold still mix, with the measured bound.
