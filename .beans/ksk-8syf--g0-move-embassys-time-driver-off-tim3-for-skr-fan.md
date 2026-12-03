---
# ksk-8syf
title: 'G0: move Embassy''s time driver off TIM3 for SKR fan hardware PWM'
status: completed
type: task
priority: normal
created_at: 2026-11-30T19:04:57Z
updated_at: 2026-12-02T12:00:00Z
---

The SKR Mini E3 V3.0's FAN0 (PC6) and FAN1 (PC7) have only TIM3_CH1/CH2 and TIM2_CH3/CH4 (DS13560 Rev 6 Table 17). TIM2 is the device tick, TIM3 Embassy's time driver (time-driver-tim3), so both stay on software PWM (ksk-l3nj). Moving the G0's time driver to another timer (e.g. TIM4, shared IRQ TIM3_TIM4, or TIM1; per-target Cargo feature since H7 keeps TIM3) would free TIM3 for FAN0/FAN1 (pwm="TIM3_CH1"/"TIM3_CH2"). Needs: Cargo target-specific embassy feature, reserved_timers update, priority/IRQ review, hardware check of the time driver.

## Summary of Changes

- Embassy time driver tied to the chip feature in `fw/kiseki-fw-stm32/Cargo.toml` (not target-specific dependency features): the three G0B1 features add `embassy-stm32/time-driver-tim4`, `stm32h723ze` adds `time-driver-tim3`; the common list no longer names a driver. `cargo tree -e features` shows only `time-driver-tim4` for the G0 build.
- `Family::reserved_timers`: G0 2, 4, 16; H7 2, 3. Tests updated (SKR now FAN0/FAN1 TIM3_CH1/CH2 AF1 plus FAN2 TIM15_CH2).
- Board file: SKR FAN0 `pwm="TIM3_CH1"`, FAN1 `pwm="TIM3_CH2"`. SKR board hash changed (0xdc1a_219f_46ce_251d; pinned test bumped), so every SKR image differs from earlier ones.
- `hal::fan_pwm_timer!` writes DIER to its reset value 0, so no fan timer interrupt on the shared `TIM3_TIM4` vector. Priorities are set for every NVIC line by `set_interrupt_priorities`: unchanged level for the time driver.
- Docs: decisions (DECIDED 2026-11-30), thermal, fw/README, user config page, step-timing, contexts, dev architecture; hardware test #175 (OPEN, nothing run on hardware); test-fan examples no longer use TIM4.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 175 (ksk-hmtd, todo)
