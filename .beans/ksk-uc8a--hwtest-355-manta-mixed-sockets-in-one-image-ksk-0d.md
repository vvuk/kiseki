---
# ksk-uc8a
title: 'hwtest 355: Manta mixed sockets in one image (ksk-0dnm): TMC2209 module lines and a TMC5160 module on MOT-SPI through the one driver task; the SPI module''s CS high from boot, module-less comm pins pulled up'
status: todo
type: task
priority: normal
created_at: 2026-12-09T06:45:59Z
updated_at: 2026-12-09T18:04:34Z
parent: ksk-2l99
blocked_by:
    - ksk-hxy4
---

Closes: the claims of ksk-0dnm on the H723: one driver task runs line jobs (timer-paced DMA) and SPI jobs (bit-banged MOT-SPI) of the same image one at a time; a TMC5160 socket module's chip select (its comm pin) is push-pull high from boot (user decision 2026-12-08), not only during a job; the comm pin of a socket with no module (and of an unused motor) is an input with pull-up from boot (user decision 2026-12-08); a declared MOT-SPI with only TMC2209 modules is opened by spi_open.rs, not driven. Blocked by hwtest 329 (the bit-banged SPI to a TMC5160 module at all).

Equipment: Manta M8P V2.0 on the bench (not the Trident's in-printer board unless its sockets allow it): a TMC2209 module in M1, a TMC5160 module in M2 (SPI jumpers), M3 empty; motor supply on; a multimeter or logic analyser on M1_CS PC13, M2_CS PE3, M3_CS PB9, MOT-SPI PG8/PG7/PG6.

Setup: cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'spi-bus "drivers" from="main:MOT-SPI"' --config-node 'firmware { socket-modules "M1=tmc2209" "M2=tmc5160"; }' --flash (the plan shows socket-modules "M1=tmc2209,M2=tmc5160").

Do:

1. Right after reset, before any host traffic: PE3 (M2 CS) high and driven (it stays high with a 10k to GND on it), PC13 and PB9 high through the pull-up (a 10k to GND pulls them low: inputs, not driven).
2. kiseki-device driver attach 0 tmc2209 0; driver attach 1 tmc5160 0; driver attach 2 tmc2209 0 (refused NoBus: no module in the image); driver attach 0 tmc5160 0 (refused NoBus).
3. Alternate driver read 0 ioin / driver read 1 ioin 100 times each; on the analyser one transaction at a time (no SCK while PC13 is driven), PE3 low only during M2's datagrams.
4. driver setup 0 --current 0.4 and driver setup 1 --current 0.4 --sense-ohm <module's>, both Ok.
5. Board mode with the bus and no socket-modules: every comm pin pulled up, no SCK ever, attach 1 tmc5160 refused NoBus.

Expected: as above; IOIN VERSION 0x21 on M1 and 0x30 on M2; no error in the interleaved reads.

Implementation: ksk-0dnm

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
