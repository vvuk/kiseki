---
# ksk-oaxx
title: 'hwtest 302: EBB36 ADXL345 over SPI2: DEVID, gravity at rest, noise at 1600 and 3200 Hz'
status: todo
type: task
priority: normal
created_at: 2026-12-07T17:24:27Z
updated_at: 2026-12-07T17:24:28Z
parent: ksk-r7oy
blocked_by:
    - ksk-fs4k
---

Closes: the ADXL345 driver against the chip (Rev. 0 facts in proposal 14.2: SPI mode 3 at 4 MHz, read bit 0x80, multi-byte 0x40, 5 us pop gap, FIFO_STATUS decoding).
Equipment: EBB36 V1.2 with the accelerometer image (hwtest 301), board at rest and level.
Setup: kiseki-device or a host client: configure 1600 Hz, 2 g, then 3200 Hz, 16 g; stream 10 s each. On the Trident the committed config does not declare the sensor (ksk-vbyg): add `spi-bus "accel" from="tool:SPI2"` and `accelerometer "toolhead" from="tool:ADXL345" bus="accel"` (ksk-kery: the bus is declared) to the config, then `cargo build-fw <that config> --device tool --flash`; without it the tool image cannot serve the sensor. On a bench EBB36 use the board-mode build of ksk-fs4k. Flash: only the image with both the eddy probe and the accelerometer is tight (2 136 bytes left of the 95 % budget: 114 600 of 116 736, measured on `main` when slice 5 landed); the accelerometer-only CAN image has about 17 KiB left.
Do: read the configuration reply; record the batches; compute the mean and rms per axis.
Expected: devid 0xE5; at rest one axis about +-1 g (+-0.1 g), the others about 0; noise rms per axis recorded at both rates (Rev. 0 gives < 1 LSB at 100 Hz only); no Bus, NotConfigured or Overflow status; sample indices without gaps.
Also (CS floats from reset until the task drives it; Rev. 0 p. 8 wants it never left unconnected): 10 cold power cycles, one configuration after each. Expected: DEVID 0xE5 on the first configuration every time.
Implementation: ksk-wwyf
