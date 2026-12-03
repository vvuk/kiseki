---
# ksk-51x1
title: "hwtest 126: Octopus H723: error path with a module removed or unpowered"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 126 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 126" or "#126" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** bring-up error naming the socket.
- **Do:** (a) remove the module from a socket the config names as `tmc2209`;
  (b) refit it, motor power off (USB only); (c) jumpers in SPI mode: first,
  board unpowered and module out, measure DRIVERn_CS to GND and 3.3 V
  (expect only the jumper path, no low-impedance source), then fit a cheap
  module and run it.
- **Expected:** bring-up fails with "the module in socket MOTORn does not answer
  ... motor supply ..." for (a) and (b), and a `BadEcho` or no-answer message
  for (c); no motor enabled in any case.
