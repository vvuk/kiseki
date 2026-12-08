---
# ksk-6afm
title: 'STM32F1: I2C bus for the LDC1612 eddy probe (Sovol Zero toolhead, I2C2)'
status: todo
type: feature
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-08T21:16:16Z
blocked_by:
    - ksk-1r0z
    - ksk-fxtx
---

The Sovol Zero toolhead carries an LDC1612 eddy probe on I2C2 (fact from the user's stock setup, ksk-ve3r). The eddy probe bus is built for the STM32G0 only (build.rs, kiseki-config firmware_options refuse it elsewhere). Port the bus to the F1 (embassy-stm32's F1 I2C v1 with DMA, the interrupt names, the bus checks in kiseki_fw_support::tables) and run kiseki_fw_support::ldc1612_task over it.

Size: the G0's eddy probe code is about 15 KiB; the F1 image is built for an assumed STM32F103xE (512 KiB, user decision 2026-12-08), where it fits; confirmed by hwtest 333 (ksk-1r0z).
