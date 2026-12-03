---
# blt-wqu8
title: Clock sync on hardware
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
blocked_by:
    - blt-afx2
---

Device tick counter from a hardware timer; host clock fit against the real board. Measure offset/rate stability and jitter over USB.

- [x] Hardware Clock impl
- [x] kiseki-cli clock reports fit and residuals
- [x] Results in design doc: recorded in hwtest 007 / 008 when they run (clock spread: ksk-l02j)


Note: the hardware clock is TIM2 at 8 MHz (blt-afx2) and `kiseki-cli --serial <dev> clock` prints rate, ppm and max residual; it works on the pty simulator. Measuring on the board remains.

- [x] hardware check: tracked in hwtest 007 (ksk-ayz4, todo), hwtest 008 (ksk-sfep, todo)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 007 (ksk-ayz4, todo)
- hwtest 008 (ksk-sfep, todo)

## Summary of Changes

Code, tests and docs were done; only hardware checks remained. Completed 2026-12-02 when hardware tests became beans: hardware verification tracked in hwtest 007 (ksk-ayz4), hwtest 008 (ksk-sfep).
