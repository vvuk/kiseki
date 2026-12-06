---
# ksk-zdij
title: 'Exclude object slice 1: markers, dropped stretch and rejoin in the G-code layer'
status: completed
type: task
priority: normal
created_at: 2026-12-06T19:44:07Z
updated_at: 2026-12-06T21:29:28Z
parent: ksk-nqp5
---

Slice 1 of docs/exclude-object-proposal.md (sections 3-5, 8, 10). EXCLUDE_OBJECT_DEFINE/START/END become built-ins (leave HARMLESS/HARMLESS_EXTENDED; move the tests that used them as harmless words), ObjectCell on JobHandle, dropping in Interpreter (G0/G1/G2/G3/G4/G10/G11 dropped, file position V, E in both modes, retraction balance B, G92 against V), rejoin (retract side, Z up, folded travel or separate travel, Z down, unretract side), EXCLUDE_OBJECT G-code form and console allow-list, job summary line. Implement the user's decisions recorded in ksk-nqp5 (the proposal's section 13). Motion-relevant: strongest model, independent review.

- [x] markers parsed (NAME bare/double/single quoted, CENTER, POLYGON, limits, notes never stop a print)
- [x] object table and excluded set shared with JobHandle
- [x] dropped stretch and rejoin
- [x] EXCLUDE_OBJECT command and allow-list
- [x] simulator tests of section 8 (all but API/CLI/web)
- [x] user guide 06/07 and docs/config.md harmless list; proposal as-built section

## Summary of Changes

Built on the simulator (2026-12-06), as `docs/exclude-object-proposal.md` section 14 "As built" describes:

- `kiseki-config`: `EXCLUDE_OBJECT_DEFINE`, `_START`, `_END` and `EXCLUDE_OBJECT` are built-in commands (`BUILTIN_COMMANDS`); `HARMLESS_EXTENDED` keeps only `SET_PRINT_STATS_INFO`; a macro with one of those names is a load error. The tests that used the labels as harmless words now use `SET_PRINT_STATS_INFO`.
- `kiseki-gcode` `objects.rs`: tolerant marker parser (bare, `"..."` or `'...'` values, whitespace inside CENTER/POLYGON, closing point dropped; anything unreadable a note, also lexer errors), strict `EXCLUDE_OBJECT` request; `ObjectTable`/`ObjectCell` with limits 1024 objects, 512 points per outline, 65 536 per job; request rules (no labels, unknown name with the first 20 names, idempotent, last object refused).
- The gate in `Interpreter::execute` and the job's arc path: dropping (G0-G3, G4, G10/G11; file position, E in both modes, G92 against the file position, retraction balance, file retraction state, feeds), M114 reports the file position; rejoin: balance retract side and G10, Z up first, folded travel or separate travel, Z down, balance push and G11. Departure: lines read after END that move neither X nor Y and deposit nothing, and G10/G11, join the open stretch (OrcaSlicer's `G1 Z.6` before each travel would otherwise send the toolhead to the excluded object's last X/Y).
- Job: one table per job, `JobHandle::objects()` / `exclude_object()`, `EXCLUDE_OBJECT` on the console allow-list, `excluded objects: ...` at the end, `JobReport.objects`; the interpreter handed back has no table.
- Test files: reduced OrcaSlicer output `configs/printers/orca-exclude-object.gcode`, `-arcs`, `-by-object`. Tests: `crates/kiseki-gcode/tests/exclude_object.rs` (21 tests, plain vs excluded runs compared line by line, geometry of committed moves) and unit tests in `objects.rs`.
- Docs: user guide 06, 07, 09 (console list), 12 (macros), `docs/config.md`, the proposal (O1 settled for OrcaSlicer, section 14 as built), `docs/dev/12-status.md`.

No hwtest bean: no hardware-dependent claim (O3 stays for a real print after slice 2).


## Fix round (review of 92884a88)

- The retraction balance is the change of the file's retraction depth over the stretch (kept job-wide on every G0-G3 with E: a retraction adds, any forward E takes off, never below 0), so extra length on restart inside an excluded object no longer adds up into one push (proposal section 14, departure 7).
- A stretch open at the end of the file, or before M18/M84, ends where the toolhead waits: retract side and Z up only; G28 of every axis: Z up and the balance, no travel (departure 8). The line-by-line comparison checks the end of the file too.
- EXCLUDE_OBJECT refuses a second NAME and an unclosed single quote; markers keep the first NAME and skip an unclosed single-quoted NAME; a joined single-quoted name gets a note; label notes capped at 20 per job; the last-object rule stated exactly in user guide 07 and the proposal (departures 9, 10).
- Tests: eof_park_after_the_last_object_excluded, restart_extra_length_does_not_add_up, motors_released_after_the_last_object_excluded, full_homing_in_a_stretch_does_not_travel_first, the arcs file as a job equal to the compared run, unit tests duplicate_and_unclosed_names, label_notes_are_capped.
