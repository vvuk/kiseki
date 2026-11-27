---
# blt-epcd
title: 'Chip database: pin alternate functions, ADC capability, RAM size'
status: todo
type: task
priority: low
created_at: 2026-11-26T07:21:40Z
updated_at: 2026-11-26T07:21:40Z
parent: blt-ekw6
---

kiseki-board checks pins for form only. Add a chip database (stm32-data / stm32-metapac for STM32; small hand tables for others) so the build and host can check that a pin can serve a bus peripheral function, ADC input, PWM, and so the firmware build takes RAM size from it instead of the hard-coded per-chip table in the firmware build.rs. Also check that pins exist on the package. See docs/board-definition.md open question 1 (chip data on the host).
