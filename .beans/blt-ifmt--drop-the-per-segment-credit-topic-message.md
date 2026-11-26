---
# blt-ifmt
title: Drop the per-segment Credit topic message
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:10:43Z
parent: blt-dxq9
---

The Enqueue reply already carries free slots and completed count, so the Credit topic is redundant per segment (it costs a CAN frame). Proposed: remove it, or send only on change while idle. Awaiting user decision.

- [x] User confirms
- [x] Remove/reduce Credit in proto, fw-core, host streamer
- [x] Re-measure frames per segment

## Summary of Changes

Kept Credit, but only as a low-rate wake-up. Removing it outright would stall the streamer: when the queue is full the host sends nothing, so no Enqueue replies come back and it would have to poll Position (a request and a reply per poll, plus a poll interval to tune). Rule now: the device publishes Credit for a motor only when free slots have grown by at least max(depth/2, 1) since the last ack or Credit for that motor, or when the motor stops (stream end, halt, fault). A host blocked on a full queue is woken after depth/2 completions and never waits forever; the stream-end Credit tells it the final completion.

- Measured in e2e: 38 Credits for 301 segments (0.126 per segment; was 1 per segment). Each is a single CAN frame.
- Completed counts are 8-bit and wrapping (`EnqueueAck.completed`, `Credit.completed`), and the host extends them (`Completions`). This is unambiguous because reports arrive at least every depth/2 completions and depth <= `MAX_QUEUE_DEPTH` = 127, which fw-core asserts at compile time and the host checks at Identify.
