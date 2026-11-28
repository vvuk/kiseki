---
# ksk-ce84
title: 'Bed mesh: visualisation'
status: todo
type: feature
created_at: 2026-11-28T18:23:43Z
updated_at: 2026-11-28T18:23:43Z
---

Follow-up of ksk-lddy. Show the measured mesh as a heat map / 3D surface (monitor or web UI) with its statistics; today only the text dump (`mesh show`, the G-code output of BED_MESH_CALIBRATE). Coordinate with the monitor work (ksk-5pdk; bean ksk-tcro where that agent tracks it, not present on this branch). Note for the monitor: the telemetry tap (`crates/kiseki-machine/src/telemetry.rs`) reports motor-frame positions, so its toolhead Z includes the mesh compensation; logical Z is `Inner::to_logical4` / `Machine::position()`.

Fix round of ksk-lddy (2026-11-28): telemetry still reports the
motor-frame toolhead and was deliberately left alone (the monitor work owns
crates/kiseki-telemetry and kiseki-monitor). When it switches to logical
positions, use `Machine::mesh_readout()` (logical Z, motor Z, mesh value
and fade at the toolhead) or `Inner::to_logical4`, and label any motor-frame
Z in the UI as such (docs/host-architecture.md, "Bed mesh").
