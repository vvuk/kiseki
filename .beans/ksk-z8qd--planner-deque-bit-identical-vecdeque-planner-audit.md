---
# ksk-z8qd
title: 'Planner deque: bit-identical VecDeque planner (audit finding 15)'
status: completed
type: task
priority: normal
created_at: 2026-12-05T20:31:47Z
updated_at: 2026-12-05T20:39:00Z
---

Fix round for repo-audit finding 15: the planner redoes the whole window on every pass. plan -> VecDeque pop_front, lazy planned-time sum, drain actions; bit-identical output proven by a pinned digest test; before/after measured.

## Summary of Changes

- `crates/kiseki-machine/src/queue.rs`: `Engine::plan` is now a
  `VecDeque<(Speeds, Trapezoid)>` popped with `pop_front()` at commit (the
  old `Vec::remove(0)` shifted every remaining entry of a 1024-move window
  on each commit); the per-pass window-length sum is computed lazily (skipped
  entirely when the window is full, the steady dense case); `fire_due` drains
  due print actions in one O(n) pass instead of `actions.remove(i)` in a
  loop. No behavioural change. A `debug_assert` before the commit pop
  checks that `plan` and `window` stay parallel.
- The backward-pass early exit was not added inside today's whole-window
  `lookahead::plan`. It would trigger: the cap `min(v_junction, v_max)`
  binds about one stopping distance from the tail (on a 0.1 mm dense arc at
  300 mm/s and 20000 mm/s^2, about 20-25 moves back), so most backward steps
  are redundant. But on its own it saves only part of the backward pass;
  the spec copy, forward pass and trapezoid rebuild stay O(window). The
  real fix is the incremental replan of ksk-hzvz.
- New golden test `crates/kiseki-machine/tests/planner_golden.rs`: a dense
  circle (3000 moves, more than a full window) and a mixed job (varied
  chord lengths, a 1.3 s dwell committed in parts, groups of print actions
  queued at one point). It pins, by FNV-1a digest, every committed
  trapezoid (`CapturedMove`) and every wire segment, asserts the actions'
  firing order and pins their instants. All digests were recorded on the
  unchanged base `1b8eb668` and are bit-identical after the change.
- Measured on `kiseki-printer --sim run` of a 50 260-move dense circle
  (release, machine time 33.6 s): wall 1.88 s -> 1.81 s (best of 3).
