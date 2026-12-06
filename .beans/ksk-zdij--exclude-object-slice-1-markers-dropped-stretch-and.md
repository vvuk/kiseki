---
# ksk-zdij
title: 'Exclude object slice 1: markers, dropped stretch and rejoin in the G-code layer'
status: todo
type: task
created_at: 2026-12-06T19:44:07Z
updated_at: 2026-12-06T19:44:07Z
parent: ksk-nqp5
---

Slice 1 of docs/exclude-object-proposal.md (sections 3-5, 8, 10). EXCLUDE_OBJECT_DEFINE/START/END become built-ins (leave HARMLESS/HARMLESS_EXTENDED; move the tests that used them as harmless words), ObjectCell on JobHandle, dropping in Interpreter (G0/G1/G2/G3/G4/G10/G11 dropped, file position V, E in both modes, retraction balance B, G92 against V), rejoin (retract side, Z up, folded travel or separate travel, Z down, unretract side), EXCLUDE_OBJECT G-code form and console allow-list, job summary line. Implement the user's decisions recorded in ksk-nqp5 (the proposal's section 13). Motion-relevant: strongest model, independent review.

- [ ] markers parsed (NAME bare/double/single quoted, CENTER, POLYGON, limits, notes never stop a print)
- [ ] object table and excluded set shared with JobHandle
- [ ] dropped stretch and rejoin
- [ ] EXCLUDE_OBJECT command and allow-list
- [ ] simulator tests of section 8 (all but API/CLI/web)
- [ ] user guide 06/07 and docs/config.md harmless list; proposal as-built section
