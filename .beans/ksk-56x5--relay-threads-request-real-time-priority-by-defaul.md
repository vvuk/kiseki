---
# ksk-56x5
title: 'Relay threads: request real-time priority by default'
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:19:55Z
updated_at: 2026-11-27T08:05:33Z
---

User decision 2026-11-26: relay design accepted (per-link priority writers, stop at once on sensor link error). Change the default: request real-time priority (SCHED_FIFO) for hub threads by default and fall back silently (recorded in rt_status, one log line) when the privilege is missing; keep a config/CLI switch to turn it off. Document how to grant the privilege (rtprio limit / CAP_SYS_NICE).


## Summary of Changes

`HubConfig::realtime()` (priority `DEFAULT_RT_PRIORITY` = 10). The CLI requests it for real devices by default; `machine { realtime-priority #false }` or `--no-rt` turns it off; a refusal prints one note and is in `Machine::rt_status`. Never for simulated worlds: library defaults stay off, `Machine::connect` clears it for in-memory links, the hub ignores it on a virtual clock, the CLI skips it with `--sim`. How to grant the privilege: docs/development.md. Test: machine tests/rt_default.rs.
