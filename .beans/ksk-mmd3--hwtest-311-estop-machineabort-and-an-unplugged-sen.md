---
# ksk-mmd3
title: 'hwtest 311: estop, machine.abort and an unplugged sensor cable mid-sweep on the Trident'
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

**Closes:** the exit paths of a measurement on hardware.

**Equipment:** Trident (Manta M8P V2.0 + EBB36 over CAN at 1 Mbit/s), its on-board ADXL345.

**Setup:** the EBB36 image with the accelerometer (resonance slice 5). Add to the Trident config (it declares none today) `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) and `resonance-test { accel "toolhead" axes="x y"; sample-rate 1600 }` (one child per line). Home, toolhead in the middle, Z well clear of the bed.

**Needs first (slice 5's hwtests):** its "sizes and boot" test (ksk-fs4k, hwtest 301), its "DEVID, gravity and noise" test (ksk-oaxx, hwtest 302), and its "CAN at 1600 Hz for 120 s" test (ksk-m3eg, hwtest 303).

**Do:** during `resonance measure x`: (a) `kiseki-cli abort` at about 5 Hz (the first seconds) and again near 130 Hz; (b) `estop` mid-sweep; (c) unplug the sensor or break its path mid-sweep (the ADXL345 is on board: if its SPI cannot be broken safely, pull the toolhead CAN instead and expect the machine fault). Time the end of motion from the log or a recording.

**Expected (pass):** (a) motion at rest within 0.75 s at 5 Hz and 0.31 s at 130 Hz, no fault, axes still homed; the head where the message says (up to about 5 mm from the start at 5 Hz, inside the travel `resonance check` reported), and a following move lands where commanded; (b) motion stops at once, the machine is faulted, the stream stops; (c) the run ends with the bus error or "sent nothing for 500 ms" message and the shaking stops within about 1.3 s (cable of the sensor), or the machine faults and everything halts (CAN pulled). In every case the shapers are unchanged.

**Results:** none yet.
