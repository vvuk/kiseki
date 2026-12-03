---
# ksk-f53i
title: "hwtest 105: Probe on the toolhead, Z on the mainboard (relay)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 105 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 105" or "#105" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** probe homing with the probe on another device than
  the Z motors (host relay path; simulated in
  `eddy_probe_on_another_device_than_the_z_motors`).
- **Do:** only once an EBB36 image with a probe bus exists
  (`--config-node 'eddy-probe "p" scl="main:I2C.3" sda="main:I2C.4" {}'`, bean ksk-b255): home Z at 2 and 5 mm/s
  with the coil on the EBB36 and Z on the mainboard; record stop latency
  and overshoot.
- **Expected:** stop latency below the 8 ms budget plus one link round
  trip; overshoot at most speed x that; homed Z as repeatable as in 97.
