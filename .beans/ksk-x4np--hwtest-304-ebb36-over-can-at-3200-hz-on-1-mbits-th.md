---
# ksk-x4np
title: 'hwtest 304: EBB36 over CAN at 3200 Hz on 1 Mbit/s: the samples actually lost'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:24:27Z
updated_at: 2026-12-07T17:24:28Z
parent: ksk-r7oy
blocked_by:
    - ksk-m3eg
---

Closes: the simulator's pessimistic CAN model (13.1: 7.8 % lost at 3200 Hz on 1 Mbit/s with one frame in flight); settles ksk-aohv and the "known to fit" statement of decision 11.
Equipment: as hwtest 303.
Setup: stream 3200 Hz, 120 s; then (if a 500 kbit/s Katapult/image is at hand) 1600 Hz on 500 kbit/s. On the Trident the committed config does not declare the sensor (ksk-vbyg): add `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) to the config, then `cargo build-fw <that config> --device tool --flash`; without it the tool image cannot serve the sensor. On a bench EBB36 use the board-mode build of ksk-fs4k. Flash: only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left of the 95 % budget: 114 600 of 116 736, measured on `main` when slice 5 landed); the accelerometer-only CAN image has about 17 KiB left.
Do: count samples received, index gaps (the device's drops), overflow flags; measure CAN frames/s of the node and bus load; note whether any queued move faults (clock model too poor) when one is sent during the stream.
Expected: the loss figure measured and recorded (the model says it cannot be carried); every loss counted (gaps equal dropped counts), none silent; no device fault.
Implementation: ksk-wwyf
