---
# ksk-gxbe
title: 'Firmware build tool slice 5: switch docs, hardware-test queue and agents to cargo build-fw'
status: completed
type: task
priority: normal
created_at: 2026-12-02T02:59:11Z
updated_at: 2026-12-02T03:10:41Z
parent: ksk-2fxf
---

Slice 5 of docs/firmware-build-proposal.md.

## Summary of Changes

- `docs/hardware-test-queue.md`: every `KISEKI_*` build command is the `cargo build-fw` command of the same image (flags, `--set`, `--features`); prose names the flags; Common setup says how, and that a test that runs a printer config needs the config's image (build hash, hardware test 223). Left direct: `cargo run`/`run-h7` under the probe, test 17's SWD command, the cargo profile override sweep image. Recorded results untouched.
- `.claude/agents/bench.md` and `implementer.md` use the tool; `.opencode/agents/` regenerated.
- `fw/README.md`, `docs/user/` 02, 03, 04, 05, 08, `docs/dev/` 11, 12, `docs/development.md`, `AGENTS.md` prose: tool first, direct build documented once as the development path; the check block keeps the direct builds.
- Proposal: slice 5 built; epic ksk-2fxf completed; `--flash` stays open as ksk-qec4.
