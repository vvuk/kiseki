---
# ksk-nadl
title: 'F1: driver SPI bus pin check and SWD-pin check cover the F1'
status: completed
type: task
priority: normal
created_at: 2026-12-09T01:01:15Z
updated_at: 2026-12-09T04:18:29Z
blocked_by:
    - ksk-ve3r
---

Found on the second f1-bxcan rebase: main's driver-SPI pin check in fw/kiseki-fw-stm32/build.rs only distinguishes G0 vs not, so an F1 board declaring a hardware driver SPI bus would be validated against the H723 pin table; the F1 SWD-pin (PA13/PA14) refusal ignores SPI bus pins. No F1 board declares such a bus today. Give the F1 its own SPI pin table (RM0008 AF remap) and run the SWD-pin check over spi-bus pins too, with tests. Relates to ksk-iwoq (SPI2 + LIS2DW on the Zero toolhead).

## From ksk-kery (2026-12-08)

`fw/kiseki-fw-stm32/src/spi_open.rs` does not compile for an F1 board that declares a hardware `spi-bus`: in embassy-stm32 0.6.0 the F1 `SckPin`/`MisoPin`/`MosiPin` take a second (AFIO remap) generic argument, so `hardware()` fails with E0107 (the `gpio` path is fine). No repo F1 board declares one. Until the F1 SPI pin table and AFIO handling are built here, `cargo build-fw` should refuse a hardware `spi-bus` on an STM32F103 device with a clear message instead of a compile error (user, 2026-12-08: deferred to this bean).

- [x] refuse a hardware spi-bus on an F1 in build-fw until F1 hardware SPI is built, or build it (spi_open.rs AFIO pins)

## Summary of Changes

Built (host tests and firmware builds only; nothing run on hardware):

- kiseki-fw-support tables: `STM32F103_SPI` (SPI1 on PA5/PA6/PA7 or, remapped, PB3/PB4/PB5; SPI2 PB13/PB14/PB15; SPI3 PB3/PB4/PB5; RM0008 Rev 21 Table 56 p. 181, DS5792 Rev 13 Table 5), one entry per remap setting so a mixed SPI1 set is refused; `spi_table(Family)` replaces the G0-or-H723 boolean in `driver_spi` / `spi_bus_open` (build.rs and cargo build-fw pass the family). `f1_swd_bus_pins` and `bus_option_pins`: the F1 SWD refusal (PA13/PA14) now also covers the pins a `spi-bus` or `i2c-bus` option names (board bus or header/@pin form) and the SPI chip selects; build.rs runs it before the F1 I2C refusal, cargo build-fw with the config's file and line.
- kiseki-fw-stm32: `spi_open::hardware` for the F1 takes embassy's AFIO type parameter (a declared but unused hardware bus now compiles on the F1); SPI drivers on a hardware SPI bus are refused on the F1 with a clear message (no F1 board has them; gpio buses build).
- Sovol Zero toolhead board file: `spi-bus "SPI2"` (PB13/PB14/PB15; the LIS2DW's bus from the stock setup; the sensor stays ksk-iwoq).
- Tests: tables `f1_spi_table`, `f1_spi_bus_accepted_and_refused` (hardware SPI1 both remaps, SPI2, SPI3, gpio accepted; mixed remap and PC10..12 refused; SWCLK on a gpio bus refused on F1 only), `f1_bus_option_pins_and_swd`; fwbuild `the_f1_toolhead_opens_a_declared_spi_bus`.
- Check lines (AGENTS.md, fw/README): `KISEKI_SPI_BUS=SPI2 cargo build-f1` / `clippy-f1`, and a build-fw line for the toolhead with `spi-bus "accel" from="main:SPI2"`.
