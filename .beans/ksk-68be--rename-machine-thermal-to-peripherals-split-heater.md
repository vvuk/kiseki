---
# ksk-68be
title: Rename machine Thermal to Peripherals; split heaters into heater.rs
status: completed
type: task
priority: normal
created_at: 2026-12-05T02:38:19Z
updated_at: 2026-12-05T02:43:11Z
---

User request 2026-12-04. Pure refactor of crates/kiseki-machine, no behaviour or wire change.

- crates/kiseki-machine/src/thermal.rs -> peripherals.rs; struct Thermal -> Peripherals (it also holds fans, sensors, leds, neopixels, warnings, health, clock, motor_on, off_gen). Field and local names (g.thermal etc.) follow.
- Heater-specific items move to a new heater.rs: HeaterRt and its impls, HeaterStatus, HoldStats, HeaterRun, HOLD, DEFAULT_LEAD_S, HOLD_SETTLED, and heater-only helpers (control, runaway monitoring; calibration and the range wait stay in machine.rs, see the summary). Peripherals keeps the per-report loop and calls into heater code.
- Crate-root re-exports keep the same public names (kiseki_machine::HeaterStatus etc.); the pub module path kiseki_machine::thermal goes away (no external users).
- Docs that name the file or struct updated (docs/dev/07-thermal.md, docs/thermal.md, others found by grep).


## Summary of Changes

- `crates/kiseki-machine/src/thermal.rs` -> `peripherals.rs`, `struct Thermal` -> `Peripherals`, `pub mod peripherals`; the `Inner` field, the queue context field and locals `thermal` -> `peripherals` across the crate (error variant `MachineError::Thermal` and runtime message texts unchanged).
- New `heater.rs` (`pub mod heater`): `HOLD`, `DEFAULT_LEAD_S`, `HOLD_SETTLED`, `REARM_GRACE`, `HeaterStatus`, `HoldStats`, `HeaterRun`, `HeaterRt` with its hold/window methods, `device_config`, and code extracted unchanged into `HeaterRt` methods: `connect` (config check, device config, controller and monitor), `on_report` (the per-report heater step of the loop), `clear_target` (all-off reset), `rearm`, `check_target`, `set_target`, `status`. `Peripherals` keeps connect, the report loop (heater, LED, neopixel, sensor, fan sends in the same order), fans, sensors, LEDs, all-off, warnings, health, clock, motor_on, off_gen, and its by-index wrappers.
- Crate-root re-exports unchanged (`HeaterStatus`, `HeaterRun`, `HoldStats` from `heater`; `FanStatus`, `LedStatus`, `SensorStatus` from `peripherals`). No user of `kiseki_machine::thermal` outside the crate.
- Docs: thermal.md, dev/07-thermal.md, protocol.md, std-heater-macros-proposal.md name the new files and types.
- Calibration, waits and manual drive stay in `machine.rs` (they are `Machine` methods under the lock, not part of the old module).
