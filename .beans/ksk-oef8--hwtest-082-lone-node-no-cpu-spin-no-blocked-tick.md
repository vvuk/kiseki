---
# ksk-oef8
title: "hwtest 082: Lone node: no CPU spin, no blocked tick"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 82 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 82" or "#82" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** transmit timeout behaviour.
- **Do:** EBB36 on a bus with no other node (adapter down or unplugged),
  RTT build, 10 minutes; also with a session that was running when the
  adapter disappeared (the device keeps sending until the timeout).
- **Expected:** `motion tick max cost` unchanged from the idle value, no
  watchdog reset, status LED pattern normal, `tx timeouts` counting at
  most 20 per second while it has something to send, error passive logged
  (TEC 128).
