---
# blt-lgd2
title: First spike on real hardware
status: completed
type: milestone
priority: normal
created_at: 2026-11-26T02:38:22Z
updated_at: 2026-12-03T06:59:23Z
---

Host talks to a real device (SKR Mini E3 V3.0 over USB, then a CAN board) using the protocol proven in the hardware-free spike: identify, clock sync, scheduled pin toggles, then segment-driven stepping. Design doc: https://claude.ai/artifact/BNUhX4TiysEkrooJuJ9bQq


## Summary of Changes
Met (user confirmed 2026-12-02): the firmware runs on the SKR in the Ender 3 (hardware sessions 2026-11-30 and 2026-12-02: moves, homing, TMC setup, heaters held, flashing through Kiseki's Katapult client).
