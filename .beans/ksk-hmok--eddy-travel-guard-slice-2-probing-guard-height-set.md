---
# ksk-hmok
title: 'Eddy travel guard slice 2: probing { guard-height } setting, guard on the Z descent, Z tilt re-home travel and eddy homing''s xy move'
status: todo
type: task
created_at: 2026-12-07T04:19:16Z
updated_at: 2026-12-07T04:19:16Z
parent: ksk-qu3e
blocked_by:
    - ksk-3mdo
---

Slice 2 of docs/eddy-travel-guard-proposal.md (PROPOSED; name and default are user decisions 2-4). kiseki-config: probing { guard-height <mm> | "off" } eddy only, validated per procedure at load and at run time for probe-at (0 < g <= scan-height - D - 0.25), default min(1.0, (scan-height - D)/2); kiseki-machine: guard the Z descent to scan-height (triggered Z move), Z tilt's travel back to the homing point, eddy Z homing's move to xy-position; config.md, user 03; tests.
