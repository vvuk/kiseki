---
# ksk-nadl
title: 'F1: driver SPI bus pin check and SWD-pin check cover the F1'
status: todo
type: task
created_at: 2026-12-09T01:01:15Z
updated_at: 2026-12-09T01:01:15Z
blocked_by:
    - ksk-ve3r
---

Found on the second f1-bxcan rebase: main's driver-SPI pin check in fw/kiseki-fw-stm32/build.rs only distinguishes G0 vs not, so an F1 board declaring a hardware driver SPI bus would be validated against the H723 pin table; the F1 SWD-pin (PA13/PA14) refusal ignores SPI bus pins. No F1 board declares such a bus today. Give the F1 its own SPI pin table (RM0008 AF remap) and run the SWD-pin check over spi-bus pins too, with tests. Relates to ksk-iwoq (SPI2 + LIS2DW on the Zero toolhead).
