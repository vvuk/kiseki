---
# ksk-hzvz
title: 'Incremental replan: keep backward-pass values between passes'
status: todo
type: task
priority: normal
created_at: 2026-12-05T20:58:44Z
updated_at: 2026-12-05T20:58:44Z
---

The motion thread replans the whole lookahead window (up to 1024 moves) on
every pass: copy of the move specs, `lookahead::plan` (one backward and one
forward pass) and the trapezoid rebuild. Follow-up of audit finding 15
(ksk-z8qd, which only removed the per-commit memmove, ~4 %).

## Measurements (review of ksk-z8qd)

Release `kiseki-printer --config configs/sim/sovol-zero-sim.kdl --sim exec`,
dense job of 50 262 chords of 0.1 mm at 300 mm/s (30.5 s machine time),
timing guards on a copy of `queue.rs`:

| part | calls | total |
|---|---|---|
| motion thread `step` (everything) | 37 036 | 851 ms |
| `replan` | 16 962 | 494 ms (58 % of the motion thread) |
| of which `lookahead::plan` | 16 962 | 241 ms |
| of which spec copy + trapezoid rebuild + collect | | ~253 ms |
| `commit` (mostly segment generation) | 37 037 | 308 ms |

## Approach (stays bit-identical: `lookahead::plan` is a pure function)

- Keep the backward-pass values (`bw_entry`) in the engine alongside `plan`.
- Backward: on an append, recompute from the new tail backwards only until a
  recomputed value equals the cached one bit for bit; every earlier value
  then has the same inputs and is unchanged. The cap `min(v_junction, v_max)`
  binds about one stopping distance from the tail: on sovol-zero-sim
  (300 mm/s, 20000 mm/s^2) 2.25 mm, about 20-25 chords of 0.1 mm instead of
  1024.
- Forward: the value at `i` depends only on the forward value before it and
  `bw_entry[i+1]`; after a commit (`pop_front`) the committed exit is the
  next move's planned entry, so the forward front is unchanged. Recompute it
  only from the first changed backward value minus one.
- Rebuild trapezoids only for the changed range.
- Full replan as fallback after `stop_window`, a dwell split,
  `skip_run_dwell` or a clear.

Expected: replan from ~494 ms to a few tens of ms on that job (about 30 %
of process time). Segment generation in commit is the next target after.

## Gate

- [ ] `crates/kiseki-machine/tests/planner_golden.rs` (dense circle and the
      mixed job with dwell split and same-point actions) unchanged
- [ ] a randomised test comparing incremental and full `lookahead::plan`
      bit for bit over random append/pop sequences
- [ ] measured before/after on the dense job
