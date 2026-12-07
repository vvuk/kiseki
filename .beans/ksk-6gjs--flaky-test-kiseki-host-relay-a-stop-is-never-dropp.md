---
# ksk-6gjs
title: 'Flaky test: kiseki-host relay a_stop_is_never_dropped_or_queued_behind_alives'
status: todo
type: bug
created_at: 2026-12-07T05:59:26Z
updated_at: 2026-12-07T05:59:26Z
---

Failed once in the status-led landing gate (cargo test-gate, 2026-12-06, load average ~105 on 16 cores): crates/kiseki-host/src/relay.rs:1398 'stop written after 0 messages' (left 0, right 1). Passed alone and in the earlier full gate. The test appears to assume the writer thread has started on the first alive message within 5 ms; under load it may not have. Make the test independent of thread start latency (wait for the writer to take the first alive, with an iteration cap) rather than a fixed delay.
