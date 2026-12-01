---
# ksk-vr0m
title: 'Fan PWM frequency: audible warble at partial duty on SKR FAN0/FAN2 (100 Hz)'
status: todo
type: task
created_at: 2026-12-01T05:32:33Z
updated_at: 2026-12-01T05:32:33Z
---

Hardware session 2026-11-30 (SKR Mini E3 V3.0, Ender 3): FAN0 and FAN2 on hardware PWM at 100 Hz (TIM3, TIM15) make a warbling noise at 50 % and 25 %; none at 100 %. The speed difference between 25 % and 50 % is audible, so the duty works. Likely the low PWM frequency beating with the fan's commutation. Follow-up: consider a per-fan PWM frequency in the config (e.g. higher, or a kick-start/min-duty policy), check the MOSFET and fan behaviour at higher frequencies, measure on the analyser. Not a safety issue.

- [ ] Decide the default fan PWM frequency (user)
- [ ] Measure fan behaviour at the candidate frequencies
