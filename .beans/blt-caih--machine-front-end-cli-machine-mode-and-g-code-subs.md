---
# blt-caih
title: 'Machine front end: CLI machine mode and G-code subset'
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:09Z
updated_at: 2026-11-27T02:33:58Z
parent: blt-qxvy
---

bullet-cli --config FILE [--sim] machine commands; bullet-gcode thin G0/G1/G28/G90/G91/M17/M18/M84/M114/G4 reader.
- [x] bullet-gcode
- [x] CLI
- [x] tests

## Summary of Changes
crates/bullet-gcode (G0/G1 XYZ F, G4, G28, G90/G91, M17, M18/M84, M114, M999; comments, N, checksum skipped; errors with line numbers); bullet-cli --config FILE [--boards DIR] [--sim [--pty] [--sim-start X,Y,Z] [--sim-scale S]] config|machine [CMDS]|gcode FILE (crates/bullet-cli/src/machine_cmd.rs); printers/square.gcode; tests/gcode.rs on the sim.
