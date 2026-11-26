---
# blt-838a
title: Streamer hangs without clock model if stream never starts
status: completed
type: bug
priority: normal
created_at: 2026-11-26T07:02:54Z
updated_at: 2026-11-26T07:04:37Z
parent: blt-dxq9
---

From review of the follow-up commit.

## Summary of Changes
New `Streamer::start_grace` (default 10 s). Without a clock model, if the stream has not visibly started this long after `run` began, `run` returns `Stalled`. So `run` always ends with a typed error. Regression test: e2e `no_clock_never_started_is_stalled` (clock frozen before the start, no clock model). Also changed: the wall-clock bound in `stream_stopped_stalled_and_long_lead` is now only a 30 s sanity bound; `SimHandle::freeze_clock(true)` is idempotent (compare-exchange), with the unit test `freeze_is_idempotent`; and there is a new `SimHandle::device_now()`.
