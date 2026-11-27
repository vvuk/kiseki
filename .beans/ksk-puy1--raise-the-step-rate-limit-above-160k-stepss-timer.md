---
# ksk-puy1
title: Raise the step-rate limit above 160k steps/s (timer-driven pulse generation)
status: todo
type: task
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-11-27T07:13:33Z
---

User decision 2026-11-26: the 20 kHz motion tick with max 8 steps per motor per tick (160,000 steps/s) is accepted as the first implementation, but raise the limit soon: high-microstep setups hit it (1280 steps/mm -> 125 mm/s). Likely approach: hardware-timer pulse trains per tick instead of busy-waited bursts in the SysTick handler. Report the new limit via Capabilities::max_steps_per_tick.
