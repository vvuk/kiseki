---
# ksk-hs6h
title: "hwtest 039: Endstop homing from the config"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
blocked_by:
    - ksk-ieln
---

Hardware test 39 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 39" or "#39" mean this bean).

Implementation: blt-65qw

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` for `ender3-skr-mini-eddy.kdl`, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` for `ender3-skr-mini-test-fixture.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** `home x`, `home y` once each (10 mm/s, second 2 mm/s, retract 5): `reference shift +0.30 / -0.025 mm, overshoot 0, stop latency 0.00 ms`, end X 5 / Y 5; correct direction, smooth. PASSED once; the 5-repeat repeatability not done; Z not homed.

- [ ] **Closes:** blt-65qw (homing on hardware).
- **Needs:** test 37, endstops wired, the DIAG jumpers removed (the config
  says `jumper "X-DIAG" off` and so on).
- **Do:**

  ```sh
  kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl &   # the daemon (terminal 1)
  kiseki-cli endstops                                     # every switch reads open (test 36)
  kiseki-cli enable
  kiseki-cli home x; kiseki-cli home y; kiseki-cli home z; kiseki-cli gcode M114
  ```

  Repeat each axis 5 times from different starting points (`kiseki-cli
  disable`, move the axis by hand, `kiseki-cli enable`, `kiseki-cli home
  x`). Stop the daemon (Ctrl-C) at the end.
- **Expected:** each axis approaches fast, backs off 5 mm (Z 2 mm),
  approaches slowly, and ends 5 mm (Z 2 mm) from the endstop. The reported
  reference shift of repeated homings agrees within one microstep
  (0.0125 mm X/Y, 0.0025 mm Z); overshoot 0 and stop latency 0 (local
  trigger). Starting with the switch pressed: one back-off, then normal
  homing. The active level of the Ender's switches on this board is not
  confirmed (`trigger="high"` in the example is UNVERIFIED): if homing
  reports `stays triggered` with the switch open, the level is inverted;
  change `trigger=` and repeat. There is no endstop query command yet, so
  this is the check. Record the right level in the example config.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
