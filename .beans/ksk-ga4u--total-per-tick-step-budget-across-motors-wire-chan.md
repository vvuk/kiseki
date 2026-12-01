---
# ksk-ga4u
title: Total per-tick step budget across motors (wire change)
status: todo
type: task
created_at: 2026-12-01T06:18:14Z
updated_at: 2026-12-01T06:18:14Z
---

The step limit is per motor and tick; the burst tick cost depends on the number of motors stepping together (emit, plan, run terms; docs/motion.md Burst cost model), so a per-motor cap cannot be both right for one motor and for four. A total per-tick budget (steps summed over motors, or a cost weight per motor) needs a wire change: Capabilities carries one max_steps_per_tick, the host planner and device overrun check enforce per motor. Candidate remedy for ksk-afus if hardware test #73 shows several motors cannot step together at any useful per-motor limit; alternatives: measure and set a lower per-motor limit, lower the G0 burst tick rate, cheaper emit (ksk-l9ro). Do not bump PROTOCOL_VERSION; the schema hash changes.


## Note 2026-11-30 (hardware test #73; user decision)

#73 at 20 kHz measured per-motor limits that fall with the motor count: one motor 14 steps/tick, two 7, three 2, four none (a guard trip at one step); the refit gives a per-tick fixed part of 190 device ticks (other 110 + emit 80), 42 per moving motor and 8 per step slot, so a per-motor cap cannot fit both one motor and four. The user lowered the G0 burst tick to 10 kHz instead (four motors fit 14 at 800 device ticks) and asked to KEEP this bean for future consideration (a total per-tick step budget advertised by the device); not to be built now.
