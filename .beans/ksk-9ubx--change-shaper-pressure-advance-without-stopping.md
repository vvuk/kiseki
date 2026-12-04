---
# ksk-9ubx
title: Change shaper / pressure advance without stopping
status: completed
type: task
priority: normal
created_at: 2026-11-30T21:16:44Z
updated_at: 2026-12-04T05:38:34Z
parent: ksk-ppoi
---

ksk-flk6: SET_INPUT_SHAPER, SET_PRESSURE_ADVANCE and M900 wait for queued motion to end, so a slicer that changes advance per feature stops the toolhead each time. A change inside a run needs a blend of two impulse sets (position-continuous) at a move boundary.

## Todo

- [x] Pressure advance change at a move boundary inside a run (per-move tag, advance epochs in the stage)
- [x] Junction limit at the boundary so the extruder stays within its speed limit
- [x] Simulator tests (no stop, continuity and exact end, limits, still-waiting cases)
- [x] Docs: host-architecture "Settings", config.md, user G-code page, gcode crate table, status
- [x] hwtest 257 (ksk-g33p)
- [x] Shaper change without a stop: not built, parked as ksk-dnb0

Hardware: hwtest 257 (ksk-g33p, todo).

## Summary of Changes

Pressure advance (`SET_PRESSURE_ADVANCE`, `M900 K`) now changes inside a run without a stop; the input shaper still waits (ksk-dnb0).

- `MoveSpec::advance`: every move is tagged at queue time with the advance in force (`QueueState::advance`), so a change applies to the moves queued after it, in order; the committed prefix is untouched.
- `shaping::Stage`: advance *epochs*. The advanced filament is split at the first piece of each move with a different tag; each part is shaped with its own impulse set centred at the run's common delay `D`; the sum is position-continuous and ends on the plan. The stage is now set up at the run's first commit from the first move's tag.
- `Shaping::live_change`: the setter changes at once when only the advance changes, a stage runs, and the new half window fits `D`; otherwise it waits as before. Same value: nothing; bad value: refused at once.
- `Inner::advance_change_cap` + `QueueState::advance_change`: the junction into the first move after a change (any kind) gets an entry limit so the extruder speed stays within `e_lim` across the transition and its speed step at the boundary within `instantaneous-velocity`; when no junction speed holds `e_lim` the change waits for the queue instead; several changes before one move are limited from the last queued setting to the newest (bound in docs/host-architecture.md "Settings"). Cost on the Ender fixture at 150 mm/s: K 0.03 -> 0.04 slows that junction to 122 mm/s, 0.03 -> 0.05 to 61 mm/s.
- Tests: `shaping::tests::advance_epochs_are_continuous_and_end_on_the_plan`, `crates/kiseki-machine/tests/advance_live.rs` (9 tests).
- Follow-ups: ksk-dnb0 (shaper), ksk-r18a (turning advance on from off / longer smooth time without a stop), ksk-jt2j (a pre-existing slow-down near the start of a straight run, shaper or not, seen on main too).
