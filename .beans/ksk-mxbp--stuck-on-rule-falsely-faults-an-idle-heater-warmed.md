---
# ksk-mxbp
title: Stuck-on rule falsely faults an idle heater warmed from outside (hot bed, chamber)
status: todo
type: bug
priority: high
created_at: 2026-12-05T20:18:40Z
updated_at: 2026-12-05T20:18:40Z
parent: ksk-q0p2
---

Repo audit 2026-12-05, finding 3.

crates/kiseki-thermal/src/monitor.rs:271-284 (defaults :69-101): with duty 0, after stuck_grace the rule tracks the lowest temperature and faults on any later rise of stuck_rise (10 C), with no check of whether the heater could cause it.

Case: Trident bed heat soak at 110 C for ~20 min with the hotend off, or eddy meshing a few mm over a hot bed: hotend drifts 25 -> 35-50 C, machine faults 'heater stuck on (shorted switch?)' before the print. Slicer start M190, G28, M109 can hit it. Tests (kiseki-thermal/tests/control.rs:340-354, kiseki-machine/tests/thermal.rs:279-293) cover only a real short.

Proposed: rate rule (rise of stuck_rise within a sliding stuck_grace window) instead of rise since the minimum; a shorted heater climbs in C/s, passive warming under ~1 C/min.

- [ ] sim test: hot bed next to an idle hotend, no fault
- [ ] keep the real-short test passing
- [ ] change the rule; docs/thermal.md
- [ ] hwtest bean for the real passive warming rate (Ender bed soak)
