---
# ksk-fbkj
title: "hwtest 191: Z direction and rotation distance (needs the user)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 191 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 191" or "#191" mean this bean).

Implementation: ksk-xnrj

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` for `ender3-eddy-hwtest.kdl`, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`; they derive different options, so reflash when you switch (Common setup).

- [ ] **Closes:** the PLACEHOLDER `invert-direction` of stepper "stepper-z" (named "z" before ksk-xnrj) in
  `configs/printers/ender3-eddy-hwtest.kdl` and a check of the user-stated
  `rotation-distance 8` (Z is belted through a reduction gear; the
  2026-11-30 session never moved Z). **Precondition of every test that
  lifts Z blind** (95, 96, 98, 194) and of every probe millimetre bound
  (a rotation distance 4x off makes the 10 mm approach bound 40 mm).
- **Equipment:** the Ender 3, VM on, `configs/printers/ender3-hwtest.kdl`
  (loads as committed), a ruler, dial indicator or calipers on the
  carriage; the bed clear; a block that holds the carriage about 30 mm
  up.
- **Do:** one `kiseki-cli` invocation per move releases Z at its end,
  so: carriage on the block (Start), `enable`, then the low-level
  per-motor move used on 2026-11-30 (`kiseki-cli move`, as in tests 31
  and 187) on the Z motor: +1600 microsteps (one revolution at 16
  microsteps) and back, slowly (at most 2 mm/s), the hand under the
  carriage at every end of an invocation; measure the carriage travel.
  Repeat three times, then once with 5 revolutions. If the low-level
  tool cannot hold Z between invocations, do the direction part only
  (a short + move, watch which way), **fill `invert-direction` into
  `configs/printers/ender3-eddy-hwtest.kdl` from it first** (the file does not
  load until both PLACEHOLDERs are filled: put a provisional value in
  `offset x= y=` too, e.g. 0 0, nothing in this test uses it), and then
  do the distance part in the interactive session with that config
  (carriage resting on the 30 mm block, `enable`, `home x y`,
  `eddy-probe-calibrate start`, `zjog 1` first: it must go **up**; then
  `zjog 5` four times = 20 mm believed, measure). A wrong guess for
  `invert-direction` moves that first 1 mm jog down, harmless with the
  carriage 30 mm above the bed (the block is under it, not the bed).
  Replace the provisional `offset` with the measured one afterwards.
- **Expected:** 8 mm of carriage travel per revolution (user-stated;
  record the measured value, and if it differs, correct the config
  before anything else). The sign that lifts the nozzle away from the
  bed is "+": if +microsteps lowered it, `invert-direction` is the
  opposite of what the move used. Record it, fill it in, and note the
  motor sound and whether 0.58 A lifts the carriage without lost steps
  (raise `run-current` within `max-current` if not). End: carriage on the
  block.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** with `invert-direction #true` the calibration session's `eddy jog 1` moved the nozzle DOWN: the Z stepper is `invert-direction #false` (all Ender 3 configs corrected). Rotation distance: belt 40 through an 80:16 gear = 8 mm per motor revolution, user-stated; not measured with a ruler (user: the scale is fine). 0.58 A lifted and held the carriage.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
