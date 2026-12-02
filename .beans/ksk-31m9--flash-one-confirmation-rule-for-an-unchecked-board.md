---
# ksk-31m9
title: 'Flash: one confirmation rule for an unchecked board identity across methods'
status: todo
type: task
created_at: 2026-12-02T09:20:54Z
updated_at: 2026-12-02T09:20:54Z
---

Found 2026-12-02 after flash slice 3 landed. When the board's identity cannot be checked, the methods differ on a terminal: probe-rs (crates/kiseki-flash/src/flow.rs, about line 513) takes '--probe ... --yes' as the answer and asks nothing, even on a terminal; rp2040-rom (rpflow::confirm_unchecked, for --usb-path and --uf2-dir) always asks on a terminal, even with --yes, and accepts --yes only without a terminal. Katapult with --port: check which it follows. Pick one rule (user decision pending: always ask on a terminal, or let the explicit naming flag plus --yes answer everywhere), implement it in one shared function, fix the docs (docs/firmware-flash-proposal.md sections 11 to 13, user flashing page) and the tests' matrix for all three methods. Parent: ksk-qec4.
