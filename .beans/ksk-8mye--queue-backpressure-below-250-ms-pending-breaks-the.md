---
# ksk-8mye
title: Queue backpressure below 250 ms pending breaks the CAN 100 ms queued-time guarantee (untraced)
status: todo
type: bug
created_at: 2026-11-27T21:12:14Z
updated_at: 2026-11-27T21:12:14Z
---

Job fix round 2026-11-27: with PENDING_AHEAD = 100 ms the simulated CAN print fell below the 100 ms device queued-time guarantee; 250 ms works. Cause not traced. Find out why before relying on the margin.
