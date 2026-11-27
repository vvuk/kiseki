---
# ksk-8azq
title: 'Virtual-time scheduler: fail fast instead of hanging (review fixes)'
status: completed
type: task
priority: normal
created_at: 2026-11-27T08:08:50Z
updated_at: 2026-11-27T08:09:34Z
---

Review of kiseki-time found should-fix issues, all about failing fast: periodic sleepers disable deadlock detection; stale deadline events; panicking callbacks hang; silent violations of block-only-through-the-clock (lints, ambient real-time fallback, std mutex/real sleep watchdog); hub clock check only debug_assert; world/device lifetime cycle and non-deterministic virtual stop; docs on the zero-host-time limitation and speed-ups.

## Summary of Changes

- kiseki-time: daemon participants (`Clock::spawn_daemon`; machine service and hub reader/writer threads use it) do not count for liveness; deadlock = every non-daemon participant blocked without a deadline (at once when nothing is scheduled, else after a per-world stall limit, default 60 s virtual, `World::set_stall_limit`); optional `World::set_time_budget`. Failure messages list every live participant, daemon flag, wait kind (sleep, Monitor::wait_until, Lock::lock, join), `#[track_caller]` location and deadline.
- Deadline events are removed when their wait ends early (State::wake), so `timed` is exact and idle worlds never jump to stale deadlines.
- Callbacks run under `catch_unwind`; a panic poisons the world and every participant panics with "virtual world poisoned: a scheduled callback panicked: ...". Participant panics end that thread (join returns the error, Lock guards release).
- Real-time watchdog thread per world (default 30 s without a scheduling step, `World::set_watchdog`): catches real sleeps, real I/O, std mutex deadlocks.
- World shutdown when the creating thread ends (thread-local membership drop) or `World::shutdown`: drops pending events (breaks world -> device -> link -> world cycle), other participants unwind silently (`WorldShutdown`). `SimHandle::stop` in virtual time waits until the device ended. `World::pending_events`, `Clock::can_block`.
- Removed ambient `kiseki_time::{now, sleep, elapsed, spawn_scoped}`; tests use explicit clocks (`m.clock()`).
- clippy.toml: Scope::spawn, Builder::spawn_scoped, JoinHandle/ScopedJoinHandle::join, park, park_timeout, yield_now, mpsc recv/iter, SyncSender::send, Barrier::wait.
- `Hub::attach` returns `Result`, `HostError::ClockMismatch` (was debug_assert).
- CLI `--sim` virtual links: 100 us delay, 50 us jitter by default.
- Docs: zero-host-time LIMITATION, real-time test table, how to run pty_relay_latency_distribution, measured release speed-ups (ender3 idle ~350x, zig-zag 168x; corexy idle ~118x, zig-zag 81x), decisions (PROPOSED). Bean ksk-7q0o for an optional host processing cost.
- Tests: reviewer probes ported (ticker with daemon, budget ticker, cbpanic, realsleep and stdmutex watchdog) plus stale deadline, participant panic, creator shutdown, sim stop and world freeing, hub clock mismatch; each failing scenario runs on a helper thread with a real-time timeout.
