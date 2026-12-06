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

- [ ] Measure per-sample round trips on bigfoot (Manta USB, can0) and find where the spread comes from (dwc2 split transactions, governor, scheduling, the estimator)
- [ ] Decide: fix the host side (filtering, the RT priority, moving the USB path), the estimator, or the per-device `max-clock-uncertainty-us` for this printer (user decision: it is a safety limit)
- [ ] Re-run hwtests 137/138/275
