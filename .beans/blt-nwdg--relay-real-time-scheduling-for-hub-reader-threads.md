---
# blt-nwdg
title: 'Relay: real-time scheduling for hub reader threads'
status: todo
type: task
priority: low
created_at: 2026-11-26T19:17:10Z
updated_at: 2026-11-26T19:17:10Z
---

relay::Hub readers are plain std threads. Give them SCHED_FIFO / pinned cores on the host so a busy host does not add milliseconds to the relayed stop. Optimisation; measure first on hardware.
