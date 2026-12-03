---
# ksk-2823
title: 'Motion tick starves thread mode on the G0: cut idle cost, measure it, guard against overrun'
status: completed
type: bug
priority: high
created_at: 2026-11-28T23:33:28Z
updated_at: 2026-12-02T12:00:00Z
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
- [x] Release profile opt-level 3 (separate commit)



## Hardware measurement (2026-11-28, SKR Mini E3 V3.0, flashed over SWD with probe-rs, opt-level 2, prefetch on)

- Enumerates on USB about 0.5 s after reset; identify and clock sync work (8000031.8 Hz, +3.98 ppm, max residual 2634 ticks).
- Idle tick cost: typical 183, max 255 device ticks of 400; no overruns.
- tick-profile typical per phase (includes measurement overhead): thermal 57, pins 41, reports 41, motion 33, stats 28, entry 16, host-watch 15, eddy-probe-flush 15, groups 14, sensors 7. host-watch max 2117 (host-loss action, one tick).
- Max entry lateness up to 18846 device ticks (2.3 ms): something in thread mode blocks SysTick; cause not found.
- Guard trip, stack high-water and cost while moving: not yet tested (hardware tests 148-150).
- Delta review: land; minors carried to the follow-up bean.



## Summary of Changes (stale-beans audit 2026-11-30)

Parts A-C are built and merged (idle cost cut, tick statistics and tick-profile, overrun guard with TickOverrun fault). Only the hardware tests remain: #148 (idle cost), #149 (slow-tick trip), #150 (four motors); measurements so far are in this bean and in the queue.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 148 (ksk-9zdi, todo)
- hwtest 149 (ksk-samf, todo)
- hwtest 150 (ksk-oezb, todo)
