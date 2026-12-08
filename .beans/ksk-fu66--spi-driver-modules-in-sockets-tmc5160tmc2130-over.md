---
# ksk-fu66
title: SPI driver modules in sockets (TMC5160/TMC2130 over SPI1 with per-socket CS)
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T05:21:46Z
updated_at: 2026-12-08T19:47:17Z
---

Deferred from ksk-4jsr (socket lines). See docs/tmc2209.md 'Socket lines' and 'Not done'.


## Merged from blt-p8bn
### SPI stepper drivers (TMC2130, TMC5160) on the driver register bus

Driver register bus over SPI: board vocabulary (spi-bus + cs per driver), device-side SPI transaction (40-bit datagrams, status byte), host register modules. Datasheets only.

## Todo

- [x] wire: DriverKind::Tmc5160 (SCHEMA_HASH), fw-core tmc_spi codec, SPI attach on sockets, TMC5160 retune set
- [x] board: driver "tmc5160" { spi-bus cs= }, socket spi-bus; Octopus SPI1 and Manta MOT-SPI (gpio) sockets
- [x] firmware: driver_spi.rs (hardware SPI / bit-banged), socket dispatch, soldered-driver task; Octopus and Manta images build
- [ ] host: kiseki-host tmc5160 (GLOBALSCALER/IRUN/IHOLD from sense resistor, chopper, microsteps, readback/verify)
- [ ] config: kind tmc5160 for soldered drivers and socket modules
- [ ] bring-up wiring (machine), kiseki-device attach kind
- [ ] simulator: SimTmc5160, sim board, e2e tests in virtual time
- [ ] docs, hwtest beans, checks
- [ ] TMC2130: deferred (bean)
