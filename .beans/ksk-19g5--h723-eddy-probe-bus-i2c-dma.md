---
# ksk-19g5
title: 'H723: eddy probe bus (I2C + DMA)'
status: todo
type: task
created_at: 2026-11-28T03:38:54Z
updated_at: 2026-11-28T03:38:54Z
---

KISEKI_I2C_BUS (KISEKI_EDDY_PROBE until ksk-kery) is refused for non-G0 chips (build.rs). The probe task uses I2C with DMA1 channels and G0 interrupt names (tables::stm32g0_i2c, stm32g0_i2c_irq). For the H723: I2C instance/pin table, interrupt names, DMA (DMAMUX on the H7; buffers must be in DMA-reachable RAM: the AXI SRAM is, the DTCM is not; D-cache is off so no coherency maintenance).
