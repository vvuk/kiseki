---
# ksk-u7ed
title: "hwtest 038: Jog every axis: direction and steps per mm"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-ieln
    - ksk-hs6h
    - ksk-ful0
---

Hardware test 38 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 38" or "#38" mean this bean).

Implementation: blt-65qw

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** NOTE: this entry is WRONG where it says the machine refuses moves before homing because of limits: the machine has no knowledge of limits before homing; it refuses unhomed moves (`NotHomed`) and has no way to set an axis position without homing (bean ksk-z3v9). Directions were found with low-level moves instead (#31). Not run as written; Z is not moved in this setup (belted Z, eddy probe homing).

- [ ] **Closes:** blt-65qw (hardware check).
- **Needs:** test 37. Put the axes mid-travel by hand first (motors
  released). The machine refuses moves before homing, so this test homes
  first; if homing (test 39) is not ready, use `move` of test 31 instead.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "home; move X100 F3000; move X150; move Y100; move Y150; move Z20 F300; move Z10; position"
  ```

- **Expected:** X moves right (+), Y moves the bed so the nozzle goes
  toward the back (+), Z goes up (+); a ruler shows 50.0 mm for each 50 mm
  X/Y move and 10.0 mm for the Z move (within 0.2 mm). If an axis moves the
  wrong way, flip its `invert-direction`; if the distance is off by a
  factor, fix `rotation-distance`/`microsteps`. `position` prints the
  same microsteps the moves targeted.
