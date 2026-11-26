---
# blt-xavc
title: Tests for StreamStopped and Stalled; refresh stale README figure
status: completed
type: task
priority: normal
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T06:55:21Z
parent: blt-dxq9
---

Reviewer notes: StreamStopped and Stalled work in a live test but have no test in the repo (needs a second client or a halt hook in the harness). README says the e2e planner averages 17.65 B; the test now prints 17.72 B.

- [x] StreamStopped test
- [x] Stalled test
- [x] README figure

## Summary of Changes
New sim test hooks: `SimHandle::halt_device()` (halts the device as another client would) and `SimHandle::freeze_clock(bool)`. The new e2e test `stream_stopped_stalled_and_long_lead` covers three cases: a halt mid-stream gives `StreamStopped`; a frozen clock gives `Stalled` within about 2.5x the stall timeout; and a long start lead completes normally. The streamer now also turns a BadStart reply into a probe, so a halt elsewhere is reported as StreamStopped rather than Enqueue(BadStart). README wire figures are refreshed.
