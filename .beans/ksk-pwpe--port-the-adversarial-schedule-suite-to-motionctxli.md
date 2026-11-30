---
# ksk-pwpe
title: Port the adversarial schedule suite to MotionCtx/LinkCtx
status: completed
type: task
priority: high
created_at: 2026-11-30T00:00:23Z
updated_at: 2026-11-30T02:40:56Z
---

Second review of ctx3 (major 2): tests_schedule.rs drives Device (step-2 wrapper, Shared::split(true), no TX ring, no ready gate, no pump). Port a subset (credits, fault ordering, stop during stream) to MotionCtx/LinkCtx with M/H runs injected at L's announce points (inside handle and pump, e.g. between push_seg and credit bookkeeping, between the pump copy and topic advance). Also a ctx test that refuses the board outbox for N ticks while a trigger fires and Credits are due: every Triggered/GroupStopped/Credit arrives later with gap-free seqs, no reply dropped (minor 3).

## Summary of Changes (branch `ctxfu`, for review; not closed)

- `fw-core::preempt` (tests only; empty inline fn otherwise): L's points
  (`LinkPort::tok` before each shared-word write, after segment/command
  pushes, pump between commit / topic advance / pop) and M/H's pre-pop
  points.
- `tests_ctx_schedule.rs`: `MotionCtx` on its own thread in strict
  hand-off with L's thread (deterministic per seed, 48 seeds, 2 under
  Miri), the interrupt (tick, M alone, H late) run inside L at its
  points: streams bit-exact with Credits conserved and gap-free topics;
  M and H faults mid-operation reach the host before the stop Credit;
  halt mid-stream then a new stream; session end mid-operation; stream
  start right after the first GroupAlive; board outbox refused for 200
  ticks while a trigger fires and Credits are due (all arrive, gap-free,
  replies in order); TX ring at its topic limit (6 of 8) with the reply
  fitting; M/H publish-before-pop; refused-tick lock-out.
- Removed from `tests_schedule.rs` (covered above): random schedules,
  TX-full Credit once, stop between push and intake, stop racing a
  refill, H fault mid-stream. `Device` stays: harness of ~180 functional
  tests in fw-core.
- Simulator: not preempting L mid-operation (documented in §13).
- No real bug found; Triggered repeats every alive interval after a fire
  are by design (test allows them).
