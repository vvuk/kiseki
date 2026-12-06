---
# ksk-btil
title: Should pressure advance set inside a job be restored at the job's end like the shapers?
status: draft
type: task
priority: normal
created_at: 2026-12-06T22:15:45Z
updated_at: 2026-12-06T22:33:17Z
parent: ksk-2xzs
---

Open point from docs/resonance-measurement-proposal.md section 9 (not part of user decision 9): PA_TOWER and SET_PRESSURE_ADVANCE/M900 inside a job leave their last value after the job. Slice 1a (ksk-w4zz) restores only the X/Y shapers (Machine::restore_shaping). If the user wants pressure advance job-scoped too, restore_shaping could carry it (the setter's live-change path makes a restore at rest the simple case). Needs a user decision first.
