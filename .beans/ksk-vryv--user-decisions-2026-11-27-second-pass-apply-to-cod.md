---
# ksk-vryv
title: 'User decisions 2026-11-27 (second pass): apply to code and docs'
status: todo
type: task
created_at: 2026-11-27T20:45:02Z
updated_at: 2026-11-27T20:45:02Z
parent: ksk-ppoi
---

Decided by the user on 2026-11-27:

1. decisions.md statuses: implementation-detail rows currently PROPOSED become a third status 'impl' (agent implementation choice, not user-reviewed, free to change). PROPOSED stays only for behaviour choices awaiting the user. Do this after the job and steprate branches land (both edit decisions.md).
2. Any machine fault turns every heater off, bed included: DECIDED as built.
3. Hotend below min-extrude-temp mid-print (commit-time cold-extrusion stop): FAULT the machine (was: stop without fault). -> job branch.
4. Abort during a heat wait (M109/M190): heaters off, NO fault, machine stays Ready (was: fault). -> job branch.
5. Heater target cap: separate per-heater 'max-target' in the config next to 'max-temp' (hard shutdown limit); no built-in max-temp minus 5 relation. Proposed detail (agent): max-target required, must be below max-temp. Do after the job branch lands (config/thermal/machine).
6. USB merge tolerance default 0.1 microstep: DECIDED.
7. CLI exit on SIGINT/SIGTERM outside a job: halt, heaters off, keep motors enabled; the device host-loss timeout decides the release (was: release all). -> job branch.
8. Config expression/macro language: OPEN (minijinja no longer proposed; compare alternatives when macros are designed).
9. CAN: classic CAN 1 Mbit/s only; CAN FD later option (ksk-e9zl).
