---
# blt-3wjm
title: 'Triggered stops: second review fixes (clock bound, re-join, leftovers)'
status: completed
type: task
priority: normal
created_at: 2026-11-26T20:30:37Z
updated_at: 2026-11-26T20:30:37Z
---

Second review of triggered stops: M1 stated clock uncertainty below real error, M2 re-join of a live arming could disable the keepalive of a moving motor, S1 lost disarm wedged a group id, S2 re-arm replaced a trigger, N-a deadline stop not distinguished, doc/version fixes.

## Summary of Changes
Root cause of M1: the clock model was fitted over ~120 ms of samples and extrapolated over the ~1 s move; per-sample midpoint noise gave tens of ppm rate error, so error grew linearly with model age (instrumented), and the old heuristic did not grow fast enough. Fix: min-RTT filtering (lower half), uncertainty() as sum |w_i| E_i (bound for symmetric delay, 600-seed property test, worst ratio 0.74), post-move clock samples so the trigger instant is interpolated; ClockPolicy max uncertainty 250 us (PROPOSED). Asymmetric-link test documents the uncovered half-asymmetry bias. Protocol 6 (schema 0xe238eadeee54b620): GroupError::AlreadyJoined/AlreadyArmed, bullet/group/list; host disarms leftover armings before each move (reported as recovered). Outcome::StoppedAtDeadline. Reviewer rv_* and dropped-Triggered tests ported. Docs corrected; relay sequential-write limit noted (blt-c2gb).
