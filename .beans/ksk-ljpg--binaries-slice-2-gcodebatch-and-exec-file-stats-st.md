---
# ksk-ljpg
title: 'Binaries slice 2: gcode.batch and exec --file --stats, standalone flags as options'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T19:05:12Z
parent: ksk-jlr9
blocked_by:
    - ksk-ifx4
---

docs/binaries-proposal.md sections 4, 5, slice 2.

Hardware test: ksk-gma4 (hwtest 251, step (g) added).

## Summary of Changes

- `kiseki-api`: `gcode.batch {lines, stats}` (queued) -> `BatchResult {lines, output[{line,text}], failed {line,text,error}, stats, machine}` with `BatchStats`/`BatchDeviceStats`; `text::batch_stats_lines` (the report of today's `gcode`); fixture and web types in step.
- `kiseki-printer` core: `console_batch` runs the lines through the console interpreter without waiting per line (lookahead across lines), one `wait_idle` at the end; checks estop since queued, the `machine.abort` mark and shutdown before each line; refused while a job prints, is paused or starts; abortable; one console-topic entry per batch.
- `oneshot::exec_batch`; `kiseki-printer ... exec --file FILE [--stats]` (`-` stdin; first-error stop exit 1; first signal queue.clear + abort, 130).
- Options `--sim-start`, `--sim-bed-tilt`, `--sim-bed-surface`, `--sim-pty`, `--sim-scale` (need `--realtime`), `--unknown`, `--stop-at-corners`, `--merge-tolerance`, `--allow-firmware-mismatch`, `--force-can-reset` (refused with `--sim`); `--sim-*` without `--sim` is a usage error.
- Tests: `tests/batch.rs` (5, virtual time), `oneshot_bin.rs` `exec_file_with_stats_and_the_sim_options`.
- Docs: binaries-proposal section 16, daemon-proposal API table row, user guide 09, AGENTS.md, decisions rows (PROPOSED/impl).
- G4 abort finding: not fixed (section 14 of the daemon proposal says a dwell is not ended by abort: a design change); bug bean ksk-gkco.
