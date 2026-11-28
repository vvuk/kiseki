---
# ksk-olj4
title: Quad gantry levelling (four Z motors, gantry)
status: todo
type: feature
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-11-28T17:20:27Z
---

Voron 2.4: four Z motors carry a flying gantry, the bed is fixed. The z-tilt maths (plane at each pivot minus the mean) applies unchanged with four pivots (each moves by the plane at its belt anchor), but the probe moves with the gantry: the measured heights are relative to a gantry that the corrections tilt, so the sign and geometry need deriving, and the config wants per-corner points. Also two-motor Z (a line: only the tilt along the pivot axis is correctable; z-tilt refuses fewer than three motors today). Found by ksk-o3tw.
