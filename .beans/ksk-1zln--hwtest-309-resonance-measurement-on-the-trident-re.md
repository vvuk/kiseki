---
# ksk-1zln
title: 'hwtest 309: resonance measurement on the Trident repeats and agrees with the ringing tower'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:38:14Z
updated_at: 2026-12-07T19:21:24Z
parent: ksk-ucrl
blocked_by:
    - ksk-1fo2
    - ksk-fs4k
    - ksk-oaxx
    - ksk-m3eg
---

Implementation: ksk-wrp4 (resonance slice 4; docs/resonance-measurement-proposal.md "As built: slice 4"). Nothing of this has run on hardware.

**Closes:** the measurement repeats and agrees with an independent method.

**Equipment:** Trident (Manta M8P V2.0 + EBB36 over CAN at 1 Mbit/s), its on-board ADXL345.

**Setup:** the EBB36 image with the accelerometer (resonance slice 5). Add to the Trident config (it declares none today) `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) and `resonance-test { accel "toolhead" axes="x y"; sample-rate 1600 }` (one child per line). Home, toolhead in the middle, Z well clear of the bed.

**Needs first (slice 5's hwtests):** its "sizes and boot" test (ksk-fs4k, hwtest 301), its "DEVID, gravity and noise" test (ksk-oaxx, hwtest 302), and its "CAN at 1600 Hz for 120 s" test (ksk-m3eg, hwtest 303).

**Do:** measure X three times and Y three times; compare with the Trident's ringing tower frequencies (hwtest 288). Record each run's frequency, damping, samples, lost, overflows, alignment and scale, and from `resonance.last` over the API the plot's coherence and used bins.

**Expected (pass):** every run gives a result; each axis's main frequency repeats within 2 % and is within 5 % of the tower's; alignment under 3 ms; no lost samples at 1600 Hz; coherence at the top of the band (one-microstep movement) good enough that those bins are used.

**Results:** none yet.
