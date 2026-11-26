---
# blt-iooj
title: Require the clock model in the streamer
status: completed
type: task
priority: normal
created_at: 2026-11-26T07:08:52Z
updated_at: 2026-11-26T07:10:26Z
parent: blt-dxq9
---

User decision: clock model required for all devices; remove no-clock fallback.

## Summary of Changes
`Streamer::new` now takes `&ClockModel` as a required argument. Removed: `with_clock`, the `probe_after` override and the probing at the nominal rate without a clock, `tick_rate_hz`, `start_grace`, the Option plumbing, and the test `no_clock_never_started_is_stalled`. The `stall_timeout` override is kept. The derived stall is now 5 windows (at least 200 ms), the same as the earlier 4 x 1.25 windows. CLI, e2e and README are updated. Diff: 120 lines added, 162 removed in crates/ and README.
