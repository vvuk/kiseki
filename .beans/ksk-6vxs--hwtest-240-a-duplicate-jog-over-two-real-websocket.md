---
# ksk-6vxs
title: "hwtest 240: A duplicate jog over two real WebSocket clients (ksk-ffhm) (needs the user)"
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
- [ ] **Closes:** the stale-jog rule over real sockets: two clients sending
  the same `eddy.jog` (same `session`, `jogs`) move Z once (one answer ok,
  the other `busy` or `stale`).
- **Do:** during an open session of 239, send the same `eddy.jog` request
  (`mm` 0.1) from two WebSocket clients at once (e.g. two `websocat`
  shells), then `eddy status`.
- **Expected:** Z moved 0.1 mm (count up by one).
