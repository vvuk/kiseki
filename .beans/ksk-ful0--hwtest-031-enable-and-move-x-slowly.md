---
# ksk-ful0
title: "hwtest 031: Enable and move X slowly"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 31 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 31" or "#31" mean this bean).

Implementation: blt-2twi, blt-p0ew

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** X `move 0 400 2` / `move 0 -400 2`: bit-exact, final position 0.000, smooth and quiet (StealthChop), about 5 mm each way by eye (not measured). Positive microsteps (DIR active) move the head LEFT on this Ender (invert-direction #true for +X = right). Y the same: positive moves the bed to the BACK (invert-direction #true). Z was enabled first (belted Z needs holding). PASSED.

- [ ] **Closes:** blt-2twi ("Stream a move on the Ender 3; position check
  passes"), blt-p0ew (explicit enable), test 15.
- **Equipment:** X motor connected, 12/24 V supply, hand near the power
  switch; carriage in the middle of the X axis (the move is 1/4 to 1 turn).
- **Do:**

  ```sh
  $CLI --serial $DEV motor disable 0     # setup needs a released motor
  $CLI --serial $DEV driver setup 0 --current 0.6 --microsteps 16
  $CLI --serial $DEV move 0 800 2       # 800 microsteps = 50 full steps = 1/4 turn, 2 s
  $CLI --serial $DEV move 0 -800 2      # back
  $CLI --serial $DEV move 0 3200 4      # one turn (200-step motor), 4 s
  $CLI --serial $DEV driver status 0
  $CLI --serial $DEV motor disable 0
  ```

- **Expected:** each `move` prints `moved ~N microsteps ... (bit-exact)`; the
  carriage moves smoothly and quietly (StealthChop): with a GT2 20-tooth
  pulley (40 mm per turn; check the Ender 3's) 1/4 turn is 10 mm and one
  turn 40 mm, and comes back to the start after the second move; it
  holds torque between moves; `status ok` after; after `motor disable` the
  carriage can be pushed by hand. Record direction (positive microsteps =
  DIR active) for the printer config.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
