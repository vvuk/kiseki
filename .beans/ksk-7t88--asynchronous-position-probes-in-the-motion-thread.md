---
# ksk-7t88
title: Asynchronous position probes in the motion thread
status: todo
type: task
priority: low
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-27T18:19:40Z
parent: ksk-ppoi
---

queue.rs pump_run still probes a stream synchronously when credit is overdue (and the service may take a synchronous clock sample if an async one was lost for 100-500 ms); both stall the other devices for a round trip. Make them asynchronous like the run's clock samples.
