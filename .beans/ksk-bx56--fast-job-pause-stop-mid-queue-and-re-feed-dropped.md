---
# ksk-bx56
title: 'Fast job pause: stop mid-queue and re-feed dropped moves'
status: todo
type: task
created_at: 2026-11-27T20:50:11Z
updated_at: 2026-11-27T20:50:11Z
---

Pause currently drains the lookahead window (up to ~2 s late). A faster pause would use stop_motion and re-queue the dropped tail from the stopped pose, mapping it back to file lines. Optimisation; capability exists.
