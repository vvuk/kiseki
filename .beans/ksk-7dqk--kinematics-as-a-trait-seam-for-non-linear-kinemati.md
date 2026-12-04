---
# ksk-7dqk
title: Kinematics as a trait (seam for non-linear kinematics)
status: todo
type: task
priority: high
created_at: 2026-12-04T04:43:22Z
updated_at: 2026-12-04T04:43:22Z
---

`crates/kiseki-machine/src/kinematics.rs` is a linear matrix (`m = M p`, rows per stepper, least-squares inverse). Callers use `row()` and `axis_motors()` directly, and the single-move planner and lookahead rely on linearity (one order-2 segment per phase; per-axis limits over a constant direction share `|u_i|`).

Turn `Kinematics` into a trait before more code depends on the matrix form, so a non-linear kinematics (delta, polar) can be added later as a host-only change.

Scope:
- Trait with motors-from-toolhead, toolhead-from-motors, axis/homing motor grouping, and a way to ask whether the kinematics is linear (exact segment mapping) or needs fitted segments.
- Cartesian and CoreXY implement it; behaviour unchanged, bit-identical segments.
- Move callers of `row()` / matrix internals behind the trait (planner, lookahead limits, homing, mirror/position).
- No delta implementation here; no wire or evaluator change.

Done when: everyday checks pass, no segment output changes in the sim tests, kinematics.rs module docs and docs/motion.md describe the seam.
