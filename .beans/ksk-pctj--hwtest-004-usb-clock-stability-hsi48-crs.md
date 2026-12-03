---
# ksk-pctj
title: "hwtest 004: USB clock stability (HSI48 + CRS)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 4 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 4" or "#4" mean this bean).

Implementation: blt-afx2

- [ ] **Closes:** decision "STM32G0 USB clock: HSI48 trimmed by CRS" (not
  verified on hardware); report in blt-afx2.
- **Equipment:** none (scope optional).
- **Do:** `dmesg -w` in one terminal; in another, run
  `for i in $(seq 120); do $DEVICE --serial $DEV clock || break; sleep 5; done`
  (10 minutes). Repeat once with the board on a hub and once on a direct port.
- **Expected:** no USB resets, `device descriptor read error` or
  disconnects in `dmesg`; every `clock` run succeeds.
