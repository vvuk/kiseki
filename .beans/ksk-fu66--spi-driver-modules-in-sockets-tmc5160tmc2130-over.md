---
# ksk-fu66
title: SPI driver modules in sockets (TMC5160/TMC2130 over SPI1 with per-socket CS)
status: completed
type: feature
priority: normal
created_at: 2026-11-28T05:21:46Z
updated_at: 2026-12-08T20:10:06Z
---

Deferred from ksk-4jsr (socket lines). See docs/tmc2209.md 'Socket lines' and 'Not done'.


## Merged from blt-p8bn
### SPI stepper drivers (TMC2130, TMC5160) on the driver register bus

Driver register bus over SPI: board vocabulary (spi-bus + cs per driver), device-side SPI transaction (40-bit datagrams, status byte), host register modules. Datasheets only.

## Todo

- [x] wire: DriverKind::Tmc5160 (SCHEMA_HASH), fw-core tmc_spi codec, SPI attach on sockets, TMC5160 retune set
- [x] board: driver "tmc5160" { spi-bus cs= }, socket spi-bus; Octopus SPI1 and Manta MOT-SPI (gpio) sockets
- [x] firmware: driver_spi.rs (hardware SPI / bit-banged), socket dispatch, soldered-driver task; Octopus and Manta images build
- [x] host: kiseki-host tmc5160 (GLOBALSCALER/IRUN/IHOLD from sense resistor, chopper, microsteps, readback/verify)
- [x] config: kind tmc5160 for soldered drivers and socket modules
- [x] bring-up wiring (machine), kiseki-device attach kind
- [x] simulator: SimTmc5160, sim board, e2e tests in virtual time
- [x] docs, hwtest beans, checks
- [x] TMC2130: deferred (bean)

## Summary of Changes

TMC5160 over SPI, soldered (board `driver "tmc5160" { spi-bus cs= }`) or as socket modules (socket `spi-bus`, its comm-pin the chip select), docs/tmc5160.md:
- proto: DriverKind::Tmc5160 (SCHEMA_HASH changes; PROTOCOL_VERSION unchanged). fw-core: tmc_spi (two 40-bit datagrams per job, a write checked by the mirrored value), SPI attach on sockets with an SPI bus (StepOutput::comm_spi), TMC5160 retune allow-list.
- board: driver tmc5160 with spi-bus cs=, socket spi-bus; Octopus sockets on SPI1, Manta sockets on MOT-SPI (gpio PG8/PG7/PG6); pinned hashes of the Octopus variants and the Manta bumped.
- firmware: driver_spi.rs (blocking hardware SPI or bit-banged, <= 1 MHz, mode 3), socket dispatch by kind, soldered-driver task; Octopus H723 and Manta images build; tables check the hardware SPI pins (G0B1, H723 SPI1).
- host: kiseki-host::tmc5160 (current rule IRUN 31 + GLOBALSCALER rounded down; setup with VERSION, mirror-checked writes, GCONF/CHOPCONF read-back, status), config kind tmc5160 (soldered and module; sensorless and homing current refused), machine bring-up attach/setup by kind, kiseki-device attach kind and SPI status/setup.
- sim: SimTmc5160 at datagram level through fw-core's tmc_spi; Sovol Zero sim board X/Y TMC5160 on a gpio bus; e2e tests crates/kiseki-machine/tests/tmc5160.rs.
Hardware tests: hwtest 329 (ksk-hxy4), 330 (ksk-zuok), 331 (ksk-ybkm), 332 (ksk-mgzq). Deferred: ksk-4oze (soldered SPI beside UART/sockets), ksk-zv9q (TMC5160 sensorless/retune), ksk-ea37 (TMC2130).
