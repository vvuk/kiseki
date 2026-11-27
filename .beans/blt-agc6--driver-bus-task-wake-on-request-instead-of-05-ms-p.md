---
# blt-agc6
title: 'Driver bus task: wake on request instead of 0.5 ms polling'
status: todo
type: task
priority: deferred
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-27T00:13:08Z
parent: blt-ekw6
---

fw/kiseki-fw-stm32/src/driver_bus.rs polls the device for a driver job every 500 us. An embassy Signal set after Device::handle would remove the poll and the up-to-0.5 ms start latency. Optimisation only; low value for configuration traffic.
