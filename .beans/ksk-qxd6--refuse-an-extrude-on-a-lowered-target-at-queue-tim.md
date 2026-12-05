---
# ksk-qxd6
title: Refuse an extrude on a lowered target at queue time, not as a machine fault at commit
status: todo
type: feature
priority: normal
created_at: 2026-12-05T21:35:43Z
updated_at: 2026-12-05T21:35:43Z
parent: ksk-q0p2
---

From the audit-fixes review (finding 5, item 4 of the 2026-12-05 repo audit).

Today the cold-extrusion guard has two parts: at queue time (may_extrude, kiseki-machine/src/peripherals.rs) a move is refused only if the reading is below min-extrude; at commit time (may_keep_extruding via commit_guard, queue.rs) a heater whose target was lowered (lowered_from, heater.rs) stops the queue and faults the machine. So after M104 S0, TURN_OFF_HEATERS, or a fault followed by recover, an extruding move on a still-hot nozzle is accepted, then faults the whole machine when it is committed.

Wanted: when the heater's target is lowered below min-extrude at the time a move is queued (nothing queued before it can raise it again), refuse the move with a plain error before any motion, as for a cold reading. Keep the commit-time guard for the case where the target is lowered by something queued ahead of the move (a queued M104 S0 mid-stream).

- [ ] decide the exact queue-time rule (target now vs. the target in force at the move's print time)
- [ ] implement in may_extrude; error text names the heater and how to extrude again (set a target)
- [ ] tests: M104 S0 / TURN_OFF_HEATERS / recover, then G1 E on a hot nozzle -> plain error, no fault; queued M104 S0 mid-stream still stops at commit
- [ ] docs/thermal.md, user guide 07/08 (they now describe the fault)
