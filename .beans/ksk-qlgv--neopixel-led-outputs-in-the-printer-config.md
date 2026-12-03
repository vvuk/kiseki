---
# ksk-qlgv
title: Neopixel / LED outputs in the printer config
status: completed
type: feature
priority: normal
created_at: 2026-11-28T07:00:51Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

`neopixel` and `led` are reserved in config format 1. A Voron Trident has Stealthburner LEDs on the EBB36 RGB pin (PD3) and often a strip on the Octopus RGB header (PB0). Needs a wire command for WS2812 data, firmware timing on G0B1/H723, config node, G-code (SET_LED-like / M150). Not safety relevant. Found by ksk-ximf.

## Progress 2026-11-30: single-colour LEDs built (part 1 of 2)

Config `led "<name>" output="<dev>:<board fan>" { default; max-power }` (kiseki-config LedConfig), machine Thermal::leds / Machine::set_led, queue_led, leds(); G-code `SET_LED [LED=] BRIGHTNESS=`; CLI `led <name> <0..1>`. Reuses the fan outputs (software or hardware PWM), no wire or firmware change. Tests crates/kiseki-gcode/tests/periph.rs. Docs thermal.md "LEDs", config.md, user guide, decisions, hardware test #181. Follow-up ksk-jf0j (plain outputs, more than four outputs).

Remaining: neopixel (WS2812/SK6812): wire, device driver (timer or SPI + DMA), board pin function, config node, G-code, simulator chain. NOT STARTED; see the handoff note of the periph branch.

## Periph review fix round (2026-11-30)

Part 1 fix round: max-power 0 and outputs beyond four are config errors, queued SET_LED ordering and max-power tested. See docs/thermal.md and the PROPOSED rows in docs/decisions.md.

## Neopixel build started 2026-11-30 (workspace neopixel)

## Summary of Changes (part 2: neopixel, 2026-11-30)

- Board: `neopixel ... timer="TIMx_CHy[N]"` checked against the chip timer tables (SKR Neopixel1 PA8 = TIM1_CH1, EBB36 RGB PD3 = TIM1_CH2N).
- Wire: `kiseki/led/info` (0x38, `LedInfo`), topic `kiseki/led/write` (0x6c, `LedWrite`: 32-byte chunks into staging, `show` latches a frame atomically, latest wins). SCHEMA_HASH changed; PROTOCOL_VERSION unchanged.
- fw-core `led.rs`: staging + latched 256-byte buffers, frame sequencing with the 500 µs reset gap, refusals counted; works in every state; compiled out of request handling when the board has no LED code.
- fw-support `neopixel.rs`: timing per timer clock inside the WS2812B and SK6812 datasheet windows, encoder, decoder; build tables (`tables.rs`).
- STM32G0 driver `fw/kiseki-fw-stm32/src/neopixel.rs`: timer PWM + DMA1 ch3 per bit, no interrupt; parked low in `force_safe_terminal`. `KISEKI_NEOPIXEL=board|off` (off by default on the EBB36: size budget), bench chain `KISEKI_TEST_NEOPIXEL=PB9:TIM17_CH1`.
- Simulator chain decoding the waveform; host `Client::led_info/led_write/led_frame`.
- Config `neopixel` (count, color-order, max-brightness, default); machine `set_neopixel`/`queue_neopixel`/`neopixels` (checked against the device buffer at bring-up); G-code `SET_LED ... INDEX=|RANGE= RED= GREEN= BLUE= WHITE=`; CLI `neopixel`, device CLI `led`, `bench stream --leds MS`.
- Tests: fw-support, fw-core `tests_led.rs`, kiseki-host `tests/led.rs`, config, kiseki-gcode `tests/neopixel.rs`.
- Docs: thermal.md "Addressable LEDs", board-definition, config, protocol, fw/README, user and dev guides, AGENTS.md, decisions; hardware tests #182-#184.
- Deferred: H723 driver ksk-zp13, more chains ksk-8g0x, effects ksk-o6c5.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 181 (ksk-s0br, todo)
- hwtest 182 (ksk-bc2z, todo)
- hwtest 183 (ksk-x0ra, todo)
- hwtest 184 (ksk-kvz2, todo)
