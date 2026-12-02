---
# ksk-xkb7
title: Board and include search (--board-dir, --include-dir; replaces --boards)
status: completed
type: feature
created_at: 2026-12-02T04:01:49Z
updated_at: 2026-12-02T04:01:49Z
---

User decisions 2026-12-01: `board=` is a bare id; boards are found in each
`--board-dir`, the config's directory, `boards/` beside it, `../boards/`;
includes beside the including file, then each `--include-dir`; no other
default; `--boards` removed.

## Summary of Changes

- `kiseki-config/src/search.rs`: one search module for host and
  `cargo build-fw`; `LoadOptions { board_dirs, include_dirs }`;
  `DeviceConfig::shadowed_boards`; `config` summary prints each board file and
  notes a board id present in more than one searched directory.
- Bare-id check (a path or suffix is an error), not-found message lists the
  directories in order (missing ones marked) with did-you-mean, absolute
  includes refused, `based-on` beside the board file only (fix round: as the firmware build script).
- `--board-dir`/`--include-dir` on `kiseki-cli`, `kiseki-daemon`,
  `cargo build-fw` (printer mode) and `kiseki-cli bench`; `--boards` gone.
- Example configs use bare ids and find boards through `../boards`.
- Tests: `kiseki-config/tests/search.rs`; helpers for temporary configs pass
  the board directory. Docs, decisions rows, systemd example updated.
