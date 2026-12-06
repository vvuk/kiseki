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

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean); retargeted for ksk-exc3 (socket lines timed by DMA: no masked window any more).

- [ ] **Closes:** clock sync is not disturbed by socket reads: each read holds thread mode for its transmit phase (460 us, docs/tmc2209.md "Socket lines"), which delays the device's answers to clock-sync requests, and its DMA adds AHB4 traffic; TIM2 itself is a hardware counter.
- **Do:** with a module in socket 0, `$DEVICE driver read 0 IOIN` 1000 times, idle and then during a long move, while the CLI logs the clock model residual and drift.
- **Expected:** no residual step or drift change at reads (delayed samples rejected or absorbed by the clock model); residual as in 114.
