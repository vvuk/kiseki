---
# ksk-8g0x
title: 'Neopixel: more than one chain per device'
status: todo
type: feature
created_at: 2026-12-01T03:35:35Z
updated_at: 2026-12-01T03:35:35Z
---

fw-core MAX_LED_CHAINS = 1 and the G0 driver uses one DMA channel; boards with two neopixel headers or a chain on a spare pin need more. docs/thermal.md 'Addressable LEDs'.
