---
# blt-7rlb
title: Virtual-time simulator so end-to-end tests do not run in real time
status: completed
type: task
priority: normal
created_at: 2026-11-27T05:29:13Z
updated_at: 2026-11-27T07:46:30Z
---

The sim runs on wall-clock time, so machine/homing/host-loss tests take seconds each (a full workspace run plus 10x idle and 10x loaded repeats of the machine test binaries takes well over half an hour) and timing asserts depend on host scheduling. A stepped/virtual time source shared by sim devices and in-memory links would make these tests fast and deterministic, and allow independent (non-heuristic) bounds in clock tests. Keep a real-time mode for interactive --sim and pty use.


## Decision (user, 2026-11-26)

Do this now, not as a low-priority item: beyond fast tests, virtual time is needed to simulate large G-code files much faster than real time.

## Plan

- [x] M1: kiseki-time (Clock, Monitor, Lock, Joiner, World) threaded through link/host/machine/sim/gcode/cli, real time unchanged; clippy disallowed-methods
- [x] M2: virtual scheduler + sim devices as events + vlink
- [x] M3: tests moved to virtual time, tightened
- [x] M4: G-code file run in virtual time, CLI flags, docs

## Summary of Changes

- New crate kiseki-time: Clock (real or virtual), Monitor, Lock, Joiner/ScopedJoiner, World. A World is a deterministic token scheduler: host threads run one at a time and hand off only when blocking through the clock; next runner = FIFO of runnable threads, else earliest event by (virtual time, insertion seq). Deadlocks panic instead of hanging. Perturbation hook (random real yields/sleeps at hand-offs) for the determinism test.
- Host code takes its clock from its links (BlockingLink::clock): Client, Hub (threads via Clock::spawn, Monitor queues), ClockModel::new(rate, &clock), streamer, trigger, machine (state behind kiseki_time::Lock, service thread), G4 dwell, CLI sleep. Client seq start seeded in virtual worlds. clippy.toml disallowed-methods enforces it.
- kiseki-link vlink: virtual-time links with per-direction delay and seeded jitter, virtual CAN (with fault injector) under CanLink::with_clock.
- kiseki-sim: device core shared by the real-time thread loop and spawn_virtual (poll at every motion tick of the device's own drifting clock, messages handled on delivery); optional step log with ticks.
- SimPrinter: SimOptions.clock/seed/delay_up/jitter/record_steps.
- Tests moved to virtual time with exact bounds (clock error within stated uncertainty, rate within jitter-derived bound, host-loss release instants, relay latency = injected delays, asymmetric-link bias exactly 250 us, NoAnswer timing, abort/fault detection lags); SERIAL locks and ClockQuality retries removed; determinism test; real-time set kept (serial_pty, triggered_links core, one machine home+move over ptys, pty session test).
- Bug found and fixed: Inner::ensure_clock refused a clock model its third re-sync had made good (never re-checked).
- kiseki-gcode: Interpreter::run_timed / RunStats, feature sim: sim::run (whole stack in virtual time); 300-move generated test (2000-move ignored).
- CLI: --sim scripted runs virtual by default, --realtime, --seed; interactive prompt and --pty real time.
- cargo test --workspace: 4m33s -> 36s wall.
- Follow-ups: ksk-4ynw (speed: idle skipping, hand-offs), ksk-tgmf (tick rounding in stated uncertainty).
