---
# ksk-213c
title: 'Bed mesh: adaptive mesh over the print area only'
status: todo
type: feature
created_at: 2026-11-28T18:23:43Z
updated_at: 2026-11-28T18:23:43Z
---

Follow-up of ksk-lddy. Measure only the region the print uses (from the G-code's extents or slicer object labels), with the grid density of the config, to save probing time. Needs: the print extents before the start G-code, a mesh region per run (today bed-mesh min/max are fixed in the config).
