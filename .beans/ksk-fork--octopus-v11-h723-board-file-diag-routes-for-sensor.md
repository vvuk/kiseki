---
# ksk-fork
title: 'Octopus V1.1 H723 board file: DIAG routes for sensorless homing'
status: todo
type: task
created_at: 2026-12-07T00:10:14Z
updated_at: 2026-12-07T00:10:14Z
---

configs/boards/btt-octopus-v1.1-h723.board.kdl has no `diag` route (the Manta M8P V2.0 file has 20), so no Octopus config can name a stall stepper: neither sensorless homing nor `STALLGUARD_TUNE` works on the Octopus, although ksk-mted (sensorless homing through the Octopus DIAG jumpers) is completed. Found in the review of ksk-jl3z.

Add the stall-input routes: for each driver socket, the M*-DIAG jumper and the endstop input it connects the module's DIAG pin to, in the same form as the Manta file, then an Octopus test in crates/kiseki-machine/tests/stall_tune.rs (and sensorless homing) on a config that uses them.

Needs the Octopus V1.1 schematic: only the Octopus Pro schematic is in ~/proj/kiseki-docs/. Get the V1.1 one (document, revision) first; do not take the routes from the Pro or from another firmware's files.

- [ ] Octopus V1.1 schematic in ~/proj/kiseki-docs/ (cite document, revision, page)
- [ ] diag routes in the board file
- [ ] a sensorless and a STALLGUARD_TUNE test on an Octopus config
- [ ] docs/tmc2209.md "Not done" line removed
