---
# ksk-ga4u
title: Total per-tick step budget across motors (wire change)
status: todo
type: task
created_at: 2026-12-01T06:18:14Z
updated_at: 2026-12-01T06:18:14Z
---

The step limit is per motor and tick; the burst tick cost depends on the number of motors stepping together (emit, plan, run terms; docs/motion.md Burst cost model), so a per-motor cap cannot be both right for one motor and for four. A total per-tick budget (steps summed over motors, or a cost weight per motor) needs a wire change: Capabilities carries one max_steps_per_tick, the host planner and device overrun check enforce per motor. Candidate remedy for ksk-afus if hardware test #73 shows several motors cannot step together at any useful per-motor limit; alternatives: measure and set a lower per-motor limit, lower the G0 burst tick rate, cheaper emit (ksk-l9ro). Do not bump PROTOCOL_VERSION; the schema hash changes.
