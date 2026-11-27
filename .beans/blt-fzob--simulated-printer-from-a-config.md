---
# blt-fzob
title: Simulated printer from a config
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:09Z
updated_at: 2026-11-27T02:33:58Z
parent: blt-qxvy
---

bullet-sim takes resources from the board file; sim printer wiring endstops through kinematics; per-device drift and delay; --sim / --pty.
- [x] sim resources from board
- [x] sim printer
- [x] tests

## Summary of Changes
bullet-sim: SimResources (motors with TMC2209 bus/address or none, inputs, pins, board hash; from_board), device core instantiated for 1..8 motors, SimOutputs vectors, InputSource::Custom, SimClock::instant_of/true_rate ground truth, SimTmcBus per-motor bus. bullet-machine::sim::SimPrinter: one sim device per config device with the config's link kind, drift and delay per device, in memory or on ptys, endstops following the physical toolhead through the kinematics, trigger ground truth.
