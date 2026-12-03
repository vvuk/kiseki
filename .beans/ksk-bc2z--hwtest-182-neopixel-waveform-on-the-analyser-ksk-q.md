---
# ksk-bc2z
title: "hwtest 182: Neopixel waveform on the analyser (ksk-qlgv part 2)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 182 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 182" or "#182" mean this bean).

Implementation: ksk-qlgv

Bench chain on a free SKR EXP1 pin (no strip needed): the build moves
the LED data line to PB9 (TIM17_CH1, DMA1 channel 3 on `TIM17_UP`); the
board's Neopixel1 pin (PA8) rests low. Analyser on PB9 (and GND),
sample rate at least 24 MHz.

```sh
cargo build-fw btt-skr-mini-e3-v3.0 --board --set test-neopixel=PB9:TIM17_CH1   # flash as fw/README.md "Flashing"
kiseki-device --serial /dev/serial/by-id/<skr> led info                 # LedInfo { chains: 1, max_bytes: 256, .. }
kiseki-device --serial /dev/serial/by-id/<skr> led ff0000 00ff00 0000ff # one 3-LED frame (9 bytes)
kiseki-device --serial /dev/serial/by-id/<skr> led 00ff00 --repeat 50 --every 5
```

- [ ] Boot log: `neopixel on TIM17: 80 counts per bit at 64000000 Hz (0: 22, 1: 45 counts high), up to 256 bytes per frame`.
- [ ] Idle: PB9 low from reset on (no pulse at boot beyond the documented boot-pulse caveat, #174b).
- [ ] The 3-LED frame: 72 bits, then low. Bit period 1.25 µs (inside 0.65..1.85 µs), T0H 0.344 µs (WS2812B 0.25..0.55, SK6812 0.15..0.45), T1H 0.703 µs (0.65..0.95 / 0.45..0.75), no gap or stretched bit anywhere in the frame (DMA keeps up). Decoded bytes (MSB first): `ff 00 00 00 ff 00 00 00 ff`.
- [ ] The repeated frames: every frame whole (24 bits), low time between frames at least 500 µs (datasheet reset: WS2812B above 50 µs, SK6812 80 µs); `led` reports `refused 0`.
- [ ] Edges: rise/fall well under 50 ns at the pin (OSPEEDR high).
- [ ] Reset into the bootloader (`kiseki-cli ... bootloader`) during a `--repeat` run: PB9 ends low.
