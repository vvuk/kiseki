---
# blt-8pad
title: 'Design: where input shaping and pressure advance sit relative to segment fitting'
status: todo
type: task
priority: low
created_at: 2026-11-26T07:42:49Z
updated_at: 2026-11-26T07:42:49Z
---

Prior art (docs/prior-art.md): Prunt shapes sampled axis positions on host before the motor transform. Bullet sends per-motor polynomials, so shaping/PA must be applied before fitting segments. Choose analytic (sum of shifted polynomials) vs sample-and-refit, and the error budget, when designing the host planner.
