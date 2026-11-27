---
# ksk-2txv
title: Record confirmed decisions (2026-11-26) in docs/decisions.md
status: todo
type: task
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-11-27T07:06:00Z
---

User confirmed, change status PROPOSED -> DECIDED: hand-assigned 1-byte message keys; host-loss release as built (5 s default, 1 s min, 24 h max, off; disconnect stops motion at once, release at timeout); machine fault policy as built (halt all, Faulted, lose homing, recover; lost link needs restart); no build option to bypass the driver-configured gate; triggered-stop defaults 10 ms keepalive / 50 ms timeout / 250 us clock-uncertainty limit; USB devices by port path accepted. Also record the three change decisions tracked in their own beans (free stepper names + mapping, optional second approach, device identity by chip-derived id with CAN discovery).
