---
# ksk-naox
title: Boot refusals keep the board off USB (no recovery without a probe)
status: todo
type: bug
priority: high
created_at: 2026-11-29T03:04:52Z
updated_at: 2026-11-29T03:04:52Z
---

User requirement: USB must always come up so the board can be recovered (identify, fault report, kiseki/bootloader/enter). Three boot checks in fw/kiseki-fw-stm32/src/main.rs instead call refuse(), which blinks the LED forever with the link never up (and, with the IWDG, reset-loops):

- chip::before_init() failure (H723: crystal against the HSI before the PLL): init from fallback_rcc_config() then refuse;
- TIM2 clock differs from chip::TIM2_CLOCK_HZ (device tick rate wrong);
- chip::after_init() failure (H723: caches, crystal check, USB supply).

Same problem the interrupt-priority check had (fixed in ksk-dhie step 1 by latching a lock-out fault via Device::lock_out and bringing the link up). For each: decide whether the link can run safely in that state (the fallback clock may not give a valid USB clock; a wrong TIM2 rate breaks clock sync), and if so latch a fault (own FaultCode) with the link up instead of refuse().
