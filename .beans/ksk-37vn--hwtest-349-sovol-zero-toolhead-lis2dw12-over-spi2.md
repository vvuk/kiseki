---
# ksk-37vn
title: 'hwtest 349: Sovol Zero toolhead LIS2DW12 over SPI2: WHO_AM_I, gravity at rest, noise, FIFO reads in order'
status: todo
type: task
priority: normal
created_at: 2026-12-09T06:12:22Z
updated_at: 2026-12-09T07:15:25Z
parent: ksk-klkn
blocked_by:
    - ksk-iwoq
    - ksk-1r0z
---

Closes: the LIS2DW12 driver (ksk-bthe) and its F103 SPI2 bus (ksk-iwoq, docs/resonance-measurement-proposal.md section 18: DMA1 channel 4 RX / 5 TX, mode 3 at 2.25 MHz = APB1 36 MHz / 16) against the chip: the DS11811 Rev 9 facts in docs/resonance-measurement-proposal.md "As built: LIS2DW12" (SPI mode 3, read bit 0x80 with the address auto-incremented by CTRL2 IF_ADD_INC, OUT_X_L..OUT_Z_H in one 7-byte read popping one FIFO sample, FIFO_SAMPLES decoding, CTRL1/CTRL2/CTRL6/FIFO_CTRL values, 3 samples dropped after a start).
Equipment: Sovol Zero toolhead (STM32F103, LIS2DW12 on SPI2: SCK PB13, MISO PB14, MOSI PB15, CS PB12) with an image that reads it (`cargo build-fw` from a config with `spi-bus "accel" from="tool:SPI2"` and `accelerometer "a" from="tool:LIS2DW" bus="accel"` on the toolhead device; ksk-iwoq), toolhead at rest and level. Optional: a logic analyser on PB12/PB13/PB14/PB15.
Setup: kiseki-device or a host client: configure 1600 Hz, ±16 g, then 800 Hz, ±2 g; stream 10 s each.
Do: read the configuration reply; record the batches; compute the mean and rms per axis; check the raw words' bits 1:0 are 0 (14-bit, left justified).
Expected: devid 0x44; at rest one axis about ±1 g (±0.1 g) after raw x 0.488 mg (±16 g) or x 0.061 mg (±2 g), the others about 0; noise rms per axis recorded at both rates (the datasheet gives 90 µg/√Hz with low noise at 200 Hz, Table 11 p. 15); no Bus, NotConfigured or Overflow status; sample indices without gaps; the first batch's values already settled (no outlier in the first samples: the driver drops 3).
Also: 10 cold power cycles, one configuration after each. Expected: 0x44 every time.
Also: a configuration of 3200 Hz is refused (NoSuchAccel) without any write but the WHO_AM_I read.
Also (the F103 bus, ksk-iwoq): the boot log's "lis2dw12: SPI clock 2250000 Hz" line; with the analyser during a stream: SCK 2.25 MHz (±1 %), idle high, CS low around each transfer only, one 2-byte FIFO_SAMPLES read then 7-byte entry reads per poll, every 5 ms at 1600 Hz. Expected: as stated; nothing else on the bus.
Implementation: ksk-bthe, ksk-iwoq
