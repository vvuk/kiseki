---
# ksk-p9zv
title: "hwtest 096: Calibration run"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 96 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 96" or "#96" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the calibration procedure and fit (`eddy-probe-calibrate`).
- **Do:** one session (Z session rule: carriage lifted to 20 mm, ruler,
  first-run `max-descent` 25): home X Y, `eddy-probe-calibrate
  start`, `zjog 1` (must go up), bring the nozzle to the paper with
  guarded jogs of your choosing (`zjog -5` while far, then smaller),
  `eddy-probe-calibrate accept`. End with the carriage supported.
- **Expected:** fit RMS <= 0.05 mm (eddy-ng typically reports a few µm),
  monotonic, the generated `<printer>.eddy-probe.kdl` written next to the
  config; a reading after moving to Z 2 agrees with 2.0 within ±0.025 mm.
- **Also (backlash, fix round):** watch the sweep: one move up to 5.5 mm,
  then 0.1 mm steps **down** to the paper height, never below it. Then
  home Z and read the probe at Z 0.5, approached once from above and once
  from below: the difference is the screw's lash as the probe sees it
  (the calibration and homing both approach downward, so it should not
  enter the homed Z); report it.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** `eddy accept` through the daemon: 51 points 0.000..5.000 mm, 3141486..3165233 Hz, fit RMS 0.0025 mm (largest 0.0060 mm). Free air 3135.0 kHz is 6.5 kHz below `f_lo`, inside one span (23.7 kHz).

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
