---
# blt-hrs4
title: Trigger inputs on header pins and raw MCU pins
status: todo
type: task
priority: normal
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T07:19:55Z
---

Firmware numbers only board input nodes as trigger inputs, so printer config refuses e.g. tool:Probe.1 (EBB36 probe header) as an endstop. Needs a firmware input table extension (build-time choice of extra inputs, like KISEKI_SPARE_PINS) and the board hash/identify reporting it.


## Decision (user, 2026-11-26)

Build this soon: any free header or raw pin named in the printer config (e.g. toolhead:PROBE.2, main:@PC14) must be usable as a trigger input, with pull configuration. Needed for the real toolhead probe.
