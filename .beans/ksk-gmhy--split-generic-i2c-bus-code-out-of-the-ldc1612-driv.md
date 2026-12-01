---
# ksk-gmhy
title: Split generic I2C bus code out of the LDC1612 driver into a standalone i2c module
status: completed
type: task
priority: high
created_at: 2026-11-28T19:41:43Z
updated_at: 2026-11-29T19:48:45Z
---

User request 2026-11-28: ldc1612.rs carries generic I2C bus code; it should live in a standalone I2C module so the chip driver is only the chip. Affects code cleanliness; do before more I2C devices are added.

Generic (move): in fw/kiseki-fw-support/src/ldc1612.rs: bus timing constants and frame-time maths (I2C_HZ, READ_BITS, WRITE_BITS, read_us, TRANSACTION_TIMEOUT_US, RETRY_US), BuiltBus / bus_matches / check_bus (build-time bus vs configured pins), BusHealth, OpenDrainPair + Recovery + recover (stuck-bus recovery by clocking SCL), the NACK/timeout error mapping; in fw/kiseki-fw-stm32/src/probe.rs: the STM32 hardware I2C setup, bounded transaction waits, 16-bit register read/write helpers.

Chip-specific (stays): register map, config/init values, id check, status latch, data assembly, poll period, reset delay.

Shape: fw-support `i2c` module (host-tested: recovery, health, timing, bus matching) + a firmware-side bus type in the stm32 crate that a device driver borrows; ldc1612 becomes a client of it. Keep behaviour identical (same timeouts, same faults); all firmware images build; fw-support tests pass. Consider whether the wire-level ProbeBus/KISEKI_EDDY_PROBE naming should become a generic I2C bus declaration in board files (note only; separate decision). Related: ksk-19g5 (probe bus on H7), ksk-b255 (probe on EBB36) should build on the split module.

## Summary of Changes

- New `fw/kiseki-fw-support/src/i2c.rs` (host-tested): I2C_HZ, READ_BITS, WRITE_BITS, read_us, TRANSACTION_TIMEOUT_US, RETRY_US, config_error, BuiltBus/bus_matches/check_bus, BusHealth, OpenDrainPair/Recovery/recover, write_frame/read_value; their tests moved with them.
- `ldc1612.rs` keeps registers, config/init values, id check, StatusLatch, data assembly, POLL_US, RESET_DELAY_US.
- New `fw/kiseki-fw-stm32/src/i2c_bus.rs`: `Bus` (hardware setup, bounded `read16`/`write16`), `Failed`, `clear_bus`, GPIO `Lines`. `probe.rs` is a client of it.
- Behaviour, timeouts, error mapping and wire unchanged. EBB36+probe text 107364 -> 107396 bytes.
- Docs: eddy-probe.md, fw/README.md.
- Note (not decided): a generic board-file I2C declaration could replace the probe-named KISEKI_EDDY_PROBE / ProbeBus when a second I2C device appears; i2c_bus.rs still uses the probe-named board aliases (ProbeI2c, ProbeIrqs), which is the part to generalise then.
