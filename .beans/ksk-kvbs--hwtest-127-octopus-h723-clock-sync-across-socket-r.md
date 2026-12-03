---
# ksk-kvbs
title: "hwtest 127: Octopus H723: clock sync across socket reads"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 127 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 127" or "#127" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** TIM2 timebase claim (masked windows lose no ticks).
- **Do:** with a module in socket 0, `$DEVICE driver read 0 IOIN` 1000 times while
  the CLI logs the clock model residual and drift.
- **Expected:** no residual step or drift change at reads; residual as in 114.
