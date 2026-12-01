---
# ksk-zp13
title: Neopixel driver on STM32H723 (Octopus PB0)
status: todo
type: feature
created_at: 2026-12-01T03:35:35Z
updated_at: 2026-12-01T03:35:35Z
---

The G0 neopixel driver (TIM + DMA1 ch3 via DMAMUX, fw/kiseki-fw-stm32/src/neopixel.rs) is G0-only. The H723 has DMA/DMAMUX and TIM3_CH3 on PB0 (TIM3 is reserved on H7): pick a usable timer or SPI, check RM0468/DS13313 tables, port the driver. docs/thermal.md 'Addressable LEDs'.
