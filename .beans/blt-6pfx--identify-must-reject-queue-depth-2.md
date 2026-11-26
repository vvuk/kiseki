---
# blt-6pfx
title: Identify must reject queue depth < 2
status: completed
type: bug
priority: normal
created_at: 2026-11-26T03:21:23Z
updated_at: 2026-11-26T03:30:07Z
parent: blt-dxq9
---

From review of the protocol v1 commit.

## Summary of Changes
`Client::identify` returns `HostError::QueueDepth(d)` unless 2 <= d <= 127. fw-core has a compile-time assert `Q >= 2`. Test: `identify_rejects_queue_depth_below_two` (0, 1 and 128 rejected; 2 and 127 accepted).
