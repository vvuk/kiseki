---
# ksk-23tv
title: 'Trident: clock model uncertainty 0.65-1.1 ms on bigfoot (Manta USB, EBB36 CAN), enable refused (limit 350 µs)'
status: completed
type: bug
priority: normal
created_at: 2026-12-06T18:06:16Z
updated_at: 2026-12-06T18:59:22Z
blocking:
    - ksk-pmoc
    - ksk-kd6v
    - ksk-7i67
---

Trident session 2026-12-06 (bench agent, main 1cba015b, deploy qkmxnypv-1cba015b on bigfoot, CM5): with the daemon idle, `kiseki-cli enable` was refused twice: `device main: clock model too poor (1.038471ms after 3 re-syncs, limit 350µs); try again` and again with 1.107 ms. The background service's uncertainty sat at 647-1107 µs for the Manta (USB) and 705-747 µs for the EBB36 (CAN, gs_usb). The Manta's rate estimate moved by about 10 ppm between reads. Hwtest 132 the day before: about 530 µs on both (no motion tried then).

Standalone `kiseki-device clock` with the daemon stopped: Manta +55.7 ppm / max residual 3936 ticks (492 µs), then -620.5 ppm / 3063 ticks a few seconds later. EBB36: +1.2 ppm / 4185 ticks (523 µs).

Host facts: the Manta CDC-ACM (12M) and the gs_usb CAN adapter (12M) are behind a high-speed hub on the CM5's **dwc2** controller (Bus 01), not on xhci; governor ondemand; no rtprio (`ulimit -r` 0, the daemon's motion thread runs without RT); kernel 6.12.119+rpt-rpi-2712 PREEMPT; idle (load 0.03).

This blocks every motion on the Trident (enable is refused), hence hwtests 137, 138 and 275.
Raw data: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-138.md and hwtest-138/. Related: ksk-l02j (USB clock exchange spread on the SKR).

- [x] Measure per-sample round trips on bigfoot (Manta USB, can0) and find where the spread comes from (dwc2 split transactions, governor, scheduling, the estimator)
- [x] Decide: fix the host side (filtering, the RT priority, moving the USB path), the estimator, or the per-device `max-clock-uncertainty-us` for this printer (user decision: it is a safety limit) -- decided by the coordinator's brief: the estimator and the sampling phase; the 350 µs limit unchanged
- [x] Fix the estimator (below) and its sampling phase
- [x] Hand the hardware check to hwtest 280 (ksk-5bzs); hwtests 137/138/275 follow it (their blocked-by on this bean is removed when hwtest 280 passes)

## Diagnosis 2026-12-06 (bench agent, read-only, no enable or motion)

Full results: ~/proj/kiseki-docs/bench-results/RESULTS-ksk-23tv.md (raw samples, daemon telemetry, scripts in `ksk-23tv/`).

**The estimator, not the host or topology.** For a full-speed device behind the FE1.1S hub's single TT on dwc2, the reply waits on the host side for the next IN service: the RTT excess (up to ~1 ms, one frame) is one-sided, and a sample's midpoint is late by half its excess. Measured: Manta, 44 fast samples (RTT ~119 µs) fit a line to 5.8 µs sd; the ~1079 µs samples sit -475 µs off it. On the dithered runs the mean residual falls as -(rtt - rtt_min)/2 for both devices. The per-sample bound in `ClockModel::fit` models exactly this, but the fit keeps the lower **half** of 64 and adds to every sample `j_best` = half the median excess. With the daemon's RTT spread evenly over ~1 ms (its 20 ms service grid plus other requests in the pass randomise the frame phase), that alone is ~285 µs, so the figure is 600-900 µs.

| | RTT min / median / max µs | current figure median | current actual error median / max | lowest 8 of 64: figure median / p90 / max, actual median / max |
|---|---|---|---|---|
| daemon idle, main (telemetry) | 130 / 700 / 1759 | 679 | n/a | n/a |
| daemon idle, tool | 818 / 1384 / 2713 | 682 | n/a | n/a |
| Manta, 100 ms + 0-1 ms dither (reproduces the daemon) | 119 / 713 / 1239 | 684 | 109 / 193 | 123 / 271 / 381, 14 / 104 |
| EBB36, 100 ms + dither | 831 / 1327 / 2224 | 602 | 92 / 176 | 164 / 240 / 351, 13 / 66 |

