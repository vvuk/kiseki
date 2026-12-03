---
# ksk-3mr2
title: "hwtest 063: Extruder direction and steps per mm, cold, filament unloaded"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 63 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 63" or "#63" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** not done: filament loaded and the hotend cold (no heat in the session). With no heater configured the machine refuses every E move (cold-extrusion guard); the low-level `kiseki-cli move 3` bypasses it.

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** done hot (200 °C, guard on) instead of cold; the Bowden extruder was empty for the direction and turn-count part. `invert-direction #false`: `G1 E10 F120` and `G1 E30 F120` retracted (user); flipped to `#true` in `ender3-hwtest.kdl`: `G1 E30 F120` feeds. `G1 E100 F300`: just under 3 gear turns, 1/16 to 1/8 turn under (expected 2.99 at rotation distance 33.5). With filament loaded and marked, `G1 E100 F120`: exactly 100 mm between the marks (user): rotation distance 33.5 confirmed. The Ender 3 only; the EBB36 example is not covered.

- [ ] **Closes:** E direction and `rotation-distance` of both example
  printers.
- **Needs:** **filament fully unloaded** (pulled out of the extruder and
  hotend; nothing in the gears), hotend cold, so the cold-extrusion guard (170 °C) must be off:
  temporarily set `allow-cold-extrusion #true` in `extruder` and remove it
  afterwards. Do
  not do this with filament in a cold hotend: the extruder would grind it
  or jam the nozzle.
- **Do:** put a paint mark on the extruder gear or the motor shaft (or the
  knob of a direct-drive extruder); `machine "home; G1 Z30"`, then G-code
  `M83` and `G1 E10 F120`: watch the gear's direction. Then `G1 E100 F300`
  and count the motor's turns: expected `100 / rotation-distance` turns of
  the gear the config describes (the Ender 3 example: 2.9 gear turns; the
  EBB36 example: 17.5 motor turns, gear ratio included in rotation-distance).
- **Expected:** the gear turns in the feed direction (into the hotend) for
  positive E; turn count within a quarter turn. Wrong direction: flip
  `invert-direction`; wrong count: `rotation-distance x counted/expected`.
  Final steps/mm with filament (marked 120 mm above the extruder, extrude
  100 mm, measure the rest) with the hotend at 200 °C (`M109 S200` first,
  guard back on).

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
