---
# ksk-k4bt
title: Temperature-controlled cooling fan (keep a sensor below a target) and temperature-only sensors
status: completed
type: feature
priority: normal
created_at: 2026-11-30T22:16:26Z
updated_at: 2026-12-02T12:00:00Z
---

User request 2026-11-30: a fan bound to a temperature sensor with a target and setpoint range, for MCU / stepper-driver cooling; must never abort because the temperature does not fall. Needs temperature-only sensors (part of ksk-ttnj).

## Summary of Changes

Host-side, no wire or firmware change. kiseki-thermal/src/cooling.rs: CoolingFan (proportional band min-temp..target, hysteresis, kick, fault duty, optional max-temp with 1 s hold; unit tests). kiseki-config: temperature-sensor node (SensorConfig) and fan cool child (CoolFan), validation (one rule per fan, band inside the sensor range, names). kiseki-machine/src/thermal.rs: SensorRt (range check -> warning, never a fault), cool branch of the fan loop, device backstop through FanLink at target + 5 C when sensor and fan share a device, Machine::sensors / take_thermal_warnings. Simulator: a plant per temperature-sensor (sim::ELECTRONICS_PLANT, SimThermal::ext_heat). CLI temps prints sensors and warnings. Tests kiseki-machine/tests/periph.rs. Trident example: chamber sensor on T1, bay sensor T2 + bay-fan FAN1. Docs thermal.md Bound fans, config.md, user guide, decisions, hardware test #180. Deferred: ksk-cwoh (MCU internal sensor), ksk-mhwq (device-side law, PI, fault option).

## Periph review fix round (2026-11-30)

Cool fan: no device backstop when capped (ksk-8e93 for the hysteresis), start wait 2 s and stale reading 1 s for a sensor on another device, max-temp hold counts time with readings. See docs/thermal.md and the PROPOSED rows in docs/decisions.md.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 180 (ksk-o6np, todo)
