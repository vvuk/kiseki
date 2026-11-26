---
# blt-bci5
title: 'bullet-board: minor validation gaps from review'
status: completed
type: task
priority: normal
created_at: 2026-11-26T07:37:38Z
updated_at: 2026-11-26T07:37:47Z
parent: blt-ekw6
---

Found in independent review of the bullet-board and fw scaffold commits.

## Summary of Changes

Positive/finite sense-ohm, positive pullup-ohm and hse-hz; TMC2209 address 0..=3 and unique per uart-bus; based-on must be a plain id; jumper/shared joining a reference to itself; jumper names unique across jumper nodes, terminations and thermistor jumpers; duplicate properties (already rejected by shape(); now also in parse_jumper_setting; the kdl crate keeps duplicates as separate entries); base-not-found shows '.' for an empty search dir; nesting limit (32) checked by a pre-scan, because the stack overflow is in the kdl crate's recursive parser, not our walk. One test per item.
