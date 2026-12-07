---
# ksk-xv46
title: 'Z tilt coarse: eddy travels after a coarse step run at 50 mm/s (about 12 s per step): a faster way to keep X/Y homed on a guard stop'
status: draft
type: task
created_at: 2026-12-07T22:51:42Z
updated_at: 2026-12-07T22:51:42Z
parent: ksk-dscn
---

Slice 1 (ksk-kejx) runs the eddy passes and parks after a coarse step at KEEP_HOMED_SPEED until the hand-over, so a guard stop (mis-declared pivots tilting the bed further) keeps X and Y homed and the undo can park over the pivots' centre. Cost on the eddy fixture: a coarse step with its pass about 16 s of virtual time instead of about 4 to 5. Options: slow only the first travel of the pass after a step; re-home X/Y inside the undo; raise KEEP_HOMED_SPEED once hwtest 'abrupt stop at speed keeps steps' measures it. Optimisation, not needed for correctness.
