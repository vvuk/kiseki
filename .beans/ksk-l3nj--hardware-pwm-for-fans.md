---
# ksk-l3nj
title: Hardware PWM for fans
status: completed
type: task
priority: normal
created_at: 2026-11-27T08:47:04Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-11g0
---

Fans use fw-core software PWM at 100 Hz from the motion tick. Timer PWM (higher frequency, quieter, less interrupt work) on boards where the fan pin has a timer channel.

User decisions 2026-11-30: hardware PWM for fans on a timer channel; software PWM as fallback and explicit choice; heaters stay software.

- [x] Board file `pwm="TIMx_CHy"` / `pwm-hz=`, per-chip timer table from the datasheets, validation + tests
- [x] Firmware build checks (reserved timers, kinds, conflicts), generated set-up / write / safe code
- [x] fw-core `fan_hw` / `set_fan_duty`, tests
- [x] Safety paths (force_safe_levels, all_off) cover hardware fans
- [x] Bench test fans (`KISEKI_TEST_FANS`) and `kiseki-cli fan`
- [x] Docs (thermal, board-definition, fw README, decisions, hardware test #174, user/dev guides)
Hardware check owed: hwtest 174 (coordinator).

## Summary of Changes

- `kiseki-board`: `fan ... pwm="TIMx_CHy" pwm-hz=` (default 100, 10..=50 000; heaters refuse it); `timers.rs` partial chip tables (G0B1 DS13560 Rev 6 Tables 13-17, H723 DS13313 Rev 5 Table 8); validation: channel on the pin, one fan per channel, one frequency per timer; absent `pwm` stays out of the hash (SKR and H723 hashes bumped on purpose).
- `kiseki-fw-support`: `pwm` (Timing for a frequency, divide-free exact compare, 0/100 % exact; tests over every duty), `tables::{fan_pwm, test_fans, fan_pwm_render, TimerKind, fans}`, `chip::Family::reserved_timers` (TIM2, TIM3, G0 TIM16).
- `kiseki-fw-core`: `Thermal::fan_hw` / `set_fan_duty`; ThermalCore writes the effective duty on change and at every ADC sample; hardware fans never keep the chore busy; two tests.
- `kiseki-fw-stm32`: `hal::fan_pwm_timer!`, `pin_to_timer`, `BoardHal::fan_period`, `force_safe_levels`/`all_off` call `board::fan_pwm_safe()`; build.rs `KISEKI_FAN_PWM`, `KISEKI_TEST_FANS`; boot log of the fan PWM.
- Boards: SKR FAN2 TIM15_CH2; H723 FAN0 TIM1_CH1, FAN1 TIM15_CH1, FAN2/3 TIM4_CH1/CH2; EBB36 software.
- `kiseki-cli fan <i> <duty> [--hold S]`.
- Follow-ups: ksk-8syf (free TIM3 on the G0 for SKR FAN0/FAN1), ksk-5h5x (complementary outputs).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 174 (ksk-hon5, todo)
