---
# ksk-s2b5
title: 'hwtest 306: EBB36 tick cost with the ADXL345 task streaming (motion tick unaffected)'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:24:28Z
updated_at: 2026-12-07T17:24:28Z
parent: ksk-e56h
blocked_by:
    - ksk-oaxx
---

Closes: the claim that the accelerometer task costs the motion tick nothing beyond the flush-slot wake-up (fw/README.md "Accelerometer": two instructions, run_chore identical).
Equipment: EBB36 with a bench-stream build with the accelerometer (cargo build-fw btt-ebb36-v1.2 --board --config-node 'spi-bus "accel" from="main:SPI2"' --config-node 'accelerometer "a" from="main:ADXL345" bus="accel"' --features bench-stream), extruder motor stepping.
Setup: bench stream on the extruder; once without, once with a 3200 Hz accelerometer stream. Build in board mode as given above (the committed Trident config does not declare the sensor, ksk-vbyg; its tool image cannot serve it until the node is added, then rebuild and reflash). Flash: only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left of the 95 % budget: 114 600 of 116 736, measured on `main` when slice 5 landed); the accelerometer-only CAN image has about 17 KiB left.
Do: compare the motion tick cost (max, typical), entry lateness and its site attribution, and the thread-mode site holds (site other).
Expected: tick cost and lateness unchanged within noise; no TickOverrun; record the per-poll SPI time and thread-mode share.
Implementation: ksk-wwyf
