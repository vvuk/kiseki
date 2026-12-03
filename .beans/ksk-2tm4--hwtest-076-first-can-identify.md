---
# ksk-2tm4
title: "hwtest 076: First CAN identify"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 76 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 76" or "#76" mean this bean).

Implementation: blt-1x5e

- [ ] **Closes:** blt-1x5e "Firmware CAN link" (first frames).
- **Do:** EBB36 alone on the bus with the adapter, 120R jumper on the
  EBB36 and termination at the adapter. `kiseki-device devices --can can0`,
  then `devices --can can0 --reset` and a printer config with only the
  toolhead (`machine status`).
- **Expected:** the passive scan lists the board (id, board hash, firmware,
  node `-`); candump shows replies on 0x7D0..0x7DF, 0x740 and 0x7E2 only;
  after bring-up the node id is listed and node traffic runs on
  0x100/0x101; `ip -details -statistics link show can0`: ERROR-ACTIVE, no
  bus errors. The boot log (RTT build) shows the bit timing line and the
  nonce.
