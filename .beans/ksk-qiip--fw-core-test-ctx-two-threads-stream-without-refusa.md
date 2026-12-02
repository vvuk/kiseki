---
# ksk-qiip
title: 'fw-core test ctx_two_threads_stream_without_refusal_bit_exactly fails under load: stale Credit read as current'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T21:08:21Z
updated_at: 2026-12-02T21:09:55Z
---

Found at the landing gate 2026-12-02 (1 failure in cargo test-gate, 20.9 s; passes alone). Reproduced on main: 7 failures in 19,200 runs (48 parallel loops of the one test): 'segment N refused: QueueFull, latched fault None', then the M thread's cap.

Cause (test only): Credit messages published during `send`'s pump stayed in `out` (`acks()` keeps other messages) and were read only later, when `free` reached 0; the newest of them could predate several acks, so its old `free` admitted a segment into a full queue. Needs M descheduled long enough for the queue to fill, hence only under load. The real host is not affected: `kiseki-host` `motion.rs` computes outstanding segments from `completed` (monotonic), never from a Credit's `free`. The machine streamer does use a Credit's `free` (harmless, a refused segment is retried): follow-up bean.

## Summary of Changes

`tests_ctx.rs`: `send` drops the Credits already in `out` just before the request is handled (they predate its ack, which carries the newer count). Same stress after the fix: 0 failures in 19,200 runs. No firmware code changed.
