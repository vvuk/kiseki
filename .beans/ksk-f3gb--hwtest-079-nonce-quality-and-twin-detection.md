---
# ksk-f3gb
title: "hwtest 079: Nonce quality and twin detection"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 79 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 79" or "#79" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** the entropy claim in `fw/kiseki-fw-stm32/src/entropy.rs`.
- **Do:** RTT build; power-cycle each of two boards 20 times (cold and
  warm), note `CAN nonce` and `LSI captures` from the boot log.
- **Expected:** `LSI captures 64` (the TIM16 LSI routing works); all 40
  nonces distinct; no visible pattern between cold boots. Twin detection
  itself needs two parts with the same UID (clones); if such boards are
  ever on hand, bring-up must report the duplicate key.
