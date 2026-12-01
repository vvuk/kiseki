---
# ksk-t4b7
title: SKR idle motion tick max 352 of 400 device ticks at boot
status: todo
type: task
created_at: 2026-12-01T06:09:54Z
updated_at: 2026-12-01T06:09:54Z
---

Hardware session 2026-11-30, normal image (main b365443f), boot log 9 s after reset, nothing moving: 'motion tick cost max 352 typical 63 device ticks (period 400)', split max fast 255, thermal 178, credits 86, host-watch 111. The maximum is 88 % of the period at idle. Find which first-tick or boot-time path costs this (cold cache, first thermal report, USB enumeration) and whether it can repeat while moving.

- [x] Reproduce with the statistics after the first minute (#73, image with `tick-profile`, 2026-11-30)
- [ ] Explain or fix


## Findings 2026-11-30 (hardware test #73, tick-profile image, idle, 10 s windows)

- Steady state (every window after the first, 7 windows, 79 s): max 255-257 of 400, from the thermal chore (186; profile phase `chore` 174-175); fast path 59. At 10 kHz (G0 burst since 2026-11-30) the same device-tick cost is about 32 % of the 800-tick period.
- First 10 s window after a reset, both boots: max 393-400, from the M-core intake phase (`m-intake` 250-251 against 18 in every later window; fast path 289-292, host watch 118, credits 80). Once per boot; not seen again. STILL UNEXPLAINED (candidates not tested: first USB configuration at 0.45-0.52 s, cold caches, first intake of host commands). The hardware session's 352 has the same pattern.
- `tick-profile` raises the typical from 63 to 104-107; maxima comparable.
- #186 repeats the idle statistics at 10 kHz (first 10 s and 60 s after).
