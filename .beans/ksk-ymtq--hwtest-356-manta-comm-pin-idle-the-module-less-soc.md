---
# ksk-ymtq
title: 'hwtest 356: Manta comm-pin-idle: the module-less sockets'' comm pins in each configured state from boot (ksk-d7w0)'
status: todo
type: task
priority: normal
created_at: 2026-12-09T17:37:10Z
updated_at: 2026-12-09T17:37:36Z
parent: ksk-2l99
---

Closes: the claims of ksk-d7w0 on the H723: each module-less socket's comm pin is configured as `comm-pin-idle` says from boot, for the life of the image (user decision 2026-12-08), and the pins the config leaves alone stay as before. The Manta has a 470 ohm pull-up to 3.3 V on every comm line (board file, `pull-up-ohm=470`), so the pin LEVEL does not show the configured mode: `pull-down`, `float` and `untouched` all read high, and `low` and `pull-down` are refused by the build. The test therefore reads the configured mode from the GPIO registers and measures a level only for the driven `high` pins.

Dependency: none on hwtest 329 (no module is needed; the bean was wrongly blocked by it). It needs the SWD probe on the Manta, and the register reads change no flash.

Equipment: Manta M8P V2.0 on the bench, no modules fitted; an SWD probe (`probe-rs read b32`, no flash change); a multimeter. Pins: M1 PC13 (module), M2 PE3, M3 PB9, M4 PB5, M5 PG14, M6 PG10, M7 PD5, M8 PC6.

Setup: `cargo build-fw fw/test-configs/full/manta-comm-pin-idle.kdl --flash` (the plan shows `socket-modules "M1=tmc2209"` and `comm-pin-idle "M2=high,M3=float,M4=untouched,M6=high"`). Expected modes: M1 table entry (input, pull-up, a line); M2 and M6 push-pull output, ODR high; M3 input, no pull; M4 never configured by the image (its mode is whatever the bootloader left: Katapult, or reset analog; compare with a build whose entry is removed only if the bootloader state is in doubt); M5, M7, M8 input with pull-up (M5 `pull-up` is the default, M7 and M8 not listed).

Do:
1. After reset, before any host traffic: read GPIOx_MODER, PUPDR, OTYPER and ODR (H723 RM0468 GPIO register map, `GPIOx_MODER` 0x00, `OTYPER` 0x04, `PUPDR` 0x0C, `ODR` 0x14; port bases per RM0468) for each pin above and compare with the expected modes. `untouched` M4: MODER is not written by the image (do not expect pull-up).
2. Measure the level of M2 and M6 (driven high: 3.3 V on the MCU-side pin, no pull needed). All the other pins read about 3.3 V through the 470 ohm pull-up whatever the mode: do not treat that as a pass or a failure.
3. Connect the host, run `kiseki-device ... identify`, then read the registers again: nothing changed.
4. A build with `comm-pin-idle "M3=low"` (or `pull-down`) is refused naming the 470 ohm resistor and the board file; with an Octopus and `spi-bus` and `MOTOR3=low` the SPI refusal reads "chip select asserted".

Expected: register states as listed; M2 and M6 high; refusals as described. Record the supply current only if a `low` image is built by hand for the measurement (the build refuses it on the Manta: not needed).

Implementation: ksk-d7w0
