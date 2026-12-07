---
# ksk-nqp5
title: 'Exclude object: cancel one object of a running print'
status: completed
type: feature
priority: normal
created_at: 2026-12-06T17:35:04Z
updated_at: 2026-12-07T00:06:28Z
---

Feature-parity gap found 2026-12-06 (no bean existed). A job file that labels its objects (slicer object definitions and start/end markers) lets the user cancel one failed object while the rest of the plate prints: moves inside an excluded object are dropped, with the extruder position and the toolhead position kept consistent across the dropped stretch.

Design from the slicers' documented output only (clean-room: no other firmware's code or docs).

- [x] design: which G-code markers are accepted, state kept across pause/resume, interaction with the lookahead queue and pressure advance at the dropped stretch
- [x] G-code layer: object definitions, start/end, exclude command
- [x] API (object list with outlines, excluded set), kiseki-cli, web control page (pick an object on a plate view)
- [x] simulator tests: excluded object produces no extrusion, positions exact afterwards
- [x] docs


## Design (2026-12-06)

Proposal: docs/exclude-object-proposal.md (PROPOSED; 8 decisions for the user in its section 13, OPEN points in section 12, sample slicer files needed for O1). Slices: ksk-zdij (G-code layer), ksk-wt1c (API, daemon, kiseki-cli), ksk-td3j (web plate view).


Decisions 2026-12-06: the user accepted all eight as recommended, and the macro-name behaviour change (proposal section 13). M486 follow-up: ksk-zcxx (draft). O1 marker syntax stays OPEN, pending sample files.

Slice 1 (ksk-zdij) built 2026-12-06 on the simulator: proposal section 14 "As built"; O1 settled for OrcaSlicer (PrusaSlicer still open).

Slice 2 (ksk-wt1c) built 2026-12-06 on the simulator: proposal section 15. Real print with an exclusion: hwtest 282 (ksk-0wf1).

## Summary of Changes

Built on the simulator and landed 2026-12-06; nothing has run on hardware.

- Design: docs/exclude-object-proposal.md, eight user decisions (2026-12-06), as-built sections 14-16.
- Slice 1 (ksk-zdij): EXCLUDE_OBJECT_DEFINE/START/END read as built-ins, EXCLUDE_OBJECT NAME=, skipped stretch with file-position tracking, retraction-depth replay, rejoin with Z up first.
- Config option (ksk-iro8): exclude-object { retraction-correction #false }.
- Slice 2 (ksk-wt1c): job.objects, job.exclude_object, job status fields, kiseki-cli objects / exclude.
- Job identifier (ksk-6b6k): job.exclude_object bound to one job.
- Slice 3 (ksk-td3j): Objects panel with plate view on the web control page; checked by component tests only, not seen in a browser.

Remaining: hwtest 282 (ksk-0wf1: a real print with an exclusion, and the web panel in a browser). Follow-ups: ksk-4k3l (takes-effect event), ksk-zcxx (M486, draft). Marker syntax is confirmed for OrcaSlicer 2.0.0 output only; PrusaSlicer output is unverified (no sample yet).
