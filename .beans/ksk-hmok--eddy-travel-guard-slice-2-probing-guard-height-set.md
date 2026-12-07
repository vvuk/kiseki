---
# ksk-hmok
title: 'Eddy travel guard slice 2: probing guard setting (covered slope or distance), guard on the Z descent, Z tilt re-home travel and eddy homing''s xy move'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:16Z
updated_at: 2026-12-07T09:58:19Z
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

## Summary of Changes

Built on the simulator (handoff docs/handoff/ksk-hmok.md; proposal 'As built: slice 2'). kiseki-config: probing { guard-height <mm> | "off"; guard-slope <percent> } (TravelGuard, GuardNeed, guard_problem): default distance min(1, (scan-height - D)/2), default slope 2.5 % (DEFAULT_GUARD_SLOPE_PCT, not yet confirmed by the user), the larger per travel; the guard height at most scan-height - D - 0.25 for a set distance and for the slope's worst case (nozzle leading by |offset| at the probing speed, or the Z descent), refused at load (Z tilt, bed mesh, probe-at when neither is configured) and at run time before motion, naming the scan-height that covers the slope; strict KDL errors (range, "off" with a slope, slope with offset 0 0, switch Z endstop). kiseki-machine: guarded_travel generalised to a 3-D straight move (GuardedTravel, GuardLift); guarded Z descent to scan-height, eddy Z homing's move to xy-position (also Z tilt's travel back; a reading and a lift first when already within g + 0.25; a stop is a homing failure), guard off = plain moves; GuardStop gains travel, trigger_z, stop_z, bed_height Option; eddy homing approach: less than half a Z microstep left counts as at the bound. Tests: kiseki-config tests/travel_guard.rs (7), kiseki-machine tests/eddy_guard.rs (22, of which 7 new; the slice 1 known-limit test changed to ender_nozzle_leading_side_is_protected_at_the_default_slope); golden/shaping tests pinned with the guard off. Hardware: hwtests 292 (Part B updated), 294 (c added), 299 (new, ksk-r40a).



## Fix round 1 (review of slice 2)

Rebased onto main 03c74c31 (the approach-bound conflict resolved to main's whole-microstep line; hwtest 296 renumbered to 299). Finding 1 (blocker): the slope's guard height of an X/Y move no longer depends on the travel direction: lead |offset| + v x 11 ms for every X/Y move (re-derived in the proposal, 'The slope rule and coverage'); GuardSpeeds (probing speed, Z travel speed, kinematics max-velocity) shared by the load check and the run time (finding 4); a guard stop in G28 / G28 Z unhomes every axis and the record and message say so (finding 2); at most one blind lift of an unhomed Z by the guard until Z homes (finding 3); the approach-floor test (finding 5); wording and doc notes (6, 7, 8). Ender covered up to 2.5 % in every direction (g 1.145 on X/Y moves, 1.186 descent), Trident eddy fixture 3.86 %. Tests: oblique-slope tests (both kinematics, both offset signs), the homing move at max-velocity (config and machine), G28 after a guard stop with Z unhomed, the floor test. Handoff docs/handoff/ksk-hmok.md 'Fix round 1'.


Delta review (review2) minors 1-4 fixed with ksk-ipvt (branch eddy-guard-s3, 'ksk-hmok follow-up' commit).
