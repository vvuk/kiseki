---
# ksk-pq4p
title: "hwtest 021: PS-ON (PC13) stays undriven"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 21 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 21" or "#21" mean this bean).

Implementation: blt-c07b

- [ ] **Closes:** decision "`output`s left hi-Z" (PS-ON: user correction
  2026-11-26, bean blt-c07b: a generic output intended to drive an external
  PSU, no board-defined active level).
- **Equipment:** multimeter or scope on J6 (PC13); nothing attached to J6.
- **Do:** measure J6 signal to GND with a 100 k resistor to 3.3 V and then to
  GND (pull test) after boot, and during the reset/boot window (as test 20).
- **Expected:** the pin follows the test resistor both ways (it is not
  driven). Driving it is a printer-config matter (config-named outputs,
  later work); nothing to verify about the board's polarity.
