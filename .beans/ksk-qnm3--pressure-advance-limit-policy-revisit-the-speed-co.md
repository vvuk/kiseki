---
# ksk-qnm3
title: 'Pressure advance limit policy: revisit the speed cost'
status: todo
type: task
priority: normal
created_at: 2026-12-01T04:56:49Z
updated_at: 2026-12-01T04:56:49Z
---

The user accepted slow-not-clip (decisions.md, shaping section, 2026-11-30) but wants the cost looked at: the Trident example prints at 18 of 30 mm/s filament speed at K 0.05, smooth time 0.04. Find whether the bound (K R + 2 (K/w) J, R and J as in the row) is tighter than needed, and whether a less conservative proof keeps the extruder limits on the wire without clipping the advance.
