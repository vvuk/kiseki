---
# ksk-jy7w
title: "hwtest 084: Clock sync quality over CAN"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 84 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 84" or "#84" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** clock service on CAN.
- **Do:** `machine status` with the toolhead for 10 minutes; note the
  clock offset/jitter the clock service reports; compare with the SKR on
  USB.
- **Expected:** jitter within the protocol's budget; no drift jumps.
