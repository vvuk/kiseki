---
# ksk-gi5s
title: 'Host rule for a heater that does not cool: duty 0, above the passive ceiling, not falling'
status: todo
type: feature
created_at: 2026-12-06T19:00:58Z
updated_at: 2026-12-06T19:00:58Z
parent: ksk-q0p2
---

From the ksk-mxbp fix round (review 2026-12-06, finding 7). The three stuck-on rules (rate, above target, passive ceiling) all need a rise with duty 0. A partial short (switch leaking a fraction of full power) whose equilibrium lies below the temperature where it begins produces no rise: after a switch-off the heater cools to that equilibrium and stays there with no report (the simulated 40 W hotend leaking 30 % stays at 201 °C after a switch-off from 250 °C). The old rule (rise since the minimum) had the same gap. docs/thermal.md 'Stuck on' lists it under 'Not reported'.

Idea, not designed: with duty 0 and no target, a temperature above passive-ceiling that has not fallen by some margin over a long window (minutes, longer than any cooling tail) is a fault. Needs: the cooling-tail bound for a bed with a large time constant, the noise margin, a false-fault study (a chamber-warmed heater with the ceiling raised).

- [ ] design the rule and its window from the slowest real cooling curve
- [ ] tests on the stuck_on.rs plants, docs/thermal.md row
