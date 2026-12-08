---
# ksk-zv9q
title: 'TMC5160: sensorless homing (StallGuard2) and retune on an enabled motor'
status: todo
type: task
created_at: 2026-12-08T20:09:15Z
updated_at: 2026-12-08T20:09:15Z
---

The config refuses endstop stall= and homing current= on a TMC5160 stepper; the host has no retune for it (the device's retune allow-list exists). StallGuard2 on the TMC5160 works in SpreadCycle (SGT in COOLCONF, DRV_STATUS.StallGuard; TMC5160A Rev. 1.17 chapter 10), unlike the TMC2209's StallGuard4. From ksk-fu66 (docs/tmc5160.md).
