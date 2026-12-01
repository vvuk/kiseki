---
# ksk-e9cn
title: 'Bench image: force catch-up ticks deterministically'
status: todo
type: task
priority: low
created_at: 2026-12-01T05:43:26Z
updated_at: 2026-12-01T05:43:26Z
---

Hardware test #73 cannot force a catch-up tick (fw-core CATCH_UP = 2 samples per motor after an entry a whole period late): no bench-image hook delays one SysTick by a set time. The burst cost model's catch-up budget (3/2 of the period, docs/motion.md "Burst cost model") is therefore unmeasured. Add a bench-only option (bench-stream feature) that, every K ticks while moving, delays the tick entry by D device ticks (e.g. a thread-mode critical section of fixed length on a host command), and a sweep series that uses it; report the catch-up tick's cost.

- [ ] bench-only stall hook
- [ ] sweep series with forced catch-up
