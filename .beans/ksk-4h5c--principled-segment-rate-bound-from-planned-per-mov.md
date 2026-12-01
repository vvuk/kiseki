---
# ksk-4h5c
title: Principled segment-rate bound from planned per-move density / deeper device queue
status: todo
type: task
priority: normal
created_at: 2026-11-28T07:46:52Z
updated_at: 2026-12-01T05:19:02Z
---

The corner floor of link_limit (ksk-7dhw, CORNER_SEGMENTS = 5) is an empirical heuristic: 4 (the worst-case shape) missed the guarantee by 14 ms on the CoreXY example, results are chaotic in the constant. Replace with a bound: predict segment density per move from its planned trapezoid after lookahead (pieces + kink flag; replan the window when the limit changes) and/or check the emitted segment count against the tail time; and/or raise firmware QUEUE_DEPTH to 127 (protocol maximum; RAM is fine on H723 and G0B1). Then drop the floor. Keep the heated-print queued-time and print-time asserts (tests/print.rs).


## Note (2026-11-30, ksk-s9ay)

After the segment fit the one simulator case still below 100 ms is the 8x-speed test print on printers/sovol-zero-sim.kdl without shaping: 77.3 ms, 0.25 s below, at the start of each layer's circle perimeter entered at 290-370 mm/s from long infill; the EWMA density lags there (toolhead falls to 140 mm/s once it catches up). A density from the planned trapezoid would address it.
