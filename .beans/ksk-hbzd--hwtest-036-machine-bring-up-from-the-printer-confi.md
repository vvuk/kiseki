---
# ksk-hbzd
title: "hwtest 036: Machine bring-up from the printer config"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-hrmo
    - ksk-thgt
    - ksk-9ht0
    - ksk-6zxa
    - ksk-spdj
    - ksk-g553
    - ksk-c7lu
    - ksk-lx7m
---

Hardware test 36 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 36" or "#36" mean this bean).

Implementation: blt-a9bu

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** bring-up from `configs/printers/ender3-hwtest.kdl` (no heaters, no Z endstop): `machine configured (motors released)`; clock at the first status -145.1 ppm, uncertainty 290.9 us (outside the expected +-100 ppm / 250 us; settled to -15 ppm / 84 us with the background service). `endstops`: both open read `low -> open`, pressed `high -> TRIGGERED` for X and Y: `trigger="high"` is right. PASSED (clock first-sample note: ksk-l02j).

- [ ] **Closes:** blt-a9bu (hardware check).
- **Needs:** tests 1-3 and 26-30 passed. Motor supply on, motors
  connected, endstops connected. Edit `configs/printers/ender3-skr-mini.kdl`:
  `path=` = `$DEV`; check `run-current` against the motors' rating.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl config     # summary, no errors
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "status"
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "endstops"   # all switches open
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "sleep 5; endstops"   # hold X pressed, then Y, then Z
  ```

- **Expected:** `machine configured (motors released)`; status shows the
  device's clock within about +-100 ppm and an uncertainty below 250 us
  that stays there (the background service samples every 100 ms; the
  `background clock samples` count grows). `endstops` prints each switch
  `open` when open and `TRIGGERED` while pressed; if it is the other way
  round, flip that stepper's `trigger=` in the config **before any
  homing** (`trigger` VERIFY lines). This is the polarity check the
  homing tests rely on. With firmware built from an
  edited board file (or the EBB36's), bring-up fails with the
  `BoardMismatch` message naming the board file and asking to reflash;
  with the USB cable unplugged it fails with `does not answer` within
  about 1 s.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
