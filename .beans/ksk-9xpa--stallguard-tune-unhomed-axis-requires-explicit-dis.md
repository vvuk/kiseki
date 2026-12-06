---
# ksk-9xpa
title: 'STALLGUARD_TUNE: unhomed axis requires explicit DISTANCE'
status: completed
type: task
priority: normal
created_at: 2026-12-06T21:46:46Z
updated_at: 2026-12-06T21:52:48Z
---

Follow-up to ksk-udp4. User decision 2026-12-06: STALLGUARD_TUNE without DISTANCE on any unhomed axis is refused before anything moves; homed axis keeps the default; the Z-homes-to-max rule becomes a case of this.

## Summary of Changes

- `stall_tune_run` (crates/kiseki-machine/src/stall.rs): `STALLGUARD_TUNE` without `DISTANCE` on any unhomed axis is refused before anything moves or is written ("<axis> is not homed ... place the carriage by hand ... pass a short signed DISTANCE"); the old unhomed-Z-homing-to-max rule is folded into it. Homed axis: default unchanged (half the axis away from the homing end). Explicit DISTANCE on an unhomed axis: unchanged.
- Tests (crates/kiseki-machine/tests/stall_tune.rs): new `unhomed_x_needs_an_explicit_distance` (refused, nothing moved, no register written, Ready; with DISTANCE the reason changes); the Z-max test asserts the general message.
- Doc comments of `Machine::stall_tune` and `Command::StallGuardTune`; docs/tmc2209.md "Tuning the threshold", user guide 05 and 07; hwtest 281 (ksk-g8rl) gains step 0 (refusal without DISTANCE on unhomed X). docs/config.md does not mention the default: unchanged.
- Review fix: the G-code layer (crates/kiseki-gcode/src/lib.rs) cleared the G92 offset (and Z hop) of an unhomed axis after any `STALLGUARD_TUNE`, also a refused one; it now clears them only when the axis lost its homing or the command was not refused. `FORCE_MOVE` had the same fault and gets the same rule (its deliberate hop reset on a Z refusal is kept). Tests: gcode `refused_stallguard_tune_on_an_unhomed_axis_keeps_the_offset` (both commands); `unhomed_x_needs_an_explicit_distance` also covers homed, released with M84, bare command refused.
