---
# ksk-s9ay
title: Dense short segments drain the device queue below the 100 ms guarantee
status: in-progress
type: bug
priority: high
created_at: 2026-11-30T22:11:37Z
updated_at: 2026-12-01T05:17:06Z
---

Simulator study of a fast CoreXY printer (printers/sovol-zero-sim.kdl, 2026-11-30): in fine-chord circles (0.2 mm chords at up to 1200 mm/s, 40000 mm/s^2) the 64-deep per-motor queue is full with credit 0, yet holds only 26-46 ms of motion (guarantee: min_queue_time 100 ms, queue.rs; limiter link_limit in machine.rs). Warning only on the simulator; on a real host a stall longer than the queued time gives QueueUnderrun and a halt.

Cause: nothing bounds segment duration except one 50 us tick. Median segment 0.7-0.8 ms; 25-27 % of segments in those regions (18 % over the print) are 1-tick kink segments from the fixed 0.01 microstep KINK_TOLERANCE; merge tolerance 0.1 microstep; the speed limiter's density estimate lags (about 20 moves).

Options (none chosen; user decision needed): A larger merge tolerance (measured least queued 65 ms at 1.0 microstep = 12.5 um, 127 ms at 2.5 = 31 um); B tie KINK_TOLERANCE to the merge tolerance; C order-3 fit of dense stretches (ksk-g79n; the 2026-11-27 hybrid decision); D minimum segment duration by joining short moves; E deeper queue (48 B per slot, to 127 without a wire change, gains about 2x only); F depth-aware guarantee; G sharper limiter (ksk-4h5c; slows those stretches to about 38 mm/s); H wire change (repeat count or wider entries). Input shaping adds segments (ksk-znog) and makes this worse.

Reports kept outside the repo: ~/.cache/kiseki-bench-checkpoint/zero-sim/. Also small: telemetry motion.speed_mm_s on the first snapshot reports the jump from the unhomed origin to the bring-up position (786 mm/s artefact); skip it.
