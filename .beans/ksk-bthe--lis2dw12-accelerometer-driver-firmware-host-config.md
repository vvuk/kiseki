---
# ksk-bthe
title: LIS2DW12 accelerometer driver (firmware, host, config, simulator)
status: completed
type: feature
priority: normal
created_at: 2026-12-09T05:11:59Z
updated_at: 2026-12-09T06:14:49Z
blocking:
    - ksk-iwoq
---

A driver for the ST LIS2DW12 3-axis accelerometer beside the ADXL345, so resonance measurement (docs/resonance-measurement-proposal.md) can use it. First user: the Sovol Zero toolhead (STM32F103, LIS2DW on SPI2 PB12..PB15, CS PB12; fact from the user's stock setup), whose stock setup maps its axes as x, z, y.

Clean-room: from the ST datasheet only (LIS2DW12 datasheet, into ~/proj/kiseki-docs/ as `lis2dw12_datasheet_<rev>.pdf`; cite revision and page). No other firmware's driver.

Follow the ADXL345's shape end to end and share what is sensor-independent:
- fw-support: register map, configuration (output data rate, full scale, high-performance mode, FIFO in stream/continuous mode, SPI 4-wire mode 3), FIFO drain and sample decoding (14-bit left-justified in 16 bits), WHO_AM_I check; host-testable with a register-level model (`adxl345.rs`, `adxl345_task.rs` as the pattern).
- fw-stm32: the task on the declared spi-bus (`spi_bus.rs`), the `accelerometer` build option naming the part (today `KISEKI_ACCELEROMETER=ADXL345`).
- proto/host/config: the sensor kind on the wire if the sample batch or setup differs (SCHEMA_HASH), `kiseki-host` accel client scaling per part, config `accelerometer ... from="<dev>:LIS2DW"`, axis mapping (check whether the existing `accelerometer` node already maps axes).
- sim: a simulated LIS2DW at register level (`kiseki-sim` accel) so the measurement run is tested end to end in virtual time.
- Rate: the maximum ODR (1600 Hz) against the CAN link's budget (hwtest 303 measured the ADXL345 at 1600 Hz on the EBB36 over CAN; the Zero toolhead's CAN goes through the H750 bridge).
- hwtest beans for the Zero toolhead (WHO_AM_I, rate, no lost batch, axis signs).

Wiring it on the Zero (board file accelerometer, F1 SPI2 build) stays in ksk-iwoq, which this blocks.

## Todo
- [x] datasheet into kiseki-docs
- [x] fw-support driver and model tests
- [x] fw-stm32 task and build option
- [x] proto/host/config/sim
- [x] docs (resonance proposal as built, fw/README) and hwtest beans


## Hardware tests

hwtest 349 (ksk-37vn), hwtest 350 (ksk-qizk), hwtest 351 (ksk-4a5a), under the Sovol Zero toolhead epic (ksk-klkn), blocked by ksk-iwoq. Deferred: ksk-7a90 (size and bus-time optimisations).

## Summary of Changes

- fw-support: the ADXL345 task made chip-independent (`accel_chip` trait as data, `accel_task` generic; ADXL345 behaviour and its 18 tests unchanged; feature `adxl345-task` renamed `accel-task`); `lis2dw12` driver from DS11811 Rev 9 (WHO_AM_I 0x44, high-performance 14-bit, low noise, ODR/2, BDU, I2C off, FIFO continuous, 800/1600 Hz, 3 start samples dropped, FIFO_SAMPLES decoding); 10 task tests against a register-level LIS2DW12; tables pick the chip from the board's `kind=` and render `board::AccelChip`.
- fw-stm32: `src/accel.rs` (was `adxl345.rs`) runs the board's chip; `spi_bus.rs` takes its mode and clock. G0 only; fixture board `fw/check-boards/stm32g0b1-lis2dw-check.board.kdl` (100 264 B text); ADXL345 images +0.6 KiB.
- proto: `AccelKind::Lis2dw12` (SCHEMA_HASH) with per-chip facts (`kiseki_proto::lis2dw12`, `AccelKind` helpers); refusals: wrong kind `WrongChip`, missing rate `NoSuchAccel`.
- config: `kind="lis2dw12"` accepted, `AccelerometerConfig::kind`, `sample-rate 3200` refused for it; no axis mapping (the measurement fits the orientation).
- host/machine/sim: `raw_to_g(kind, range, raw)`; the measurement configures and scales the config's chip; `SimAccelSpec::chip`; simulator measurement with the Zero's x, z, y mounting at 1600 Hz over CAN.
- AGENTS.md check lines; docs: proposal section 17, fw/README, config, board-definition, user guide, dev 02/10/11/12-status; handoff docs/handoff/ksk-bthe.md.
