---
# blt-6k02
title: Board definition file for the SKR Mini E3 V3.0
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T07:22:13Z
parent: blt-ekw6
---

First board definition file (KDL): MCU, clock, pin names, stepper/driver/heater/sensor pin map, USB. It must be usable by both the host (pin names) and the firmware build. Confirm the MCU and pinout from the vendor schematic, not from memory.

- [x] Minimal board file schema (only what the spike needs)
- [x] SKR Mini E3 V3.0 file
- [x] Parsed by a small crate usable from build.rs


Proposal drafted for review (not yet accepted): docs/board-definition.md, boards/btt-skr-mini-e3-v3.0.kdl, boards/btt-ebb36-v1.2.kdl. Both parse as KDL v2 (kdl-py). Awaiting user review before checking off items.

User feedback 2026-11-25: MCU package removed (not needed); supply nodes and supply= removed (not relevant); connector= kept as a reference-only label.

User decisions 2026-11-25: flash-kib stated in board file (overridable per device instance); vref-volts and level-volts removed; reference syntax accepted; peripheral instances named explicitly; bootloader recorded, overridable per device instance; host reads board file at runtime; tiers dropped in favour of an optional constrained flag.

Proposed 2026-11-25 (awaiting user): based-on with whole-node replacement and explicit remove. Also decided: clock model required for all devices (no streamer fallback).

Decided 2026-11-25: based-on with whole-node replacement and remove; printer config includes use the same rules; files named <id>.board.kdl; exactly one board node per file and its id must match the file stem.

## Summary of Changes

- `crates/bullet-board`: loads `<id>.board.kdl` (KDL v2 via `kdl` 6.7), typed
  model for the closed vocabulary, unknown nodes/properties/values are errors
  with file:line:column and help text; `based-on` resolution (whole-node
  replacement by (type, name), `remove`, cycle detection, search path);
  validation (flash-kib, bootloader offset, pin form, bus/jumper/detect
  references, board-file pin conflicts with `jumper`/`shared` declarations,
  resource namespace); board hash over the resolved model (SHA-256 of the
  canonical JSON, first 8 bytes); reference lookup (`X`, `X.diag`, `EXP1.8`,
  `@PB9`). 18 tests.
- `bullet-cli board check <file>`.
- Doc: added `shared` node, namespaces, pin-conflict rule, hash definition,
  stepper part references, header pins by number only, value enums.
- EBB36: `shared "STATUS-SWDIO"` declares the LED on SWDIO.
- Follow-up: blt-epcd (chip database).
