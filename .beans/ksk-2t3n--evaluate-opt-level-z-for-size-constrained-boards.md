---
# ksk-2t3n
title: Evaluate opt-level z for size-constrained boards
status: todo
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-11-28T08:14:50Z
parent: ksk-3nj3
---

opt-level z saves ~6.3K (~18.6K with defmt off). Consider z globally with s/3 for hot motion crates via profile.release.package. Measure motion tick (SysTick) timing before adopting.
