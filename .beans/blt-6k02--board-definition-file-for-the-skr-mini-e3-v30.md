---
# blt-6k02
title: Board definition file for the SKR Mini E3 V3.0
status: todo
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-ekw6
---

First board definition file (KDL): MCU, clock, pin names, stepper/driver/heater/sensor pin map, USB. It must be usable by both the host (pin names) and the firmware build. Confirm the MCU and pinout from the vendor schematic, not from memory.

- [ ] Minimal board file schema (only what the spike needs)
- [ ] SKR Mini E3 V3.0 file
- [ ] Parsed by a small crate usable from build.rs
