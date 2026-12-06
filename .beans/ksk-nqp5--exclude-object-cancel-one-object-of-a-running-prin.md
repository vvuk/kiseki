---
# ksk-nqp5
title: 'Exclude object: cancel one object of a running print'
status: in-progress
type: feature
priority: normal
created_at: 2026-12-06T17:35:04Z
updated_at: 2026-12-06T21:04:41Z
---

Feature-parity gap found 2026-12-06 (no bean existed). A job file that labels its objects (slicer object definitions and start/end markers) lets the user cancel one failed object while the rest of the plate prints: moves inside an excluded object are dropped, with the extruder position and the toolhead position kept consistent across the dropped stretch.

Design from the slicers' documented output only (clean-room: no other firmware's code or docs).

- [x] design: which G-code markers are accepted, state kept across pause/resume, interaction with the lookahead queue and pressure advance at the dropped stretch
- [x] G-code layer: object definitions, start/end, exclude command
- [ ] API (object list with outlines, excluded set), kiseki-cli, web control page (pick an object on a plate view)
- [x] simulator tests: excluded object produces no extrusion, positions exact afterwards
- [ ] docs


## Design (2026-12-06)

Proposal: docs/exclude-object-proposal.md (PROPOSED; 8 decisions for the user in its section 13, OPEN points in section 12, sample slicer files needed for O1). Slices: ksk-zdij (G-code layer), ksk-wt1c (API, daemon, kiseki-cli), ksk-td3j (web plate view).


Decisions 2026-12-06: the user accepted all eight as recommended, and the macro-name behaviour change (proposal section 13). M486 follow-up: ksk-zcxx (draft). O1 marker syntax stays OPEN, pending sample files.

Slice 1 (ksk-zdij) built 2026-12-06 on the simulator: proposal section 14 "As built"; O1 settled for OrcaSlicer (PrusaSlicer still open).

Slice 2 (ksk-wt1c) built 2026-12-06 on the simulator: proposal section 15. Real print with an exclusion: hwtest 282 (ksk-0wf1).
