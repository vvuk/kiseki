---
# ksk-gbpb
title: 'Print job runner: kiseki-cli print FILE with progress, pause, resume, cancel'
status: in-progress
type: feature
created_at: 2026-11-27T20:39:21Z
updated_at: 2026-11-27T20:39:21Z
parent: ksk-ppoi
---

User request 2026-11-27. First target: Ender 3 with SKR Mini E3 V3.0 over USB (extruder on the main board, no toolboard), config printers/ender3-skr-mini.kdl. A job runner in the host library plus a CLI front end: run a G-code file, report progress (file position, layer/Z if known, elapsed and estimated remaining time, temperatures, queue health), pause/resume/cancel cleanly, defined end state on completion, cancel and fault.

## Summary of Changes

- `kiseki_gcode::job`: `Job` (open/from_reader/from_text), `JobHandle` (pause/resume/cancel flags, status snapshot), `JobStatus` (read vs executed views via print-time markers, layer, Z, elapsed/paused, remaining estimate, heaters, waiting heater, queue health), `JobReport::exit_code`. Interruptible M109/M190 wait in the runner (`Interpreter::begin_wait` split out).
- `kiseki-machine`: `Machine::stop_motion` (requested clean stop: shortest stop along the path, rest dropped, Ready and homed), `Machine::queue_health`/`QueueHealth`, `MotionStats::buffered`, `Machine::halt` (signal: fault, heaters off, motors kept enabled).
- User decisions 2026-11-27 (ksk-vryv items 3, 4, 7): commit-time cold-extrusion stop now faults; abort during a heat wait turns heaters off without a fault; CLI signal outside a job halts and keeps motors enabled.
- CLI `print FILE`: progress line (TTY) / plain lines, p/r/c keys, Ctrl-C cancel then halt, exit codes 0/1/2/130. `gcode FILE` unchanged.
- Tests `crates/kiseki-gcode/tests/job.rs` (7), safety tests updated for the decisions.
- Docs: host-architecture "Print jobs", thermal, decisions, development, AGENTS.md, hardware tests 66-68. Deferred: ksk-qdwo, ksk-f4fh, ksk-bx56, ksk-mstu.
