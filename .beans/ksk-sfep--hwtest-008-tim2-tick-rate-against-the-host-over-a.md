---
# ksk-sfep
title: "hwtest 008: TIM2 tick rate against the host over a long interval"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 8 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 8" or "#8" mean this bean).

Implementation: blt-wqu8

- [ ] **Closes:** blt-wqu8 (rate plausibility).
- **Do:** `$DEVICE --serial $DEV call kiseki/clock; date +%s.%N`, wait 10
  minutes, repeat. Rate = delta ticks / delta seconds (add 2^32 if the tick
  wrapped; it wraps every 537 s, so wait less than that or count wraps).
- **Expected:** within ~100 ppm of 8 000 000 and consistent with test 7's ppm
  (the USB round trip adds about 1 ms of uncertainty to each reading, i.e.
  ~2 ppm over 10 minutes).
