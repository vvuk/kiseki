---
# ksk-85sj
title: Clean up docs/config.md and docs/board-definition.md
status: completed
type: task
priority: normal
created_at: 2026-12-04T06:41:17Z
updated_at: 2026-12-04T06:44:15Z
---

Editorial clean-up: duplicated blocks, stale statements, walls of text, status tags in headings. No change of facts.

## Summary of Changes

Editorial only; facts unchanged except statements that were plainly stale.

config.md: a duplicated block of seven rules removed; the single rules list split into titled sections; status tags moved out of headings; the heater/fan, eddy-probe, Z tilt, bed mesh, sensorless-homing and board-search paragraphs turned into lists; I2C buses, the board-declared probe and the calibration file given headings; the design-only sections gathered under one heading; `--no-rt` attributed to kiseki-printer.

board-definition.md: long schema-table cells moved to 'Notes on nodes'; the printer-config example replaced with current syntax and the 'differences from this sketch' and 'not in format 1 yet' text dropped; the stale 'on-board eddy probe: not built' footer removed; the input-table and resource-table bullets split.
