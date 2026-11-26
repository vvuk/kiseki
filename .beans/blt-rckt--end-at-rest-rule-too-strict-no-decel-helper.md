---
# blt-rckt
title: End-at-rest rule too strict; no decel helper
status: completed
type: bug
priority: normal
created_at: 2026-11-26T03:21:23Z
updated_at: 2026-11-26T03:30:07Z
parent: blt-dxq9
---

From review of the protocol v1 commit.

## Summary of Changes
- Shared rule `bullet_motion_eval::ends_at_rest`: |next delta| <= `END_D1_TOLERANCE` = 2^-16 µstep/tick. Justification: worst-case host rounding residual is about 2^-20 µstep/tick (d1 2^-33, n*d2 <= 2^-31, C(n,2)*d3 <= 2^-21), so the threshold has a 16x margin; at 2^-16 the motor would take 65 536 ticks to move one µstep. At stream end the device drops the residual (`Evaluator::stop`). Position is untouched, so the host mirror (which only tracks positions) stays bit-exact.
- Host helper `motion::decel_to_rest(v, n)`: d2 is rounded first, then d1 = -n*d2 on d1's grid, leaving a residual of at most one d1 quantum (2^-32).
- Found while testing: `validate` used the triangle bound |d1| + n|d2| <= 127, which rejected any deceleration from above 63.5 µstep/tick. For d3 = 0 the delta is linear, so it now checks the two end points exactly; this is sound because every intermediate delta lies between them. Cubic segments keep the triangle bound. New prop test `linear_delta_full_range` and unit test `linear_delta_bound_is_exact`.
- Tests: host `decel_to_rest_ends_within_tolerance` (>5000 cases: durations 1..2^24, |v| 0.001..126, both signs; worst residual <= 2^-32); fw-core `end_segment_within_tolerance_is_accepted`. The e2e planner now ends with `decel_to_rest` instead of a dwell.
