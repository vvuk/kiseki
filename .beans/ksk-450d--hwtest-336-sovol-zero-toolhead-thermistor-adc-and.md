---
# ksk-450d
title: 'hwtest 336: Sovol Zero toolhead thermistor ADC and CAN nonce'
status: todo
type: task
priority: normal
created_at: 2026-12-08T21:15:15Z
updated_at: 2026-12-08T21:15:16Z
parent: ksk-klkn
blocked_by:
    - ksk-1y6p
---

Closes: the F1 thermistor ADC of ksk-ve3r (chip/f1.rs Thermistors: register-level ADC1, 12 bit, 239.5-cycle sample time, calibrated at start) and the F1 CAN nonce (ADC noise of the temperature sensor and VREFINT plus the tick; no LSI source on the F103C8).

Equipment: the toolhead on CAN, its hotend thermistor connected, a reference thermometer; heater disconnected or never commanded.

Blocked by: hwtest 334, and the board file with the thermistor pin and pull-up.

Do:
1. Read the thermistor through the host (thermal report) at room temperature and with the hotend warmed by a hot-air tool; compare with the reference: within 2 °C at room temperature.
2. Leave it for 5 minutes: the readings neither drift nor freeze (no stale fault).
3. Log the CAN nonce over 20 boots (logging image, 'CAN nonce' line): every value differs.

Expected: as described.

Implementation: ksk-ve3r
