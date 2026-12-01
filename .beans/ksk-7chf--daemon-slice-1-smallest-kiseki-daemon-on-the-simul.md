---
# ksk-7chf
title: 'Daemon slice 1: smallest kiseki-daemon on the simulator (state, console G-code, start/pause/cancel a print, estop) with CLI and web clients'
status: completed
type: task
priority: normal
created_at: 2026-11-30T21:04:30Z
updated_at: 2026-11-30T23:04:22Z
parent: ksk-a7ay
---

docs/daemon-proposal.md, section 9 slice 1 (sections 1-4 and 8 for the design). Do not start before the user has answered the decisions of section 10.

Two branches:

- [x] Branch A (shared foundation, first): move HTTP upgrade and static files from crates/kiseki-monitor/src/web.rs into a new crate kiseki-httpd, no behaviour change
- [x] kiseki-api: request/response/notification/error types, hello, method classes (queued, immediate, read), fixture test
- [x] kiseki-daemon core on kiseki-time: session, command queue (FIFO, bound 64), intake thread (immediate commands, reads), publisher (state document, events, console, job topics), DaemonHandle
- [x] Link source: simulator (SimPrinter::spawn) and real (open_links_with); slice 1 is verified on the simulator only
- [x] Methods: state.get, subscribe/unsubscribe, gcode.run, machine.home/enable/disable/recover, files.list, job.start/pause/resume/cancel, estop
- [x] Server: Unix socket (JSON lines, mode 0600) and WebSocket /api/ws on loopback with the Origin check; bounded outbound queues that never block the core
- [x] Telemetry tap started as kiseki-cli print does; tap survives a session change (kiseki-machine/src/telemetry.rs)
- [x] Check whether Monitor::notify_all from a non-participant is sound in a virtual world (the design polls every 10 ms and does not need it)
- [x] kiseki-cli --daemon [SOCK] status|gcode|print|pause|resume|cancel|estop
- [x] web: #/control route (state, console, start/pause/cancel, stop), types.ts checked against the kiseki-api fixture
- [x] Virtual-time tests through DaemonHandle (scenarios in section 8); one real-time socket smoke test
- [x] Docs: host-architecture.md, monitor.md, web/README.md, user guide page, AGENTS.md status and repo map; decisions rows to impl

## Summary of Changes

Built on branch `daemon1` (2026-11-30), simulator only; the user confirmed
the eight decisions of proposal section 10 as recommended the same day.
What is built and where it differs from the proposal: docs/daemon-proposal.md
section 12; decisions: "Host daemon" in docs/decisions.md.

- `kiseki-httpd` (own commit): request head, replies, static files and the
  WebSocket upgrade moved out of kiseki-monitor, monitor unchanged.
- `kiseki-api`: envelope, 14 methods with their class, results, closed
  error codes, topics, typed state document with the reserved `ext` map,
  `API_VERSION` 0; fixture written for the web types.
- `kiseki-daemon`: core (command, intake, publisher threads on
  kiseki-time; `DaemonHandle`, `LocalClient`), server (Unix socket JSON
  lines mode 0600, WebSocket `/api/ws` with the Origin check, static
  files, bounded outbound queues), flat G-code directory, binary
  (`--sim` required, paced 1x by default).
- `kiseki-cli --daemon [SOCK] status|gcode|home|enable|disable|recover|files|print|pause|resume|cancel|estop`.
- web: `#/control` (state, console, job, events, emergency stop), API
  types checked against the fixture, client and view tests.
- Tests: 15 virtual-time scenarios, 3 real-socket tests, the outside-wake
  check; estop path measured on the simulator (0.4 ms virtual), nothing
  claimed for hardware.

Not built here (differences listed in section 12): the real link source
and everything of slice 2 (ksk-dbvq), including `machine.abort`,
`queue.clear`, `log.get`, bring-up retry, the tap across sessions and the
CLI signal rule; the monitor address setting for the web app (slice 4,
ksk-htax). The link-source item above is done for the simulator only.
Follow-up: ksk-t6c7 (kiseki-time: notify from outside a virtual world).

