---
# ksk-7q8d
title: Six tests fail on main after the Trident X homing change (5221d4b0)
status: completed
type: bug
priority: normal
created_at: 2026-12-08T20:54:34Z
updated_at: 2026-12-08T21:08:15Z
---

cargo test-quick on main 06cbd86f: 6 failures, 5 in kiseki-machine sensorless/stall_tune tests, 1 in kiseki-gcode. They derive scenarios from configs/printers/trident-manta-ebb36.kdl, changed in 5221d4b0 (X homes toward min; at first blamed on 37c7e5a6, the Z change before it). Found by the ksk-dobv implementer and reviewer, both confirmed on main.

## Todo
- [x] identify the 6 tests and why each fails
- [x] fix the tests (or the config if the config is wrong), keeping the config's intent
- [x] everyday checks green

## Summary of Changes

The cause was not 37c7e5a6 (Z) but 5221d4b0: the Trident config now homes X toward min (toolhead 1), and the tests expected max. The config is correct and unchanged.

Tests now derive X's homing direction and the retracted position from the loaded config. `a_stall_never_detected_ends_at_the_travel_bound_and_restores`, which still passed but no longer bounded anything toward min, now checks travel toward the homing end. Docs naming the declared toolhead now say toolhead 1 (`trident-ebb36-7572`).
