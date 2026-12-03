---
# ksk-2j7t
title: 'Daemon: config.reload/SIGHUP, machine.abort, queue.clear, log.get, files.list off the intake, join server threads'
status: completed
type: task
priority: normal
created_at: 2026-12-01T20:04:47Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-a7ay
---

(The decision-6 line for faults cleared at bring-up was settled in the slice 2 fix round: PROPOSED row in docs/decisions.md.)

Deferred from slice 2 (ksk-dbvq, docs/daemon-proposal.md section 13 'Known and left'): config.reload and SIGHUP (section 6), machine.abort, queue.clear, log.get (section 3), files.list off the intake thread, join server threads at shutdown, a CAN test for real_source.

## Summary of Changes

Slice 2b (user decision 2026-12-01: a separate small slice after slice 2),
simulator only, docs/daemon-proposal.md section 14:

- `kiseki-api`: `config.reload` (queued), `machine.abort`, `queue.clear`
  (immediate), `log.get` (read) with `ReloadResult`/`ReloadOutcome`,
  `AbortResult`, `QueueClearResult`, `LogGetParams`/`LogResult`; fixture
  and `web/` types updated (new enum list `reload_outcome`).
- `kiseki-daemon` core: `DaemonOptions::reload` (`ConfigLoader`); reload
  on the command thread (unchanged / invalid / reloaded through the
  reconnect path; latch untouched; allowed in config-error, no-device,
  idle, faulted, shutdown and while latched); `DaemonHandle::reload_from_signal`
  (SIGHUP, outcome as events); abort marks and aborts the running command,
  refused during a job; `queue.clear` shares the drain with `estop`;
  `log.get` pages the kept event log. Binary: SIGHUP, the start-up loader
  reused for reloads.
- `kiseki-cli --daemon reload | abort | clear-queue | log`; web `#/control`
  Abort and Reload config buttons.
- Tests: `tests/control.rs` (12, virtual time), SIGHUP in `tests/signal.rs`
  (real binary), `same_config` helper unit test.
- Docs: proposal section 14 (abort vs cancel vs estop, reload safety
  argument, measurements), user page 9, decisions rows (PROPOSED: reload
  outcome shape, reload while latched, abort refused during a job,
  queue.clear of any client's commands, log.get shape), dev guide,
  AGENTS.md, hardware tests #220, #221.
- Left: abort window and dwell (ksk-3qge); files.list off the intake,
  server thread joins, CAN test (ksk-e8bj).

## Fix round

Review findings acted on: `machine.abort` answers `effect` (`nothing`,
`signalled`, `not-abortable`; a reload, reconnect or recover is not marked
or signalled), CLI/web text no longer claims an end; SIGHUP bursts coalesce
(pending flag) and refused signal reloads log at most once a second;
`same_config` cuts the `origins` maps with a string-aware scanner and
treats uncuttable text as changed; web Abort and Reload ask for a confirm;
tests for a failed reload bring-up, abort during reload/reconnect, SIGHUP
storms, braces in strings. Reconnect still has no web confirm (pre-existing).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 220 (ksk-e2i4, todo)
- hwtest 221 (ksk-mt7y, todo)
