---
# ksk-yov4
title: "hwtest 086: TMC2209 UART on PA15 (half duplex, swapped)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 86 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 86" or "#86" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** the PA15 single-wire bus.
- **Do:** motor supply on, motor connected: `driver setup 0 --current
  0.4`, read GCONF, IFCNT and DRV_STATUS, a short `move`.
- **Expected:** setup succeeds (echo and CRC good), IFCNT increments by
  the number of writes, the motor turns; analyser on PA15 shows the
  request and the driver's reply on the one wire with clean edges (rise
  time well under a bit at 115200 with the internal pull-up; if not, an
  external pull-up is needed: record). Also measure the idle level and
  rise time with the driver powered: the TMC2209's PDN_UART pin has an
  internal pull-down (datasheet) that works against the MCU's ~40 kOhm
  pull-up (the board file states no external pull-up); record the idle
  voltage (must read high) and whether the line still rises in time.
