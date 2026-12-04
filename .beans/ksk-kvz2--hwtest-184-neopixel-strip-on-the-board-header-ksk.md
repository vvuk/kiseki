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

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

A real WS2812B or SK6812 strip (a few LEDs) on the SKR's Neopixel1
header (PA8 through the 74LVC1G125 level shifter), header power by
jumper "Neo-PWR1" on 5 V. Default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
Config: the `neopixel "strip"` node of
`configs/printers/ender3-skr-mini-test-fixture.kdl` with `count` set to the strip.

- [ ] Bring-up (the daemon `kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl`; the lines below through `kiseki-cli gcode '...'` or `kiseki-cli console`): the strip shows the `default` colour.
- [ ] `SET_LED LED=strip RED=1 GREEN=0 BLUE=0`, `SET_LED LED=strip INDEX=2 RED=0 GREEN=1 BLUE=0`, `SET_LED LED=strip RANGE=1-3 RED=0 GREEN=0 BLUE=1`, `SET_LED RANGE=1-2 GREEN=1`: the right LEDs in the right colours (wrong colours: `color-order`).
- [ ] `max-brightness 0.25`: visibly dimmer; current at full white about a quarter of the uncapped value (meter in the 5 V line).
- [ ] An SK6812RGBW strip with `color-order "GRBW"`: `WHITE=1` lights the white LED only.
- [ ] Machine fault and host kill (`kill -KILL` the daemon): the strip keeps its colours; board reset: the strip keeps what it had latched or goes dark (LED-dependent), the data line is low.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
