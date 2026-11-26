---
# blt-ifo3
title: Start on a busy motor with a wrong sequence number should not fault
status: completed
type: task
priority: normal
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T06:55:21Z
parent: blt-dxq9
---

Currently a start segment sent to a busy motor gives a benign BadStart if seq matches the expected one, but a latching SequenceGap fault otherwise, because the sequence check precedes the busy check. Proposed: always a plain BadStart, no fault. Awaiting user decision.

User approved 2026-11-25.

## Summary of Changes
fw-core rejects a start segment on a busy motor with BadStart before the sequence check, so it never latches a fault. Tested with a wrong seq in `start_resets_sequence_after_clean_stop`. `queue_full_and_bad_start` now expects BadStart for a start on a full (busy) queue.
