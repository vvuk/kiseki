---
# ksk-icy8
title: 'Printer config: free stepper names with explicit axis/role mapping in kinematics'
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-11-27T08:05:32Z
---

User decision 2026-11-26: steppers get any name; the kinematics node lists which steppers drive which role (e.g. corexy a/b belts, z motors). Replaces the current rule that steppers are named after axes (x, y, z, z1...). Endstop/limits/homing placement to follow from the mapping. Update kiseki-config, kiseki-machine, example printers, docs/config.md, docs/decisions.md.


## Summary of Changes

- Steppers have free names; `kinematics` maps roles to steppers: cartesian `x`/`y`/`z`, CoreXY `a`/`b`/`z`, several steppers per role. `kiseki_config::Role` with rows; CoreXY convention a = x + y, b = x - y (documented in words in config.md, tested on raw simulated steps with swapped ports and an inverted belt, tests/corexy_mapping.rs).
- Endstop (trigger input, pull, min duration) moved from `stepper` to `axis` (`AxisConfig::endstop`); a stepper `endstop` is refused with a hint. Per-motor Z endstops and DIAG inputs left as documented extension points (not built).
- Errors: unknown stepper in a role (did you mean), stepper mapped twice, missing role (with suggestion), role not of the kinematics, stepper driving no role, homing without endstop.
- Examples, tests (config, machine, motion, planner), docs/config.md migrated.
- Committed together with the host side of blt-hrs4 and with ksk-wvv1, ksk-5w78, ksk-56x5 (shared files).
