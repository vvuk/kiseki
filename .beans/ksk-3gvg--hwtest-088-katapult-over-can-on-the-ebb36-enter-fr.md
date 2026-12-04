---
# ksk-3gvg
title: "hwtest 088: Katapult over CAN on the EBB36: enter from Kiseki"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 88 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 88" or "#88" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** "every board has Katapult" on the EBB36 (CAN entry;
  `docs/katapult-interface.md` CAN facts: G0B1 FDCAN support, transport-
  independent RAM request, bit rate).
- **Do:** install Katapult once over ROM DFU, built for STM32G0B1, CAN on
  PB0/PB1, 8 KiB application offset, 1 Mbit/s. Flash the Kiseki CAN image
  through it (it starts the application by itself when the application
  area was empty, so the first Kiseki image goes in with `flashtool.py -i
  can0 -q` / `-u <UUID>`). Then, Kiseki running with a heater on at low
  duty: `kiseki-device --can can0 --id <ID> bootloader`; once with a motor
  stream running (must be refused).
- **Expected:** refused while moving (`MotorsMoving`); otherwise accepted,
  HE0 off before the reset (analyser on PB13), the device disappears from
  `kiseki-device devices --can can0`, and `flashtool.py -i can0 -q` lists one
  Katapult node with a UUID. If Katapult never appears on CAN: check its
  build (CAN pins, bit rate) and record whether the README's "F-series
  only" CAN statement holds for the G0B1.

Watchdog (user decision 2026-12-03, ksk-6yzp): every image now has the IWDG on, Katapult included. If Katapult never appears on CAN or resets about 0.5 s after entering, the IWDG survived the reset on this chip: that reopens the decision; report to the user and build this board with `firmware { watchdog #false }` meanwhile (recovery in docs/katapult-interface.md). Measured only on the G0B1 of the SKR (test 45), the EBB36 is the same chip.
