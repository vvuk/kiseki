---
# ksk-t4b7
title: SKR idle motion tick max 352 of 400 device ticks at boot
status: todo
type: task
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-01T06:09:54Z
---

Hardware session 2026-11-30, normal image (main b365443f), boot log 9 s after reset, nothing moving: 'motion tick cost max 352 typical 63 device ticks (period 400)', split max fast 255, thermal 178, credits 86, host-watch 111. The maximum is 88 % of the period at idle. Find which first-tick or boot-time path costs this (cold cache, first thermal report, USB enumeration) and whether it can repeat while moving.

- [ ] Reproduce with the statistics after the first minute
- [ ] Explain or fix
