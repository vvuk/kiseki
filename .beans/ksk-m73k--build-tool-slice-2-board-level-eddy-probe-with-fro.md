---
# ksk-m73k
title: 'Build tool slice 2: board-level eddy-probe with from='
status: completed
type: task
priority: normal
created_at: 2026-12-02T22:16:05Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-g6xe
---

docs/board-mode-config-proposal.md section 3 and slice 2: kiseki-board eddy-probe node, kiseki-config from= merge, board mode compile-in, btt-eddy-usb node, board check, examples, docs.

## Summary of Changes

Board eddy-probe node in kiseki-board (names, bus, count, based-on, hash); from= in kiseki-config with child-by-child merge at resolve (full load and firmware view), board diagnostics at board lines, check_board_probes; board mode compiles a board probe in; kiseki-cli board check reads values; btt-eddy-usb board node (400 kHz, external pull-ups from test 217); ender3-eddy-usb-hwtest and sim tests use from=; docs (board-definition, config, rp2040, user 05, proposal 'Slice 2 as built', decisions rows, hardware test 245, AGENTS). ksk-ekpa left open (hash folds 400/external). Handoff docs/handoff/ksk-m73k.md.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 245 (ksk-bfa8, todo)
