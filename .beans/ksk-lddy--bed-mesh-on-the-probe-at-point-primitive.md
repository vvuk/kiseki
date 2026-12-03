---
# ksk-lddy
title: Bed mesh on the probe-at-point primitive
status: completed
type: feature
priority: normal
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-12-02T12:00:00Z
---

Reuse Machine::probe_point / Inner::probe_point (crates/kiseki-machine/src/ztilt.rs: switch probe, homing-style trigger-time reference, samples with spread check, lift-and-travel, failure paths) for bed meshing (ksk-3is6). Needs: its own settings (the probe settings now live in `z-tilt`: lift, speeds, samples, tolerances; split them into a probe-level node shared by both), a grid, mesh storage and application in the planner. Found by ksk-o3tw.

## Progress (2026-11-28, builder)

- [x] `probing` node shared by Z tilt and the mesh (settings moved out of `z-tilt`)
- [x] `bed-mesh` config with reachability, fade, lift and eddy-range checks
- [x] Measurement: switch probe (probe-at-point, depth max-range), eddy probe (static readings)
- [x] Bilinear mesh, zero at the nozzle's homing point, stats, dump
- [x] Z compensation in `queue_move` / `move_to` with bounded subdivision and fade; logical position reports
- [x] Lifetime: discarded on Z homing, suspended while unhomed
- [x] G-code BED_MESH_CALIBRATE / G29 / BED_MESH_CLEAR; CLI `mesh calibrate|clear|show`
- [x] Simulated bed surface; tests (machine, G-code, config)
- [x] Docs, decisions, hardware tests 145-147; follow-up beans ksk-j7ql (save/load), ksk-213c (adaptive), ksk-ce84 (visualisation); ksk-3is6 updated (rapid scan)
- [x] Independent review and fix round (fix round: hardware tests 145-147 guarded first use, REPL mesh readout, clamped-strip curvature bound, physical zero tests, Z velocity step cap at junctions, logical Z kept on apply, below-min check)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 145 (ksk-dbrm, todo)
- hwtest 146 (ksk-0ctp, todo)
- hwtest 147 (ksk-xrjb, todo)
