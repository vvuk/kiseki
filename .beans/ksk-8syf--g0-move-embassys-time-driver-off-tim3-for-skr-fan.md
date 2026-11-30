---
# ksk-8syf
title: 'G0: move Embassy''s time driver off TIM3 for SKR fan hardware PWM'
status: todo
type: task
created_at: 2026-11-30T19:04:57Z
updated_at: 2026-11-30T19:04:57Z
---

The SKR Mini E3 V3.0's FAN0 (PC6) and FAN1 (PC7) have only TIM3_CH1/CH2 and TIM2_CH3/CH4 (DS13560 Rev 6 Table 17). TIM2 is the device tick, TIM3 Embassy's time driver (time-driver-tim3), so both stay on software PWM (ksk-l3nj). Moving the G0's time driver to another timer (e.g. TIM4, shared IRQ TIM3_TIM4, or TIM1; per-target Cargo feature since H7 keeps TIM3) would free TIM3 for FAN0/FAN1 (pwm="TIM3_CH1"/"TIM3_CH2"). Needs: Cargo target-specific embassy feature, reserved_timers update, priority/IRQ review, hardware check of the time driver.
