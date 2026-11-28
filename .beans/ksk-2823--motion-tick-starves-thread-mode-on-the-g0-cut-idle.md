---
# ksk-2823
title: 'Motion tick starves thread mode on the G0: cut idle cost, measure it, guard against overrun'
status: in-progress
type: bug
priority: high
created_at: 2026-11-28T23:33:28Z
updated_at: 2026-11-28T23:46:47Z
---

Found by ksk-sta8 (hardware test 17, SKR Mini E3 V3.0): the SysTick motion body at 20 kHz costs at least its 50 us period with nothing configured (measured max 443 device ticks against 400), so USB never enumerates.

- [x] Part A: cut the idle cost (probe batch interval precomputed, early-outs, Pwm subtraction, flash prefetch, supervisor_lost no per-tick work)
- [x] Part A: disassembly check of the idle path
- [x] Part B: fix tick statistics, add typical figure
- [x] Part B: tick-profile feature with fw-core phase hook
- [x] Part C: tick-overrun guard (fw-support logic + tests, wrapper, TickOverrun fault, lockout in fw-core, sim injection + test, LED)
- [x] Docs: decisions, hardware test queue, fw/README, thermal liveness
- [x] Checks

- [ ] Hardware: tests 148-150 (idle cost, slow-tick trip, four motors)
- [ ] Release profile opt-level 3 (separate commit)
