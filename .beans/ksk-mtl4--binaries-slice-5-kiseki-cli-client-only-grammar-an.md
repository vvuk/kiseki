---
# ksk-mtl4
title: 'Binaries slice 5: kiseki-cli client-only grammar and console REPL'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T19:48:21Z
parent: ksk-jlr9
blocked_by:
    - ksk-uwtq
    - ksk-x7kz
---

docs/binaries-proposal.md section 6, slice 5.

- [ ] a `kiseki-cli` command for `machine.skip_dwell` (ksk-autx, user decision 2026-12-03: comes with this slice)

Hardware test: ksk-pltp (hwtest 253).

## Summary of Changes

- `kiseki-cli [--socket SOCK] COMMAND` is the client of `kiseki-printer` (`crates/kiseki-cli/src/client.rs`, replacing `daemon_cmd.rs`): every earlier client command plus `temps`, `endstops`, `mesh [show|calibrate|clear]`, `batch FILE|- [--stats]` (`gcode.batch`), `skip-dwell`, `heater calibrate H T [FAN]` (progress live), `probe-at X Y`, `help`; `status` with sensors and LEDs; `--daemon` refused (64); exit codes 0/1/2/3/64 (PROPOSED).
- `kiseki-cli console` (`console.rs`): prompt, command words or G-code per line, events live, Ctrl-C = `machine.abort` of the running line, typed immediate words (estop, abort, skip-dwell, ...) sent at once on a terminal, scripts from a pipe in order and stopping at the first failure (PROPOSED rows).
- Shared rendering moved to `kiseki_api::text` (`status_text`, `temps_text`, `job_summary`, `log_line`, `event_line`, `batch_failure_line`).
- Standalone `--config` path unchanged and hidden from the usage.
- Tests: in-process virtual-time client/console tests (`tests_client.rs`), unit tests, real-binary test `tests/client_bin.rs` (realtime group), kiseki-api rendering test.
- Docs: binaries-proposal section 19, user guide page 9 (client table, console), dev guide (host, repo map), decisions rows, AGENTS.md; open daemon hwtest procedures rewritten from `--daemon` to `--socket`/no flag; hwtest 253 (ksk-pltp).
