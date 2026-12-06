---
# ksk-k7n4
title: 'hwtest 124: Octopus H723: socket line bit timing on the analyser, with motion running'
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:35:18Z
parent: ksk-8oub
---

Hardware test 124 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 124" or "#124" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** the software UART timing argument (docs/tmc2209.md "Socket
  lines").
- **Do:** analyser on PC4 (MOTOR0 line) and a STEP pin. Socket jobs are refused
  while a motor moves, so: (a) `driver read 0 IOIN` in a loop while idle; (b)
  start a long move on MOTOR1 and issue `driver read 0 IOIN` during it; (c)
  measure the masked window: STEP bursts of a move started right after a read.
- **Expected:** (a) bits 8.68 us +- 0.4 us from each start edge, no gaps inside
  a byte, gaps between request bytes < 50 us, the reply sampled cleanly
  (no `Bus`/`NoReply` over 1000 reads); (b) `MotorActive`, no bytes on PC4
  while MOTOR1 steps; (c) no `Late` fault; motion tick lateness
  (the firmware's 10 s tick-stats log) <= 1.5 ms only around reads.



## Reasons for Scrapping

Superseded by ksk-exc3 (socket lines timed by DMA, no masked software UART, no quiet-device rule): the claims this test checked no longer hold by design. Replaced by hwtest 283 (bit timing, release, decoding) and hwtest 284 (reads during motion and homing, tick lateness).
