---
# ksk-clbl
title: Share the eddy probe sampling loop between kiseki-fw-stm32 and kiseki-fw-rp
status: completed
type: task
priority: normal
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-01T22:26:03Z
---

kiseki-fw-rp/src/probe.rs duplicates the STM32 probe.rs loop over a different I2C driver. After branch eddyprep (bus speed/pull-up options) lands, move the loop into fw-support behind a small async 16-bit register bus trait, and the USB link's session logic likewise if practical. From ksk-aqh1 stage 1.

Fix round of rp2040 (2026-12-01): not done in that round. Since eddyprep
both loops share the mode, timing (`kiseki_proto::probe_timing`) and checks
(`i2c::check_bus`); what remains duplicated is the loop over embassy's
timers and each crate's `motion::with_link`. Moving it needs an async bus
trait plus time and link abstractions in fw-support and changes the STM32
images (EBB36 CAN default: 116 bytes of headroom), so it is its own branch.

## Summary of Changes

Branch ldc: the LDC1612 task (configure, poll, session, outer loop with recovery) lives once in fw-support (ldc1612_task, feature ldc1612-task), generic over embedded_hal_async::i2c::I2c with embassy-time timeouts, host-tested on embassy-time mock-driver against a mock I2c/port/link (15 tests). Per-chip seams: BusPort (driver build + GPIO bus clear via OdLines) and ProbeLink (fw-core hand-off). probe.rs renamed ldc1612.rs in both crates (user decision). Cancellation checked for embassy-stm32 0.6.0 and embassy-rp 0.10.0 (both reset the block on rebuild).

ldc fix round: `ProbeLink` renamed `EddyProbeLink`; `BusPort::clear` replaced by `BusPort::lines` (the pins as pulled-up open-drain GPIOs, held by the task through the retry pause and used for the clear, so the lines never float between dropping the driver and the clear); `BusPort::open` documents the fresh-driver/reset contract.
