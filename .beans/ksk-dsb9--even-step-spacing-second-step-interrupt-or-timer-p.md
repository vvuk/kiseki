---
# ksk-dsb9
title: 'Even step spacing: second step interrupt or timer-paced DMA to GPIO BSRR'
status: scrapped
type: task
priority: normal
created_at: 2026-11-27T20:49:17Z
updated_at: 2026-12-03T07:08:04Z
---

Deferred from ksk-puy1. The parallel step slots (docs/motion.md 'Step output') emit each tick's steps as a clump (25 in ~30 us, then a gap, every 50 us). Even spacing options: (b) a second, faster timer interrupt that plays out per-tick counts (needs an NVIC line unmasked and priorities set, both unsafe: user decision on the unsafe exception; the device lock delays it), (c) a timer-paced DMA stream writing a precomputed BSRR edge table per tick (board independent, frees the CPU). SKR Mini E3 V3.0 STEP pins have no four independent timer outputs (PB13 TIM1_CH1N/TIM15_CH1N, PB10 TIM2_CH3, PB0 TIM1_CH2N/TIM3_CH3, PB3 TIM1_CH2/TIM2_CH2), so per-pin PWM pulse trains are out. Start only if hardware test #71 shows clumping matters, or for rates above 500 k.


## Reasons for Scrapping
Replaced by the step-timing work (ksk-3kkc, ksk-h0vz, ksk-kqav); stale-bean review 2026-12-02, user approved.
