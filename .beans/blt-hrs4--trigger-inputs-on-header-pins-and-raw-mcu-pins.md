---
# blt-hrs4
title: Trigger inputs on header pins and raw MCU pins
status: todo
type: task
priority: normal
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-11-27T07:23:52Z
---

Firmware numbers only board input nodes as trigger inputs, so printer config refuses e.g. tool:Probe.1 (EBB36 probe header) as an endstop. Needs a firmware input table extension (build-time choice of extra inputs, like KISEKI_SPARE_PINS) and the board hash/identify reporting it.


## Decision (user, 2026-11-26)

Build this soon: any free header or raw pin named in the printer config (e.g. toolhead:PROBE.2, main:@PC14) must be usable as a trigger input, with pull configuration. Needed for the real toolhead probe.


## Decision (user, 2026-11-26): pull configuration

The board definition must be able to specify a default pull config (up / down / none) on any pin, and the printer config must be able to override it per pin. Today the firmware leaves the MCU pull off for all inputs. Implement: board-file default pull per pin; printer-config override; host sends the pull setting to the device at bring-up (small 'configure input' protocol message, so no firmware rebuild is needed). Input index order is an internal detail (derived from the board file on both sides, guarded by the board hash) and not a user-facing decision.
