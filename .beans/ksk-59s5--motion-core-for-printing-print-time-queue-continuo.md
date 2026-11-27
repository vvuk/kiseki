---
# ksk-59s5
title: 'Motion core for printing: print-time queue, continuous streams, lookahead, extruder, slicer G-code'
status: in-progress
type: feature
created_at: 2026-11-27T08:45:56Z
updated_at: 2026-11-27T08:45:56Z
parent: ksk-ppoi
---

Milestones (one commit each):
- [x] M1 planner queue + continuous streaming with stop-at-corners (junction 0) proven clean
- [x] M2 lookahead (junction deviation cornering, forward/backward passes, per-axis/motor limits)
- [x] M3 extruder axis (config, E in planner, M82/M83, G92, cold-extrusion guard hook) + G-code
- [ ] M4 unknown-command policy, CLI stats, long-file runs, docs, shaping/PA proposal, hardware-test-queue entries
Covers blt-uofd and blt-03eq; feeds blt-8pad (proposal only).
