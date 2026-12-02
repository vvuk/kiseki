---
# ksk-31m9
title: 'Flash: one confirmation rule for an unchecked board identity across methods'
status: completed
type: task
priority: normal
created_at: 2026-12-02T09:20:54Z
updated_at: 2026-12-02T19:07:37Z
---

Found 2026-12-02 after flash slice 3 landed. When the board's identity cannot be checked, the methods differ on a terminal: probe-rs (crates/kiseki-flash/src/flow.rs, about line 513) takes '--probe ... --yes' as the answer and asks nothing, even on a terminal; rp2040-rom (rpflow::confirm_unchecked, for --usb-path and --uf2-dir) always asks on a terminal, even with --yes, and accepts --yes only without a terminal. Katapult with --port: check which it follows. Pick one rule (user decision pending: always ask on a terminal, or let the explicit naming flag plus --yes answer everywhere), implement it in one shared function, fix the docs (docs/firmware-flash-proposal.md sections 11 to 13, user flashing page) and the tests' matrix for all three methods. Parent: ksk-qec4.

## Summary of Changes

User decision 2026-12-02: the naming flag plus `--yes` answers an unchecked
identity everywhere. New `kiseki-flash/src/confirm.rs` (`decide`, `ask`)
holds the one rule: naming flag + `--yes` -> no question (terminal or not);
terminal without `--yes` -> asked; no terminal without `--yes` -> refused,
naming the flags. Used by probe-rs (`flow.rs`, `--probe`, still folded into
the one question with unknown-state reasons), RP2040 BOOTSEL (`--usb-path`)
and `--uf2-dir` port-matched and UNVERIFIED (`rpflow.rs`), and a board
already in Katapult (`katflow::already_in`, `--port`; before, it went ahead
without a terminal even without `--yes`). The notices still say what is
written, where, and IDENTITY NOT CHECKED. Unknown-state and energised-board
rules unchanged. Tests: three-case matrices for probe-rs, rp2040 (both
flags) and Katapult `--port`, UNVERIFIED drive cases; Katapult pty tests now
pass `--yes`. Docs: decisions (new uniform row, rows rewritten),
firmware-flash-proposal 11-13, user flashing page, rp2040.md, hardware
tests 232, 233, 235.
