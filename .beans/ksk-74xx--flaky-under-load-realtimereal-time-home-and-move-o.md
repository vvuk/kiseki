---
# ksk-74xx
title: 'Flaky under load: realtime::real_time_home_and_move_over_ptys'
status: todo
type: bug
priority: low
created_at: 2026-12-01T05:43:26Z
updated_at: 2026-12-01T21:30:16Z
---

kiseki-machine --features sim test realtime::real_time_home_and_move_over_ptys (real time over ptys) failed once in a full run while other agents' test runs loaded the machine (burstlimit review, 2026-11-30); alone it passed (14 s). Real-time, load-sensitive; not chased. If it recurs: find the wait or timeout that a loaded machine overruns and give it a margin or move the test to virtual time.

- [ ] reproduce under load (only when chasing this) and fix or widen the bound

2026-12-01: realtime::real_time_home_and_move_over_ptys (kiseki-machine --features sim) failed once inside a full-crate run during the daemon2b fix round and passed alone.
