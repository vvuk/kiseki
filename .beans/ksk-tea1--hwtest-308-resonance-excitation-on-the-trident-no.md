---
# ksk-tea1
title: 'hwtest 308: resonance excitation on the Trident: no underrun, queued time held, travel and motor noise as computed'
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

**Closes:** the excitation runs on real motors as computed, without starving the Manta's queues.

**Equipment:** Trident (Manta M8P V2.0 + EBB36 over CAN at 1 Mbit/s), its on-board ADXL345.

**Setup:** the EBB36 image with the accelerometer (resonance slice 5). Add to the Trident config (it declares none today) `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) and `resonance-test { accel "toolhead" axes="x y"; sample-rate 1600 }` (one child per line). Home, toolhead in the middle, Z well clear of the bed.

**Needs first (slice 5's hwtests):** its "sizes and boot" test (ksk-fs4k, hwtest 301), its "DEVID, gravity and noise" test (ksk-oaxx, hwtest 302), and its "CAN at 1600 Hz for 120 s" test (ksk-m3eg, hwtest 303).

**Do:** `resonance check x` and `y`; `resonance measure x` and `y`; `M114` before and after; read the motion statistics (min queued time) after each sweep; film or gauge the toolhead and listen at about 10, 40, 100 and 130 Hz.

**Expected (pass):** no underrun or fault; minimum queued time at least 100 ms on the Manta; the toolhead stays within the check's travel figures (travel never past them by more than 0.5 mm) and ends where it started (`M114` equal); the pitch rises steadily to the top of the band with no stall or skipped steps (a re-home afterwards lands on the same position).

**Results:** none yet.
