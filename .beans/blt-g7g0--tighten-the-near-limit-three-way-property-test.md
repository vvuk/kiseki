---
# blt-g7g0
title: Tighten the near_limit_three_way property test
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:10:43Z
parent: blt-dxq9
---

crates/bullet-motion-eval/tests/prop.rs: the near-limit generator never produces nonzero d1, or d2 and d3 nonzero together, so a mixed-term overflow would slip past it.

- [x] Generator covers nonzero d1, d2, d3 together near the limits
- [x] Tests still pass (or a real bug is filed)

## Summary of Changes

`near_limit()` now generates nonzero d1, d2 and d3 together, with durations 3..=MAX_CUBIC_DURATION and start positions up to ±2^84 raw. Random weights split each of the three range bounds (position, d1, d2) between the terms, and the total stays at 50-90% of each limit. `near_limit_three_way` asserts that all three terms are nonzero, and compares the sample loop, the closed form and an independent i128 reference bit for bit. It passes, so no bug was found.
