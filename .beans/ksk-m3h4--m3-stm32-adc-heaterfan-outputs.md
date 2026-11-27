---
# ksk-m3h4
title: 'M3: STM32 ADC + heater/fan outputs'
status: completed
type: task
priority: normal
created_at: 2026-11-27T08:18:30Z
updated_at: 2026-11-27T08:46:12Z
parent: ksk-11g0
---

Milestone of the thermal epic.

## Summary of Changes
- fw/kiseki-fw-support gen: heaters then fans in held (heater i = held[i]), ADC channel table and adc_pins! macro, limits of 4 each.
- fw/kiseki-fw-stm32: adc.rs task (ADC1, 12-bit, 160.5-cycle sample, 1 ms, sequence-numbered atomics), BoardHal implements fw-core Thermal (heater/fan pins driven by fw-core soft PWM, still inactive at boot and until configured+commanded; panic/Katapult paths unchanged, power_cutoff no-op).
- Size: text 69 724 B, data 6 656 B, bss 11 072 B (about +3.6 KiB flash, +0.8 KiB RAM against an older main build). Not verified on hardware.
