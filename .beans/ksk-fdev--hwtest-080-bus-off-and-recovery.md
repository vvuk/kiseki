---
# ksk-fdev
title: "hwtest 080: Bus-off and recovery"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 80 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 80" or "#80" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** bus-off policy (`can_link.rs`).
- **Do:** with a session running (motors idle, heaters off), short CANH
  to CANL for about 1 s while the device sends (it must be transmitting:
  the short makes the bus recessive, so its own frames give bit errors and
  TEC climbs to bus-off; a silent device never goes bus-off), then remove
  the short.
- **Expected:** the log shows `CAN bus-off ... recovering automatically`,
  then error active; the device answers again without a reset; the host
  sees a supervision fault or recovers; nothing on the toolhead turns on.
