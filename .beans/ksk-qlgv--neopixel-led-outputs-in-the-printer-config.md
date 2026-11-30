---
# ksk-qlgv
title: Neopixel / LED outputs in the printer config
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T07:00:51Z
updated_at: 2026-11-30T23:28:43Z
parent: ksk-ppoi
---

`neopixel` and `led` are reserved in config format 1. A Voron Trident has Stealthburner LEDs on the EBB36 RGB pin (PD3) and often a strip on the Octopus RGB header (PB0). Needs a wire command for WS2812 data, firmware timing on G0B1/H723, config node, G-code (SET_LED-like / M150). Not safety relevant. Found by ksk-ximf.

## Progress 2026-11-30: single-colour LEDs built (part 1 of 2)

Config `led "<name>" output="<dev>:<board fan>" { default; max-power }` (kiseki-config LedConfig), machine Thermal::leds / Machine::set_led, queue_led, leds(); G-code `SET_LED [LED=] BRIGHTNESS=`; CLI `led <name> <0..1>`. Reuses the fan outputs (software or hardware PWM), no wire or firmware change. Tests crates/kiseki-gcode/tests/periph.rs. Docs thermal.md "LEDs", config.md, user guide, decisions, hardware test #181. Follow-up ksk-jf0j (plain outputs, more than four outputs).

Remaining: neopixel (WS2812/SK6812): wire, device driver (timer or SPI + DMA), board pin function, config node, G-code, simulator chain. NOT STARTED; see the handoff note of the periph branch.

## Periph review fix round (2026-11-30)

Part 1 fix round: max-power 0 and outputs beyond four are config errors, queued SET_LED ordering and max-power tested. See docs/thermal.md and the PROPOSED rows in docs/decisions.md.

## Neopixel build started 2026-11-30 (workspace neopixel)
