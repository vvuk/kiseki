---
# ksk-ttnj
title: Chamber heaters and temperature-only sensors
status: todo
type: task
priority: normal
created_at: 2026-11-27T08:47:04Z
updated_at: 2026-11-30T22:23:26Z
parent: ksk-q0p2
---

Heaters without min-extrude, chamber with slow plant, sensors without heater (temperature-sensor node), heater-linked fans for chamber; config vocabulary.

## Progress 2026-11-30 (ksk-k4bt)

Temperature-only sensors are built: config node temperature-sensor (kiseki-config SensorConfig), machine Thermal::sensors / Machine::sensors(), simulator plant, used by cool fans. Remaining here: chamber heaters (heater without min-extrude, slow plant defaults), heater-linked fans for a chamber, sensors in M105 output and telemetry.
