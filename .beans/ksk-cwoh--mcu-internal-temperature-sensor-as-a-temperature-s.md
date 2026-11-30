---
# ksk-cwoh
title: MCU internal temperature sensor as a temperature-sensor source (STM32)
status: todo
type: task
created_at: 2026-11-30T22:16:26Z
updated_at: 2026-11-30T22:16:26Z
---

A cool fan's natural sensor for 'cool the MCU' is the chip's internal temperature sensor. Not built with ksk cooling fan work: needs the ADC task to convert the internal channel (G0B1: ADC1 IN12, sampling time >= 5 us; H723: ADC3 IN18), the factory calibration words (TS_CAL1/TS_CAL2 at 30 and 130 C, taken at VDDA 3.0 V) and VREFINT compensation carried to the host (a wire addition: calibration points in ThermalInfo or a linear sensor curve reported by the device), a host curve type for a linear sensor, and a fifth ADC channel where MAX_WIRE_ADC = 4 is already full (Octopus). Config sketch: temperature-sensor "mcu" sensor="main:mcu-temp".
