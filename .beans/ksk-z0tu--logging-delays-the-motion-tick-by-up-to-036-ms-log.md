---
# ksk-z0tu
title: 'Logging delays the motion tick by up to 0.36 ms: logger without a critical section, or cut the periodic statistics lines'
status: todo
type: bug
priority: high
created_at: 2026-11-29T01:17:37Z
updated_at: 2026-11-29T01:17:37Z
---

Measured on the SKR Mini (2026-11-28): max SysTick entry lateness 2897 device ticks, attributed to site 'log' by the lateness instrumentation, every 10 s when the statistics lines are written. Delta review of ksk-2v2n, from the code: defmt-rtt masks interrupts (no BASEPRI on the G0) for the whole encode and copy of each line, so this happens with no probe attached too; non-blocking mode only removes the wait for buffer room.

- [ ] Preferred: a custom defmt global logger that takes a thread-mode-only flag instead of a critical section (logging from interrupt context then needs its own answer: drop, or a separate small buffer). unsafe is allowed where necessary (user decision 2026-11-28).
- [ ] Otherwise: statistics lines short, only on change or on request, or compiled out by default; expose the counters to the host instead (ksk-7h4j).
- [ ] Check every other log line that can be emitted while motors run.
- [ ] Hardware: max entry lateness with motors streaming stays under one motion tick.
