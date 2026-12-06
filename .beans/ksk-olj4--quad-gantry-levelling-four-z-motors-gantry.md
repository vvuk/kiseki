---
# ksk-olj4
title: Quad gantry levelling (four Z motors, gantry)
status: todo
type: feature
priority: normal
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-12-06T22:10:39Z
---

Voron 2.4: four Z motors carry a flying gantry, the bed is fixed. The z-tilt maths (plane at each pivot minus the mean) applies unchanged with four pivots (each moves by the plane at its belt anchor), but the probe moves with the gantry: the measured heights are relative to a gantry that the corrections tilt, so the sign and geometry need deriving, and the config wants per-corner points. Also two-motor Z (a line: only the tilt along the pivot axis is correctable; z-tilt refuses fewer than three motors today). Found by ksk-o3tw.


## Bed probing (2026-12-06)

Measure the corners through Inner::measure_bed (ksk-k2ic, docs/bed-probing-proposal.md): it returns the bed surface Z in the Z frame at the probe X/Y (+ = bed higher), switch or eddy; the gantry geometry and sign stay with QGL.
