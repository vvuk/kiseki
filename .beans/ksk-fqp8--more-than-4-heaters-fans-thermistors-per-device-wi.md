---
# ksk-fqp8
title: More than 4 heaters, fans, thermistors per device (wire limit)
status: todo
type: task
created_at: 2026-11-28T03:38:54Z
updated_at: 2026-11-28T03:38:54Z
---

kiseki-proto MAX_WIRE_HEATERS/MAX_WIRE_ADC and fw-core MAX_FANS are 4. The Octopus V1.1 has 5 heaters (BED, HE0..HE3), 6 fans (FAN0..FAN5) and 5 thermistors (TB, T0..T3). The H723 image holds all of them inactive from boot and in every safe-state path, but only the first 4 of each are controllable; HE3, FAN4, FAN5 and T3 are unusable (build warning, tables::thermal_beyond_wire). Raising the limits changes the ThermalReport/config wire types (SCHEMA_HASH), fw-core state sizes and the host thermal layer.
