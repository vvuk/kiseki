---
# ksk-w4zz
title: 'Resonance slice 1a: macro-readable limits and shapers, job-scoped shaper restore'
status: completed
type: task
priority: normal
created_at: 2026-12-06T20:46:28Z
updated_at: 2026-12-06T22:15:52Z
parent: ksk-2xzs
---

Slice 1a of docs/resonance-measurement-proposal.md (route R1, section 2.3). Host support the tower macros need; lands before slice 1b.

- [x] macro names: printer.toolhead.velocity/.accel/.square_corner_velocity, printer.config.kinematics.max_velocity/.max_accel/.square_corner_velocity, printer.last_move.cruise, printer.shaper.x|y.type/.frequency/.damping (kiseki-gcode, kiseki-machine accessors)
- [x] job-scoped shaper restore per decision 9 (DECIDED (a), user, 2026-12-06): record at job start, restore on done/cancel/abort/fault (kiseki-gcode job.rs)
- [x] Machine::restore_shaping(saved): direct set when the queue is idle and empty in any state (Faulted included), else wait for rest; not through begin_drain
- [x] tests: cancelled, aborted and faulted job restore the previous shapers
- [x] docs/user/12-macros.md 'Printer state' table


## Summary of Changes

- `kiseki-machine`: `Shapers`, `Machine::shapers`, `Machine::restore_shaping` (X/Y shapers replaced at once under both locks when nothing is queued or running, any state, Faulted included, no motion, no state change, no stop taken; else flush and wait in 100 ms looks until drain, stop or fault empties the queue); `Machine::last_queued_move` (move count, cruise speed limit of the last queued move) with a `moves_queued` counter in the queue state.
- `kiseki-config`: macro names `printer.toolhead.*`, `printer.last_move.cruise`, `printer.shaper.<x|y>.<type|frequency|damping>`, `printer.config.kinematics.*` (constants).
- `kiseki-gcode`: the names read in the macro state; `Interpreter::moves_before_job` scopes `last_move.cruise` to the job; `Job::run` records the shapers at its start and restores them at its single end point (every end path).
- Tests: `kiseki-gcode/tests/job_shaper_restore.rs` (9), `kiseki-machine/tests/shaping.rs` `restore_shaping_*` (3).
- Docs: decision 9 recorded (proposal, `docs/decisions.md`), proposal 2.5 "As built", `docs/host-architecture.md`, `docs/user/12-macros.md`, `07-supported-gcode.md`, `05-printer-configuration.md`, `docs/dev/12-status.md`; handoff `docs/handoff/ksk-w4zz.md`.
- Deferred: ksk-btil (pressure advance job-scoped? draft, needs a user decision). No hwtest (host logic, simulator-tested).
