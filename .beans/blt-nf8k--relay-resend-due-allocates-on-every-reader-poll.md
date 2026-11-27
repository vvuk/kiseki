---
# blt-nf8k
title: 'Relay: resend_due allocates on every reader poll'
status: todo
type: task
priority: low
created_at: 2026-11-27T01:29:45Z
updated_at: 2026-11-27T01:29:45Z
---

From the blt-c2gb review. Shared::resend_due collects fired routes into a Vec on every reader wake-up (every 2 ms per link). Iterate under the routes lock instead (or keep a fired flag), so the relay path does not allocate. Optimisation.
