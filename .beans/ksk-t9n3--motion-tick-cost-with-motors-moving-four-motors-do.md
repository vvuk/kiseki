---
# ksk-t9n3
title: 'Motion tick cost with motors moving: four motors do not fit the 20 kHz tick on the G0'
status: in-progress
type: bug
priority: critical
created_at: 2026-11-29T08:06:18Z
updated_at: 2026-11-29T08:06:55Z
---

Bench stream on the SKR Mini (2026-11-29, see ksk-9l68 for the table): one moving motor adds about 80 device ticks per tick (idle 53 -> 134-138 of 400); four motors replaying the test print cost 546 and fault (Late) within three ticks; each segment start costs 1400-1550 in one tick; enqueue handling holds the device lock up to 4517 ticks; entry lateness saturates its counter. The evaluator's per-tick step itself is three 64-bit additions and a shift, so most of the cost is around it.

- [ ] Profile the moving path with the bench image (per-phase and per-motor), find where the 640 cycles per motor per tick go.
- [x] Segment start: no validation or wide arithmetic in the interrupt (validated at enqueue). Measured: start spike 1524 -> about 240.
- [x] Enqueue: validate outside the device lock (built; hold measurement pending, #163).
- [ ] Target at 20 kHz on the G0: four motors typical under 50 % of the period, no tick over the period at a segment start.
- [ ] Each change measured on hardware with the bench image before the next.

## Stop 1 on hardware (2026-11-29, SKR Mini, level 2, period 400)

a: tick max 366, typical 141/145/155, fast 238 / 93-97-102, start ticks
236, overruns 0, bit-exact. d: tick max 474, typical 139/141/149, fast
425 / 91-94-99, start ticks 240, overruns 3, bit-exact. b run 1: device
latched `Motor(2) SequenceGap` (expected 94, got 95) while queuing; run
2: 337 overruns, host timed out on `kiseki/system/timing`. Before stop 1:
a 138/106/1557, d 134/102/1421, overruns 31 and 987. Lock holds: usb-handle
855 (a), 3255 (d). Reading: start spike fixed; the steady cost of one
moving motor (fast typical 97 vs idle 25: about 70 device ticks, 560
cycles) did not move. Table in #163.

## After stop 1 (branch movecost, not measured yet)

- Enqueue work before the lock (`SegmentWork`); lateness statistic fixed
  (longest single delay, lost ticks counted); counters for received-frame
  drops and segment-request hold/work; `check-tick-code.sh` guard.
- Static path count (disassembly of `fast_path_busy`): one moving,
  non-stepping motor executes about 85 instructions in its own loop body
  (advance: 4 x 64-bit state in memory, 13 loads, 10 stores, 1 literal
  load), but the busy fast path as a whole is about 350 instructions
  against the idle path (timed-wake scan of 8 slots, news checks, 4 motor
  iterations, groups, summary, reports), about 40 of them literal-pool
  loads from flash (each a data read at 2 wait states) and about 25 taken
  branches (prefetch refill). 560 cycles / 350 instructions = 1.6 CPI,
  plausible for an M0+ at 2 WS: the earlier 70-instruction count was the
  motor body only. Unconfirmed until the bench-lean and tick-in-ram runs.
- SequenceGap (b run 1): detail 0x005E005F = expected 94, got 95: segment
  94 never accepted. With the host's window (`next - done < depth`, done
  from completions) the ring cannot overflow, and no other refusal
  applies before a fault or a stop; the remaining causes are a dropped
  received frame (now counted: `received frames dropped`) or a refusal
  whose reply was lost in a full transmit channel. Not reproduced on the
  simulator (`--sim-bench` profile b streams clean). Next run decides.

