---
# blt-svab
title: TMC2209 chopper and StealthChop tuning, periodic DRV_STATUS polling
status: todo
type: task
priority: low
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-27T00:13:08Z
parent: blt-ekw6
---

Bullet writes the datasheet quick-guide start values (TOFF 5, TBL 2, HSTRT 4/0, HEND 0) and leaves PWMCONF/TPWMTHRS at reset. Add per-motor tuning in the printer config, StealthChop/SpreadCycle switch velocity (TPWMTHRS), and have the host poll GSTAT/DRV_STATUS while printing (ot, otpw, s2g) and react.
