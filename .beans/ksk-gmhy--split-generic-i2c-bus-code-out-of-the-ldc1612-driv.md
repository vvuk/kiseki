---
# ksk-gmhy
title: Split generic I2C bus code out of the LDC1612 driver into a standalone i2c module
status: todo
type: task
priority: high
created_at: 2026-11-28T19:41:43Z
updated_at: 2026-11-28T19:41:43Z
---

User request 2026-11-28: ldc1612.rs carries generic I2C bus code; it should live in a standalone I2C module so the chip driver is only the chip. Affects code cleanliness; do before more I2C devices are added.

Generic (move): in fw/kiseki-fw-support/src/ldc1612.rs: bus timing constants and frame-time maths (I2C_HZ, READ_BITS, WRITE_BITS, read_us, TRANSACTION_TIMEOUT_US, RETRY_US), BuiltBus / bus_matches / check_bus (build-time bus vs configured pins), BusHealth, OpenDrainPair + Recovery + recover (stuck-bus recovery by clocking SCL), the NACK/timeout error mapping; in fw/kiseki-fw-stm32/src/probe.rs: the STM32 hardware I2C setup, bounded transaction waits, 16-bit register read/write helpers.

Chip-specific (stays): register map, config/init values, id check, status latch, data assembly, poll period, reset delay.

Shape: fw-support `i2c` module (host-tested: recovery, health, timing, bus matching) + a firmware-side bus type in the stm32 crate that a device driver borrows; ldc1612 becomes a client of it. Keep behaviour identical (same timeouts, same faults); all firmware images build; fw-support tests pass. Consider whether the wire-level ProbeBus/KISEKI_PROBE naming should become a generic I2C bus declaration in board files (note only; separate decision). Related: ksk-19g5 (probe bus on H7), ksk-b255 (probe on EBB36) should build on the split module.
