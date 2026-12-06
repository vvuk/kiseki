---
# ksk-w4zz
title: 'Resonance slice 1a: macro-readable limits and shapers, job-scoped shaper restore'
status: todo
type: task
created_at: 2026-12-06T20:46:28Z
updated_at: 2026-12-06T20:46:28Z
parent: ksk-2xzs
---

Slice 1a of docs/resonance-measurement-proposal.md (route R1, section 2.3). Host support the tower macros need; lands before slice 1b.

- [ ] macro names: printer.toolhead.velocity/.accel/.square_corner_velocity, printer.config.kinematics.max_velocity/.max_accel/.square_corner_velocity, printer.last_move.cruise, printer.shaper.x|y.type/.frequency/.damping (kiseki-gcode, kiseki-machine accessors)
- [ ] job-scoped shaper restore per decision 9 (OPEN, recommended (a)): record at job start, restore on done/cancel/abort/fault (kiseki-gcode job.rs)
- [ ] Machine::restore_shaping(saved): direct set when the queue is idle and empty in any state (Faulted included), else wait for rest; not through begin_drain
- [ ] tests: cancelled, aborted and faulted job restore the previous shapers
- [ ] docs/user/12-macros.md 'Printer state' table

Waits for the user's answer to decision 9.