A fixed request period locks the phase (Manta: 2-5 ms gaps ~1.07 ms RTT, 20 ms 0.27, 100 ms 0.45), which is why `kiseki-device clock` and fixed-period samplers looked fine or randomly bad. The `ensure_clock` re-sync (`sync_clock(8, 2 ms)`) samples phase-locked in the 1 ms slot: that explains the figure getting worse after the re-syncs. On fully phase-locked data the current figure can also *under*-state the error (Manta 2 ms run: figure ~60-120 µs, actual offset ~400 µs).

Host: governor ondemand (root-owned, not changed); RT refused (`ulimit -r` 0 hard, `chrt` EPERM); load ~0. Neither is needed to explain the data. Topology: schematic p. 3, CM USB2 pins 103/105 -> SW2 -> FE1.1S; no other CM USB path on the Manta.

**Recommendation, ranked:**
1. Estimator (fixes every slow host link, also ksk-l02j, ksk-y5oo): fit only the lowest-RTT samples (about 8 of 64). Replace the `j_best` allowance with a measured term (e.g. 2 x residual sd of the kept samples): replayed on the data, figure p90 240-270 µs, never below its actual error. Dither every clock sample instant by a random 0-1 ms, including the `sync_clock` burst (no fixed 2 ms gap), so the minimum-RTT slot is found and a locked phase cannot fake a tight model. Keep the symmetric-base-delay assumption documented: an asymmetry-proof bound (rtt/2) would be ~220 µs for the Manta but at least 415 µs for the EBB36 through gs_usb.
2. Host config, optional: an rtprio limit for the user (limits.d) for the relay and motion threads; governor not shown to matter.
3. Topology: nothing to change on this board. Moving the CAN bridge onto the Manta (ksk-zpqc / ksk-e9cv) would cut the EBB36's two USB legs.
4. Per-device limit: no change justified. 350 µs is a pragmatic number (raised from a 250 placeholder for the Eddy), and the fixed estimator fits under it.

**Open, found during the diagnosis (needs its own bug):** both devices sampled at once every 10 ms caused 822 `usb 1-1: clear tt 1 (...) error -71` in 7 s, then a hub reset that disconnected and re-enumerated all three full-speed devices (10:13:28-37). Both came back and identify. Run once, not repeated. At 100 ms concurrently, single-device down to 2 ms, and with the idle daemon: no error. Whether print-rate streaming to both devices hits this is unknown.

## Hardware tests

