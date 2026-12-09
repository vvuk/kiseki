---
# ksk-dn5j
title: 'hwtest 310: a print with the suggested shapers rings less on the Trident'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:38:14Z
updated_at: 2026-12-07T19:21:24Z
parent: ksk-ucrl
blocked_by:
    - ksk-fs4k
    - ksk-oaxx
    - ksk-m3eg
---

Implementation: ksk-wrp4 (resonance slice 4; docs/resonance-measurement-proposal.md "As built: slice 4"). Nothing of this has run on hardware.

**Closes:** the suggested shapers reduce ringing on a print.

**Equipment:** Trident (Manta M8P V2.0 + EBB36 over CAN at 1 Mbit/s), its on-board ADXL345.

**Setup:** the EBB36 image with the accelerometer (resonance slice 5). Add to the Trident config (it declares none today) `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) and `resonance-test { accel "toolhead" axes="x y"; sample-rate 1600 }` (one child per line). Home, toolhead in the middle, Z well clear of the bed.

**Needs first (slice 5's hwtests):** its "sizes and boot" test (ksk-fs4k, hwtest 301), its "DEVID, gravity and noise" test (ksk-oaxx, hwtest 302), and its "CAN at 1600 Hz for 120 s" test (ksk-m3eg, hwtest 303).

**Do:** after a measurement, print a ringing test with no shaper, then again after `resonance apply x` and `resonance apply y` (or with the config lines pasted). Photograph both. Note the microstep setting; if ringing remains, repeat with a finer one.

**Expected (pass):** ripple on both wall directions clearly smaller with the shapers than without, and corner rounding acceptable. Also record whether a floor remains that follows the microstep setting: on the simulated plant 16 microsteps alone left 0.27 of a small move's unshaped ringing whatever the shaper (ksk-qtza).

**Results:** none yet.
