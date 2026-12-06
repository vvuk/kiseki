---
# ksk-ae56
title: Runaway settings accept values that switch the host rules off
status: todo
type: bug
priority: normal
created_at: 2026-12-05T20:18:40Z
updated_at: 2026-12-06T19:02:57Z
parent: ksk-q0p2
---

Repo audit 2026-12-05, finding 5.

crates/kiseki-config/src/thermal.rs:713 (ranged 0..3600 for every runaway value), :1134-1139 (only heating-window > 0 checked); effect in crates/kiseki-thermal/src/monitor.rs:244-248, 259-262, 277.

Cases: heating-rise 0 -> 'not heating' never fires on a dead heater with a wobbling reading (temp >= r + 0 resets the window); hold-band 3600 or hold-time 3600 -> 'temperature lost' never fires; stuck-rise 0 -> false fault after every idle stuck-grace. docs/config.md:802-808 does not say 0 turns a rule off. The firmware's own rules still apply.

Proposed: real lower bounds (e.g. heating-rise >= 0.5, stuck-rise >= 2, hold-band >= 2) and upper bounds that keep each rule meaningful (hold-band < max-target, hold-time / heating-window <= 600); document in docs/config.md.

- [ ] bounds per key, with config tests
- [ ] docs/config.md



Note (ksk-mxbp fix round, 2026-12-06): `stuck-grace` now has a lower bound of 10 s (kiseki-config `MIN_STUCK_GRACE`): since ksk-mxbp it is also the window of the stuck-on rate rule, and 0 to 2 s switched that rule off (review finding 2). `passive-ceiling` (new) is bounded by `max-temp` - `stuck-rise`. `stuck-rise` itself is still unbounded (0 still means a false fault on every idle heater; a large value weakens all three stuck-on rules): left for this bean.
