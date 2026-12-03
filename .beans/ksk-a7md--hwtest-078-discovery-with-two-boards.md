---
# ksk-a7md
title: "hwtest 078: Discovery with two boards"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 78 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 78" or "#78" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** with #50 (run #50 with two EBB36 or an EBB36 plus
  another CAN device).
- **Expected:** as #50; additionally each board logs its node id on
  assignment.
