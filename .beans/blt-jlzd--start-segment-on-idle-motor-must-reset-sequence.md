---
# blt-jlzd
title: Start segment on idle motor must reset sequence
status: completed
type: bug
priority: normal
created_at: 2026-11-26T03:21:23Z
updated_at: 2026-11-26T03:30:07Z
parent: blt-dxq9
---

From review of the protocol v1 commit.

## Summary of Changes
fw-core `enqueue` skips the sequence check for a start segment on an idle motor, so a start (re)sets the sequence. The rule is the same after a clean stop, a halt or a clear-fault. Mid-stream segments are still checked, and a start on a busy motor is still checked and then refused. This is documented on `EnqueueSegment.seq` and in the README. Tests: fw-core `start_resets_sequence_after_clean_stop` (two streams both from 0, continued numbering, a restart after halt, a gap still caught mid-stream), and e2e `stream_restarts_lost_credit_and_dead_device`.
