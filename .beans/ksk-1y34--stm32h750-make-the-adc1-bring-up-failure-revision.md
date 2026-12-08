---
# ksk-1y34
title: 'STM32H750: report the silicon revision and the ADC1 bring-up status to the host'
status: todo
type: task
created_at: 2026-12-08T20:57:42Z
updated_at: 2026-12-08T22:00:00Z
---

On the Sovol Zero main board (no SWD header) the STM32H750's silicon revision (DBGMCU_IDC.REV_ID) and the cause of an ADC1 bring-up failure go only to the defmt log, which nobody can read there. fw/kiseki-fw-stm32/src/chip/h7/adc1.rs writes ADC_CR's BOOST for revision V (0x2003) or Y (0x1003) (user decision 2026-12-08) and refuses only an unknown revision; that refusal, and any other ADC1 bring-up failure (calibration, read-back), reaches the host only as RAW_INVALID readings and SensorStale once a heater uses the sensor. Safety holds (no readings, nothing heats); only the diagnosis is lost, and the revision has to be read from the package marking (hwtest 326).

No existing wire path carries it without a schema change (no REV_ID or ADC status in system info; a BootCheck cause would lock out the whole device, a behaviour change). Options: REV_ID in system info, or an ADC bring-up status (step) in system info, or both.

Found in the review of ksk-dobv (finding 6, 2026-12-08); reworded when revision Y became supported (2026-12-08).