- hwtest 280 (ksk-5bzs, todo): on bigfoot, daemon idle, both devices under the limit for 10 minutes with re-syncs; `kiseki-cli enable` accepted; a streaming phase (the queue's samples); the host's time-sync state logged.

## Summary of Changes

Branch `clock-minrtt` (host only; no firmware, wire or evaluator change).

- `kiseki-host/src/clock.rs`: the window is 128 samples (12.8 s at the 100 ms service interval). The fit uses only the fastest samples: candidate least-squares fits over the 8, 12, 16 and 24 lowest-RTT samples (newest first among equal round trips), the one with the least bound 100 ms after the newest sample kept. Per-sample bound `E_i = (rtt_i - rtt_min)/2 + 3 * residual sd (n-2 dof) + 1 tick` replaces the half-median-excess allowance; with fewer than three kept samples, half the least RTT stands in for the spread term. `sample_dither(clock)`: a random 0 to 1 ms (from `kiseki-time`, seeded in virtual time).
- Dither on every clock sample: `Device::sync_clock` (first sample waits 0-1 ms, later gaps are gap - 0.5 ms + 0-1 ms so a burst takes as long as before), the machine's background `sample`, the queue's asynchronous samples (interval shortened by a random up to 1 ms), `kiseki-device clock` (4.5-5.5 ms, now also prints the uncertainty).
- Test infrastructure: `vlink::VirtualLink::frame_handle` (deliveries on a frame grid, as a USB reply waiting for the next poll) and `SimOptions::frame_up`.
- Tests: replay of two traces recorded on the Trident (`kiseki-host/testdata/`, Manta USB and EBB36 CAN, 450 samples each, dithered 100 ms sampling): figure at most 290 / 316 µs from the 51st sample on, never below the real error (worst error/figure 0.35); the old rule on the Manta trace never below 409 µs. Symmetric jitter with outliers over 6000 seeds (was 600): worst 0.87. Symmetric 20 µs jitter: mean figure 10 µs against the old rule's 24 µs. Equal round trips fit the newest samples. `kiseki-host/tests/clock_phase.rs`: undithered fixed-phase samples on a 1 ms frame link miss a 340 µs error (the hazard), the host's dithered sampling covers it (worst 0.47, 108 µs settled), a symmetric low-jitter link stays under 60 µs. `kiseki-machine/tests/clock_frame.rs`: the Trident config with every reply on a 1 ms frame, idle 2 min, uncertainty covers the error and stays under 350 µs after 15 s (232 / 265 µs), then `enable` is accepted. Both frame tests fail with the dither off.
- Existing tests adjusted: goldens re-recorded (stream digests only, timing; trapezoid digests unchanged), two refusal tests whose noisy-link premise the longer min-RTT window rides out (sensorless: wait 20 s; eddy later-step: the link also gets faster), the Z-tilt offset test's quantisation tolerance 2 -> 4 microsteps (clock part under 0.05 µm).
- Docs: host-architecture.md "Clock maintenance" (what the uncertainty means, why the dither), triggered-stops.md, dev/09-host.md, monitor.md, user/01-getting-started.md, dev/12-status.md.

### Fix round (review of 9b760f6d)

- Finding 1 (blocker): the queue's asynchronous samples went out at the motion thread's next 1 ms pass, so every one met the same frame phase (figure 0.3 µs, real error 440 µs during a print on the frame link). Each is now due the lifeline interval after the last reply less a random 0 to 1 ms, and the motion thread's wake is set to that instant (`Inner::sample_due`, `queue.rs`). Regression test `clock_frame.rs::trident_on_a_frame_locked_link_keeps_its_figure_during_a_print` (fails with the old send instant).
- Finding 3 (major): a gap term for the best sample's unseen wait, common to every candidate: an order-statistic estimate from the window's 24 lowest round trips, factor set for a 1e-4 miss chance per window; the per-sample floor is the larger of it and 3 residual sds. Review link models over 1000 seeds × 600 samples: none over (worst 0.78). The docs now call the figure a high-confidence bound and list what it rests on and what is not covered.
- Finding 2 (major): a 3 ppm rate-wander term in the bound (covers any rate wander within that band exactly; anchored at the weighted median of the prediction instant and the samples, so an extrapolated burst does not blow it up: main's ksk-6kxy `uplink_slowing_after_enable_still_homes` caught the first form), a break test on the window's residuals (newest 3/6/12/24 samples against the older samples' line, 5 standard errors, at least half the per-sample floor) that restarts the fit from the samples after the break (at least 16), and a per-sample consistency check that halves the window. Steps of 2, 5 and 20 ppm on a narrow symmetric link and on the frame link: covered at every check; real error on the narrow link 5 / 8 / 13 µs (old rule 3.6 / 7.4 / 27). Not covered: 20 ppm on a narrow heavy-tailed link for about 0.6 s (up to 1.7×), the same with the link turning noisy at once (4.7×, was 56×), 100 ppm and more for about a second.
- Finding 4: fewer than 10 samples count each with half its round trip (a bound whatever the split).
- Finding 5: the 1 ms dither span assumption written down (sample_dither, host-architecture.md); no detection, no wider dither.
- Finding 6: a link turning noisy is seen in 0.4 to 0.9 s (was 11.4 s; the break test's clip is at least its scatter floor, so a simulator link whose quiet samples are all alike is caught too); the eddy and sensorless refusal tests are back to noise only and 10 s (the sensorless one at 3 ms of jitter: at 400 µs or 1 ms the fastest of a noisy window can legitimately pin the model under its 100 µs limit).
- Note 7: the trigger keepalives and the stop relay run on hub threads, never under the machine lock; the background sample's 0 to 1 ms sleep under the lock delays neither (only the homing/probing loop's next service pass).
- Note 8: the trace replay asserts its truth line against the samples under 250 µs (within 125 µs whatever the asymmetry); the stale `WINDOW` figure is labelled.
- Trident trace replays after the 50th sample: 266 µs (Manta), 326 µs (EBB36), worst error/figure 0.54 / 0.35.
- hwtest renumbered 276 -> 278 -> 280 (firmware retraction took 276, adaptive bed mesh 278 and 279).
- Goldens re-recorded again (stream digests only; trapezoids and the mixed action log unchanged). The restarted-model test now asserts relative spacing (8 samples are hard-bounded).
