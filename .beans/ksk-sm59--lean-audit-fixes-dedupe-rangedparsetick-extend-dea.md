---
# ksk-sm59
title: 'Lean audit fixes: dedupe ranged/parse/tick-extend, dead code, unused deps'
status: completed
type: task
priority: normal
created_at: 2026-12-05T20:14:46Z
updated_at: 2026-12-05T20:27:32Z
---

Fix round from repo audit 2026-12-05 finding 19 (D-lean.md): three ranged helpers -> one, five finite-f64 closures -> one, three tick extenders -> kiseki_proto::extend_tick, key_matches removed, dead thermal branches and one-line wrappers, web ReconnectingSocket, unused deps removed. No user-visible zero-handling change: every key accepts or refuses 0 as before.



## Summary of Changes

Fix round from the 2026-12-05 repo audit (finding 19, lean/near-copies):

- One `ranged`/`ranged_nonzero` in `kiseki-kdl`; the three printer-config copies are gone. `probing { settle-ms 0 }` stays refused (user decision); only the eddy probe `calibrate { settle-ms }` accepts 0, as before; every other key keeps refusing 0, and every out-of-range message of a `ranged_nonzero` key still ends in "(and not 0)". A wrong argument count or an unknown property on a ranged key (`tolerance 0.01 0.02`, `fade-start 1 2`) is now reported once, not twice.
- One finite-f64 helper in `kiseki-gcode` (five copies gone).
- `kiseki_proto::extend_tick`; the host clock model and the machine queue use it.
- `kiseki_proto::key_matches` deleted; `WireKey` `==` at every call.
- fw-core: the dead `stuck_reports` branches gone; `HouseCore::hand` and `LinkCore::refresh_gates` inlined (`publish_gates` is now `pub(crate)`).
- Web: one `ReconnectingSocket` shared by the monitor feed and the API client; `stop()` clears the socket before closing it, so a pending API call fails with "the page closed the connection".
- `kiseki-fwbuild` no longer depends on `kiseki-proto`; `kiseki-flash`'s duplicated dev-dependencies dropped.
