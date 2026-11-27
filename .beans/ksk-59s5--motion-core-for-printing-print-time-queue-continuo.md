---
# ksk-59s5
title: 'Motion core for printing: print-time queue, continuous streams, lookahead, extruder, slicer G-code'
status: completed
type: feature
priority: normal
created_at: 2026-11-27T08:45:56Z
updated_at: 2026-11-27T18:21:58Z
parent: ksk-ppoi
---

Milestones (one commit each):
- [x] M1 planner queue + continuous streaming with stop-at-corners (junction 0) proven clean
- [x] M2 lookahead (junction deviation cornering, forward/backward passes, per-axis/motor limits)
- [x] M3 extruder axis (config, E in planner, M82/M83, G92, cold-extrusion guard hook) + G-code
- [x] M4 unknown-command policy, CLI stats, long-file runs, docs, shaping/PA proposal, hardware-test-queue entries
Covers blt-uofd and blt-03eq; feeds blt-8pad (proposal only).

## Summary of Changes

- Print-time queue (`kiseki-machine/src/queue.rs`): command thread queues moves, dwells, actions; motion thread plans a lookahead window, commits moves within a 250 ms horizon, streams one run per motor (rest to rest) under credit with fire-and-forget sends, asynchronous clock samples, adaptive wake; flush points (`wait_idle`/M400 via the print-time hook, homing, single moves); faults mid-queue halt all and drop the queue; refusals leave earlier motion to end at rest.
- Lookahead (`lookahead.rs`): junction-deviation cornering from `square-corner-velocity`, extruder speed step limit, backward/forward passes, asymmetric trapezoids, pieces.
- Segments (`trajectory.rs`): pieces sampled on each device's clock-model grid, anchored order-2 segments, 1-sample corner segments above 0.01 µstep, optional merge tolerance, decel-to-rest end.
- Extruder axis: config `extruder` node, E as fourth pose coordinate, extrude-only limits, cross-section check, cold-extrusion guard trait.
- G-code: E, G92, M82/M83, M220/M221, M400, queued G4, G21, unknown-command policy; CLI `--unknown`, `--stop-at-corners`, `--merge-tolerance`, motion statistics; `printers/small-print.gcode`, generated `printers/test-print.gcode`.
- Tests: tests/lookahead.rs (junction maths, property tests, sampled exactness), tests/continuous.rs, tests/extruder.rs (targets with E, cross-device skew, guard, refusal/abort/device loss, host stall vs underrun).
- Docs: motion.md, host-architecture.md (print-time queue, link budget), config.md, decisions.md (PROPOSED rows), motion-shaping-proposal.md, hardware-test-queue 51-53, development.md, AGENTS.md.
- Follow-ups: ksk-arnf, ksk-l9rq, ksk-jwq2, ksk-g79n, ksk-rnol, ksk-7t88, ksk-gbh4, ksk-gz2c, ksk-6ru1, ksk-sr7b.
