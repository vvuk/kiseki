---
# blt-hrs4
title: Trigger inputs on header pins and raw MCU pins
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:31:24Z
updated_at: 2026-12-02T12:00:00Z
---

Firmware numbers only board input nodes as trigger inputs, so printer config refuses e.g. tool:Probe.1 (EBB36 probe header) as an endstop. Needs a firmware input table extension (build-time choice of extra inputs, like KISEKI_SPARE_PINS) and the board hash/identify reporting it.


## Decision (user, 2026-11-26)

Build this soon: any free header or raw pin named in the printer config (e.g. toolhead:PROBE.2, main:@PC14) must be usable as a trigger input, with pull configuration. Needed for the real toolhead probe.


## Decision (user, 2026-11-26): pull configuration

The board definition must be able to specify a default pull config (up / down / none) on any pin, and the printer config must be able to override it per pin. Today the firmware leaves the MCU pull off for all inputs. Implement: board-file default pull per pin; printer-config override; host sends the pull setting to the device at bring-up (small 'configure input' protocol message, so no firmware rebuild is needed). Input index order is an internal detail (derived from the board file on both sides, guarded by the board hash) and not a user-facing decision.


## Summary of Changes

- Board vocabulary: `external-pull=` (resistor fitted on the board, a fact; R on `input`, O on header signal pins) and `pull=` (default MCU pull, configuration, default none) on `input` and header pins, `none|up|down`; MCU pull against the external one refused; old `pull="up-external"` refused with a hint. SKR PWR-DET and Z-PROBE.2 default `pull="up"`; EBB36 Probe.1 `external-pull="up"`. Hashes changed: SKR 0b88eecc5b3db998, EBB36 8c74dd4e9634918a, sim mainboard 7d0c61c449adef17.
- Input table (`kiseki_board::Device::input_table`/`input_slot`): board inputs, then free header signal pins (not in the chosen-link reserved set, aliases once), max 32; raw pins resolve to a slot by MCU pin. Shared by host, sim and firmware build (fw-support gen.rs); spare output pins keep their index but are unavailable.
- Protocol: `kiseki/input/cfg` (key 0x20) InputConfig { input, pull: Option<InputPull> }; InputLevels gains `configured`; `GroupError::InputNotConfigured`. fw-core tracks the configured mask; reads mask unconfigured inputs, arming refuses them, reconfiguring an armed input refused. Schema hash 0x373e167c31032d4f (no version bump).
- STM32: `InputSlot` over Embassy `Flex` (`set_as_input(pull)`), boots released; +1236 B flash, +80 B RAM on the SKR image (23 slots).
- Printer config: endstop on the axis (see ksk-icy8) takes any free input/header/raw pin with `pull=` override; errors for used/unbroken-out/non-input pins and pins used twice; floating-input warning.
- Host: bring-up configures each used input with the effective pull and verifies the configured mask; `endstops` shows MCU pull (and whether board default) and board pull; reading an unconfigured endstop errors.
- Sim: honours configuration; `InputSource::Contact` (switch to GND/V+, pulls decide the open level, floating reads low); machine sim wires endstops as the config implies, overridable (`SimOptions::wiring`).
- CoreXY example: Z probe on `tool:Probe.1` with `pull="up"`. Tests: board, fw-core, fw-support, config, machine (tests/inputs.rs). Hardware tests 47, 48 queued.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 047 (ksk-8dwx, todo)
