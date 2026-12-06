---
# ksk-5hfj
title: 'hwtest 107: H723: Katapult and first flash'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-8oub
---

Hardware test 107 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 107" or "#107" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** the H7 Katapult facts (`docs/katapult-interface.md`:
  application at `0x0802_0000`, request slot `0x2401_FFF8` in the AXI
  SRAM) and the flashing steps in `fw/README.md`.
- **Do:** install Katapult for the H723 with the 128 KiB application
  offset and USB on PA11/PA12 (first time: ROM DFU, `fw/README.md`).
  Leave Katapult's "GPIO pins to set at startup" option **empty**:
  anything there is driven by Katapult itself during its wait, before
  Kiseki's safe levels (a heater pin there would be switched on). Flash
  the image with `flashtool.py`. Then `kiseki-device bootloader` and check
  Katapult enumerates again (its own USB ids); flash again.
- **Expected:** Kiseki enumerates after the flash (test 109); the
  bootloader request lands in Katapult every time (10 of 10). A miss
  means the request word did not survive the system reset (AXI SRAM ECC
  write buffering: the slot is written as two 32-bit stores into one
  aligned 64-bit word; record it, bean ksk-rm47).


## Observation 2026-12-05 (hwtest 268, ksk-yods)
**Correction (user, 2026-12-05): the board measured was the Trident's BTT Manta M8P V2.0 (STM32H723), not an Octopus; nothing here is an Octopus result.** Katapult is installed on that H723 board and enumerates as 1d50:6177 'stm32h723xx' (by-id usb-katapult_stm32h723xx_31003E000651323235363233-if00). Kiseki's own flash of the config's main image was refused before CONNECT: the image (136,608 bytes, log on) is larger than Katapult's 128 KiB window (ksk-b7tb). The first flash, the application start reported by CONNECT and the 10/10 bootloader request are not yet done.
