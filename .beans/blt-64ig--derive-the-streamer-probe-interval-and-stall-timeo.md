---
# blt-64ig
title: Derive the streamer probe interval and stall timeout from the stream
status: draft
type: task
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T03:38:54Z
parent: blt-dxq9
---

probe_after defaults to 250 ms, which only guarantees no hang; to survive a lost Credit without underrun it must be shorter than the queued motion. stall_timeout (2 s) is measured from the start of run, so a start lead time above 2 s gives a false Stalled. Proposed: derive both from the clock model, queue duration and lead time. Awaiting user decision.
