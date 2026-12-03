---
# ksk-i0jg
title: 'Binaries slice 0: rename kiseki-daemon to kiseki-printer'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T20:03:00Z
parent: ksk-jlr9
---

docs/binaries-proposal.md sections 11, 13 slice 0. Crate, lib, binary, systemd example, docs, AGENTS.md, CARGO_BIN_EXE users, open hwtest procedures naming kiseki-daemon (name swap only). No behaviour change. Lands alone first.

- [x] crate/bin rename, tests green
- [x] systemd example and user/dev docs
- [x] hwtest bean procedures (list in section 11)


## Summary of Changes

Crate, library and binary `kiseki-daemon` renamed to `kiseki-printer` (`crates/kiseki-printer`, lib `kiseki_printer`; workspace, `Cargo.lock`, `kiseki-cli` dependency, `.config/nextest.toml` filters, `CARGO_BIN_EXE_` users). The systemd example is `docs/user/examples/kiseki-printer.service`. Text naming the binary swapped in AGENTS.md (status, repo map, docs index), README, user and dev guides, development.md, monitor.md, host-architecture.md, protocol.md, extensions-and-api.md, web text and READMEs, error messages (`systemctl stop kiseki-printer`, `is kiseki-printer running?`), log lines and test fixtures. The 13 open hwtest beans named in the proposal had the binary name swapped in their procedure text (Result sections and completed beans untouched). Proposal docs, decisions.md, handoffs and completed beans keep the old name. No behaviour change; no on-disk path default contained the old name. Checks: test-quick 1438 passed, the slow printer/flash/link tests passed, doc tests, clippy, fmt, web block green.
