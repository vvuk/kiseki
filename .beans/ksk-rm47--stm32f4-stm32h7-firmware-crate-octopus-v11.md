---
# ksk-rm47
title: STM32F4 / STM32H7 firmware crate (Octopus V1.1)
status: todo
type: task
created_at: 2026-11-27T23:59:13Z
updated_at: 2026-11-27T23:59:13Z
parent: ksk-ppoi
---

Firmware only exists for the STM32G0 (fw/kiseki-fw-stm32). The Octopus V1.1 needs an F4 build (F446/F429/F407: bxCAN, OTG_FS USB, 12 MHz HSE, SD bootloader at +32 KiB) and, for the user's board, an H7 build (H723: FDCAN in classic mode, OTG_HS with internal FS PHY, 16-bit ADC, bootloader at +128 KiB, D-cache/MPU policy). Board files: boards/btt-octopus-v1.1-*.board.kdl. build.rs chip_ram needs the RAM layout of each chip.
