---
# ksk-6klg
title: queue_temperature re-arms a heater with a blocking request under the machine lock
status: todo
type: task
created_at: 2026-11-27T20:03:17Z
updated_at: 2026-11-27T20:03:17Z
---

Review N1: Machine::queue_temperature calls Thermal::rearm_one (configure_heater, a blocking request) while holding the inner lock in Ready; during a streaming run this blocks the motion thread for a round trip (or the client timeout), risking underrun. Rare (heater must be disarmed). Options: re-arm via a fire-and-forget request matched later, or only when the queue is idle.
