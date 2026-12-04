---
# ksk-opou
title: kiseki-cli console line editor and kiseki-cli tui
status: in-progress
type: feature
created_at: 2026-12-04T03:27:24Z
updated_at: 2026-12-04T03:27:24Z
parent: ksk-jlr9
---

User request 2026-12-03: readline-like editing in `kiseki-cli console` (own editor on crossterm raw mode, history file, completion), output that never lands on the prompt, ~ expansion of local paths, colours; and a full-screen `kiseki-cli tui` (status panel from the state topic, scrollback log, the same editor and line runner).

- [x] Stage 1: editor, line console front end, ~ expansion, upload event once
- [ ] Stage 2: kiseki-cli tui
- [ ] Docs and decisions
- [ ] Real run in a pty
