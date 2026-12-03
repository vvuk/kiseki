---
# ksk-z43u
title: "hwtest 114: H723: clock sync quality"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 114 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 114" or "#114" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** the 8 MHz device tick on TIM2 from the 400 MHz tree.
- **Do:** `kiseki-device --serial <dev> clock` for 10 minutes (covers one
  32-bit tick wrap at 537 s).
- **Expected:** rate within the crystal tolerance (a few tens of ppm),
  residual jitter comparable to the SKR Mini (bean data), no step at the
  wrap.
