---
# ksk-7a2b
title: "hwtest 097: Repeatability of Z homing"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 97 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 97" or "#97" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** probe Z homing accuracy.
- **Do:** one daemon session (Z session rule). Unhomed starts must be below
  the config's `home-max-approach` (10 mm, a first-run setting): home Z 5 times from unhomed starts of 3,
  5 and 8 mm (raise with `force-move z=<mm>`, which leaves Z
  unhomed), then 5 times with Z
  homed from 5, 10, 20 and 28 mm (`G1 Z..` in the console; `position-max` is 30; the
  homed path is bounded by the known-Z floor, not by 10 mm). After each,
  record Z and a dial indicator / feeler reading at the same XY. End
  with the carriage supported.
- **Expected:** spread of the homed Z (or of the indicator) within about
  ±0.01 mm across both kinds of start; report the numbers.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** by the probe's own reading only (no gauge): after each homing, at Z 4.000, the probe read 3.9440..3.9484 mm over 6 runs, then drifted over 40 runs from 3.937 to about 3.920 mm (scatter about +-3 um run to run; drift not explained) and stayed 3.917..3.924 mm over 20 runs at 5 mm/s. The reading is about 0.06 to 0.08 mm below the commanded 4 mm (not explained).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
