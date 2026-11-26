---
# blt-wqu8
title: Clock sync on hardware
status: todo
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T07:58:54Z
parent: blt-ekw6
blocked_by:
    - blt-afx2
---

Device tick counter from a hardware timer; host clock fit against the real board. Measure offset/rate stability and jitter over USB.

- [x] Hardware Clock impl
- [x] bullet-cli clock reports fit and residuals
- [ ] Results in design doc


Note: the hardware clock is TIM2 at 8 MHz (blt-afx2) and `bullet-cli --serial <dev> clock` prints rate, ppm and max residual; it works on the pty simulator. Measuring on the board remains.

- [ ] hardware check: see docs/hardware-test-queue.md #7, #8
