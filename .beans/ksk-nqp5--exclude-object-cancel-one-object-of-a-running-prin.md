---
# ksk-nqp5
title: 'Exclude object: cancel one object of a running print'
status: todo
type: feature
created_at: 2026-12-06T17:35:04Z
updated_at: 2026-12-06T17:35:04Z
---

Feature-parity gap found 2026-12-06 (no bean existed). A job file that labels its objects (slicer object definitions and start/end markers) lets the user cancel one failed object while the rest of the plate prints: moves inside an excluded object are dropped, with the extruder position and the toolhead position kept consistent across the dropped stretch.

Design from the slicers' documented output only (clean-room: no other firmware's code or docs).

- [ ] design: which G-code markers are accepted, state kept across pause/resume, interaction with the lookahead queue and pressure advance at the dropped stretch
- [ ] G-code layer: object definitions, start/end, exclude command
- [ ] API (object list with outlines, excluded set), kiseki-cli, web control page (pick an object on a plate view)
- [ ] simulator tests: excluded object produces no extrusion, positions exact afterwards
- [ ] docs
