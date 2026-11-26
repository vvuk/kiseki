---
# blt-877m
title: Explicit end-of-stream flag on the last segment
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T02:39:00Z
updated_at: 2026-11-26T03:10:43Z
parent: blt-dxq9
---

Proposed: last segment of a motion stream carries an end flag so an empty queue after it is not an underrun. Underrun otherwise stays an immediate StopMotion fault. Awaiting user decision.

- [x] User confirms
- [x] Add flag to segment message, fw-core, host streamer
- [x] Tests: clean end vs. true underrun
- [ ] Record in design doc decision log

## Summary of Changes

- The end flag rides in the message key, not a body byte: first segment on `bullet/motion/start` (`StreamStart { motor, seq, start, end, segment }`), middle on `bullet/motion/enq`, last on `bullet/motion/end` (both `EnqueueSegment { motor, seq, segment }`).
- fw-core: empty queue after an end segment = clean stop; otherwise `QueueUnderrun` StopMotion fault, now also when the motor is at rest. An end segment must finish at rest (`EnqueueError::EndNotAtRest`). After an end segment, further segments get `BadStart` until the stream has finished; the next stream needs a start tick again.
- Host `Streamer` flags the last segment (`terminate`, default true). Tests: fw-core `end_flag_is_clean_stop_and_closes_stream`, `unterminated_stream_at_rest_is_underrun`; e2e checks a clean end, an at-rest unterminated underrun and a moving underrun.
