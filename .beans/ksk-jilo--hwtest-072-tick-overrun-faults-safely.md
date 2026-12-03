---
# ksk-jilo
title: "hwtest 072: Tick overrun faults safely"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 72 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 72" or "#72" mean this bean).

Implementation: ksk-puy1 (named in the queue section "Step rate (69-73)"; the test itself names no bean)

- [ ] **Closes:** PROPOSED decision "motion tick overrun is a StopMotion
  fault".
- **Equipment:** debug probe.
- **Do:** add a test build that busy-waits 60 us in the tick (once, then
  on every tick) and start a stream on a motor.
- **Expected:** one overrunning tick does not fault (count rises in the
  log line); `Late` `StopMotion` from `System` only after 3 consecutive
  overruns, detail > 400 (cost in device ticks); motion stops, drivers
  stay enabled, USB still answers; no fault while idle.
