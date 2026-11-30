---
# ksk-3380
title: 'Timed step fill: cut M0+ cost to the proposal''s estimate'
status: todo
type: task
priority: normal
created_at: 2026-11-30T03:16:38Z
updated_at: 2026-11-30T08:16:39Z
---

Round A's fill (fw-support step_time) costs about 620 instructions per moving motor and 70 per step on thumbv6m (QEMU instruction count, docs/motion.md 'Timed step placement'), against the proposal's ~30 cycles per motor and 15..20 per step; an over-budget fill (two counting passes) about 24 000. Ideas: a non-generic fill for the common case with the frame pointer hoisted (register pressure: the loop spills), events counted per frame by the fill instead of popcount, the per-motor prologue (slot offset, window, clamps) folded, the budget passes reusing placements. Measure on the SKR with the bench profiles of round B first.

## Progress (round A fixes, 2026-11-29)

- [x] Repeatable bench: `fw/step-time-bench/run.sh` (thumbv6m, QEMU microbit, instruction counts per scenario; `PROFILE=n` per-address counts)
- [x] Event counter per frame (no popcount), 32-bit reciprocal, cached increment (no recompute at constant speed), tracks/stats in place, clamp-free fast path, absolute slot numbers (seal touches no track), budget by seal-time regrid (no counting passes)
- Results (instructions): idle 254 -> 111; 1 motor 1 step 1 340 -> 445; per motor ~600 -> ~248; per step ~75 -> ~40; typical 3x2 2 763 -> 1 230 (accel 2 865 -> 1 557); over budget 4x10 24 931 -> 6 189, 4x30 60 586 -> 13 934
- [ ] Per motor still ~250 (target 120-180) and over budget > 4 000: register spills on the M0+ (7 usable low registers, every loop spills) and ~80 instructions per regridded event. Next: run fill/seal from SRAM, hand-shaped loops (one frame base register), regrid on whole map words, measure cycles on the SKR (hardware queue #169)

## After the interval mechanism (2026-11-29)

The slot-table placement this bean targeted is gone. What remains: the
interval handler's step event costs ~285-330 QEMU instructions (fill
160-280 per sample); the four-motor limit (1 step/tick) is set by it.
Next: a hand-shaped hot loop for `Player::run` (motor state in registers,
no Option/bounds paths, one pass), target ~120 instructions per event.

## User decision 2026-11-30
Hand-shape the TIM2 handler hot path (target about 200 CPU cycles per step; measured about 630 on the lean bench image: 78.7 device ticks per isolated step, 50 per step when four share an entry) AND drop the G0 timed motion tick to 5 kHz. Not dispatched yet: the user asked to wait until the running agents finish, then pause.
