---
# blt-sgl2
title: Streamer has no deadline; credit retry and idle credit
status: completed
type: bug
priority: normal
created_at: 2026-11-26T03:21:23Z
updated_at: 2026-11-26T03:30:07Z
parent: blt-dxq9
---

From review of the protocol v1 commit.

## Summary of Changes
- Host `Streamer`: if no ack or Credit reports progress for `probe_after` (default 250 ms), it calls `check()` (position, bit-exact) and infers completions exactly from the device's stream tick via `Mirror::completed_at`. If the device stopped early it returns `HostError::StreamStopped` (a pending Fault event is returned instead if one arrived). No stream-tick advance for `stall_timeout` (2 s) gives `HostError::Stalled`. A silent device gives `HostError::Timeout`. It also finishes correctly when the final Credit or ack is lost.
- Device: a Credit is marked reported only when the publish actually succeeded, so it is retried on the next poll. `Motor::stop` sets `credit_due` only if the motor was active or had queued segments.
- Tests: fw-core `credit_retried_when_outbox_full`, `halt_on_idle_motors_sends_no_credit`. e2e drops every Credit (the stream finishes via 26 probes) and makes the device go silent (typed Timeout in under 5 s).
- Not tested: StreamStopped caused by a halt from another client. The test harness has no second client.
