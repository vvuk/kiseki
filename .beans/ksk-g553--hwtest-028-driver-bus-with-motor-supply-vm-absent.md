---
# ksk-g553
title: "hwtest 028: Driver bus with motor supply (VM) absent: USB power only"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 28 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 28" or "#28" mean this bean).

Implementation: blt-7gto

- [ ] **Closes:** blt-7gto (bench behaviour without VM).
- **Equipment:** USB only, **no 12/24 V**.
- **Do:** `$DEVICE --serial $DEV driver read 0 ioin`, `driver setup 0 --current 0.5`,
  `motor enable 0`, `motor disable 0`.
- **Expected:** `driver read` fails with `driver register access failed:
  NoReply` (not `BadEcho`: the MCU's own bytes still echo through the
  resistors, so the echo check passes and the bus wiring is shown fine). The
  datasheet says VCC_IO "does not supply IC logic part" (p. 10); the logic is
  fed from the internal 5 V regulator off VS. `driver setup` fails the same
  way at its first read. `motor enable 0` fails with "motor 0: driver not
  configured ... run `kiseki-device driver setup 0`" (protocol 8 gate);
  `motor disable 0` succeeds. Record if instead the line is held low (echo fails: `BadEcho`), which
  would mean an unpowered TMC2209 clamps PDN_UART. Then switch VM on and
  repeat test 27 without a reset: expect it to work and test 30's
  `was reset true` (GSTAT.reset after power-up).
