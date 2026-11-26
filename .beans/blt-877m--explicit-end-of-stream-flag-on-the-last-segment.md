---
# blt-877m
title: Explicit end-of-stream flag on the last segment
status: draft
type: task
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T02:39:00Z
parent: blt-dxq9
---

Proposed: last segment of a motion stream carries an end flag so an empty queue after it is not an underrun. Underrun otherwise stays an immediate StopMotion fault. Awaiting user decision.

- [ ] User confirms
- [ ] Add flag to segment message, fw-core, host streamer
- [ ] Tests: clean end vs. true underrun
- [ ] Record in design doc decision log
