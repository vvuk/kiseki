---
# blt-vw48
title: Fix review findings on USB link
status: completed
type: task
priority: normal
created_at: 2026-11-26T08:05:08Z
updated_at: 2026-11-26T08:07:00Z
parent: blt-ekw6
---

- [x] Stale replies after reconnect (fw clears TX/decoder; host random seq + drain; pty test)
- [x] clippy arithmetic/indexing lints on mod cobs
- [x] Decoder enforces exact max message
- [x] Bound host events queue
- [x] Reword blt-njl3
- [x] Retry-policy bean

## Summary of Changes

- Stale replies: firmware clears the TX channel and decoder on USB disconnect and on any DTR change; host `Client` starts seq at a random value and `identify` drains input until 20 ms quiet (max 500 ms). Pty test `stale_replies_from_an_earlier_session_are_ignored` (fails without the drain).
- `mod cobs` under `warn(indexing_slicing, arithmetic_side_effects)`; arithmetic rewritten with checked/saturating ops and documented invariants.
- `Decoder::new(max)` enforces the exact max message; test for a MAX+1 message that fits the buffer slack.
- Host events queue bounded at `MAX_EVENTS` = 1024 (oldest dropped, `events_dropped()`), with a test.
- blt-njl3 reworded; low-priority bean for request retry/idempotency.
