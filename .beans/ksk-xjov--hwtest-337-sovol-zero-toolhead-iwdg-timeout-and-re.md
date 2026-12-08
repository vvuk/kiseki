---
# ksk-xjov
title: 'hwtest 337: Sovol Zero toolhead IWDG timeout and reset cause'
status: todo
type: task
priority: normal
created_at: 2026-12-08T21:15:15Z
updated_at: 2026-12-08T21:15:17Z
parent: ksk-klkn
blocked_by:
    - ksk-1y6p
---

Closes: the F1 watchdog and reset flags of ksk-ve3r (chip/f1.rs: IWDG from the 30..60 kHz LSI, /8, reload 2499, 500 ms typical, frozen in debug halt; RCC_CSR read and cleared).

Equipment: the toolhead on CAN, a debug probe for RTT.

Blocked by: hwtest 334.

Do:
1. Boot normally: system info reports the reset cause (pin or power after a power cycle) and watchdog on.
2. Build with --features watchdog-test (hangs the executor 10 s after boot): the chip resets; the next boot reports independent_watchdog; the time from the hang to the reset (a scope or candump -t d on the CAN silence; RTT only on a part with room for a logging image) is 333..667 ms.
3. Halt the core with the probe for 5 s: no reset (DBG_IWDG_STOP).
4. kiseki/bootloader/enter: Katapult is not reset by the IWDG Kiseki started while it waits (if it is, record it: the G0 behaves differently, hwtest 45).

Expected: as described.

Implementation: ksk-ve3r
