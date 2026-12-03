---
# ksk-amrx
title: "hwtest 121: H723: DIR setup across ports at the first move after boot"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 121 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 121" or "#121" mean this bean).

Implementation: ksk-kv0j, ksk-4jsr (named in the queue section "Octopus V1.1 H723 step output (116-121)"; the test itself names no bean)

- [ ] **Closes:** DIR set once from `None` on every port before the first
  pulse.
- **Do:** analyser on all DIR and STEP pins; first move after boot on all
  8 motors, half of them negative.
- **Expected:** every changed DIR edge precedes the first STEP edge of the
  tick by >= 250 ns.
