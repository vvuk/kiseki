---
# ksk-56x5
title: 'Relay threads: request real-time priority by default'
status: todo
type: task
created_at: 2026-11-27T07:19:55Z
updated_at: 2026-11-27T07:19:55Z
---

User decision 2026-11-26: relay design accepted (per-link priority writers, stop at once on sensor link error). Change the default: request real-time priority (SCHED_FIFO) for hub threads by default and fall back silently (recorded in rt_status, one log line) when the privilege is missing; keep a config/CLI switch to turn it off. Document how to grant the privilege (rtprio limit / CAP_SYS_NICE).
