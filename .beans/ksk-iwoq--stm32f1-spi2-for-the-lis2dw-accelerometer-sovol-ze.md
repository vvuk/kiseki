---
# ksk-iwoq
title: 'STM32F1: read the LIS2DW12 on the Sovol Zero toolhead (SPI2, PB12..PB15)'
status: completed
type: feature
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-09T07:24:15Z
blocked_by:
    - ksk-1r0z
    - ksk-fxtx
---

Read the LIS2DW12 accelerometer on the Sovol Zero toolhead (STM32F103,
assumed an F103xE; LIS2DW12 on SPI2: SCK PB13, MISO PB14, MOSI PB15, CS
PB12; fact from the user's stock setup).

Already done elsewhere: the LIS2DW12 driver and the shared sampling task
(ksk-bthe, MCU-independent in kiseki-fw-support), the toolhead's pins and
its board file's `accelerometer "LIS2DW" kind="lis2dw12"` entry (ksk-fxtx).
ksk-1r0z (hwtest 333, the F103xE part read) stays a hardware blocker only.

What is per chip family and is this bean's work:

- the SPI bus glue in `fw/kiseki-fw-stm32/src/spi_bus.rs` and the rendered
  `board.rs` (DMA channels and their interrupts, the SPI clock divider, the
  pins' AFIO remap on the F1);
- the gate "the accelerometer is read by the STM32G0 firmware only so far"
  in `fw/kiseki-fw-stm32/build.rs`, `crates/kiseki-config/src/firmware_options.rs`
  and the message in `fw/kiseki-fw-rp/build.rs`: lifted for the F1, kept
  for the families not checked (H7, RP2040);
- `kiseki_fw_support::tables::accelerometer`'s pin check (G0-only table).

Facts from RM0008 Rev 21 and DS5792 Rev 13 (SPI2 on APB1, its divider,
DMA1 channels 4/5 for SPI2 RX/TX, no other F1 user of them).

## Todo

- [x] bean rewritten, in progress
- [x] fw-support: accelerometer pins per family, F1 render (DMA1 Ch4 RX / Ch5 TX), SPI clock at or below the chip's
- [x] fw-stm32: build.rs gate lifted for F1, spi_bus clock
- [x] config / fwbuild / rp gate messages and tests
- [x] board file comments; toolhead image with the accelerometer built, size, tick-code check
- [x] AGENTS.md check lines
- [x] docs (proposal, fw/README, config, status), hwtests amended / added
- [x] checks; handoff docs/handoff/ksk-iwoq.md

## Hardware tests

hwtest 349 (ksk-37vn, amended: the F1 bus's clock, mode and poll pattern),
350 (ksk-qizk), 351 (ksk-4a5a), all naming ksk-iwoq, gated by hwtest 333
(ksk-1r0z).

## Summary of Changes

- fw-support: `tables::accelerometer` takes the chip family (the family's
  SPI pin table; F1 on SPI2 only; H7 refused there instead of build.rs);
  `accelerometer_render` writes the F1's fixed DMA (SPI2 RX DMA1 Ch4, TX
  Ch5, one vector each; RM0008 Rev 21 Table 78 p. 282) and `AccelSpi`;
  `accel_chip::spi_clock_at_most` (fastest divider at or below the chip's
  SPI_HZ).
- fw-stm32: `spi_bus.rs` asks for that clock from the SPI's kernel clock
  (F1 2.25 MHz = APB1 36 MHz / 16; G0 unchanged at 4 MHz) and logs it;
  build.rs's G0-only gate removed.
- kiseki-config / kiseki-fwbuild / fw-rp: an accelerometer on an F103
  device accepted (H7, RP2040 still refused); fwbuild checks it with the
  family.
- Board file comments; AGENTS.md resolve, build-f1 (+ tick-code) and
  clippy-f1 lines; docs: proposal section 18, fw/README, config,
  dev/11, dev/12-status, user guide 06.
- Tests: toolhead F1 render and refusals, the clock helper, fwbuild plan.
- Image: 125 508 + 188 bytes (24 %). Handoff docs/handoff/ksk-iwoq.md.
