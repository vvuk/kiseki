---
# ksk-23tv
title: 'Trident: clock model uncertainty 0.65-1.1 ms on bigfoot (Manta USB, EBB36 CAN), enable refused (limit 350 µs)'
status: todo
type: bug
created_at: 2026-12-06T18:06:16Z
updated_at: 2026-12-06T18:06:16Z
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
- [ ] Decide: fix the host side (filtering, the RT priority, moving the USB path), the estimator, or the per-device `max-clock-uncertainty-us` for this printer (user decision: it is a safety limit)
- [ ] Fix the estimator (below) and its sampling phase
- [ ] Re-run hwtests 137/138/275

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
