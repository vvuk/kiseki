---
# ksk-6x8w
title: 'SET_VELOCITY_LIMIT: toolhead velocity/accel overrides from G-code'
status: completed
type: task
priority: normal
created_at: 2026-12-03T07:20:17Z
updated_at: 2026-12-03T21:21:38Z
parent: ksk-ppoi
---

OrcaSlicer in Klipper mode writes `SET_VELOCITY_LIMIT ACCEL=...` (and on some versions `ACCEL_TO_DECEL=` or `MINIMUM_CRUISE_RATIO=`) whenever per-feature accelerations differ. Today it is an unknown command and stops the job. Implement it in `kiseki-gcode` over a runtime limit override in `kiseki-machine`.

## Scope
- Parameters: `VELOCITY`, `ACCEL`, `SQUARE_CORNER_VELOCITY`; `MINIMUM_CRUISE_RATIO` and `ACCEL_TO_DECEL` accepted and ignored with one note per name (DECIDED 2026-12-02 by the user). Any other parameter is an error, as for the other extended commands. With no parameters: report the current limits.
- Takes effect at the planning point: applies to moves after the command, never to moves already queued (ksk-6ru1: the committed-prefix invariant needs limits of queued moves to stay as they were).
- Values are capped at the printer config's kinematics limits (`max-velocity`, `max-accel`, `square-corner-velocity`): the config is the hardware ceiling (DECIDED 2026-12-02 by the user: cap with one note, not an error). Per-axis and extruder limits are unchanged and still apply.
- Shaping and pressure-advance limit proofs (`docs/host-architecture.md` "Limits: the proofs") must still hold under a lowered toolhead accel; check every place that reads toolhead `max-accel` / `max-velocity` / square-corner velocity at plan time versus at bring-up.
- Lifetime (DECIDED 2026-12-02 by the user): overrides reset to the config values at the start and end of a print job and on reconnect/reload.
- Not on the daemon console allow-list during a print (it changes motion).

## Todo
- [x] Runtime limit override in the machine layer, applied at the planning point
- [x] `SET_VELOCITY_LIMIT` parsing and execution in `kiseki-gcode`, tests (parse, cap, ordering vs queued moves, reset at job boundaries)
- [x] Simulator end-to-end test: an Orca-style file with alternating ACCEL values runs to completion and the planned moves respect each value
- [x] Docs: user guide supported G-code page, `docs/host-architecture.md`, `docs/decisions.md` rows (DECIDED items), the OrcaSlicer setup note
- [x] Everyday checks green (landing gate on the rebased result)

## Fix round (review of 107010db)
- Finding 1: `Machine::move_to` with a bed mesh now plans with `ToolheadLimits::of_config` (`queue_move_with`; `move_spec` and `compensated_specs` take the limits explicitly); G-code G0/G1 always go through `queue_move` and obey the override with or without a mesh. User decisions 2026-12-03 recorded as DECIDED. Tests: `gcode_moves_obey_the_override_with_and_without_a_mesh`, `internal_moves_keep_the_config_limits` (homing, mesh probing, `move_to` with and without a mesh; fails on the old code).
- Finding 2: `queued_moves_keep_their_limits` checks every committed move of three groups (config, lowered, raised back to the config) through a new test hook `Machine::take_captured_moves` (`QueueOptions::capture`, `CapturedMove`: queued limits and the committed profile), and that the groups ran in one run.
- Note 3: decisions row and user page say once per interpreter: once per job, once per console session; test `velocity_limit_on_the_console_resets_with_a_reconnect` (kiseki-printer `tests/devices.rs` after the rename on main; also covers the reconnect reset, which was verified by reading only).
- Note 4: confirmation only, nothing to do.

## Summary of Changes
- `SET_VELOCITY_LIMIT` in `kiseki-gcode` (`VELOCITY`, `ACCEL`, `SQUARE_CORNER_VELOCITY`; no parameters reports the current limits) over a runtime toolhead-limit override in `kiseki-machine`, applied at the planning point: moves already queued keep their limits.
- Values are capped at the printer config's kinematics limits with one note; OrcaSlicer's `MINIMUM_CRUISE_RATIO` and `ACCEL_TO_DECEL` are accepted and ignored with one note per name (once per interpreter); any other parameter is an error.
- The override resets to the config values at the start and end of a print job and on reconnect/reload.
- G-code G0/G1 obey the override with and without a bed mesh; internal moves (homing, probing, mesh probing, `Machine::move_to`) keep the config limits.
- Tests: parsing, capping, ordering against queued moves (every committed move checked through a capture hook), job-boundary and reconnect resets, an Orca-style simulator file with alternating ACCEL values.
- Docs: user guide supported G-code page, `docs/host-architecture.md`, `docs/decisions.md` rows, the OrcaSlicer setup note.
