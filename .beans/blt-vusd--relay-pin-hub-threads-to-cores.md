---
# blt-vusd
title: 'Relay: pin hub threads to cores'
status: todo
type: task
priority: low
created_at: 2026-11-27T00:37:03Z
updated_at: 2026-11-27T00:37:03Z
---

Optimisation (from blt-nwdg). HubConfig::rt_priority gives SCHED_FIFO; core pinning (an isolated core for reader/writer threads) is not done. Measure relayed latency under load with and without RT first (hardware-test-queue #32).
