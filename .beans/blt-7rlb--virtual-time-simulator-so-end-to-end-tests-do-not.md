---
# blt-7rlb
title: Virtual-time simulator so end-to-end tests do not run in real time
status: in-progress
type: task
priority: normal
created_at: 2026-11-27T05:29:13Z
updated_at: 2026-11-27T07:27:24Z
---

The sim runs on wall-clock time, so machine/homing/host-loss tests take seconds each (a full workspace run plus 10x idle and 10x loaded repeats of the machine test binaries takes well over half an hour) and timing asserts depend on host scheduling. A stepped/virtual time source shared by sim devices and in-memory links would make these tests fast and deterministic, and allow independent (non-heuristic) bounds in clock tests. Keep a real-time mode for interactive --sim and pty use.


## Decision (user, 2026-11-26)

Do this now, not as a low-priority item: beyond fast tests, virtual time is needed to simulate large G-code files much faster than real time.

## Plan

- [x] M1: kiseki-time (Clock, Monitor, Lock, Joiner, World) threaded through link/host/machine/sim/gcode/cli, real time unchanged; clippy disallowed-methods
- [ ] M2: virtual scheduler + sim devices as events + vlink
- [ ] M3: tests moved to virtual time, tightened
- [ ] M4: G-code file run in virtual time, CLI flags, docs
