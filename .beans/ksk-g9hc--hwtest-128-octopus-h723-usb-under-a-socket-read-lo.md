---
# ksk-g9hc
title: "hwtest 128: Octopus H723: USB under a socket read loop"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 128 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 128" or "#128" mean this bean).

Implementation: ksk-4jsr (named in the queue section "Octopus V1.1 H723 socket lines (122-131)"; the test itself names no bean)

- [ ] **Closes:** USB tolerance of the masked window (OTG FS NAKs meanwhile).
- **Do:** run a 1000-read loop on socket 0, interleaved with other host requests
  (`identify`, input reads), and run `lsusb -v` on the device (control
  transfers) during the loop.
- **Expected:** no disconnect, no CDC errors, every request answered.
