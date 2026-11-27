---
# blt-spey
title: Per-motor / per-board driver current limit
status: todo
type: task
priority: low
created_at: 2026-11-27T01:13:16Z
updated_at: 2026-11-27T01:13:16Z
---

A configured maximum run current per motor (motor rating) and per board (driver/sense resistor/thermal), checked by the host before tmc2209::setup writes IHOLD_IRUN. Belongs to the printer-config design (docs/config.md); not built. The datasheet maximum with 0.11 R is 1.768 A RMS, which the host already refuses above.
