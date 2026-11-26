---
# blt-6qce
title: Prove the STM32F042 sensor tier fits in 32 KB
status: todo
type: task
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-njl3
---

Sensor tier floor is the F042 (32 KB flash, 6 KB RAM, no motion). Unproven with Embassy + CAN driver + bootloader allowance. If it does not fit, the tier floor changes.

- [ ] Sensor-only firmware build for F042
- [ ] Flash/RAM breakdown and headroom
- [ ] Same check for F072 motion tier
