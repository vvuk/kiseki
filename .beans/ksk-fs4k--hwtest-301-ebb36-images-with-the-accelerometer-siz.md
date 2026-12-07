---
# ksk-fs4k
title: 'hwtest 301: EBB36 images with the accelerometer: size and boot'
status: todo
type: task
created_at: 2026-12-07T17:24:27Z
updated_at: 2026-12-07T17:24:27Z
parent: ksk-r7oy
---

Closes: the image claims of resonance slice 5 (docs/resonance-measurement-proposal.md 14.4, fw/README.md "Accelerometer").
Equipment: EBB36 V1.2 on CAN (1 Mbit/s) with Katapult; host with can0.
Setup: build with `cargo build-fw btt-ebb36-v1.2 --board --config-node 'accelerometer "a" from="main:ADXL345"'` (flash under 116 736 B, measured 99 684 B), and the same plus `--config-node 'i2c-bus "b" scl="main:I2C.3" sda="main:I2C.4"' --config-node 'eddy-probe "p" bus="b" {}'` (114 600 B on `main` when slice 5 landed; 114 420 B before its rebase). Flash: only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left of the 95 % budget: 114 600 of 116 736, measured on `main` when slice 5 landed); the accelerometer-only CAN image has about 17 KiB left. The committed Trident config does not declare the sensor (ksk-vbyg), so `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool` builds an image without the driver: for the Trident add `accelerometer "toolhead" from="tool:ADXL345"` first, then rebuild and reflash the toolhead.
Do: flash each with --flash; identify; check the link comes up, the watchdog does not reset, the thermal report runs; send kiseki/accel/cfg (1600 Hz, 16 g). Flash the plain image (no accelerometer) and send kiseki/accel/cfg.
Expected: both accelerometer images link under the 95 % budget, boot and stay up for 10 min; cfg answers with AccelChipId (or a chip error), never a hang; the plain image answers the accelerometer endpoints as an unknown key (no such sensor).
Implementation: ksk-wwyf
