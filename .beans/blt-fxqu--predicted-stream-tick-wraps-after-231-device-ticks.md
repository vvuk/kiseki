---
# blt-fxqu
title: predicted_stream_tick wraps after 2^31 device ticks
status: completed
type: bug
priority: normal
created_at: 2026-11-26T07:02:54Z
updated_at: 2026-11-26T07:04:37Z
parent: blt-dxq9
---

From review of the follow-up commit.

## Summary of Changes
The streamer now places the start tick on the clock model's extended u64 timeline (`start_extended`); only the short lead goes through a wrapping difference. The predicted stream tick is computed in i128 from there. Audit of the rest of the host: the clock extender diffs consecutive observations (fine); `check()` compares wrapping u32 ticks on both sides (fine); the lead uses `tick_diff` only for start minus now (fine). Regression test: e2e `long_stream_past_2_pow_31_ticks_with_lost_credits`. Settings: 2 GHz tick, 20 kHz motion tick, 3.3e9 device ticks, all Credits dropped. It finishes via probes.
