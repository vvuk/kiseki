---
# blt-0gfc
title: Per-link message size limits
status: draft
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

CAN framing caps messages at 255 bytes; USB should not be held to that. Proposed: max message size is a property of the link, reported at Identify, and the host sizes batches per link. Awaiting user decision.

- [ ] User confirms
- [ ] Expose limit via Link trait / Identify
- [ ] Host respects per-link limit
