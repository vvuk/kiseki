---
# ksk-vsso
title: Expose single tick-overrun count and entry latency to the host
status: todo
type: task
created_at: 2026-11-27T22:32:15Z
updated_at: 2026-11-27T22:32:15Z
---

From ksk-puy1 review: the motion interrupt counts single overrunning ticks (step::OverrunMonitor.singles) but only logs it via defmt. Carry it in a status/info message to the host, and measure SysTick entry latency (start-to-start interval) which the start-of-body timestamp does not see.
