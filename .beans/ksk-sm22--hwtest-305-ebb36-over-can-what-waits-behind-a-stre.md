---
# ksk-sm22
title: 'hwtest 305: EBB36 over CAN: what waits behind a stream (fault message, thermal reports, stop latency)'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:24:27Z
updated_at: 2026-12-07T17:24:28Z
parent: ksk-r7oy
blocked_by:
    - ksk-x4np
---

Closes: the computed bounds of 13.1: at most 3 batches, 30 frames, 8.1 ms at 1 Mbit/s ahead of a fault message; thermal report period kept during a filling stream; stop latency.
Equipment: as hwtest 303; heaters disconnected or the hotend cold; a way to inject a device fault (sensor open on TH0).
Setup: stream 3200 Hz on 1 Mbit/s (the path filled). On the Trident the committed config does not declare the sensor (ksk-vbyg): add `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) to the config, then `cargo build-fw <that config> --device tool --flash`; without it the tool image cannot serve the sensor. On a bench EBB36 use the board-mode build of ksk-fs4k. Flash: only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left of the 95 % budget: 114 600 of 116 736, measured on `main` when slice 5 landed); the accelerometer-only CAN image has about 17 KiB left.
Do: candump with timestamps; open the thermistor during the stream; send kiseki/accel/stream off and note when the last batch leaves; record the gaps between thermal reports.
Expected: the fault message within about 8.1 ms (30 frames) of the fault's first frame slot; thermal reports at their period (longest gap recorded; the simulator saw 252 ms for 250 ms); no batch more than the queued ones after the stop.
Implementation: ksk-wwyf
