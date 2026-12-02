---
# ksk-4poa
title: Move printer configs and boards under configs/
status: completed
type: task
priority: normal
created_at: 2026-12-02T01:15:39Z
updated_at: 2026-12-02T01:30:22Z
---

User decision 2026-12-01: configs/printers, configs/boards, configs/sim (sim-only boards and the printers that need them); old printers/ and boards/ removed.

## Summary of Changes

- `printers/` and `boards/` moved to `configs/printers/`, `configs/boards/`, `configs/sim/` (plain moves). `configs/sim/` is flat: the three simulator-only boards (`simulated #true`) and the printers that need them (`corexy-4z-ebb36`, `sovol-zero-sim`) with the Sovol G-code files; all other configs and G-code are in `configs/printers/`.
- Board lookup: the config's own directory, then the `--boards` directories (default `configs/boards`); the implicit `<config dir>/boards/` subdirectory is dropped. Firmware build scripts read `configs/boards/` by id and already refuse `simulated #true`.
- Every reference updated (code, tests, fw build scripts, docs, AGENTS.md, .gitignore); decisions rows added; board hashes (pinned tests), SCHEMA_HASH and motion digests unchanged; default SKR image byte-identical to main.
