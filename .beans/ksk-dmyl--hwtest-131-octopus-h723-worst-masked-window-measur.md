---
# ksk-dmyl
title: 'hwtest 131: Octopus H723: worst masked window measured'
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:35:19Z
parent: ksk-8oub
---

Hardware test 131 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 131" or "#131" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** the 1.41 ms bound (`Timing::masked_read_ticks`).
- **Do:** no module in socket 0 (NoReply path, the longest wait), attach it by
  hand only after the 126 (c) pin check, run 100 reads, and read the motion
  tick's entry-lateness statistics (10 s tick-stats log) or toggle a spare
  GPIO around the masked section in a debug build.
- **Expected:** worst masked window <= 1.41 ms; tick lateness <= 1.5 ms only
  around reads.



## Reasons for Scrapping

Superseded by ksk-exc3 (socket lines timed by DMA, no masked software UART, no quiet-device rule): the claims this test checked no longer hold by design. Replaced by hwtest 283 (bit timing, release, decoding) and hwtest 284 (reads during motion and homing, tick lateness).
