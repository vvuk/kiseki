---
# ksk-opou
title: kiseki-cli console line editor and kiseki-cli tui
status: completed
type: feature
created_at: 2026-12-04T03:27:24Z
updated_at: 2026-12-04T03:27:24Z
parent: ksk-jlr9
---

User request 2026-12-03: readline-like editing in `kiseki-cli console` (own editor on crossterm raw mode, history file, completion), output that never lands on the prompt, ~ expansion of local paths, colours; and a full-screen `kiseki-cli tui` (status panel from the state topic, scrollback log, the same editor and line runner).

- [x] Stage 1: editor, line console front end, ~ expansion, upload event once
- [x] Stage 2: kiseki-cli tui
- [x] Docs and decisions
- [x] Real run in a pty

## Summary of Changes

- `crates/kiseki-cli/src/editor.rs`: line editor state machine (movement, kills, Ctrl-Y, history with the typed line kept, Ctrl-R search, Tab completion of command words and local paths after `upload`/`batch`, horizontal scroll by display width), history file (`$XDG_STATE_HOME/kiseki/history`, 1000 lines, silent failures), `expand_tilde`.
- `console.rs`: one runner `run_front` over a `Front` trait (`Kind` per output line, events, busy, state docs, `Input::Terminate`); `PlainFront` keeps the old behaviour for pipes; the upload's own event is dropped once (`Conn::uploaded`).
- `term.rs`: raw-mode `LineFront` (output above the prompt, prompt redrawn with the typed line), key conversion, `NO_COLOR`, signals, panic hook and restore.
- `tui.rs`: `kiseki-cli tui` (status panel, scrollback log, input line, footer; degrades on small terminals; refused without a terminal, exit 64).
- `client.rs`: `~` expansion in `upload`/`batch`, `tui` command word.
- Tests: editor units, runner upload rule, TUI rendering and TUI sessions on the simulated daemon in virtual time, binary refusal test.
- Docs: user guide 09 (Line editing, The TUI), binaries-proposal section 25, decisions rows (confirmed by the user 2026-12-03), AGENTS.md.
- Deferred: ksk-hofb (daemon file name completion).
