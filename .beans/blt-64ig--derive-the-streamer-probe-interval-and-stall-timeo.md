---
# blt-64ig
title: Derive the streamer probe interval and stall timeout from the stream
status: completed
type: task
priority: normal
created_at: 2026-11-26T03:38:54Z
updated_at: 2026-11-26T06:55:21Z
parent: blt-dxq9
---

probe_after defaults to 250 ms, which only guarantees no hang; to survive a lost Credit without underrun it must be shorter than the queued motion. stall_timeout (2 s) is measured from the start of run, so a start lead time above 2 s gives a false Stalled. Proposed: derive both from the clock model, queue duration and lead time. Awaiting user decision.

User approved 2026-11-25.

## Summary of Changes
- `Streamer::with_clock(&ClockModel)`. `probe_after` and `stall_timeout` are now `Option` overrides; `Streamer::timing()` returns the derived `StreamTiming`.
- With a clock model the host predicts the device's stream tick. It probes `slack` (window/4, 5 ms..1 s) after the point where the next report was due: the completion of segment done + depth/2, or the stream end. Here window = the shortest run time of depth/2 consecutive segments. Without a clock it probes after 1.25 window.
- Stall = 4 probe intervals (at least 200 ms) without the stream tick advancing, counted from the predicted start instant. Without a clock, only a stream that has visibly started can stall.
- e2e results: 0 probes in normal streaming, 7 probes and no underrun with every Credit dropped (default settings), and a 1.5 s start lead with a 0.2 s stall timeout gives no false Stalled. The CLI attaches its clock model.
