---
# ksk-clbl
title: Share the eddy probe sampling loop between kiseki-fw-stm32 and kiseki-fw-rp 
status: todo
type: task
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-01T20:46:29Z
---

kiseki-fw-rp/src/probe.rs duplicates the STM32 probe.rs loop over a different I2C driver. After branch eddyprep (bus speed/pull-up options) lands, move the loop into fw-support behind a small async 16-bit register bus trait, and the USB link's session logic likewise if practical. From ksk-aqh1 stage 1.

Fix round of rp2040 (2026-12-01): not done in that round. Since eddyprep
both loops share the mode, timing (`kiseki_proto::probe_timing`) and checks
(`i2c::check_bus`); what remains duplicated is the loop over embassy's
timers and each crate's `motion::with_link`. Moving it needs an async bus
trait plus time and link abstractions in fw-support and changes the STM32
images (EBB36 CAN default: 116 bytes of headroom), so it is its own branch.
