---
# ksk-naox
title: Boot refusals keep the board off USB (no recovery without a probe)
status: completed
type: bug
priority: high
created_at: 2026-11-29T03:04:52Z
updated_at: 2026-12-02T12:00:00Z
---

User requirement: USB must always come up so the board can be recovered (identify, fault report, kiseki/bootloader/enter). Three boot checks in fw/kiseki-fw-stm32/src/main.rs instead call refuse(), which blinks the LED forever with the link never up (and, with the IWDG, reset-loops):

- chip::before_init() failure (H723: crystal against the HSI before the PLL): init from fallback_rcc_config() then refuse;
- TIM2 clock differs from chip::TIM2_CLOCK_HZ (device tick rate wrong);
- chip::after_init() failure (H723: caches, crystal check, USB supply).

Same problem the interrupt-priority check had (fixed in ksk-dhie step 1 by latching a lock-out fault via Device::lock_out and bringing the link up). For each: decide whether the link can run safely in that state (the fallback clock may not give a valid USB clock; a wrong TIM2 rate breaks clock sync), and if so latch a fault (own FaultCode) with the link up instead of refuse().

## Summary of Changes

Boot checks never refuse. Each failure is logged; the first latches
`FaultCode::BootCheck` (detail = cause byte + value, `kiseki_proto::boot_check`)
via `Device::lock_out`; the link comes up (H723 crystal failure: fallback
400 MHz tree from the HSI, USB on HSI48 + CRS). Only a missing VDD33USB
leaves no link (USB driver not started, LED only, IWDG fed). Status LED
five flashes. A locked-out device re-sends its fault ahead of the
`ClearFault` ack; machine bring-up refuses it (`MachineError::LockedOut`);
`kiseki-cli identify` names the cause. Fake-failure features
`boot-{crystal,tick-clock,after,usb-supply}-test`; hardware test 156.



## Hardware (2026-11-28, SKR Mini E3 V3.0)

- Normal image: boots 'clock HSE -> 64 MHz', no fault, USB configured at 0.36 s, idle tick typical 62 / max 198, max entry lateness 44.
- boot-crystal-test image: 'clock HSI -> 64 MHz', BootCheck latched (detail 0x04000000), USB configured at 0.38 s, identify answers, clock rate +1176 ppm (internal oscillator), 'driver setup 0' refused with Faulted.
- Observed: 'kiseki-cli identify' on that image printed no fault line on its first run after the flash and reset (expected the cause to be shown): check.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 156 (ksk-hfvo, todo)
- hwtest 157 (ksk-ryp0, todo)
