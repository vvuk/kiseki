---
# ksk-6afm
title: 'STM32F1: I2C bus for the LDC1612 eddy probe (Sovol Zero toolhead, I2C2)'
status: todo
type: feature
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-09T16:46:56Z
blocked_by:
    - ksk-1r0z
    - ksk-fxtx
---

The Sovol Zero toolhead carries an LDC1612 eddy probe on I2C2 (fact from the user's stock setup, ksk-ve3r). The eddy probe bus is built for the STM32G0 only (build.rs, kiseki-config firmware_options refuse it elsewhere). Port the bus to the F1 (embassy-stm32's F1 I2C v1 with DMA, the interrupt names, the bus checks in kiseki_fw_support::tables) and run kiseki_fw_support::ldc1612_task over it.

Size: the G0's eddy probe code is about 15 KiB; the F1 image is built for an assumed STM32F103xE (512 KiB, user decision 2026-12-08), where it fits; confirmed by hwtest 333 (ksk-1r0z).


## Note (ksk-iwoq)

The F103's I2C2 DMA requests are fixed on DMA1 channel 4 (TX) and 5 (RX)
(RM0008 Rev 21, Table 78, p. 282), the same two channels the LIS2DW12's
SPI2 uses since ksk-iwoq (RX 4, TX 5). The toolhead has both sensors, so
one of the two needs another plan: I2C without DMA (interrupt-driven or
blocking reads in the task), sharing the channels between the two tasks,
or images with one sensor each. Decide before building.

- [ ] Todo (review ksk-iwoq): lifting the F1 I2C refusal must add the sharing scheme below (or else a named build-time refusal) for DMA1 channels 4/5 against the F1 accelerometer on SPI2, so the two cannot both be built silently.


## DMA1 channels 4/5 shared with the accelerometer (decided 2026-12-09)

Options considered: (a) one of the two buses without DMA (I2C on
interrupts or blocking reads, or the accelerometer's SPI without DMA);
(b) share DMA1 channels 4 and 5 between the eddy probe's I2C2 and the
accelerometer's SPI2; (c) images with one sensor each.

**Decided (user, 2026-12-09): (b), one sensor active at a time.** Both
sensors are built into the toolhead image. The handover is simple: when a
sensor is activated (an eddy probe stream or probing session starts, an
accelerometer stream starts), its task checks that the DMA channels are
free; if the other sensor holds them, the activation fails with a fault
(an error reply naming the busy sensor), nothing waits or preempts. A
sensor releases the channels when it stops. No scheduling or arbitration
beyond that. The review todo above becomes: the build accepts both on
the F1 only with this sharing in place.
