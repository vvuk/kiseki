---
# blt-0gvp
title: More fractional bits for acceleration and jerk terms
status: draft
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

All of pos/d1/d2/d3 are Q32.32 (provisional). d2 and d3 are tiny per tick, so they need more fractional bits to avoid drift over long segments. Proposed: separate, wider fractional scaling for d2/d3. Awaiting user decision; needs an error analysis.

- [ ] User confirms direction
- [ ] Error analysis: worst-case position error vs. duration for candidate formats
- [ ] Change bullet-motion-eval and wire types
- [ ] Update property tests and limits
