---
# ksk-7q8d
title: Six tests fail on main after the Trident nozzle-probe config change (37c7e5a6)
status: todo
type: bug
created_at: 2026-12-08T20:54:34Z
updated_at: 2026-12-08T20:54:34Z
---

cargo test-quick on main 06cbd86f: 6 failures, 5 in kiseki-machine sensorless/stall_tune tests, 1 in kiseki-gcode. They derive scenarios from configs/printers/trident-manta-ebb36.kdl, changed in 37c7e5a6 (Z homing position -0.2, position-min -0.5; commit says tests that derive scenarios from this config follow). Found by the ksk-dobv implementer and reviewer, both confirmed on main.

## Todo
- [ ] identify the 6 tests and why each fails
- [ ] fix the tests (or the config if the config is wrong), keeping the config's intent
- [ ] everyday checks green
