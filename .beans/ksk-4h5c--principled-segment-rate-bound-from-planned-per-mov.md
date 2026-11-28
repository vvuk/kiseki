---
# ksk-4h5c
title: Principled segment-rate bound from planned per-move density / deeper device queue
status: todo
type: task
created_at: 2026-11-28T07:46:52Z
updated_at: 2026-11-28T07:46:52Z
---

The corner floor of link_limit (ksk-7dhw, CORNER_SEGMENTS = 5) is an empirical heuristic: 4 (the worst-case shape) missed the guarantee by 14 ms on the CoreXY example, results are chaotic in the constant. Replace with a bound: predict segment density per move from its planned trapezoid after lookahead (pieces + kink flag; replan the window when the limit changes) and/or check the emitted segment count against the tail time; and/or raise firmware QUEUE_DEPTH to 127 (protocol maximum; RAM is fine on H723 and G0B1). Then drop the floor. Keep the heated-print queued-time and print-time asserts (tests/print.rs).
