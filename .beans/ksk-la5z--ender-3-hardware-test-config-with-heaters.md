---
# ksk-la5z
title: Ender 3 hardware-test config with heaters
status: completed
type: task
priority: normal
created_at: 2026-12-02T20:41:50Z
updated_at: 2026-12-02T20:44:41Z
---

Child work of ksk-ps5w (its type cannot be a parent). configs/printers/ender3-heat-hwtest.kdl: the wired Ender 3 of ender3-hwtest.kdl with heaters (hotend, bed), FAN0 bound to the hotend, conservative first-run limits. Used by hardware tests 51-61 and 63.

## Summary of Changes

- `configs/printers/ender3-heat-hwtest.kdl`: a layer (`include "ender3-hwtest.kdl"`) that removes the two `temperature-sensor`s and adds `heater "hotend"` (HE0/TH0, max-temp 275, max-target 220) and `heater "bed"` (HB/THB, max-temp 120, max-target 70), bang-bang, `min-extrude-temp 170`; FAN0 bound to the hotend (`on-above 50`), FAN2 plain. No `heat-without-watchdog`; header gives the order tests 45, 20/61, 52, ksk-ok0v.
- Test `crates/kiseki-gcode/tests/ender3_heat_hwtest.rs`, config list in `kiseki-config` search test, AGENTS.md print loop, hardware-test-queue thermal intro, user guide config table.
- Not run on hardware.
