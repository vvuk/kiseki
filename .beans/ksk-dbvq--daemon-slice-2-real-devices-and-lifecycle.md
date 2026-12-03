---
# ksk-dbvq
title: 'Daemon slice 2: real devices and lifecycle'
status: completed
type: feature
priority: normal
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-a7ay
---

docs/daemon-proposal.md section 9 slice 2 and 'Slice 1 as built'. Real link source (open_links_with) and the binary without --sim; bring-up retry in no-device (every 2 s); session.reconnect; config.reload and SIGHUP; signals by the CLI rule of 2026-11-27 (first signal in a job cancels it, else Machine::halt with motors kept enabled); real-time priority as the CLI; telemetry tap bound once and pointed at each new Machine (kiseki-machine/src/telemetry.rs); longest machine-lock hold counter in front of Machine::halt; estop latency measured on hardware (the 100 ms target is PROPOSED, the worst case OPEN); machine.abort, queue.clear, log.get; systemd unit example; hardware test entries (bring-up, estop latency, unplug and reconnect, daemon kill).

From the slice 1 fix round (2026-11-30): files.list reads the directory on the intake thread in front of an estop (move it off that thread or bound it); an estop during machine.recover: since fix round 2 the recover ends at its next device request when a halt is pending (one round trip; one request timeout, 0.5 s, if a device does not answer): measure with real links; Machine::start still reports and clears faults latched on the devices at bring-up (state the rule under decision 6 for real devices); automated tests for SIGINT/SIGTERM and for kiseki-cli --daemon against a daemon; join server threads at shutdown; (done in fix round 2: a fault while a halt is pending carries the halt's reason). From fix round 2: Daemon::shutdown closes after 5 s even if the command thread has not left its command, but still joins that thread (a command that never ends would hold it); the over-bound Unix estop path runs on the accept thread (a flood of over-bound connections is served at about 4 per second while it lasts).

## Summary of Changes

Built 2026-12-01 on branch `daemon2` (simulator and pty only; NOT run on hardware):

- `kiseki_daemon::real_source` (every bring-up calls `open_links_with`); `kiseki-daemon` runs without `--sim` on the config's devices; `--no-rt`; real-time priority for the link threads as the CLI (refusal = warning event).
- Bring-up retry every 2 s while there is no session (`no-device`), summary stays `no-device`, a repeated failure with the same reason is not logged again.
- `session.reconnect` (kiseki-api, queued; no-device/idle/faulted/shutdown): `Machine::shutdown`, fresh console interpreter, new bring-up; taken while an estop is latched (the new machine is halted as it comes up).
- Telemetry tap sockets survive a session (`Tap::detach`).
- `kiseki_time::Lock::longest_hold`, `Machine::longest_lock_hold`, state field `machine.lock_hold_max_s`.
- `FatalGuard` on every daemon thread plus a panic hook in the binary: a failed thread halts the machine and the process exits 70 (fix round).
- The estop latch survives a restart (latch file); faults a board held at bring-up latch unless `HostLost` (fix round, PROPOSED).
- `kiseki-cli --daemon reconnect`, device lines in `status`; web `#/control` Reconnect button; fixture and types updated.
- systemd user unit example `docs/user/examples/kiseki-daemon.service`.
- Tests: `tests/devices.rs` (virtual time), `tests/real_device.rs` (real binary over a pty, incl. SIGTERM), kiseki-time unit test.
- Docs: proposal section 13 (safety argument, measurements), user page 9, decisions rows, hardware tests #196 to #201, dev guide, AGENTS.md.

Not built (bean ksk-2j7t): config.reload/SIGHUP, machine.abort, queue.clear, log.get, files.list off the intake, join server threads. Signals: the daemon releases the motors at SIGTERM (PROPOSED, question for the user). Hardware: tests #196 to #201.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 196 (ksk-yy3i, todo)
- hwtest 197 (ksk-pech, completed)
- hwtest 198 (ksk-x37f, todo)
- hwtest 199 (ksk-byr5, todo)
- hwtest 200 (ksk-u50a, todo)
- hwtest 201 (ksk-vuuz, todo)
