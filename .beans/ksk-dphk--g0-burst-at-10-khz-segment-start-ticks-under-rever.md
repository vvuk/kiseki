---
# ksk-dphk
title: 'G0 burst at 10 kHz: segment-start ticks under reversal run over two periods (motion ticks lost at 14 steps/tick)'
status: in-progress
type: bug
priority: high
created_at: 2026-12-01T17:30:02Z
updated_at: 2026-12-01T17:37:40Z
---

Hardware test #186 (2026-12-01, SKR, drivers off): profile c at 14 steps/tick with four reversing motors lost 18 motion ticks; 2101 ticks over the period; longest tick 1738 of 800; no guard trip, no Late, positions bit-exact. Reversing-4 sweep: first failure at N=8 (1 tick lost, longest 1513), N=15 fails twice. Steady series clean to 25 on 1-4 motors (typical 552 at 4 motors, N=25). The long ticks are segment-start ticks (fast path 1637, lock holds about 5465); cause not found. The average cost model is not the limiter. Blocks deciding the SKR/EBB36 burst limits (ksk-afus). Results: ~/.cache/kiseki-bench-checkpoint/RESULTS-bench186-2026-12-01.md, bench186/.
