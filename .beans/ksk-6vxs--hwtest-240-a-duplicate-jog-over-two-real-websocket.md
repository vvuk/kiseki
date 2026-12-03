---
# ksk-6vxs
title: "hwtest 240: Force-moves from two real WebSocket clients (ksk-ffhm, reworked by ksk-nbu7) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 240 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 240" or "#240" mean this bean).

Implementation: ksk-ffhm

- **Energised:** as 239.
- [ ] **Closes:** `machine.force_move` over real sockets: requests from
  two clients are queued and each runs once, in arrival order (the
  stale-jog rule this test used to check is gone, ksk-nbu7).
- **Do:** during an open session of 239, send `{"method":
  "machine.force_move", "params": {"z": 0.1}}` from two WebSocket clients
  at once (e.g. two `websocat` shells).
- **Expected:** both answer ok; Z moved 0.2 mm in total.
