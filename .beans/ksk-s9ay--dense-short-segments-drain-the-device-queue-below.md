---
# ksk-s9ay
title: Dense short segments drain the device queue below the 100 ms guarantee
status: completed
type: bug
priority: high
created_at: 2026-11-30T22:11:37Z
updated_at: 2026-12-02T12:00:00Z
---

Simulator study of a fast CoreXY printer (printers/sovol-zero-sim.kdl, 2026-11-30): in fine-chord circles (0.2 mm chords at up to 1200 mm/s, 40000 mm/s^2) the 64-deep per-motor queue is full with credit 0, yet holds only 26-46 ms of motion (guarantee: min_queue_time 100 ms, queue.rs; limiter link_limit in machine.rs). Warning only on the simulator; on a real host a stall longer than the queued time gives QueueUnderrun and a halt.

Cause: nothing bounds segment duration except one 50 us tick. Median segment 0.7-0.8 ms; 25-27 % of segments in those regions (18 % over the print) are 1-tick kink segments from the fixed 0.01 microstep KINK_TOLERANCE; merge tolerance 0.1 microstep; the speed limiter's density estimate lags (about 20 moves).

Options (none chosen; user decision needed): A larger merge tolerance (measured least queued 65 ms at 1.0 microstep = 12.5 um, 127 ms at 2.5 = 31 um); B tie KINK_TOLERANCE to the merge tolerance; C order-3 fit of dense stretches (ksk-g79n; the 2026-11-27 hybrid decision); D minimum segment duration by joining short moves; E deeper queue (48 B per slot, to 127 without a wire change, gains about 2x only); F depth-aware guarantee; G sharper limiter (ksk-4h5c; slows those stretches to about 38 mm/s); H wire change (repeat count or wider entries). Input shaping adds segments (ksk-znog) and makes this worse.

Reports kept outside the repo: ~/.cache/kiseki-bench-checkpoint/zero-sim/. Also small: telemetry motion.speed_mm_s on the first snapshot reports the jump from the unhomed origin to the bring-up position (786 mm/s artefact); skip it.


## Summary of Changes

User decision 2026-11-30: (A) corner tolerance tied to the merge tolerance, (B) cubic fit of dense stretches; both host only (crates/kiseki-machine/src/trajectory.rs FitOptions, QueueOptions::fit; no wire, evaluator or firmware change). The merge check runs on the emitted polynomial, so the error bound is unchanged: merge tolerance + 0.01 µstep + rounding (1.4 µm at 80 steps/mm on USB). Tests: legacy fit reproduces the recorded stream bit for bit; fitted stream within the bound of the exact stream over the pinned job (worst 0.101 of 0.122 µstep); sampled ideal bound for both fits at tolerance 0, 0.1, 0.25; step cap; cubic helpers; UNSHAPED_STREAM re-recorded (430 -> 344 requests). Telemetry speed none while an axis is unhomed (786 mm/s first-snapshot artefact).

Measured on the simulator (docs/host-architecture.md 'Queue-time guarantee'): 1-tick segments 5-17 % -> 0; dense job at max-velocity 300: least queued 27.9 -> 103.9 ms (mzv: 77.8 -> 150); fast print 1200 mm/s: 48.0 -> 77.3 ms unshaped, 73.5 -> 102.8 ms with mzv; Ender and Trident test print 150 ms before and after, segments -16 to -22 %.

Still short: the fast print unshaped, 77.3 ms (0.25 s below) at the start of each layer's circle perimeter entered at about 350 mm/s from infill; the speed limiter's learned density lags there (ksk-4h5c). Hardware: test queue #185.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 185 (ksk-8a9j, todo)
