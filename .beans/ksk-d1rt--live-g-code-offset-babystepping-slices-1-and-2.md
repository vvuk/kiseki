---
# ksk-d1rt
title: Live G-code offset (babystepping), slices 1 and 2
status: completed
type: feature
created_at: 2026-12-04T01:01:24Z
updated_at: 2026-12-04T01:01:24Z
---

Build docs/gcode-offset-proposal.md (ACCEPTED 2026-12-03). Slice 1: user offset cell, target rule, G92/M114/reset changes, SET_GCODE_OFFSET/GET_GCODE_OFFSET, MOVE=1, gcode-offset { max-change } config node, slice-3b allow-list, job summary, simulator tests (section 8). Slice 2: gcode_offset.set/adjust API, state field, kiseki-cli offset, web #/control buttons, user guide.

- [x] slice 1
- [x] slice 2

## Summary of Changes

Built both slices on the simulator (docs/gcode-offset-proposal.md section 13; hwtest 255, ksk-rzgv, open).

- User decisions of 2026-12-03 recorded DECIDED (option A: a change rides on the next move naming any of X/Y/Z; recover, reconnect and reload keep the offset; default max-change 0.5 mm).
- kiseki-gcode: `offset.rs` (shared `GcodeOffset` cell, `SET_GCODE_OFFSET` parsing, limit check); interpreter target rule, G92, M114 line, G28/force-move/Z-tilt keep `u`, `GET_GCODE_OFFSET`, `MOVE=1` (refused in jobs); job shares the cell, starts from the console's applied offset, allow-list, summary line.
- kiseki-config: `gcode-offset { max-change }`.
- kiseki-api: `gcode_offset.set`/`adjust` (immediate), `GcodeOffsetParams`, `GcodeOffsetState`, state field `gcode_offset`; fixture regenerated.
- kiseki-printer: one cell per daemon, kept across recover/reconnect/reload; max-change from the config at start and reload.
- kiseki-cli `offset`; web #/control offset line, Z buttons, X/Y entry.
- Docs: decisions, proposal section 13, config.md, user guide pages 05, 07, 09, 10, AGENTS.md status.
- Tests: kiseki-gcode `tests/gcode_offset.rs` (6), offset unit tests (2), kiseki-config `gcode_offset_node`, kiseki-printer `gcode_offset_api_state_and_session_life`, kiseki-cli `offset_arguments`, web view test.
