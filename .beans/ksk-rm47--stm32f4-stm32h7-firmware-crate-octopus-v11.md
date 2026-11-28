---
# ksk-rm47
title: STM32F4 / STM32H7 firmware crate (Octopus V1.1)
status: in-progress
type: task
priority: normal
created_at: 2026-11-27T23:59:13Z
updated_at: 2026-11-28T03:29:11Z
parent: ksk-ppoi
---

Firmware only exists for the STM32G0 (fw/kiseki-fw-stm32). The Octopus V1.1 needs an F4 build (F446/F429/F407: bxCAN, OTG_FS USB, 12 MHz HSE, SD bootloader at +32 KiB) and, for the user's board, an H7 build (H723: FDCAN in classic mode, OTG_HS with internal FS PHY, 16-bit ADC, bootloader at +128 KiB, D-cache/MPU policy). Board files: boards/btt-octopus-v1.1-*.board.kdl. build.rs chip_ram needs the RAM layout of each chip.

Variant structure (DECIDED by the user 2026-11-27): one thin variant file per exact chip; the F4 variants differ in flash (F446ZE/F407ZE 512 KiB, F429ZG 1 MiB). Board hash: the variant's `mcu` node is part of the hash, so each variant has its own hash and a firmware built for one chip refuses to run against another variant's host config, as intended.

Hardware tests owed (add to docs/hardware-test-queue.md when built):
- H723: crystal Y1 marking and clock tree at 550 MHz; FDCAN1 on PD0/PD1 through the MCP2542 at 1 Mbit/s classic CAN (alternate-function number also still to be checked in the datasheet); USB OTG_HS with the internal FS PHY on PA11/PA12; 16-bit ADC thermistor readings (PF3..PF7 channels); bootloader offset 0x20000 boots.
- F4: bxCAN CAN1 on PD0/PD1, OTG_FS enumeration, 12-bit ADC, SD bootloader +32 KiB.
- Each: heater/fan gate polarity (active-high), PA13/PA14 shared SWD pins, MOTOR3 enable level at reset (test #74).
