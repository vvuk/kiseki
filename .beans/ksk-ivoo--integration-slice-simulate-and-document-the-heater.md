---
# ksk-ivoo
title: 'Integration slice: simulate and document the heater builtins'
status: completed
type: task
priority: normal
created_at: 2026-12-04T22:28:23Z
updated_at: 2026-12-04T23:30:54Z
parent: ksk-enc8
blocked_by:
    - ksk-3wzc
---

Slice 3: exercise the three public commands end to end in virtual-time console and job tests, then update the G-code guide and thermal/daemon documentation.

Hardware tests: ksk-x8ig (hwtest 259), ksk-7gi8 (hwtest 260), ksk-ypbb (hwtest 261).

## Summary of Changes

- `JobStatus.waiting` now holds display text set where the wait starts (`heating hotend` for M109/M190, `waiting for sensor chamber` / `waiting for heater bed` for `TEMPERATURE_WAIT`); `JobStatus::line`, the kiseki-api text summary, the CLI TUI and the web monitor/control pages print it verbatim. No prefix parsing remains (review nit 7). Wire shape unchanged, content changed; fixtures updated.
- End-to-end job tests (`kiseki-gcode/tests/job.rs`): the acceptance row's four-line job with a config test macro checking state before EOF cleanup; a cold standalone sensor crossing its range on a scheduled plant change.
- Daemon tests (`kiseki-printer/tests/macros.rs`, chamber fixture): idle console, job with injection and pause, cancel in wait and drain with `machine.abort` refused during a job, `machine.abort` during a console wait, machine fault during a job wait, `session.reconnect` and daemon shutdown during a console wait.
- Docs: user guide page 7 section "Named heaters, range waits, all off", page 9 console table, thermal.md, monitor.md, proposal status and "As built" slice 3, AGENTS.md index, 12-status.
- hwtest 259 to 261 under the thermal hwtest epic.
