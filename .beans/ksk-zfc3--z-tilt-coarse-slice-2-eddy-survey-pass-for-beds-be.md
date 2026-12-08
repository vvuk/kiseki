---
# ksk-zfc3
title: 'Z tilt coarse slice 2: eddy survey pass for beds beyond the reading range within the caps'
status: draft
type: task
priority: deferred
created_at: 2026-12-07T18:02:20Z
updated_at: 2026-12-08T00:28:46Z
parent: ksk-ppoi
---

Only if the user picks decision 1 (b) of docs/ztilt-coarse-level-proposal.md. Design: section 9 (b): traverse at S + D_cap, guarded descent tripping at scan-height per point toward max(position-min, S - D_cap(p)), stationary reading; trip at arm or no trip by the floor = beyond the caps, refusal. Run only where a normal pass failed to read a point and X/Y stayed homed; else refusal naming Z_TILT_ADJUST COARSE=1. No repo config can have such a bed today (proposal section 2).


User decision 2026-12-07: decision 1 (a) chosen (no survey); this stays a draft future option for a config whose limits reach past the reading range.
