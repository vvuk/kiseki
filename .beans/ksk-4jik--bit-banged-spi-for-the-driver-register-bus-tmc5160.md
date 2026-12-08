---
# ksk-4jik
title: Bit-banged SPI for the driver register bus (TMC5160 on non-SPI pins)
status: completed
type: feature
priority: normal
created_at: 2026-12-08T19:20:45Z
updated_at: 2026-12-08T20:10:06Z
---

A software (bit-banged) SPI master for the driver register bus, for boards that wire SPI stepper drivers to pins that are not a hardware SPI set.

Sovol Zero main board (STM32H750, user's printer, stock config): X and Y are TMC5160 on a shared SPI with SCK PB4, MISO PB5, MOSI PB6 and per-driver chip selects (PE0, PD4); those pins do not form a hardware SPI pin set, so the stock firmware bit-bangs them. Without this the Zero's X/Y driver currents cannot be configured.

ksk-fu66 (TMC5160/TMC2130 over hardware SPI1 with per-socket CS) has the TMC5160 register work and the 40-bit datagram; this bean is the transport underneath for the bit-banged case: board vocabulary (an SPI bus given by GPIO pins instead of a peripheral), device-side transfer (mode 3 for the TMC5160, a clock well under its limit, no transfer from the motion interrupt: driver register traffic runs outside the tick), and the same transaction interface the hardware-SPI bus offers so the driver modules do not care which they get. Chip-independent where possible (plain GPIO).

## Todo
- [x] board vocabulary and validation for a GPIO SPI bus
- [x] device-side bit-banged transfer behind the driver register bus interface
- [x] host side: TMC5160 over it (with ksk-fu66)
- [x] hwtest beans

## Summary of Changes

Board `spi-bus { gpio sck= miso= mosi= }`; fw-support soft_spi: bit-banged SPI master (mode 3, half period >= 500 ns, embedded-hal SpiBus) and the shared datagram transaction (CS high >= 1 us), host-tested against a pin-level TMC5160 model; the firmware uses it for a gpio driver SPI bus (Manta M8P sockets on PG8/PG7/PG6; the Sovol Zero main board's PB4/PB5/PB6 when ksk-dobv adds that board). Never from the motion interrupt; tick code guard unchanged. Host side with ksk-fu66. Hardware tests: hwtest 329 (ksk-hxy4). See docs/tmc5160.md.
