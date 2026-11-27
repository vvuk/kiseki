---
# blt-8ygf
title: Scheduled pin toggles measured on the logic analyser
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T19:03:48Z
parent: blt-ekw6
blocked_by:
    - blt-wqu8
---

Toggle a pin at host-chosen device ticks and measure real timing error against the 25 us cross-device placeholder target.

- [x] Hardware Pins impl with timer-driven scheduling (from the motion interrupt; 0..50 us resolution, compare channel = blt-ek1u)
- [ ] Logic analyser capture (user) — hardware check: see docs/hardware-test-queue.md #11, #12
- [ ] Results in design doc

## Summary of Changes (firmware; hardware verification pending)

- Exposed pins: board `led`s (SKR: pin 0 = STATUS, PD8) plus build-chosen
  spare header pins (`KISEKI_SPARE_PINS=IO.1` -> pin 1 = PD5). Heaters, fans
  and `output`s are never exposed. 8 schedule slots.
- fw-core's pin schedule runs inside the 20 kHz SysTick interrupt, so an edge
  is 0..50 us late plus latency; this misses the 25 us placeholder target by
  design until blt-ek1u (TIM2 compare). Status LED blink stops at the first
  host toggle of it.
- Test procedure with a concrete kiseki-cli `call` sequence: test 11 in
  docs/hardware-test-queue.md (no kiseki-cli change needed).
