---
# ksk-wvv1
title: 'Homing: make the slow second approach optional per axis'
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-11-27T08:05:33Z
---

User decision 2026-11-26: homing sequence accepted (pre-check, back off if pressed, fast approach, retract, slow approach, final retract) with the second approach optional per axis (single approach), e.g. for sensorless homing later. Config vocabulary + kiseki-machine homing + docs.


## Summary of Changes

`homing { second-approach #false }` (default #true): no retract/slow approach; the fast trigger tick is the reference, then the final retract; `second-speed` with `#false` is an error; `HomingConfig::second_speed: Option<f64>`; plan still validated whole before motion. Tests: config (single_approach_homing), machine tests/single_approach.rs. Docs: config.md, host-architecture.md.
