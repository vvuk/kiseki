---
# ksk-m6is
title: 'hwtest 129: Octopus H723: socket reads refused while a group is armed'
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T22:35:18Z
parent: ksk-8oub
---

Hardware test 129 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 129" or "#129" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** the quiet precondition (`Device::socket_quiet`) on hardware.
- **Do:** start a homing move on an axis whose endstop is on the Octopus and,
  while it runs (or with a group joined by hand), `$DEVICE driver read 0 IOIN`.
- **Expected:** the read fails with the "Busy ... stop group" error; no bytes
  on PC4 (analyser); the homing stop is unaffected; after homing the read
  succeeds.



## Reasons for Scrapping

Superseded by ksk-exc3 (socket lines timed by DMA, no masked software UART, no quiet-device rule): the claims this test checked no longer hold by design. Replaced by hwtest 283 (bit timing, release, decoding) and hwtest 284 (reads during motion and homing, tick lateness).
