---
# blt-g7g0
title: Tighten the near_limit_three_way property test
status: todo
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

crates/bullet-motion-eval/tests/prop.rs: the near-limit generator never produces nonzero d1, or d2 and d3 nonzero together, so a mixed-term overflow would slip past it.

- [ ] Generator covers nonzero d1, d2, d3 together near the limits
- [ ] Tests still pass (or a real bug is filed)
