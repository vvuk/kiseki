---
# ksk-11g0
title: 'Thermal subsystem: sensors, heaters, fans, control, safety'
status: completed
type: epic
priority: normal
created_at: 2026-11-27T08:18:30Z
updated_at: 2026-11-30T22:09:22Z
blocking:
    - ksk-ppoi
---

Thermistor/ADC support, device-side thermal safety, heater control (bang-bang + model-based), fans, G-code, STM32 integration. Part of first-real-print (ksk-ppoi items 2-4, 7).

## Status 2026-11-27
M1-M3 done (sim-verified), docs done; hardware tests owed (ksk-ps5w). Follow-ups: ksk-jlm3 (PS-ON cut-off), ksk-kddy, ksk-5mk2, ksk-ttnj, ksk-w77m, ksk-04vg, ksk-l3nj.



## Summary of Changes

Completed 2026-11-30 (user decision). M1-M3 and hardware PWM for fans are built and tested on the simulator; nothing has run on hardware (tests #51-#60, bean ksk-ps5w). The eight open follow-up beans moved to the epic ksk-q0p2 (Thermal improvements).
