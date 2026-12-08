---
# ksk-fu66
title: SPI driver modules in sockets (TMC5160/TMC2130 over SPI1 with per-socket CS)
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T05:21:46Z
updated_at: 2026-12-08T19:34:13Z
---

Deferred from ksk-4jsr (socket lines). See docs/tmc2209.md 'Socket lines' and 'Not done'.


## Merged from blt-p8bn
### SPI stepper drivers (TMC2130, TMC5160) on the driver register bus

Driver register bus over SPI: board vocabulary (spi-bus + cs per driver), device-side SPI transaction (40-bit datagrams, status byte), host register modules. Datasheets only.
