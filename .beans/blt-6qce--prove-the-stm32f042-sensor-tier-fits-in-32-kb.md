---
# blt-6qce
title: Prove a sensor-only STM32F042 build fits in 32 KB
status: todo
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T07:48:27Z
parent: blt-njl3
---

The smallest sensor-only target is the F042 (32 KB flash, 6 KB RAM, no motion). Unproven with Embassy + CAN driver + bootloader allowance. If it does not fit, the F042 is not a supported sensor-only target (or needs the board's constrained flag).

- [ ] Sensor-only firmware build for F042
- [ ] Flash/RAM breakdown and headroom
- [ ] Same check for an F072 motion build
