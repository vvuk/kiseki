---
# ksk-3wzc
title: 'G-code slice: dispatch three heater builtins in console and jobs'
status: completed
type: task
priority: normal
created_at: 2026-12-04T22:28:14Z
updated_at: 2026-12-04T23:03:16Z
parent: ksk-enc8
blocked_by:
    - ksk-sm2s
---

Slice 2: reserve names, validate typed arguments, dispatch the machine operations, enforce injection and stop rules, and test both source forms.


## Summary of Changes

- `kiseki-gcode`: `Command::{NamedHeater, TemperatureWait, TurnOffHeaters}`;
  `SET_HEATER_TEMPERATURE`, `TEMPERATURE_WAIT`, `TURN_OFF_HEATERS` in
  `parse_call` (one checker, `heater_params`, for console/file lines and
  typed macro yields) and in `kiseki_config::macros::BUILTIN_COMMANDS`.
- Interpreter: named set as M104 (`queue_temperature`), all-off immediate
  (`turn_off_heaters`), range wait polled with the fixed 30-minute deadline,
  `macro_check` and the machine abort checked inside the wait (abort or stop:
  every heater off, error, no fault; the poll consumes the flag and the
  queue stop; an abort that failed the wait's begin is handled the same way;
  the check is skipped while the machine flag is raised so the text reads
  `aborted`).
- Job runner: the wait intercepted in `Runner::exec` (file lines and macro
  yields), cancel/console/pause first, deadline-aware pause (expires while
  paused, not renewed on resume), `JobStatus.waiting` = `sensor <n>` /
  `heater <n>` shown as `(waiting for ...)`, cleared on every exit.
- Injected console lines: named set at once with the M104 extrusion refusal;
  all-off refused while printing if the extruder heater has a minimum, at
  once when paused; injected range wait refused; same for console macro
  yields. daemon-proposal §16 table extended.
- Tests: lib parser tests, tests/macros.rs (typed dispatch, stop inside the
  wait), tests/job.rs (status, pause deadline [slow list], cancel, abort in
  drain and wait), tests/job_console.rs (guards, macro yields),
  kiseki-config names_and_calls. Proposal "As built" slice 2.
- Fix round: `Job::run` clears the abort flag after its cleanup
  (`clear_abort_after_command`), so an aborted job leaves nothing for the
  next command; regression tests for the stale abort, the stale queue stop
  after a drain abort, the abort before an interpreter wait, the
  check-and-abort text; the drain test asserts Ready/idle/no flag.