## Fix round (2026-11-30, after the independent review)

Rebased onto main f11f04da. Review findings 1 to 17 acted on (docs/daemon-proposal.md section 12; decisions rows under Host daemon).

- Blocker: the emergency stop is a latch. It always calls Machine::halt when a machine exists (never decided from published state), cancels every queued command (each answered cancelled; dropped in the answer), and only a machine.recover requested after the latest stop clears it. A recover gate in kiseki-machine (Machine::set_recover_gate, asked under the machine lock) keeps every other recover out, M999 on the console or in a job file included.
- Major: the state document no longer waits for the machine lock (Machine::try_status); it advances every 250 ms during homing, shows queue.running, and carries the age of its machine part (machine_age_s).
- Machine::enable ends its settle wait on the abort flag: estop during enable 14 ms on the simulator.
- Server: WebSocket frame and message cap enforced by the library before buffering; 64 connections at once with a typed refusal; the Origin rule uses the connection's local address (a wildcard bind serves its own page); a half-closing Unix client gets its answers; the socket is hard-linked into place and removed only if still the same file; no default socket without XDG_RUNTIME_DIR; per-client inbox bound (256) that never refuses an estop.
- One summary rule for the document and the refusals; job control answered from the requests so far; Daemon::shutdown repeats cancel or abort until the command thread has left its command; Daemon has a Drop.
- Rust/TypeScript check covers enum values (fixture enums lists, schema.test.ts).
- Tests: 25 virtual-time scenarios in tests/daemon.rs, 7 real-socket tests in tests/server.rs.

Left for slice 2 (noted in ksk-dbvq): files.list on the intake thread, the hold of the machine lock by a recover in front of an estop, device faults cleared at bring-up versus decision 6, automated signal and CLI-against-daemon tests.

## Fix round 2 (2026-11-30, after the delta review)

- Blocker: a stop could be starved across operations (job lines, a recover): `Lock` is not fair and `begin_op` cleared the abort flag. Fixed at the root in kiseki-machine with the halt-pending rule (`HaltGate`; docs/host-architecture.md "Halt and exit paths"): `Machine::halt` raises a marker only it lowers, then the abort flag, then takes the lock with the new `kiseki_time::Lock::lock_urgent`; while the marker is raised no operation starts, no clear lowers the flag, no recover runs, and a fault carries the halt's reason. Also closes the real-clock gap between the daemon's stop-count check and an operation's start. Job-line stop 7.2 s -> 2.3 ms; mesh case 27.7 s -> under 100 ms; recover 129.5 ms -> 17.5 ms worst.
- Shutdown bounded: halt after 1 s of cancel/abort, close after 5 s (G4 S30: 29.3 s -> 1.0 s).
- A Unix connection beyond the 64 can still deliver an `estop` (hello, one request within 250 ms on the accept thread).
- An `Origin` header that is not readable text is refused.
- Tests: kiseki-machine `tests/halt.rs` (8), kiseki-time urgent lock, kiseki-cli signal during enable, daemon sweeps observing the time between request and answer (travel, drivers, heaters).

## Fix round 3 (review delta 2)

- Over-bound Unix request: total 250 ms deadline from the accept and a 4 KiB cap (a trickling client no longer holds the accept thread); regression test.
- `Machine::halt` lowers the halt-pending marker by a guard; `HaltGate` count and reason change together; `lock_urgent` undoes its waiter count on unwind; `halt` precondition documented.
- SIGUSR1 = emergency stop with the daemon left running (user decision 2026-11-30): signal-hook replaces ctrlc in the daemon; `DaemonHandle::estop_from_signal`; virtual-time and real-process tests.
- Decisions: shutdown limits, over-bound estop path and SIGUSR1 DECIDED (user, 2026-11-30).
