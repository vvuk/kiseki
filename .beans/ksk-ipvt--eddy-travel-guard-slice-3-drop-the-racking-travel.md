---
# ksk-ipvt
title: 'Eddy travel guard slice 3: drop the racking travel clearance for the eddy path while the guard is on; narrow ksk-yieg to the switch path'
status: todo
type: task
created_at: 2026-12-07T04:19:16Z
updated_at: 2026-12-07T04:19:16Z
parent: ksk-qu3e
blocked_by:
    - ksk-3mdo
---

Slice 3 of docs/eddy-travel-guard-proposal.md (PROPOSED; user decision 8). kiseki-config ztilt.rs: the rule scan-height >= max(max-skew, max-total-correction) + 1 is skipped for an eddy Z endstop with the guard on (the reading window rule stays); config tests; config.md; bed-probing-proposal pointer; ksk-yieg narrowed to the switch path.
