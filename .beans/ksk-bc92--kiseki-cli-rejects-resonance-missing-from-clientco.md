---
# ksk-bc92
title: 'kiseki-cli rejects ''resonance'': missing from client::COMMANDS'
status: completed
type: bug
priority: high
created_at: 2026-12-07T17:46:14Z
updated_at: 2026-12-07T18:36:05Z
parent: ksk-2xzs
---

kiseki-cli resonance check|measure|last|apply fails with 'unknown command `resonance`' (exit 64) from the shell, and the console does not route it either: the word is not in client::COMMANDS (crates/kiseki-cli/src/client.rs, the 36-entry list), which client::main, console.rs and main.rs gate on. The test resonance_commands calls client::command directly and so passes. Fix: add the word to the list and test through client::main and the console. Check the TUI's completion list too. Found while documenting slice 4 (ksk-wrp4) by running the built binary against kiseki-printer --sim. The daemon methods themselves work (resonance.* over the socket).


## Summary of Changes

Fix round 1 of ksk-wrp4: `resonance` added to `client::COMMANDS` (37 words; the binary's gate, the console's routing and its tab completion all read it) and to `kiseki_config::macros::CLIENT_WORDS` (a macro named RESONANCE gets the load warning). Tests: `the_usage_and_the_command_list_agree` (every command word of USAGE is in COMMANDS and the other way round, and the completion offers it: it would have caught this bug); `client_bin::resonance_through_the_binary_and_the_console` (the real kiseki-cli against a `--sim` daemon: a refusal (exit 1), a usage error (64), check, a narrowed measure with its live progress lines, last, apply; in the console the lower-case word is routed to the client command and `RESONANCE ...` is sent as G-code and refused, decision 8).
