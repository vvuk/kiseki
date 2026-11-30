---
# ksk-jf0j
title: LEDs on plain board outputs and heater outputs; more than four switched outputs per device
status: todo
type: task
priority: low
created_at: 2026-11-30T22:26:05Z
updated_at: 2026-11-30T22:26:05Z
---

The printer config's led drives a board fan output through the fan machinery (ksk-qlgv part 1). Not built: (a) an led on a board output (plain GPIO, e.g. a header pin with an external MOSFET) or on a spare heater output; (b) fw-core drives at most MAX_FANS = 4 fan outputs per device (the Octopus FAN4/FAN5 are never switched), so fans and leds share four outputs; raising it costs RAM and thermal-slot time on the G0 and needs ThermalInfo/fans_forced to follow.
