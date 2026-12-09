---
# ksk-zuok
title: 'hwtest 330: hardware SPI1 to a TMC5160 module in an Octopus socket'
status: todo
type: task
priority: normal
created_at: 2026-12-08T20:09:07Z
updated_at: 2026-12-09T18:04:33Z
parent: ksk-8oub
blocked_by:
    - ksk-hxy4
---

Closes: hardware SPI driver bus on the H723 (docs/tmc5160.md 'Device side').
Equipment: Octopus V1.1 H723, a TMC5160 module in MOTOR0 (SPI jumpers), motor supply on, logic analyser on PA5/PA6/PA7 and PC4.
Setup: image cargo build-fw btt-octopus-v1.1-h723 --board --config-node 'spi-bus "drivers" from="main:SPI1"' (spi-bus "SPI1"). Do: kiseki-device driver attach 0 tmc5160; driver read 0 ioin; driver setup 0 --current 0.8 --sense-ohm 0.075; driver status 0.
Expected: the image boots (no panic: the SPI1 kernel clock is per_ck = HSI, RM0468 Rev 3 p. 393) and its log shows `socket SPI modules on SPI1 ...`; SCK measured at 1 MHz (64 MHz / 64); as hwtest 329 otherwise (mode 3, 40 clocks per CS low), VERSION 0x30, setup ok, status ok. With the module removed (or its logic unpowered): NoReply (MISO pull-up on PA6), not BadEcho or a VERSION mismatch. A TMC2209 module in MOTOR1 keeps working on its line at the same time (driver read 1 ioin = 0x21...).
Implementation: ksk-fu66



Note (ksk-0dnm, driver-table slice 2): a board-mode image routes a socket only when its module is named: add `--config-node 'firmware { socket-modules \"...\"; }'` (e.g. "MOTOR0=tmc2209" ... for the Octopus, "M2=tmc5160" for the Manta, with the SPI bus declared for a tmc5160); without it `driver attach` on that socket is refused NoBus. Slice 4 (ksk-qu3g) rewrites this test.

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
