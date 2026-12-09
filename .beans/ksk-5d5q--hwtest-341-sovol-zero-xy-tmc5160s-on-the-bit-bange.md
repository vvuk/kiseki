---
# ksk-5d5q
title: 'hwtest 341: Sovol Zero X/Y TMC5160s on the bit-banged SPI beside the Z line in one image'
status: todo
type: task
priority: normal
created_at: 2026-12-09T01:05:31Z
updated_at: 2026-12-09T18:04:33Z
parent: ksk-uxtd
blocked_by:
    - ksk-2bth
---

Hardware test 341 (Sovol Zero main board). Implementation: ksk-on50 (board file X/Y driver nodes; the socket-line task also runs soldered SPI jobs). Blocked by hwtest 339. Related: hwtest 329 (bit-banged SPI on the Manta).

Closes: the Zero's X/Y driver facts (configs/boards/sovol-zero-main.board.kdl: TMC5160, chip selects PE0 and PD4, SCK PB4 MISO PB5 MOSI PB6 bit-banged, sense 0.05 Ohm, from Sovol's pin sheet and the stock configuration) and one image serving both the soldered SPI drivers and the Z line from one driver task (fw/kiseki-fw-stm32/src/socket_bus.rs).

- [ ] **Equipment:** Sovol Zero main board, motor supply on; logic analyser on PB4/PB5/PB6, PE0, PD4 and PA6 if reachable.
- [ ] **Firmware:** cargo build-fw sovol-zero-main --board --config-node 'spi-bus "drivers" from="main:DRV-SPI"' (the plan shows spi-bus "DRV-SPI"); also check that the image without the declaration leaves X/Y unused (build warning) and PB4/PB5/PB6 idle.
- [ ] **Do:** kiseki-device driver info 0 and 1 (TMC5160, address 0); driver read 0 ioin, driver read 1 ioin; driver attach 2 tmc2209 3; then alternate driver read 0 ioin / driver read 2 ioin / driver read 1 ioin 100 times each.
- [ ] **Expected:** IOIN bits 31..24 = 0x30 on X and Y, the TMC2209's version 0x21 on Z; no error in the interleaved reads; on the analyser one transaction at a time (never SPI clocks while PA6 is driven), mode 3, SCK at most 1 MHz.
- [ ] **Record:** errors per motor, which chip select answers which motor (X = PE0, Y = PD4 per the board file, UNVERIFIED).



Note (ksk-0dnm, driver-table slice 2): the X/Y SPI jobs and the Z line jobs now run in the one driver task (fw/kiseki-fw-stm32/src/drivers.rs, dispatch by board::DRIVER_ROUTE), not in socket_bus.rs; X/Y chip selects PE0/PD4 push-pull high from boot. Implementation also: ksk-0dnm.

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
