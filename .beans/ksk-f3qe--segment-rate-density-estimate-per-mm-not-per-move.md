---
# ksk-f3qe
title: Segment-rate density estimate per mm, not per move
status: todo
type: task
created_at: 2026-11-28T19:21:00Z
updated_at: 2026-11-28T19:21:00Z
---

The planner learns seg_density as an average of segments per move. Mesh pieces of travel moves and Z hops merge into very few segments, which lowers the average and raises the cap on dense short arcs (14.6 to 21.6 mm/s on a 0.1 mm arc on the Ender). A fine mesh (5 mm cells) adds many near-empty pieces; dense arcs just below the kink threshold could then be under-estimated, and the only backstop is the below_guarantee warning. Learn density per mm of path (or per piece class), or leave pieces under one segment out of the average. Regression test: 49x49 mesh and dense 0.1 mm arcs at 32 microsteps on the Trident, assert the least queued motion is at least the guarantee. References ksk-4h5c and ksk-7dhw (segment-rate limit), ksk-lddy (mesh).
