---
# ksk-3380
title: 'Timed step fill: cut M0+ cost to the proposal''s estimate'
status: todo
type: task
priority: normal
created_at: 2026-11-30T03:16:38Z
updated_at: 2026-12-02T12:00:00Z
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

## Hand-shaped handler (branch handshape, 2026-11-30)

- [x] disassembly of the SKR timed image and the bench trace: top costs were loop-invariant hoisting of every motor's queue/state addresses into stack slots per entry (~30 instr), `Option<Entry>` through the stack into out-of-line `start` with spills (~80), hot fields beyond 124-byte offsets, 15-instruction lowest-bit search, two redundant TIM2 reads per event
- [x] reshaped: `repr(C)` hot words first, STEP word in the motor state, single-motor run straight-line, `take` from the queue into the state, multi-motor and continuing runs out of line, de Bruijn low bit, edge read reused as `now`; fill: queue high-water from the push's own length
- [x] bench harness: I/O as volatile words at fixed addresses (as MMIO); scenario 2 fixed to measure a step inside an entry; before measured with the same harness
- [x] QEMU cycles before -> after: inside an entry 471 -> 295, entry's last step + next taken 636 -> 385, kick 666 -> 592, four out of phase 755 -> 613, four in one write 1564 -> 1228; fill 1 motor 352 -> 326
- [ ] target 200 cycles/step NOT met: remaining cost mostly inherent; next steps would be the entry prepared by the fill (handler copies ready state) or assembly
- [x] full statistics' note_late moved after the falling edge (was inside the pulse: the 3.1 us pulse on the full mirror image); run_max includes the entry overhead (mean per entry can no longer exceed it)
- [ ] hardware #173: measure entry cost (G0_COST.entry 50 ESTIMATED), lead calibration (1 us likely shorter than compare-to-spin, ~14 ticks)

## Hardware results (#173, 2026-11-30, handshape 3c0428e9, SKR, no motor driven)

- [x] handler cost measured: 69.9 device ticks (about 560 cycles) per isolated step (profile a), 67.9 (d); four motors sharing an entry 112.8 per entry = 226 cycles per step. The QEMU count (385 cycles) undercounted the hardware. `G0_COST.entry` = 70; limits now SKR 2 steps/tick = 10 000 steps/s per motor, one motor 11 (PROPOSED)
- [ ] the target of 200 cycles per step is NOT met (about 560 isolated, 226 per step with four sharing an entry); next: the entry prepared by the fill, or assembly
- [ ] `lead` / `lead_kick` calibration (per chip, compare-to-spin latency plus margin)
- [ ] about 10 % of single-motor step intervals deviate by more than 1 us (up to +-4.5 us) in timed and burst builds: attributed, not proven, to interrupt-masked sections (Embassy time queue, USB driver, our PRIMASK sections); measure and bound them
- [ ] driven-motor tests

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 173 (ksk-2247, todo)
