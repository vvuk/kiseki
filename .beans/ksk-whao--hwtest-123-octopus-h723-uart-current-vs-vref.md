---
# ksk-whao
title: "hwtest 123: Octopus H723: UART current vs VREF"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 123 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 123" or "#123" mean this bean).

Implementation: ksk-4jsr

- [ ] **Closes:** ksk-4jsr (VREF-vs-UART precedence, `I_scale_analog = 0`).
- **Do:** set a module's VREF potentiometer to a low current; bring up a config
  with `run-current 0.8` on that socket; measure the coil current (clamp or
  sense-resistor voltage) at standstill and moving; turn the potentiometer.
- **Expected:** the current matches 0.8 A within the datasheet tolerance and does
  not follow the potentiometer once configured; GCONF reads I_scale_analog 0.
