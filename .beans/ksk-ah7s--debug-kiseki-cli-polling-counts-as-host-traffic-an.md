---
# ksk-ah7s
title: Debug kiseki-cli polling counts as host traffic and keeps a dead host's drivers on
status: completed
type: task
priority: normal
created_at: 2026-12-02T04:01:37Z
updated_at: 2026-12-02T12:00:00Z
---

Found while fixing ksk-qung. Identify and describe no longer restart a device's host-loss timer, but every other request does: a plain kiseki-cli (no config) command that talks clock/position/status, run repeatedly against a board whose host died with drivers enabled, keeps them enabled. By design the CLI is a host session; decide whether read-only debug requests (clock, position, status reads) should also be pre-session, or whether the CLI should release/halt on exit. Not urgent: needs a user polling deliberately.

## Summary of Changes

- Session lifeline established first: every session (machine layer) kept
  its devices alive with the plain `kiseki/clock` exchange (idle clock
  service every 100 ms per device; the run's samples; fire-and-forget
  every 250 ms in triggered-move waits, long stream segments and the
  Faulted liveness service). The debug CLI sends the same request.
- Rule (PROPOSED): only commands and configuration restart the device's
  host-loss timer; reads never do. One table: each row of
  `kiseki_endpoints!`/`kiseki_topics!` declares `Liveness::{Counts, Never,
  OnWrite}` (`EndpointDecl::liveness`, `TopicDecl::liveness`,
  `host_liveness(key)`); `OnWrite` = `driver/reg` and `host/timeout`
  count when they write. Pinned by `host_liveness_table_is_pinned`. The
  ksk-qung identify/describe special case is folded into the table.
- Wire: new endpoint `kiseki/host/alive` (0x17, `() -> ClockSample`), a
  clock exchange that counts; `SCHEMA_HASH` changed, `PROTOCOL_VERSION`
  not bumped. fw-core applies the table at the end of dispatch (writer
  unchanged: L via `heard_now`; enable/heater pre-restart kept).
- Host: `Client::set_session`, `clock_sample`/`send_clock` use the
  lifeline for a session, `send_alive` always; the machine's clients are
  sessions; the streamer, trigger wait, Faulted liveness, bench stream and
  `move --poll-driver` send `host/alive`. Same instants and sizes as
  before, so recorded virtual-time results are unchanged.
- Lifeline rule: `LIFELINE_MAX_PERIOD` = HOST_TIMEOUT_MIN_MS/4 (250 ms),
  compile-time check on `HOST_ALIVE_INTERVAL`, machine clock samples
  clamped to it; configs cannot go below 1 s.
- Tests: fw-core (`reads_never_keep_it_alive`,
  `a_timeout_set_counts_a_query_does_not`,
  `clock_is_a_read_host_alive_counts`), host
  (`a_debug_tool_polling_every_read_does_not_keep_outputs_on`: 5.00 s /
  2.0 s), machine `tests/liveness.rs` (10 min idle at 1 s: USB, USB+CAN
  p2p and shared bus, probe-only RP2040; jitter, slow up-links), gcode
  `long_dwell_and_long_pause_hold_at_the_shortest_timeout`.
- Docs: protocol.md "Host liveness", host-architecture, daemon-proposal
  section 13 row, decisions, user guide pages 04 and 08, dev guide 03,
  AGENTS.md, hardware test #228.

## Fix round (review REVIEW-ah7s)

- The review found the liveness tests masked by heater/fan/LED traffic
  (those count). Added bare-config tests (`common::bare`) with a
  device-side observer (`SimConfig::record_host_heard`,
  `SimHandle::host_heard_max_gap`): idle 10 minutes (USB, USB+CAN, shared
  CAN bus, RP2040), Faulted holding Z 10 minutes, homing wait, probe
  homing, a print with a 12 s G4 and pause, the streamer, and the real
  interactive CLI binary. Each fails under the three mutations (clients
  not sessions, Faulted service sending the clock, interval 1 s).
- A request that commanded nothing no longer counts (undecodable body,
  refused `driver/reg` write); fw-core test.
- The device-side gap of a device outside a homing move reached 296 ms
  (blocking boundaries around the move); not changed (a lifeline there
  would shift every recorded stream), the test allows it and says why.
- Hardware test renumbered #228, step (b) on a bare config, step (c) turns
  the extruder only.
- Superseded ksk-qung row repaired. Bug filed for the slow-up-link
  bring-up underrun the review found: ksk-6kxy.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 228 (ksk-pz1o, todo)
