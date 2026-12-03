---
# ksk-kvz2
title: "hwtest 184: Neopixel strip on the board header (ksk-qlgv part 2; needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 184 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 184" or "#184" mean this bean).

Implementation: ksk-qlgv

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

A real WS2812B or SK6812 strip (a few LEDs) on the SKR's Neopixel1
header (PA8 through the 74LVC1G125 level shifter), header power by
jumper "Neo-PWR1" on 5 V. Default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
Config: the `neopixel "strip"` node of
`configs/printers/ender3-skr-mini.kdl` with `count` set to the strip.

- [ ] Bring-up (`kiseki-cli --config configs/printers/ender3-skr-mini.kdl machine`): the strip shows the `default` colour.
- [ ] `neopixel strip 1 0 0`, `neopixel strip 0 1 0 @2`, `neopixel strip 0 0 1 @1-3`, G-code `SET_LED RANGE=1-2 GREEN=1`: the right LEDs in the right colours (wrong colours: `color-order`).
- [ ] `max-brightness 0.25`: visibly dimmer; current at full white about a quarter of the uncapped value (meter in the 5 V line).
- [ ] An SK6812RGBW strip with `color-order "GRBW"`: `WHITE=1` lights the white LED only.
- [ ] Machine fault and host kill: the strip keeps its colours; board reset: the strip keeps what it had latched or goes dark (LED-dependent), the data line is low.
