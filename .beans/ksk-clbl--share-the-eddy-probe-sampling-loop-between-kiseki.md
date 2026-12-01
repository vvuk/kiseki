---
# ksk-clbl
title: Share the eddy probe sampling loop between kiseki-fw-stm32 and kiseki-fw-rp (after eddyprep lands)
status: todo
type: task
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-01T20:46:29Z
---

kiseki-fw-rp/src/probe.rs duplicates the STM32 probe.rs loop over a different I2C driver. After branch eddyprep (bus speed/pull-up options) lands, move the loop into fw-support behind a small async 16-bit register bus trait, and the USB link's session logic likewise if practical. From ksk-aqh1 stage 1.
