---
# blt-ifmt
title: Drop the per-segment Credit topic message
status: draft
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

The Enqueue reply already carries free slots and completed count, so the Credit topic is redundant per segment (it costs a CAN frame). Proposed: remove it, or send only on change while idle. Awaiting user decision.

- [ ] User confirms
- [ ] Remove/reduce Credit in proto, fw-core, host streamer
- [ ] Re-measure frames per segment
