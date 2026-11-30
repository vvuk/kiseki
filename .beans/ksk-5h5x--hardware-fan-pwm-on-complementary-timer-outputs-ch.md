---
# ksk-5h5x
title: Hardware fan PWM on complementary timer outputs (CHyN)
status: todo
type: task
created_at: 2026-11-30T19:04:57Z
updated_at: 2026-11-30T19:04:57Z
---

ksk-l3nj builds hardware fan PWM on TIMx_CHy outputs only. The EBB36's FAN2 (PA1) has TIM15_CH1N (AF5, DS13560 Rev 6 Table 13) besides the reserved TIM2_CH2; supporting CHyN (CCxNE, CCxNP, MOE, OSSR) would give it hardware PWM. Check the output-control table in RM0444 before building.
