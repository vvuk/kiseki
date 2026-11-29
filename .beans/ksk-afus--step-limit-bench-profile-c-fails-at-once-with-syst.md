---
# ksk-afus
title: Step-limit bench profile c fails at once with System/Late (4 motors x 25 steps/tick)
status: todo
type: bug
priority: high
created_at: 2026-11-29T21:51:48Z
updated_at: 2026-11-29T21:51:48Z
---

Hardware 2026-11-29 (SKR, bench images at e52ca555, RAM and flash): profile c ends immediately with System/Late, detail 4236 / 6172 device ticks (10-15 periods), zero samples. Builder diagnosis: tick cost at the step limit at or above the 400-tick period, but the reported cost is more than the cost model explains. Next: tick-profile bench run on profile c; decide whether the advertised 25 steps/tick limit holds on the G0 at 20 kHz. Related: step-timing proposal (ksk-anuh).
