---
# ksk-6x8w
title: 'SET_VELOCITY_LIMIT: toolhead velocity/accel overrides from G-code'
status: in-progress
type: task
priority: normal
created_at: 2026-12-03T07:20:17Z
updated_at: 2026-12-03T07:20:32Z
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
- [ ] Everyday checks green
