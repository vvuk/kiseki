---
# ksk-hxy4
title: 'hwtest 329: bit-banged SPI to a TMC5160 (Manta M8P socket module)'
status: todo
type: task
priority: normal
created_at: 2026-12-08T20:09:06Z
updated_at: 2026-12-09T18:04:33Z
parent: ksk-2l99
---

Closes: the bit-banged driver SPI bus (docs/tmc5160.md 'Device side').
Equipment: Manta M8P V2.0 with a TMC5160 module in socket M1 (SPI jumpers), motor supply on, logic analyser on PG8 (SCK), PG6 (MOSI), PG7 (MISO) and the M1 CS line.
Setup: image built from the branch with the bus declared (an image opens an SPI bus only when the config declares it): cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'spi-bus "drivers" from="main:MOT-SPI"' (the plan shows spi-bus "MOT-SPI"); kiseki-device on USB. Also check that the Trident's own image (cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main, TMC2209s only, no spi-bus declared) has no spi-bus option and leaves PG6/PG7/PG8 alone (scope: no SCK activity at boot).
Do: kiseki-device driver attach 0 tmc5160; driver read 0 ioin; driver write 0 gconf 0x8; driver read 0 gconf; capture each.
Expected: mode 3 (SCK idle high, MOSI stable at the rising edge), SCK at most 1 MHz, CS low for exactly 40 clocks per datagram and high at least 1 us between them; IOIN bits 31..24 = 0x30; the write mirrored (no BadEcho); GCONF reads 0x8. Record: the measured SCK frequency, the job duration (thread-mode hold), the time from CS falling to the first SCK edge (at least 500 ns), the status byte of the replies at setup (standstill b3 set?: decides whether the device may refuse an all-zero reply to any write, docs/tmc5160.md 'One job'), and GLOBALSCALER written as 256 mirrored as 256 (driver write 0 0x0b 256). On a scope: one MISO 0-to-1 edge at the MCU pin (MOT_MISO comes back through U23 74LVC1G17 with R191 10K nearby; rise time against the 500 ns half period). With the module removed: what the empty socket reads (NoReply expected; record what it is).
Implementation: ksk-4jik



Note (ksk-0dnm, driver-table slice 2): a board-mode image routes a socket only when its module is named: add `--config-node 'firmware { socket-modules \"...\"; }'` (e.g. "MOTOR0=tmc2209" ... for the Octopus, "M2=tmc5160" for the Manta, with the SPI bus declared for a tmc5160); without it `driver attach` on that socket is refused NoBus. Slice 4 (ksk-qu3g) rewrites this test.

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
