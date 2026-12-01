---
# ksk-0yca
title: 'Typical G0 burst tick about 40 device ticks (5 us) higher after the tick-grid change (#188 vs #186)'
status: todo
type: task
priority: low
created_at: 2026-12-01T19:51:38Z
updated_at: 2026-12-01T19:51:38Z
---

Hardware tests #188/#189 (2026-12-01) against #186: typical tick up about 40 device ticks at every step count (steady4 at 14: 464 -> 507; at 25: 552 -> 594; profile c at 14: 466 -> 506-515; idle steady max 255 -> 265). Suspect the grid computation added to the SysTick entry (ksk-dphk fix round; one division in SysTick per check-tick-code.sh) or the changed entry-lateness reference; not investigated. Find the cause from the disassembly or the tick-profile image; fix only if cheap. Also seen once: probe-rs attach right after flashing the sweep image stopped in the tick with Breakpoint(Unknown), recovered by the DEMCR write and reset.
