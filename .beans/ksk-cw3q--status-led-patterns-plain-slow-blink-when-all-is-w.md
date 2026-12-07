---
# ksk-cw3q
title: 'Status LED patterns: plain slow blink when all is well'
status: completed
type: task
priority: normal
created_at: 2026-12-07T05:17:56Z
updated_at: 2026-12-07T05:24:17Z
---

User request 2026-12-06. Host connected: 1 s on / 1 s off. No host: 2 flashes. 3 overrun, 4 priorities, 5 boot check; N flashes = 100 ms on / 100 ms off, then 1 s dark. Fault: 100/100. Bench host pattern keeps long+short with 1 s pause. RP2040 aligned.


## Summary of Changes

- Patterns moved to `fw/kiseki-fw-support/src/status_led.rs` (host tests); used by the STM32 and RP2040 supervisors. A change of pattern restarts the frame.
- Host connected: 1 s on / 1 s off. No host: 2 flashes. 3/4/5 flashes unchanged in meaning; all followed by 1 s dark. Fault blink unchanged on the STM32; the RP2040 fault blink went from 50/50 ms to 100/100 ms (same as STM32). Bench host pattern ends with the same pause.
- STM32 supervisor's once-a-second work has its own counter.
- RP2040: same scheme (it no longer holds the LED on with a session). Its doc claimed 'off before USB configured', which the code never did; the doc is corrected, behaviour not added.
- Docs, decisions.md, open hwtest beans updated; stale H723 wrong-crystal LED sentence in fw/README.md corrected.
- Not run on hardware: hwtest 012 (ksk-qpw4) covers it.
