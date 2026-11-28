---
# ksk-v2wx
title: 'H723: faster motion tick, D-cache, DTCM'
status: todo
type: task
created_at: 2026-11-28T03:38:54Z
updated_at: 2026-11-28T03:38:54Z
---

Optimisation, after the H723 runs on hardware. The H723 image keeps the 20 kHz motion tick (same as the G0) at 400 MHz with the D-cache off and all RAM in the AXI SRAM. Measure the tick cost on hardware (the 10 s log line), then consider: a faster tick (the protocol reports motion_tick_ticks; host and device evaluators stay bit-exact), D-cache with an MPU region for DMA buffers, DTCM for the stack and the device state, 520/550 MHz (VOS0, CPU_FREQ_BOOST).
