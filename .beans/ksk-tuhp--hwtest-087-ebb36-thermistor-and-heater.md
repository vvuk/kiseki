---
# ksk-tuhp
title: "hwtest 087: EBB36 thermistor and heater"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 87 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 87" or "#87" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** thermal I/O on the EBB36.
- **Do:** #52 for HE0 first (heater disconnected). Thermistor TH0 at room
  temperature, then a short heat with the heater connected, over CAN.
- **Expected:** TH0 reads room temperature (PT1000 jumper off: 4.7K
  pull-up); heating follows the controller; all thermal faults behave as
  on the SKR (#52 and the thermal tests).
