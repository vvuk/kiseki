---
# ksk-ifx4
title: 'Binaries slice 1: kiseki-printer one-shot run/exec/check'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T18:56:08Z
parent: ksk-jlr9
blocked_by:
    - ksk-i0jg
---

docs/binaries-proposal.md sections 2, 3, 8, 9, slice 1 (ACCEPTED 2026-12-03). Subcommands check, run FILE (alias print FILE, user decision 2026-12-03), exec LINE...; private defaults (no listener, temporary data dir, bring-up once, virtual time as fast as possible); exit codes; signals; shutdown path at the end; device lock refusal with hint. Blocked by slice 0.

Hardware test: ksk-gma4 (hwtest 251).

## Summary of Changes

- `kiseki-printer --config X [...] check | run FILE | print FILE | exec LINE...` (`src/main.rs`): one parser, a subcommand ends the options; daemon mode unchanged with no subcommand. One-shot defaults: no listener unless `--socket`/`--listen`, private `$TMPDIR/kiseki-printer-<pid>-<n>` data dir (no latch file, no journal) removed on every exit path unless `--data`, `retry = None`, no reload, virtual time unpaced under `--sim` unless `--pace`/`--realtime`, device locks as the daemon (`real_source`), the daemon's shutdown at the end. Signals: first SIGINT/SIGTERM cancel (`run`) or queue.clear + machine.abort (`exec`), exit 130; second estop, 131; third exits at once; SIGUSR1 estop, exit 1; SIGHUP ignored. Terminal keys p/r/c for `run`; `--quiet`; sim footer.
- `kiseki_printer::oneshot` (library): `wait_ready` (exit 3 with the owner hint), `run_job`, `exec_lines`, `split_lines`, `Signals`, exit-code constants.
- `DaemonHandle::start_job_path` / `LocalClient::start_job_path` in `core.rs` (in-process only; path held by (client, request id)).
- `kiseki_api::text`: `hms`, `job_line`, `job_end_line`.
- Tests: `tests/oneshot.rs` (6, virtual time), `tests/oneshot_bin.rs` (3, real binary; in the realtime test group). Docs: binaries-proposal section 15, user guide 09 "One-shot commands", AGENTS.md, decisions rows (5 PROPOSED, 2 impl).
