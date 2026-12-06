---
# ksk-wkve
title: 'Bed mesh: adaptive area from slicer object labels'
status: todo
type: feature
priority: normal
created_at: 2026-12-06T19:51:04Z
updated_at: 2026-12-06T19:51:11Z
---

Follow-up of ksk-213c. The adaptive mesh (BED_MESH_CALIBRATE ADAPTIVE=1) takes the print area from the bounding box of the job file's extruding moves (crates/kiseki-gcode/src/extents.rs), so purge lines, skirts and brims count. Slicers also write object definitions (exclude-object labels with outlines or centres); using them would measure only the objects (and could follow object cancel). Needs: reading the slicer's object definitions in the pre-scan, a choice between objects only and objects plus purge, and object cancel (ksk-nqp5, not built) if it should shrink the area. Park until object cancel is designed.
