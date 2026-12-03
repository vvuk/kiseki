---
# ksk-p1d3
title: 'kiseki-printer: an unknown argument exits 1, the proposal says usage errors are 64'
status: todo
type: bug
created_at: 2026-12-03T21:51:04Z
updated_at: 2026-12-03T21:51:04Z
---

Found in the review of docs/user (ksk-bs0s). docs/binaries-proposal.md sections 15 to 17 make usage errors exit 64. In the code (crates/kiseki-printer/src/main.rs, parse of unknown argument) an unknown flag exits 64 but an unknown positional word (kiseki-printer --config X --sim bogus) exits 1 ('unknown argument'), as it is read as a daemon command line (the proposal keeps 1 for a usage error without a subcommand). run /nonexistent.gcode also exits 1. The guide (docs/user/06) documents the behaviour. Decide: make the unknown positional 64, or correct the proposal.
