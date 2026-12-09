---
# ksk-nadl
title: 'F1: driver SPI bus pin check and SWD-pin check cover the F1'
status: in-progress
type: task
priority: normal
created_at: 2026-12-09T01:01:15Z
updated_at: 2026-12-09T04:09:37Z
blocked_by:
    - ksk-ve3r
---

Found on the second f1-bxcan rebase: main's driver-SPI pin check in fw/kiseki-fw-stm32/build.rs only distinguishes G0 vs not, so an F1 board declaring a hardware driver SPI bus would be validated against the H723 pin table; the F1 SWD-pin (PA13/PA14) refusal ignores SPI bus pins. No F1 board declares such a bus today. Give the F1 its own SPI pin table (RM0008 AF remap) and run the SWD-pin check over spi-bus pins too, with tests. Relates to ksk-iwoq (SPI2 + LIS2DW on the Zero toolhead).

## From ksk-kery (2026-12-08)

`fw/kiseki-fw-stm32/src/spi_open.rs` does not compile for an F1 board that declares a hardware `spi-bus`: in embassy-stm32 0.6.0 the F1 `SckPin`/`MisoPin`/`MosiPin` take a second (AFIO remap) generic argument, so `hardware()` fails with E0107 (the `gpio` path is fine). No repo F1 board declares one. Until the F1 SPI pin table and AFIO handling are built here, `cargo build-fw` should refuse a hardware `spi-bus` on an STM32F103 device with a clear message instead of a compile error (user, 2026-12-08: deferred to this bean).

- [ ] refuse a hardware spi-bus on an F1 in build-fw until F1 hardware SPI is built, or build it (spi_open.rs AFIO pins)
