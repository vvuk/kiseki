---
# ksk-hmok
title: 'Eddy travel guard slice 2: probing guard setting (covered slope or distance), guard on the Z descent, Z tilt re-home travel and eddy homing''s xy move'
status: todo
type: task
priority: normal
created_at: 2026-12-07T04:19:16Z
updated_at: 2026-12-07T05:21:17Z
parent: ksk-qu3e
blocked_by:
    - ksk-3mdo
---

Slice 2 of docs/eddy-travel-guard-proposal.md (PROPOSED; name and default are user decisions 2-4). kiseki-config: probing { guard-height <mm> | "off" } eddy only, validated per procedure at load and at run time for probe-at (0 < g <= scan-height - D - 0.25), default min(1.0, (scan-height - D)/2); kiseki-machine: guard the Z descent to scan-height (triggered Z move), Z tilt's travel back to the homing point, eddy Z homing's move to xy-position; config.md, user 03; tests.


## User direction (2026-12-06): two ways to set the guard

Replaces the single `guard-height` idea above (names, units and defaults still PROPOSED, decisions 2-4 of the proposal). The guard amount is settable in two forms:

- (a) a **slope** in percent that the guard must cover;
- (b) a **distance**: the travel stops when the eddy reading comes closer than it (for example 1.5 mm).

Worked through in docs/handoff/ksk-3mdo.md 'Fix round 1' (finding 1) and the proposal's 'Coverage by direction' / 'Config surface'. Proposed rules for this slice:

- slope s -> per travel g = s (L + d) + c, L = the travel's nozzle lead (-offset . u, 0 when the coil leads), d = probing speed x 11 ms, c = 0.1 mm;
- both given: the larger distance wins, per travel;
- load check per procedure (depth D): the worst direction (L = |offset|) must satisfy g <= scan-height - D - 0.25, else refuse naming the scan-height that would cover the slope (g + D + 0.25); the distance alone keeps 0 < g <= scan-height - D - 0.25; g inside the calibration range at run time;
- proposed default: today's distance min(1.0, (scan-height - D)/2) and a slope of 2.5 %, larger wins (every config that loads today still loads; Ender worst direction g 1.14 at 2.5 %, limit 1.25; 2 % would not protect the Ender's +X side, where contact starts at 2.13 % with the bed tied to Z 0 at the homing point).

Numbers: Ender (|offset| 41.2, 50 mm/s): 3 % -> g 1.35, scan-height >= 2.65; 5 % -> g 2.19, scan-height >= 3.45 (+X alone: 2.6 and 3.4). Trident eddy fixture (|offset| 20, 200 mm/s): 3 % -> g 0.77, 5 % -> g 1.21, scan-height 3 covers both.
