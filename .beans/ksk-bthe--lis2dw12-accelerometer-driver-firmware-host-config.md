---
# ksk-bthe
title: LIS2DW12 accelerometer driver (firmware, host, config, simulator)
status: todo
type: feature
created_at: 2026-12-09T05:11:59Z
updated_at: 2026-12-09T05:11:59Z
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
- [ ] datasheet into kiseki-docs
- [ ] fw-support driver and model tests
- [ ] fw-stm32 task and build option
- [ ] proto/host/config/sim
- [ ] docs (resonance proposal as built, fw/README) and hwtest beans
