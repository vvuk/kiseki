---
# ksk-1aom
title: Eddy probe for Z tilt and probing at a point
status: todo
type: feature
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-11-28T17:20:27Z
---

z-tilt refuses the eddy probe (endstop eddy-probe=) today. Eddy probing at a point could be a stationary reading through the calibrated map at a fixed height (no descent, much faster) or a triggered descent as for homing; decide, reuse the probe's own offset instead of probe-offset, and extend the simulator (its eddy height ignores the bed tilt model). Found by ksk-o3tw.
