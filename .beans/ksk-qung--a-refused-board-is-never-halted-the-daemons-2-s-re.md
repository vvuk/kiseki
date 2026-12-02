---
# ksk-qung
title: 'A refused board is never halted: the daemon''s 2 s retries restart its host-loss timer forever'
status: todo
type: bug
created_at: 2026-12-02T03:53:29Z
updated_at: 2026-12-02T03:53:29Z
---

Found by the delta review of the firmware build tool's slice 4 (2026-12-01); true before that change too. A board the host refuses at bring-up (id, previous-id, schema hash, build hash) is identified and dropped, never halted. Any request restarts its host-loss timer, so the daemon's 2 s retry loop keeps restarting the 5 s timer. If the previous host died without shutting down, that board's drivers stay enabled with nothing bounding it (heaters are bounded by the device: each heater command lapses after at most 3 s). Fix idea: send a refused board a halt (or a short host timeout) before dropping it; check which request is acceptable to an image with a mismatching schema. Safety-relevant: opus build and review.
