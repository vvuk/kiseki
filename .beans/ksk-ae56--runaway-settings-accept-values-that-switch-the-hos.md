---
# ksk-ae56
title: Runaway settings accept values that switch the host rules off
status: todo
type: bug
priority: normal
created_at: 2026-12-05T20:18:40Z
updated_at: 2026-12-05T20:18:40Z
parent: ksk-q0p2
---

Repo audit 2026-12-05, finding 5.

crates/kiseki-config/src/thermal.rs:713 (ranged 0..3600 for every runaway value), :1134-1139 (only heating-window > 0 checked); effect in crates/kiseki-thermal/src/monitor.rs:244-248, 259-262, 277.

Cases: heating-rise 0 -> 'not heating' never fires on a dead heater with a wobbling reading (temp >= r + 0 resets the window); hold-band 3600 or hold-time 3600 -> 'temperature lost' never fires; stuck-rise 0 -> false fault after every idle stuck-grace. docs/config.md:802-808 does not say 0 turns a rule off. The firmware's own rules still apply.

Proposed: real lower bounds (e.g. heating-rise >= 0.5, stuck-rise >= 2, hold-band >= 2) and upper bounds that keep each rule meaningful (hold-band < max-target, hold-time / heating-window <= 600); document in docs/config.md.

- [ ] bounds per key, with config tests
- [ ] docs/config.md
