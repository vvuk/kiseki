---
# ksk-f7w0
title: "hwtest 062: First continuous multi-move run on real steppers"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-hbzd
    - ksk-ieln
    - ksk-u7ed
    - ksk-hs6h
---

Hardware test 62 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 62" or "#62" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` for `ender3-skr-mini-eddy.kdl`, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` for `ender3-skr-mini-test-fixture.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** a 40 mm XY square at F1200 from G-code lines fed into one `machine` session (`configs/printers/hwtest-xy-square.gcode`, no Z, no E): ends at X117 Y117, no fault, quiet, no skipping (user). Not the 200-move zig-zag; no analyser.

- [ ] **Closes:** continuous streaming (print-time queue) on hardware.
- **Needs:** tests 36-39 (homing, direction), the toolhead **off the bed**:
  home, then `G1 Z30` so nothing can touch; hand near the power switch.
- **Do:** start the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl`; from a second terminal
  `kiseki-cli enable`, `kiseki-cli batch configs/printers/square.gcode --stats`,
  then a file of 200 short moves (`G1 X..` zig-zag with 0.5 mm steps at
  F3000, generated like `configs/printers/test-print.gcode` without E words)
  with `kiseki-cli batch FILE --stats`, and `kiseki-cli status` afterwards.
- **Expected:** no pause between moves (one run), no fault, `status`
  Ready, position equal to the last target; the `--stats` motion line reports
  1 run and 0 stops for collinear moves. Listen for stalls at the zig-zag
  corners (5 mm/s square-corner speed). Measure, if a logic analyser is at
  hand, the STEP gap at a junction: none. Repeat with the daemon's `--no-rt` off/on and
  report any `QueueUnderrun` (host too slow: the device queue holds only a
  few ms of short moves).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
