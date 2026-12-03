---
# ksk-q35o
title: 'IrqCell: a refused motion tick must latch a fault'
status: completed
type: bug
priority: high
created_at: 2026-11-30T01:51:42Z
updated_at: 2026-12-02T12:00:00Z
---

Review ctx3c minor 3 (2026-11-29): if IrqCell refuses a tick the outputs are set safe but no fault is recorded; the next tick turns the drivers back on and the move continues with steps silently lost. Cannot happen in a healthy system (all four callers checked) but only fires on a bug, so latch a fault there. Also from the same review: minor 1 (H pops a command without first publishing its state words; matters on a second core), minor 5 (SysTick 3,389 instructions: the per-command status update runs on every forwarded command, not a rare path). ksk-pwpe (interleaving tests on the real contexts) blocks step 4 and any dual-core port. Do before contexts step 4.

## Summary of Changes (branch `ctxfu`, for review; not closed)

- New `FaultCode::InternalError` (appended; schema hash changes, protocol
  version not bumped) with cause `kiseki_proto::INTERNAL_TICK_REFUSED`
  (bits 31..16) + refusal count; host `lock_out_cause` names it.
- `fw-support::irq_cell::TickHold`: the motion interrupt's entry state
  (tripped / refusal owed), plain load/store, SysTick the only writer. A
  refused entry notes the refusal; the next entry that gets the cell runs
  `latch` first (firmware: `MotionCtx::lock_out(InternalError)`), then
  the body. Replaces `TICK_TRIPPED` (`motion::tick_tripped()`); the
  tripped path is out of line. Host tests (Miri filter `irq_cell`):
  latch once on the next entry, refusal while owed stays owed, trip
  inside the body kept, tripped hold runs nothing.
- fw-core: `ctx_refused_tick_lock_out_stops_motion_until_reset` (stream
  stops at once, starts/enables refused, ClearFault re-sends, link up,
  with L preempted).
- Hardware test image `refused-tick-test` (thread mode holds the cell
  for three ticks at 5 s); hardware queue #168.
- H publishes `heaters_active` before it pops a command (minor 1), test
  `ctx_m_and_h_publish_their_words_before_the_pop` (fails with the old
  order).
- Minor 5: corrected in `fw/check-tick-code.sh` and proposal §13;
  SysTick 3,389 -> 3,338 instructions.
- Docs: decisions (PROPOSED row), protocol.md, proposal §13, hardware
  queue #168.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 168 (ksk-zan2, todo)
