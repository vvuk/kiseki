---
# ksk-qung
title: 'A refused board is never halted: the daemon''s 2 s retries restart its host-loss timer forever'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T03:53:29Z
updated_at: 2026-12-02T12:00:00Z
---

Found by the delta review of the firmware build tool's slice 4 (2026-12-01); true before that change too. A board the host refuses at bring-up (id, previous-id, schema hash, build hash) is identified and dropped, never halted. Any request restarts its host-loss timer, so the daemon's 2 s retry loop keeps restarting the 5 s timer. If the previous host died without shutting down, that board's drivers stay enabled with nothing bounding it (heaters are bounded by the device: each heater command lapses after at most 3 s). Fix idea: send a refused board a halt (or a short host timeout) before dropping it; check which request is acceptable to an image with a mismatching schema. Safety-relevant: opus build and review.

## Summary of Changes

- Today's behaviour, by test: every known request or topic restarted the
  device's host-loss timer, Identify included (fw-core `link.rs`
  `heard_now`). With the old rule the new tests show the drivers of a board
  left enabled by a dead host stay enabled for all 60 s of a refusing
  bring-up retrying every 2 s, a schema-mismatched one (identify only) and
  an identify poll every 100 ms. CAN discovery frames never counted.
- Mechanism (device side, no wire change, `SCHEMA_HASH` unchanged):
  `kiseki/identify` and `kiseki/describe` are pre-session reads and do not
  restart the timer; they still let held faults go out. Bound: release at
  the timeout in force from the dead host's last session message (5 s
  default), heaters off at their command deadline (2 s). Simulator: 5.00
  to 5.01 s and 2.0 s. The next accepted bring-up reports `HostLost` from a
  previous session (cleared, not latched by the daemon).
- Tests: fw-core `tests_host` (identify/describe do not restart; session
  traffic after identify still does), `kiseki-host/tests/refused_board.rs`
  (a, b, c, d, e), `kiseki-machine/tests/bringup.rs`
  `an_accepted_bring_up_after_a_refusal_reports_host_lost`.
- Docs: protocol.md (host-loss watchdog, safety argument), host-architecture
  (bring-up liveness), daemon-proposal section 13 (safety row), decisions
  (PROPOSED row), hardware test 224.
- Deferred: ksk-ah7s (debug CLI polling other requests is host traffic),
  ksk-6c1g (host-side release of a refused board as a fast path).

## Fix round (review of 031f92eb)

- Finding 1 (major): a bring-up that fails after pass 1 had already sent
  counted traffic to the devices it started, so a retrying daemon kept a
  dead host's drivers enabled on them and re-applied its config's
  host-loss timeout (possibly `Off`) every 2 s. Now `Machine::connect_with`
  keeps every started device in a `Started` guard and, on any error (or a
  panic, on unwind), halts it, sets every heater off and releases every
  motor (200 ms per request, a mute device skipped; cleanup errors beside
  the original in `MachineError::BringUpCleanup`); `Machine::start_with`
  shuts the machine down if the driver configuration fails. The config's
  host-loss timeouts are set only once the whole bring-up passed (end of
  `connect_with`; after the driver configuration in `start_with`). Same
  code for the daemon retry, `session.reconnect`, `config.reload` and
  `kiseki-cli --config`. Simulator: safe by the end of the first failed
  attempt (0.18 s through the daemon, 0.20 to 0.31 s at machine level),
  never re-enabled in 60 s of retries. Tests:
  `kiseki-machine/tests/failed_bringup.rs` (locked-out toolhead, `Off` in
  the retrying config, a silent TMC2209, a failing cleanup, a panic),
  `kiseki-daemon/tests/failed_bringup.rs`; test support
  `kiseki_machine::sim::Reattach` (boards that persist across host
  sessions).
- Finding 2: identify alone no longer starts thermal reports and, on a
  board whose timer ran out idle, leaves `host_active` false (an unforced
  CAN reset is accepted). Both kept as intended, documented (protocol.md,
  decisions PROPOSED) and tested (`identify_alone_is_not_an_active_host`).
- Finding 3: a motor enable or heater command restarts the timer before it
  takes effect; `tests_ctx_schedule::enable_right_at_the_limit_restarts_the_timer_first`
  (fails with the old order).
- Finding 4: hardware test 224 rewritten (all drivers enabled, Z resting on
  a support, a second part for a failure after pass 1).
- ksk-6c1g closed: a pass-1 refusal stays device-side by design; the
  failure after pass 1 is now released by the host.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 224 (ksk-f41s, todo)
