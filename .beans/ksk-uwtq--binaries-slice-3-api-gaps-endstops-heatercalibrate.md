---
# ksk-uwtq
title: 'Binaries slice 3: API gaps (endstops, heater.calibrate, probe.at, mesh.get, sensors, leds, SET_FAN)'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T19:17:13Z
parent: ksk-jlr9
blocked_by:
    - ksk-i0jg
---

docs/binaries-proposal.md sections 4, 5, slice 3.

## Summary of Changes

Binaries slice 3 (simulator only; hardware test 252, ksk-xkyc):
- kiseki-api: `machine.endstops`, `heater.calibrate {heater,target,fan?}`, `probe.at {x,y}` (queued), `mesh.get` (read); result types; `StateDoc.sensors[]`, `StateDoc.leds[]` (led and neopixel); `Event.progress` (z-tilt, bed-mesh, heater-calibrate). 30 methods. Fixture regenerated, web types in step.
- kiseki-printer: the methods on the command thread / intake, progress events, state arrays; `convert.rs` texts as the standalone prompt.
- kiseki-machine: `Status` carries sensors, LEDs, neopixels, mesh; `calibrate_heater_with` (phase progress, stop check); the calibration now ends on the abort flag (heater off, no fault).
- kiseki-gcode: `SET_FAN FAN= SPEED=`; `Interpreter::progress` sink.
- Tests: `crates/kiseki-printer/tests/gaps.rs` (6, virtual time, incl. abort/estop/shutdown mid-calibration with the heater off), `set_fan_parses`.
- Docs: binaries-proposal section 17, daemon-proposal API table, user guide pages 07 and 09, decisions rows (PROPOSED/impl), AGENTS.md status. Slice 1 and 2 PROPOSED rows flipped to DECIDED 2026-12-03 (G4 / ksk-gkco stays open).
