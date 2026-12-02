---
# ksk-qung
title: 'A refused board is never halted: the daemon''s 2 s retries restart its host-loss timer forever'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T03:53:29Z
updated_at: 2026-12-02T04:06:21Z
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
