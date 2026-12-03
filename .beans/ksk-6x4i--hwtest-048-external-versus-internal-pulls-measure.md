---
# ksk-6x4i
title: "hwtest 048: External versus internal pulls: measure the board facts"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 48 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 48" or "#48" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** the UNVERIFIED pull facts in both board files.
- **Needs:** multimeter or logic analyser, powered boards, nothing
  plugged into the measured pins, firmware with the host connected (so
  the pins are configured as the printer config says).
- **Do:** with the input released (not used by the config), measure each
  input pin to GND and to 3.3V: SKR X/Y/Z/E0-STOP, PWR-DET (PC12),
  Z-PROBE pin 2 (PC14), SD-DET; EBB36 PB5/PB6/PB7 and Probe pin 1 (PB8).
  Then configure one with `pull="up"` and once `pull="down"` (temporary
  printer config) and measure the voltage of the open pin.
- **Expected:** an external pull-up shows as about 3.3 V on the open pin
  with the MCU pull off (SKR endstops 10K, EBB36 endstop 10K, EBB36 PB8
  4.7K); PC14 and PC12 float (no external pull) and read about 3.3 V only
  with `pull="up"`. Record any difference in the board files
  (`external-pull=`, and the default `pull=`), which changes the board
  hash.
