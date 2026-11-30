---
# ksk-4y83
title: 'Refused-tick latch: review minors'
status: todo
type: task
priority: normal
created_at: 2026-11-30T02:40:56Z
updated_at: 2026-11-30T02:40:56Z
---

Review ctxfu (2026-11-29), all minor: (1) TickHold::run treats 'no state installed yet' as a refusal, so a tick before install would latch a spurious InternalError (cannot happen today; tell the two cases apart). (2) If every later tick is refused the board stays safe but the host hears nothing; only the watchdog bounds it: document. (3) The lock-out test calls lock_out directly rather than the real latch-then-body order and does not check heating is refused. (4) No host test for the InternalError cause text; docs/protocol.md does not say the refusal count saturates at 255. Also still open from earlier reviews (bench only): tx_dropped counts refusals as losses; stale tick_prev_end.
