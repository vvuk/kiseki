---
# ksk-m3eg
title: 'hwtest 303: EBB36 over CAN at 1600 Hz for 120 s: rate, no overflow, no lost batch, CAN load, toolhead clock model'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:24:27Z
updated_at: 2026-12-07T17:24:28Z
parent: ksk-r7oy
blocked_by:
    - ksk-oaxx
---

Closes: "1600 Hz at 1 Mbit/s is the CAN rate known to fit" (proposal 13.1, decision 11) on hardware.
Equipment: Trident (or EBB36 on a bench CAN bus at 1 Mbit/s), accelerometer image.
Setup: stream 1600 Hz, 120 s (the device's limit), toolhead at rest; candump or bus-load tool on can0. On the Trident the committed config does not declare the sensor (ksk-vbyg): add `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) to the config, then `cargo build-fw <that config> --device tool --flash`; without it the tool image cannot serve the sensor. On a bench EBB36 use the board-mode build of ksk-fs4k. Flash: only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left of the 95 % budget: 114 600 of 116 736, measured on `main` when slice 5 landed); the accelerometer-only CAN image has about 17 KiB left.
Do: record every batch; fit the real rate (AccelStream::fit); count FIFO overflow flags, index gaps and dropped counts; measure the CAN bus load; log the toolhead clock model's uncertainty through the stream.
Expected: measured rate within a few % of 1600 Hz (record it); zero overflow flags, zero gaps; CAN load about 25 % (+ keepalives); last batch TimeLimit at 120 s; the clock model uncertainty stays under the 350 us limit (record the maximum).
Also record the timestamp jitter (proposal 14.3): the fit residuals, the share of `left == 0` reads the fit keeps under its 2-period cut, and the largest lag.
Implementation: ksk-wwyf
