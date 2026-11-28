---
# ksk-qlgv
title: Neopixel / LED outputs in the printer config
status: todo
type: feature
created_at: 2026-11-28T07:00:51Z
updated_at: 2026-11-28T07:00:51Z
parent: ksk-ppoi
---

`neopixel` and `led` are reserved in config format 1. A Voron Trident has Stealthburner LEDs on the EBB36 RGB pin (PD3) and often a strip on the Octopus RGB header (PB0). Needs a wire command for WS2812 data, firmware timing on G0B1/H723, config node, G-code (SET_LED-like / M150). Not safety relevant. Found by ksk-ximf.
