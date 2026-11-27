---
# blt-ui4w
title: Kinematics and single-move planner
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:09Z
updated_at: 2026-11-27T02:33:58Z
parent: blt-qxvy
---

Cartesian/CoreXY linear kinematics, discrete trapezoid to rest, exact per-motor order-2 segments, multi-device common start.
- [x] kinematics
- [x] planner + segment builder
- [x] exactness tests
- [x] cross-device sync test

## Summary of Changes
kinematics.rs (linear rows, least-squares forward), planner.rs (continuous trapezoid, per-device whole-tick phases, exact order-2 segments per phase, rounding_bound), Machine::move_to (limits, homed/limits checks, microstep targets at n+1/2, common start instant over clock models, bit-exact end check). Measured: worst fit error 2.7e-4 usteps (bound 4.0e-4); cross-device start skew <= 5.6 us vs stated bound 58..77 us, end skew <= 74 us (< 1 motion tick). Follow-ups: blt-uofd, blt-03eq, blt-9vvg. Hardware check: #38.
