---
# ksk-flk6
title: Pressure advance and input shaping on the host (simulator)
status: completed
type: feature
priority: normal
created_at: 2026-11-30T21:04:48Z
updated_at: 2026-11-30T21:21:52Z
---

Build both per docs/motion-shaping-proposal.md as a host trajectory-transform stage between lookahead and segment generation; no wire or evaluator change. Covers ksk-jwq2 and ksk-l9rq.

- [x] Config: axis input-shaper, extruder pressure-advance
- [x] shaping.rs: shapers (ZV, MZV, ZVD), taps, transform stage, exact piecewise-quadratic emission
- [x] Queue integration: run start/end, stops, planner limits
- [x] Run-time setters and G-code commands
- [x] Tests: conservation, residual vibration, advance steady state, junction/retraction, limits, disabled bit-identical, sim print
- [x] Docs, decisions, hardware-test-queue, example config, follow-up beans
- [x] Full checks

## Summary of Changes

- `kiseki-config`: `input-shaper "<zv|mzv|zvd>" frequency= damping=` in `axis "x"`/`"y"`; `pressure-advance`, `pressure-advance-smooth-time` in `extruder`; range checks shared with the run-time setters; top-level spellings refused with a hint.
- `kiseki-machine/src/shaping.rs` (new, pure): shaper impulses derived from the zero-residual condition (Singer and Seering 1990), `residual`, `Shaping` settings, aligned `Taps` (one common delay), the `Stage` (history of committed pieces in five channels: x, y, z, plain E, advanced E) and `emit` (exact piecewise-quadratic intervals per motor through `MotorGen::add_with`).
- `queue.rs`: a run carries an optional stage; `commit_move` feeds it and emits up to the committed end, the final stop adds the tail; print-time actions shifted by the common delay; `QueueOptions::capture` test hook; `e_jump_scale`.
- `machine.rs`: planner limits for advance (move slowed, advance never clipped), 5 % step-rate margin for motors under two different shapers, `Machine::shaping`, `set_input_shaper`, `set_pressure_advance` (wait for the queue first).
- `kiseki-gcode`: `SET_INPUT_SHAPER`, `SET_PRESSURE_ADVANCE`, `M900 K`.
- No wire, evaluator or firmware change; `SCHEMA_HASH` and `PROTOCOL_VERSION` untouched. Off = the old path, bit-identical.
- Deviation from the 2026-11-27 decision (hybrid D): exact order-2 emission only, dense stretches reduced by the existing merge tolerance; cubic refit stays ksk-g79n. PROPOSED row in docs/decisions.md.
- Tests: `kiseki-machine/tests/shaping.rs` (8), `shaping.rs` unit tests (3), `kiseki-gcode` parse test and three print tests, `kiseki-config` test. `--sim print printers/test-print.gcode` with both on: 7:20 (cartesian, 7:15 off), 7:06 (CoreXY + CAN toolhead, 7:00 off), least queued motion 150 ms.
- Docs: host-architecture "Input shaping and pressure advance", config.md, motion-shaping-proposal status and differences, decisions, hardware-test-queue #176 to #178, user guide 5/6/7, dev guide 4/12, AGENTS.md, example comments in `printers/ender3-skr-mini.kdl`.
- Follow-ups: ksk-2xzs (resonance measurement), ksk-3f6m (advance tuning pattern), ksk-2ehi (EI shapers), ksk-9ubx (change without stopping), ksk-znog (CoreXY step-rate bound, corner floor), ksk-g79n (cubic refit, existing).
