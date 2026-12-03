---
# ksk-sh90
title: "hwtest 122: Octopus H723: TMC2209 modules answer on each of the 8 socket lines"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 122 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 122" or "#122" mean this bean).

Implementation: ksk-4jsr

- [ ] **Closes:** ksk-4jsr (socket lines, address 0, PDN_UART position).
- **Setup:** a TMC2209 module in every socket, jumpers in UART mode (fw/README
  "Octopus V1.1 H723"), MS jumpers off, motor power on. Default H723 image.
- **Do:** for each motor 0..7: `$DEVICE driver attach <m>`, `$DEVICE driver read <m>
  IOIN`, `$DEVICE driver read <m> IFCNT`, `$DEVICE driver read <m> GCONF`.
- **Expected:** every attach `Ok`; IOIN VERSION 0x21; IFCNT a number; GCONF
  the reset value. A failure on one socket only: its jumpers or module.
