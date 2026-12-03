---
# ksk-rvsd
title: "hwtest 085: Cross-device pin toggle sync (EBB36 vs SKR)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 85 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 85" or "#85" mean this bean).

Implementation: blt-1x5e

- [ ] **Closes:** blt-1x5e "Cross-device pin toggle sync".
- **Do:** EBB36 built with `--config-node 'firmware { spare-pins "I2C.3" }'` (PB3), SKR with
  `--config-node 'firmware { spare-pins "IO.1" }'`; schedule toggles at the same machine time on
  both (one host, both devices); analyser on both pins.
- **Expected:** edges within the clock-sync error bound (record it).
