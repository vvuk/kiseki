# RP2040 PIO step output, redesigned (proposal)

Status: DECIDED (section 13), being built. This document replaces section
6 of [rp2040-motion-proposal.md](rp2040-motion-proposal.md) ("Stage (c):
a PIO step output") and its decisions 6 and 7 (section 14). Read that
section, those decisions, [../motion.md](../motion.md) "Step output and the
step-rate limit" and "Precise-interrupt step output", and
[../rp2040.md](../rp2040.md) "Two cores" first.

The stage (c) output as built on the unlanded branch `pico-pio-step`
(one 32-bit level word per 1 us slot, fed by DMA from a 512-word ring,
gated by a PIO countdown) does not fit the 100 us motion tick of the SKR
Pico. This document weighs five ways to a sub-tick step output against
the bench measurements, names the one that is built, and details it far
enough to build.

## Contents

1. What it is and is not
2. The measurements
3. What a printer gains from sub-tick placement
4. The options
5. The choice
6. The design: per-motor run words
7. Testing
8. Costs
9. Build plan
10. The branch `pico-pio-step`
11. Where this disagrees with older design text
12. Open points
13. Decisions
14. As built (D1)

## 1. What it is and is not

It is a step output for the RP2040 that places each step at its own time
inside the sample's window. The ideal times are the ones every precise
output in Kiseki already uses (`step_interval::Filler::entry`: equally
spaced along the sample's chord). It keeps the device's step count exactly
equal to what reached the pins in every stop and fault case. It keeps a
hardware bound on how long steps can continue once core 1 stops, and core
1 stays free of locks.

It is not a change to the wire, the evaluator or the host's mirror. The
`burst` output stays the default and stays available. Nothing here
changes the STM32 outputs.

## 2. The measurements

All on the SKR Pico V1.0 at 125 MHz, core 1 running only the motion tick,
bare board, no analyser. "typ" is the highest running mean of the tick
body, "max" the longest tick. Sources:
`~/proj/kiseki-docs/bench-results/skr-pico-tick-cost/` (burst) and
`.../skr-pico-precise-pio-cost/` (the branch's mode).

| quantity | value | basis |
|---|---|---|
| burst, 4 motors x 16 steps per tick | 38 typ / 45 max us | measured |
| burst, 4 x 25 | 46 typ / 53 max (rev4 65 max) | measured |
| burst per step of N, all motors together | 0.87 us | measured (fit) |
| entry lateness, any run | at most 1 us | measured |
| evaluation and bookkeeping, 4 motors, no step output | 10 to 12 us | derived from measured fits |
| tail (chore, guard, statistics) | 7 us | measured |
| segment-start term, 4 motors (rev4) | 8 to 10 us | measured (maxima) |
| slot mode, idle tick | 28 typ / 49 max; resolve + permit 17 | measured |
| slot mode, 4 motors at 1 step per tick | 89 typ | measured |
| slot mode, 4 x 16 | 137 (123 to 151) | projected from measured terms |
| slot mode split at 4 x 16: clear | 19 (9.5 per 16-pin ring) | measured |
| per-sample setup | 26 (6.5 per motor) | measured |
| placement | 29.6 (58 cycles per step) | measured |
| resolve + permit | 38 (19 cycles per changed slot, 21 per slot at idle) | fit, projected |
| begin (gate, TXSTALL, position) | 3 idle, 5.8 moving | measured |
| one motor's sample fill on the STM32G0 (also a Cortex-M0+) | 40 to 48 device ticks at 8 MHz = 320 to 384 cycles | measured (`step_interval::G0_COST.fill`) |

The slot mode also locked out on four motors from N = 2
(`StepRingOverflow`, `StepGateClosed`), overflowed after seconds on one
and two motors with the furthest write always at 307 slots, and spent 62
to 106 us in the first tick of four-motor motion. None of these is
analysed here: the chosen design has no renderer ring and no
resolve pass, so the questions do not carry over.

**Target.** At 4 motors x 16 steps the typical tick under 60 us and the
longest under the overrun guard's 87.5 us, with the measured 10 to 12 us
evaluation and 7 us tail as fixed terms. That leaves 41 us typical for
the step output and about 15 us between typical and longest (chore
maximum 8, segment start 8 to 10).

## 3. What a printer gains from sub-tick placement

`burst` emits a sample's steps right after its evaluation, one parallel
slot (0.87 us) per step, so a step is up to one tick (100 us) early or
late against its ideal time. The position is exact at every tick end
([../motion.md](../motion.md) "Step output"). The error in distance is at
most one tick of travel, `v x 100 us`:

| motion | steps/mm | step rate | burst error, at most | in steps |
|---|---|---|---|---|
| X/Y printing, 100 mm/s | 80 | 8 000 /s | 10 um | 0.8 |
| X/Y travel, 300 mm/s | 80 | 24 000 /s | 30 um | 2.4 |
| X/Y travel, 500 mm/s | 160 | 80 000 /s | 50 um | 8 |
| extruder, 15 mm3/s of 1.75 mm filament | 400 | 2 500 /s | 0.6 um of filament | 0.25 |
| Z, 10 mm/s | 400 | 4 000 /s | 1 um | 0.4 |

Every precise output has the chord error instead (`a T^2 / 8`, far below
a microstep) plus its rounding: 1 us for slot words, 8 ns for the design
built here.

What this means for a print:

- The burst error is a sawtooth at the 10 kHz tick rate, common to all
  motors in phase. Its mean (half a tick of lag on every axis) moves no
  line. The ripple lies far above the axes' mechanical resonances (tens
  to a few hundred Hz for belt-driven axes, an estimate), so its effect at
  the nozzle is expected to be well under a microstep. Not measured.
- The likelier effects are in the driver: the TMC2209 derives its
  velocity (`TSTEP`) from step spacing, which drives MicroPlyer
  interpolation, the stealthChop/spreadCycle switch and the StallGuard
  threshold. Bunched steps give it uneven spacing. Also possible: audible
  tones at the tick rate. None of this is measured in Kiseki.
- The same burst at the same 10 kHz is the default output of the SKR Mini
  E3 V3 (G0), the first target printer.
- The comparisons that would show a difference, hwtests 377 and 378
  (K-654, K-655: burst against precise-dma on the Sovol Zero, sound and
  accelerometer spectra, then a print), have not run.

**Building stage (c) costs a printer nothing it has today.** No printer
uses the SKR Pico (it is a bare board on the bench). `burst` on two cores
runs 4 x 25 with the longest tick at 65 of 87.5 us, and stays the default
and the fallback. What the output adds is an RP2040 output on par with
the STM32 precise outputs, which are themselves experimental, and the
chance to measure whether precise placement matters on prints, next to the
Sovol Zero hwtests that ask the same of the STM32 outputs.

## 4. The options

Common terms in every estimate: evaluation 10 to 12 us and tail 7 us
(measured); per moving motor a sample fill (`Filler::entry` and its
bookkeeping) of 2.6 to 3.1 us, which is the G0's measured 320 to 384
cycles at 125 MHz. The RP2040 runs from SRAM with no wait states, so this
is an upper estimate. "Cycles" are 8 ns system clock cycles.

### A. Slot words made cheaper

**A1: the built design with cheaper loops.** Generation marks instead of
the clear (about 2 cycles more per slot in the resolve), a hand-written
resolve of 10 to 12 cycles per slot (measured: 21) and 10 per changed
slot (measured: 19), placement at 25 to 30 cycles per step (measured:
58), renderer set-up halved.

| term at 4 x 16 | us | basis |
|---|---|---|
| begin | 5.8 | measured |
| resolve floor, 100 slots | 8 to 9.6 + 1.6 marks | estimate |
| changed slots, 128 | 10 | estimate |
| per-sample setup: fill 10.4 to 12.4 + renderer 6 | 16 to 18 | G0 measured + estimate |
| placement, 64 steps | 12.8 to 15.4 | estimate |
| permit | 0.5 | estimate |
| step output | 55 to 61 | |
| **whole tick** | **72 to 80** | |

A 2 us slot halves only the resolve floor (about 5 us less) and halves the
pulse rule's limit. **No combination of A1 meets 60 us typical by these
estimates.** It meets the guard. The per-slot floor is the resolve pass
over three set/reset slices, which the next variant removes.

**A2: block level words.** Keep the 1 us level word, the DMA ring and the
countdown gate, but drop the set/reset rings and the resolve. Each sample
window is exactly one 100-slot block of the ring. The tick fills the
block for the sample it evaluates with the rest word (every DIR level,
STEP low) by `stm` of four registers, then ORs each STEP bit into its
slot. A DIR change can only fall at a block start (samples change
direction only between windows), so it is part of the fill. The gate
arithmetic still holds: with a permit of 200 us pushed at the end of tick
`j` (blocks up to `j + 2` written), playback never stalls and never
reaches an unwritten block while every tick body ends within 100 us.

| term at 4 x 16 | us | basis |
|---|---|---|
| begin | 3 to 5.8 | measured |
| block fill, 100 words | 1.6 to 2 | estimate (Cortex-M0+ `stm`, 1 + n cycles) |
| fill per motor 2.6 to 3.1, block set-up 0.5 | 12.4 to 14.4 | G0 measured + estimate |
| placement: 16 to 30 cycles per step, 64 steps | 8.2 to 15.4 | estimate |
| permit | 0.5 | estimate |
| step output | 26 to 38 | |
| **whole tick** | **43 to 57** | rises 0.13 to 0.24 us per motor-step |

A2 meets the target and keeps decisions 6 and 7. It does not keep the
reason given for decision 6: the `step_ring` renderer and its tests are
replaced by a new block placer with its own rules (least period across
blocks, DIR hold, steps pushed past a block's end).

### B. Event words, one state machine

The tick merges the four motors' steps in time order into (delay, levels)
words for one state machine with `out pins, 32`. The program holds STEP
high for a fixed time and returns to a rest word kept in Y, so one event
per step suffices. Events closer than the pulse width must share an event
(a grouping window of about 0.5 us, as `precise-ring`). Word counts vary
per tick, so a DMA ring feeds it, and a ring replays: the countdown gate
stays.

| term at 4 x 16 | us | basis |
|---|---|---|
| begin, DMA, gate | 5.8 | measured (same mechanism) |
| fills | 10.4 to 12.4 | G0 measured |
| 4-way merge and write, 64 events x 30 to 40 cycles | 15.4 to 20.5 | estimate |
| permit | 0.5 | estimate |
| **whole tick** | **49 to 58** | rises 0.25 to 0.3 us per motor-step |

This is the event-word format that decision 6 rejected.

### C. One state machine per motor, a delay word per step

PIO0's four state machines each run one motor: a word is the delay to the
next step, STEP is side-set, DIR an `out` pin. A motor's steps are already
in time order, so nothing merges, and the machines share one program.
Sixteen steps a tick do not fit an 8-word FIFO between two ticks, so each
machine needs a DMA channel. A DMA ring replays, and the countdown gate
would need a fifth state machine in PIO0, which has four. A per-tick DMA
transfer count (a channel cannot be extended while busy) needs two
chained channels per motor: eight channels.

| term at 4 x 16 | us | basis |
|---|---|---|
| fills | 10.4 to 12.4 | G0 measured |
| a word per step, 64 x 12 to 16 cycles | 6.1 to 8.2 | estimate |
| DMA re-arm per motor, stall check | 1 to 2 | estimate |
| **whole tick** | **35 to 42** | |

Not slot words. Its weak point is the dead-man, which the next option
removes along with the DMA.

### D. One state machine per motor, run words (chosen)

As C, but a word pair describes a whole sample: the wait before the DIR
point, the DIR level, the step count, the wait to the first step and the
interval between steps. The sample's steps are equally spaced along its
chord, exactly the ideal times every precise output already computes,
so the state machine generates them itself. Two words per motor per
sample (one for a sample without steps) fit the 8-word FIFO with the
2-tick lead, so the tick writes the FIFOs directly: no DMA, no ring, no
gate. An emptied FIFO stalls the machine with STEP low, which is the
dead-man. Section 6 has the detail.

| term at 4 x 16 (and at any N up to the cap) | us | basis |
|---|---|---|
| begin: one FDEBUG read | 0.2 | count |
| fill and encode per motor 2.6 to 3.8, 4 motors | 10.4 to 15.2 | G0 measured + encoder estimate |
| **whole tick** | **28 to 35** | flat in N |

### Comparison

Timing figures are per step against its ideal (chord) time.

| option | whole tick, 4 x 16 typ | grows per motor-step | timing | dead-man bound | PIO, DMA | decision 6 / 7 |
|---|---|---|---|---|---|---|
| burst (now) | 38 measured | 0.22 us | up to 100 us early or late; 0.87 us spacing in a burst | not needed (no queue) | none | n/a |
| as built | 137 projected | 0.46 + 0.3 us | 1 us grid, skew 0, STEP high 1 us | 200.1 us after the last permit, any ring content | 2 SM, 2 DMA | kept |
| A1 | 72 to 80 | 0.2 to 0.4 us | as built | as built | as built | kept |
| A2 | 43 to 57 | 0.13 to 0.24 us | as built | as built | as built | kept (renderer not reused) |
| B | 49 to 58 | 0.25 to 0.3 us | 8 ns resolution, events within about 0.5 us grouped | as built | 2 SM, 2 DMA | 6 changed |
| C | 35 to 42 | 0.1 us | 8 ns, skew at most 1 cycle | weak: needs 8 DMA channels, no gate SM | 4 SM, 4 to 8 DMA | 6 and 7 changed |
| **D** | **28 to 35** | **0** | **8 ns resolution, at most 100 ns rounding at 25 steps, skew at most 1 cycle, STEP high 512 ns** | **300 us after the last tick entry for words the encoder makes; about 85 ms for any words** | **4 SM, no DMA** | **6 and 7 changed** |

The estimates of A1, A2, B and C rest on loops not yet written. D's only
uncertain term is the fill, which has a measured upper anchor on the same
core type.

## 5. The choice

D is the design for the RP2040's precise output. It is the only option
cheaper than `burst` itself, its cost does not depend on the step rate,
it places steps 125 times more finely than slot words, and it needs no
DMA, no ring and no gate, because an empty FIFO is already a dead-man.
It replaces decisions 6 and 7 of the RP2040 proposal (section 11).

It is built in three slices (section 9). The first is bench-only and is
measured before anything else is built on it. If its numbers are bad,
the work stops there and `burst` on two cores remains the RP2040's step
output.

## 6. The design: per-motor run words

### 6.1 Resources

| resource | use |
|---|---|
| PIO0 SM0 to SM3 | one per driven motor, motor `i` on SM `i`; all run one program |
| PIO0 instruction memory | 17 of 32 words |
| PIO1 SM1 to SM3 | analyser mirrors in a mirror image only (6.9) |
| DMA | none (the LED chain keeps channel 0) |
| RAM | per motor a cursor and a record of the queued samples, about 80 bytes in all; no ring |

A board with more than four motors would put motors 5 to 7 on PIO1 SM1
to SM3 with a second copy of the program (17 + the LED's 4 words), and
lose the mirrors. No RP2040 board in Kiseki has more than four. The Eddy
USB drives no motor and keeps refusing the option.

Each state machine has its own pin ranges (RP2040 datasheet, build
4c5ccacb2c2f, 3.2.5, printed p. 309), so non-contiguous pins need nothing
special. Side-set base is the motor's STEP pin, `SIDESET_COUNT` 1 without
the enable bit, which leaves 4 delay bits (3.5.1, printed p. 321).
`OUT_BASE` is its DIR pin, `OUT_COUNT` 1. Shift right, autopull off,
`FJOIN_TX` (an 8-word TX FIFO, 3.5.3, printed p. 323), clock divider 1.
A state machine writes only pins whose FUNCSEL is PIO0, and for a pin
written by none, the level holds (3.2.5).

### 6.2 Word format

| word | bits | field | unit |
|---|---|---|---|
| R (run) | 0 to 14 | `W`: wait before the DIR point | cycles, 0 to 32 767 |
| | 15 | DIR level | |
| | 16 to 20 | `n`: steps in this run, 0 to 31 | |
| | 21 to 31 | zero | |
| P (placement), only when `n > 0` | 0 to 13 | `S`: wait from the DIR point to the first rising edge | cycles, 0 to 16 383 |
| | 16 to 29 | `I`: interval less the loop's fixed 67 cycles | cycles, 0 to 16 383 |

The encoder keeps bits 14, 15, 30 and 31 of P zero. The PIO reads 16
bits for `S` and `I`, so a malformed word can reach 65 535 there (6.6).
A sample of more than 31 steps (above the advertised cap of 25, only when
`Late` is already raised) is split into runs of at most 31.

### 6.3 Program

Clock divider 1, so one PIO cycle is one system cycle (8 ns). Side-set
happens in the first cycle of an instruction even when it stalls (3.2.4,
printed p. 309), so a machine stalled at `pull` holds STEP low. Encodings
follow Table 373 (3.4.1, printed p. 312); `jmp` conditions `!y` and
`y--` are in 3.4.2 (printed p. 313).

```
; side_set 1 (STEP), out pins = DIR, shift right, wrap 0..16
 0  top:  pull block        side 0        ; R; stalled here: STEP low
 1        out x, 15         side 0        ; W
 2  w1:   jmp x-- w1        side 0        ; W + 1 cycles
 3        out pins, 1       side 0        ; DIR point
 4        out y, 5          side 0        ; n
 5        jmp !y top        side 0        ; a run with no steps ends here
 6        jmp y-- 7         side 0        ; Y = n - 1
 7        pull block        side 0        ; P
 8        out x, 16         side 0        ; S (bits 14, 15 zero)
 9  w2:   jmp x-- w2        side 0        ; S + 1 cycles
10  hi:   nop               side 1 [15]   ; rising edge
11        nop               side 1 [15]
12        nop               side 1 [15]
13        jmp !y top        side 1 [15]   ; 64 cycles high; last: to top
14        mov x, osr        side 0        ; X = I (OSR holds I now)
15  w3:   jmp x-- w3        side 0        ; I + 1 cycles
16        jmp y-- hi        side 0        ; Y-- (Y > 0 here)
```

Cycle accounting (cycle 0 = the cycle `top` pulls R):

| quantity | cycles |
|---|---|
| a run without steps | `W + 6` |
| DIR point | `W + 3` |
| first rising edge | `W + S + 10` (DIR setup `S + 7`) |
| step period | `I + 67` (least 67 = 0.54 us) |
| STEP high | 64 = 512 ns |
| after the last rising edge to the next `top` | 64 (STEP falls at `top`) |

Pulse rules, those of `step_interval::PlayTiming` on the G0:
STEP high 512 ns (the TMC2209 needs about 100 ns), DIR setup and hold at
least 1 us (125 cycles), least step period 2 us. The encoder enforces
them; the program alone guarantees only the high time and 0.54 us. The
pulse rule's limit is 50 steps per tick; the cap stays 25
(`MAX_STEPS_PER_TICK`).

### 6.4 The encoder (core 1, every tick)

All arithmetic is in system cycles on a wrapping 32-bit counter whose
origin is the arm instant (6.5); a device tick is exactly 125 cycles,
both clocks come from the 12 MHz crystal, so they never drift. Per motor
the encoder keeps `cursor`, the cycle at which the machine will pull its
next R.

For each sample (fw-core's `step_timed`, evaluated `LEAD_TICKS` = 2 ticks
ahead as on the STM32 precise outputs):

1. `Filler::entry` gives the first step's device tick and Q.16 fraction,
   the Q.16 interval and the signed count. Convert: `r1 = (first - T0) x
   125 + (frac x 125) >> 16 - c0`, `P = round(interval x 125 / 2^16)`.
2. Clamp `r1` to the rules: at least 2 us after the previous rising edge;
   on a direction change, the DIR point at least 1 us after the previous
   fall (`cursor`) and `r1` at least 1 us after it. A step later than its
   window end plus 2.5 us counts as late (the G0's rule).
3. Write `W = dir_point - cursor - 3`, `S = r1 - dir_point - 7`,
   `I = P - 67`, then R and P into the motor's TX FIFO. A sample without
   steps writes one R with `W` up to the window's end.
4. `cursor = r1 + (n - 1)(I + 67) + 64`. Record `(r1, I, n, dir)` in the
   motor's record of queued samples (four entries).

Step `i` lands at `r1 + i (I + 67)`. Rounding `P` to whole cycles costs at
most half a cycle per step, so at most 12 cycles (100 ns) at the 25th
step; every sample starts afresh from its own `r1`, so nothing
accumulates across samples. Motors armed together share cycle 0, so equal
ideal times give the same cycle on every motor: skew at most 1 cycle.

**FIFO room.** During tick `j` a machine plays the window that tick
`j - 2` encoded (at most 2 words left), the next window waits (2 words),
and tick `j` adds 2: at most 6 of 8. A catch-up tick adds 2 more: 8. The
encoder reads `FLEVEL` before writing; whatever does not fit waits in a
per-motor software queue of 8 words, written first in the next tick (only
reachable above the cap, with `Late` raised). `FDEBUG.TXOVER` set means
this rule was broken: `InternalError`.

### 6.5 Arming

At boot, after the motion state is installed, and after each lock-out is
cleared:

1. Configure the four machines (disabled); exec `nop side 0` and a `set
   pins` with `SET_BASE` = DIR to load STEP low and DIR at its current SIO
   level into the PIO output latch; then move STEP and DIR to FUNCSEL
   PIO0. No edge (the pattern of the branch's arm).
2. Write one R per machine: a run without steps up to the next tick
   boundary.
3. Spin until `TIMERAWL` changes (at most 1 us), then write CTRL with
   `SM_ENABLE` and `CLKDIV_RESTART` for all four (3.7, Table 377, printed
   p. 356): the machines start in the same cycle, `c0` cycles after that
   device tick `T0`.

The machines then run for as long as the image runs. A tick at idle
writes one R per motor (a run without steps to the next window's end),
so an armed machine never stalls in normal operation. Underrun is
detected, not prevented (6.7).

### 6.6 Dead-man

If core 1 stops writing words, each machine plays what its FIFO holds
and stalls at `pull` with STEP low. No CPU and no DMA take part.

- **Words the encoder makes.** The last tick `j` wrote the sample whose
  window ends at `t_j + 3T`. The machine stops by then, plus at most the
  clamp of 6.4 (a few us). **Last edge at most 300 us after the last
  tick's entry.** The as-built gate gives at most 287.6 us after the same
  entry (200.1 us after a permit pushed up to 87.5 us into the tick).
- **Any words.** `out x, 16` and `mov x, osr` read 16 bits, so a
  malformed P word can hold `S` and `I` up to 65 535. The widest pair
  lasts `W + S + 31 (I + 67) + 75` cycles, at most 32 767 + 65 535 +
  31 x 65 602 + 75 = 2 132 039 cycles = 17.1 ms. The OSR and 8 FIFO words
  hold at most five such pairs: **at most about 85 ms**, below stall layer
  2 (100 to 150 ms) and the watchdog (500 ms). The countdown gate bounded
  this case at 200 us; D does not.
- A machine never leaves STEP high: every instruction that can stall has
  `side 0`, and the high phase is a fixed 64 cycles.
- ENABLE stays on SIO, as now; heaters and fans are untouched.

A variant keeps a countdown gate as decision 7 chose: three motors on
PIO0 with a gate state machine, the fourth on PIO1 with a second gate,
each rising edge preceded by `wait 0 irq 0`. It costs one more permit
write per tick, the mirrors (PIO1 would be full) and a split of the
motors across blocks. Not recommended: the case it adds (core 1 writes
malformed words and then stops) is bounded at 85 ms anyway.

### 6.7 Stops, faults and accounting

The rule in [../decisions.md](../decisions.md): an ordinary stop plays
placed steps out; steps are dropped only where the firmware no longer
trusts itself, and then counted.

| event | action | position |
|---|---|---|
| ordinary stop (halt, triggered stop, host loss, `StopMotion`) | nothing: the queued samples play, at most the lead plus the current window (300 us) | exact: every counted step plays |
| lock-out or `Shutdown` (core 1) | exact halt (below), drop the queued samples | exact: played counted, the rest dropped and counted |
| stall of the stream (`FDEBUG.TXSTALL`) | re-anchor, section 13 decision 4 | exact either way |
| stall layer 2 (core 0: core 1 stopped) | recoverable force: STEP and DIR to SIO, STEP low. The FIFOs have already drained (6.6) | position no longer trusted: `MotionStalled` needs a reset, as now |
| panic, HardFault, bootloader (either core) | terminal force: OUTOVER on STEP | as now |

**Exact halt** (core 1, no lock):

1. Read SysTick's current value, write CTRL with `SM_ENABLE` cleared for
   all four machines, read SysTick again. Core 1's SysTick counts system
   cycles and its period is one motion tick, so the two reads bracket the
   instant `e` the machines stopped to a few cycles.
2. Per motor read `SMx_ADDR` (3.7, Table 393, printed p. 362).
3. Played = the recorded rising edges before `e`. A rising edge inside
   the bracket counted if and only if the address is in the high phase
   (10 to 13). Edges are at least 2 us apart and the high phase lasts
   512 ns, so the bracket and the address settle every case.
4. Move STEP and DIR to SIO at their current levels, then STEP low (a
   falling edge only). Clear the FIFOs by toggling `FJOIN_TX`, which
   discards their contents (3.5.3, printed p. 323), and `SM_RESTART`.
   Drop the queued samples with their counts.

The last rising edge is at `e`, a few cycles after the decision, as with
the as-built halt.

**Underrun.** A machine stalls only when its next word is missing, that
is when a tick comes more than about 1.5 periods late (the window it
needed was due from the tick before). `TXSTALL` (3.7, printed p. 357) is
sticky. The next tick's begin reads it before writing. A stalled machine
sits at `pull` (address 0 or 7), so every step before it has played and
none after it, and the count stays exact. What follows is decision 4 of section 13.

**Re-anchor**: write the missing samples with `W` computed from
SysTick at the write, so the machine starts at once and the timeline is
again on the device clock. Steps already due play late, counted as
`late_steps` and as one slip. This is the rule in decisions.md that an
isolated step-timing slip never stops motion. At idle the same code
replaces the as-built's silent re-arm.

### 6.8 Core 1 rules

Core 1 does plain stores to TX FIFOs, a load of `FLEVEL` and `FDEBUG`, a
write-one-to-clear of `FDEBUG`, CTRL writes (arm and halt only),
`SMx_ADDR` loads and a FUNCSEL read-modify-write at a halt. Nothing
masks interrupts, spins on a lock or logs. Core 0 never writes PIO0; its
forces use OUTOVER and FUNCSEL, as now. The race noted in the branch's
review (core 0's recoverable force against core 1's arm) remains and gets
the same fix: the arm refuses while core 0's force flag is set.

### 6.9 Mirrors

Run words carry no mirror bits. In a `stepper-mirror` image PIO1 SM1 to
SM3 each run one instruction, `mov pins, pins`, with `IN_BASE` = the
mirrored STEP or DIR pin and `OUT_BASE` = the mirror pin (GPIO0, GPIO1,
GPIO29): the mirror follows the pin about 3 cycles later with no CPU.
That a PIO reads a pin muxed to the other PIO is from 3.2.5's "can
observe their input levels" and is confirmed on the analyser in D2.

### 6.10 Selection

`firmware { step-output "precise-pio"; }`, RP2040 only, as on the
branch. In D1 the build refuses it outside a `bench-stream` image. The
limit model `RP2040_PIO_COST` becomes `other + m x fill` with no step
term, so the advertised limit is the cap of 25 for one to four motors.

## 7. Testing

### 7.1 Host tests (fw-support, `cargo test`, no hardware)

The branch's PIO interpreter, extended with side-set, `jmp !y`, `jmp
y--`, `out` to pins, X and Y, `mov x, osr`, wrap, FLEVEL, TXSTALL and
TXOVER, runs the program words themselves.

| test | asserts |
|---|---|
| encodings | each program word against Table 373's fields |
| placement | random entries over 10 000 samples: every rising edge at the encoder's cycle, `n` per sample, DIR level at each edge, 64 cycles high, DIR setup and hold at least 125 cycles, period at least 250 |
| against ideal | each edge within `i / 2` cycles of `step_interval`'s ideal time, or clamped and counted late by the rule |
| FIFO room | lead 2 with catch-up and reversals: never more than 8 words; above the cap the software queue keeps every step |
| dead-man | stop writing at a random tick: last edge at most `t_j + 3T` plus the clamp; random words: within the 85 ms bound, STEP never high for more than 64 cycles |
| exact halt | halt at every cycle of a sample with brackets of 0 to 16 cycles: the count from bracket and address equals the interpreter's edges |
| underrun | 1 to 3 missing ticks: positions exact, stall seen, re-anchored edges on the device clock |
| stops | ordinary stop plays out; lock-out drops and counts |

### 7.2 Simulator (virtual time, D3)

`SimStepOutput::PrecisePio`: the same encoder, and a decoder that turns
R and P words into edge times on the simulated device. Switches for a
missing tick and a halted machine. An end-to-end test on
`configs/sim/cartesian-skr-pico.kdl`: home, print `data/test-data/`
G-code, bit-exact mirror, the advertised limit kept.

### 7.3 Bench, before the rest is built (D1)

Bare board, USB only, no analyser, `ks-device tick-bench` on a D1
`bench-stream` image, against the burst image of the same tree:

| run | pass |
|---|---|
| idle minute, with and without USB traffic | whole tick typ at most 10 us; no stall, no TXOVER |
| `--profile s`: steady1 to steady4 and rev4, N = 1 to 25 | 4 x 16 typ under 60 us (expected 28 to 35), every max under 87.5; slope of the tick over N under 0.1 us per step; positions bit-exact |
| the fit | per-motor intercept = fill cost; if above 6 us, stop and report before D2 |
| segment start (rev4 maxima) | within about 10 us of steady4's |

The StepDma page carries the fill time and the counters (samples, steps,
late, stalls, TXOVER), as the branch's bench image did.

### 7.4 Hardware tests (D2, analyser)

Replacing hwtests 453 to 456 (K-1063 to K-1066), rewritten with D2:
edge times against the ideal (at most 0.2 us), skew between motors with
equal ideal times (at most 16 ns), STEP high 512 ns, DIR setup and hold
at least 1 us; the dead-man with the tick stopped by a bench command
(last edge at most 300 us after the last tick marker); lock-out counts
against counted edges; a provoked late tick of 250 us (re-anchor); the
mirrors.

## 8. Costs

| cost | D | branch as built |
|---|---|---|
| flash and SRAM code | about +3 KB (encoder, program, halt) | +15 KB |
| RAM | about 80 bytes | 2 KiB level ring, 4 KiB renderer rings |
| wire, evaluator, `SCHEMA_HASH` | none | none |
| CPU, 4 x 16 | 28 to 35 us whole tick (estimate) | 137 projected |
| CPU, idle | about 8.5 us (burst's 8 plus four stores) | 28 measured |
| PIO, DMA | PIO0 four machines, 17 instructions; no DMA | PIO0 two machines; DMA 10 and 11 |

## 9. Build plan

| slice | what | crates | size |
|---|---|---|---|
| D1 measure | program words, encoder, interpreter tests (7.1 rows 1 to 4), arm, FIFO writes, TXSTALL to a lock-out without exact counts; option allowed only in `bench-stream` images; bench statistics; one test config | fw/kiseki-fw-support, fw/kiseki-fw-rp, fw/test-configs, kiseki-config (accept the value), kiseki-fwbuild (pinned), scripts/check-fw-config.sh | about 1 000 lines |
| D2 stops and faults | exact halt, forces, re-anchor, ordinary stops, the rest of 7.1, `RP2040_PIO_COST`, mirrors on PIO1, the option for printer configs, docs, hwtests rewritten. Safety-critical: opus build, review and delta review | fw-support, fw-rp, kiseki-config, docs | about 900 |
| D3 simulator | 7.2 | kiseki-sim, kiseki-machine, kiseki-gcode (test) | about 400 |

D1 is measured on the bench (7.3) before D2 starts. Its whole value is
the fill figure and the flat slope. The estimate is a whole tick of 28 to
35 us at 4 motors x 16 steps, flat in the step count; `burst` measures
38 us. D2 does not start unless, on the bare board:

- the whole tick at 4 x 16 is under 60 us (the limit of 7.3); a result
  above 38 us means the design does not beat `burst`, and the user
  decides whether to go on;
- the per-motor fill cost (the intercept of the fit) is at most 6 us;
- the slope of the tick over the step count is under 0.1 us per step;
- no tick exceeds 87.5 us, and positions are bit-exact;
- no TXSTALL, TXOVER or lock-out in the idle minutes.

D2 also has to settle two things D1 leaves open (section 14):

- **Zero-step samples of a running stream** are filled only to the newest
  window's start, about 90 us of margin before a stall against about
  190 us for an idle motor. Filling to the window's end needs the
  stream's next sample time per motor.
- **The two-sample tick.** With two samples for every motor the tick body
  is about 92 to 96 us, above the 87.5 us guard. The cost model has to
  cover that tick for every motor, evaluation included, or catch-up has
  to be limited so that it fits the guard.

Any other result stops the work after D1 with a report. Each slice has an
issue, a step of stage (c) in the plan: K-1076 (D1), K-1077 (D2) and
K-1078 (D3). K-963 holds the stage and the decisions. The cost model
(K-1068) and the late-tick tolerance (K-1069, decision 4's re-anchor) are
part of D2, and D3 replaces the simulator issue K-1067.

## 10. The branch `pico-pio-step`

Do not land it. Keep the bookmark as a reference until D2 lands, then
delete it and its workspace. The D1 builder starts from `main` and copies
what survives with `jj restore --from <change> <paths>`:

| change | content | fate |
|---|---|---|
| `ntswtnvl` | fw-support: program, resolve, virtual ports, permit rule, `step_ring` const generic `G`, interpreter tests | keep the interpreter (extend, 7.1); drop the rest |
| `xyumrslz` | fw-rp output, host option plumbing | keep: `precise-pio` in kiseki-config and its refusals, the schema enum, `STEP_STREAM_PIO`, the `check-fw-config.sh` lines, the edge-free move to PIO0, the forces, the core 0 panic re-force; drop: DMA ring, gate, `PioOut` |
| `uupkmpnw` | docs | rewrite in D2 |
| `kvomyrnu` | fix-round WIP: `Playback`, `PioHw`, playback tests | keep the `PioHw` pattern (registers in the image, a model in tests); drop `Playback` |
| `pnsolwkp` | bench image and statistics | keep the test config, the statistics words and their StepDma page, the bench limit's const assert |

## 11. Where this disagrees with older design text

[rp2040-motion-proposal.md](rp2040-motion-proposal.md), which carries a
pointer to this document:

| that proposal says | this proposal |
|---|---|
| 6.2, decision 6: one 32-bit level word per 1 us slot through `out pins, 32`, fed by DMA | two run words per motor and sample into four state machines' FIFOs, no DMA |
| 6.2: event words "timeline slip on any underrun", not recommended | an underrun stalls at a sample boundary, `TXSTALL` shows it, and the count stays exact |
| 6.3, decision 7: a PIO countdown gate on SM1 | the FIFO drain bounds steps (6.6); no gate state machine |
| 6.4: `Shutdown` disables SMs and aborts DMA | exact halt by CTRL, SysTick bracket and `SMx_ADDR` (6.7) |
| 6.5: about 15 steps per tick for four motors, from a placement cost per step | the tick has no per-step work; the cap of 25 holds for one to four motors |
| 8: the simulator copies precise-dma with a 9-slot read-ahead | the simulator runs the encoder and a word decoder (7.2) |

## 12. Open points

1. CLOSED: the fill cost on the RP2040 (`Filler::entry` and the
   encoder) is measured: 2.85 to 3.6 us per moving motor (section 14).
2. OPEN: the arm offset `c0` and the halt bracket's width under core 0's
   bus traffic; the interpreter assumes a fixed offset, the D2 analyser
   test measures it.
3. OPEN: whether a PIO1 machine reads a pin muxed to PIO0 (6.9); D2.
4. OPEN: whether three ticks of lead (FIFO 8 of 8 in a catch-up tick)
   would be worth the longer play-out of ordinary stops. PROPOSED: two,
   as every STM32 precise output.

## 13. Decisions

Taken by the user on 2026-12-17, after reading the design.

1. **Build now.** D1 is built now and measured with `tick-bench`; D2 and
   D3 follow if D1's numbers hold (section 9). The earlier advice to
   defer stage (c) is not taken.
2. **The design: D**, one PIO0 state machine per motor fed with run
   words. It replaces the slot words of decision 6 of the RP2040
   proposal.
3. **The dead-man: the FIFO drain.** An empty FIFO stalls the state
   machine with STEP low: 300 us after the last tick for encoder-made
   words, about 85 ms for any words. It replaces the PIO countdown gate
   of decision 7. No gate state machine and no DMA.
4. **A stalled stream while moving** (a tick more than about 1.5 periods
   late): re-anchor on the device clock, count the late steps and one
   slip, motion continues. An isolated slip never stops motion, so there
   is no lock-out.
5. **The branch `pico-pio-step`** is not landed. Its bookmark stays as a
   reference until D2 lands.
6. **Mirrors:** PIO1 copy state machines on GPIO0, GPIO1 and GPIO29 keep
   the analyser mirror pins in a precise-pio image.

## 14. As built (D1)

Slice D1 is built: `kiseki_fw_support::pio_run` (program, word format,
encoder, host tests on a PIO interpreter) and `kiseki-fw-rp`'s
`pio_step.rs` (registers only). The option is accepted by the config
and refused by `kiseki-fwbuild` and by the firmware build script for any
image that is not `bench-stream` (so also `motors-only`, ENABLE never
driven, no driver traffic). Test config
`fw/test-configs/skr-pico-precise-pio-bench.kdl` (limit 25). An earlier
build has been measured on the bare board without an analyser (below), so
nothing is known about the pins' waveform.

**Program and words** as 6.2 and 6.3, at offset 0 of PIO0, one machine
per motor (motors 0 to 3 on SM0 to SM3). The interpreter runs the
program's words and confirms the cycle table of 6.3 (DIR at `W + 3`,
first edge at `W + S + 10`, period `I + 67`, high 64, a run without steps
`W + 6`). A step lands at `r1 + i P` with `P` the rounded period: at most
half a cycle per step plus half a cycle for `r1`, so 12.5 cycles
(100 ns) at the 25th step, as 6.4 says. No division anywhere on the
path: the Q.16 interval and fraction of `Filler::entry` are converted
with one multiply each, and a motor slower than 1/256 step per tick gets
its first crossing from a 16-step shift and subtract (the same value as
the 64-bit division it replaces).

**The tick's time.** fw-core decides which samples are due against the
tick's scheduled time on the SysTick grid (`tick_grid`, anchored on the
first trigger as on the STM32), not against the timer read after the
intake. Each tick moves that time by exactly one period and each
evaluated sample moves its motor's next sample by one period, so a tick
evaluates at most one sample per motor. Two (fw-core's catch-up limit)
come only after a lost trigger, which needs a body longer than a period,
or for a stream that arrived less than about the lead (200 us) before its
start. The tick's start, the horizons below and the arm use the same
time.

**Fill horizons.** A motor with a stream running or queued (fw-core's
`motor_busy`) is filled with runs without steps up to the newest
window's start (the scheduled time plus the lead): its next window may
start anywhere after it, because a stream's start time is the host's and
is not on the tick grid. A motor with no stream is filled one period
further, to the newest window's end: its next stream reaches fw-core
through a later tick's intake, so a window before that end could only be
one whose stream arrived with less than the lead plus a period (300 us)
to spare; its first steps would then come up to a period late (counted,
positions exact). A moving motor's machine holds its own windows to
their ends. So after a tick the machines hold work until at least the
newest window's start less 10 us for a busy motor without steps there,
until 290 us after the tick's scheduled time for an idle motor, and
until the end of the newest window it was given for a moving one. A
tick whose writes come more than about 90 us late (190 us for an idle
motor) can let a machine stall; the re-anchor below takes it up. A motor
whose running stream has a sample without steps (Z, the extruder, the
slow ends of moves) is busy, so it is filled only to the window's start
and has about 90 us of margin.

**Choices beyond 6.4:**

- `S` takes as much of the gap from the cursor as fits (16 383 cycles),
  `W` the rest, so P is pulled early in its run; on a direction change
  `W` covers the DIR hold and `S` at least the DIR setup. A gap above
  `W` and `S` together (393 us) is spent first in runs without steps.
- **Tail runs.** A run ends 64 cycles after its last edge. When the rest
  of its window is at least 10 us, a run without steps follows to the
  window's end, so the next tick's words come before the machine needs
  them. Every run without steps ends 10 cycles before its target, so a
  step due exactly at a window's start (a backward step from a whole
  position) keeps its cycle. A sample takes two or three words. At a
  tick's writes a FIFO holds the current window's last word, the next
  window's three and this tick's three: 7 of 8. A tick that evaluates two
  samples for a motor fills it: 8 of 8 is within the rule, the room
  check keeps it there, and nothing is lost when it does.
- **Two paths.** The common sample (same direction, 1 to 31 steps, the
  period within the rules, the first step within `S` of the cursor and
  not held back by a rule, room for three words) takes a straight path
  out of line, the rest the general one. Both write the same words for
  every sample the straight path takes (host-tested against each other on
  random samples and on whole runs). The rules are compile-time constants
  of the cycles per device tick.
- **No room:** a sample whose R and P do not both fit is not written and
  its steps are counted `lost` (the cursor stays). There is no software
  queue.
- **Stall and re-anchor:** a cursor at or before the present cycle (from
  the device tick, 1 us resolution, read right before the encoder) means
  the machine may wait at `pull`. The encoder moves its cursor to the
  present cycle plus 94 cycles, the middle of the window in which the
  store restarts the machine, and counts it (`rearms`). The restarted
  timeline is right to about 0.6 us. The pulse rules do not depend on
  that: the least period and the DIR hold are counted from the machine's
  pull of the next R, which comes no earlier than the end of its last
  run, and only runs the machine plays use them up. A re-anchor leaves
  them as they are, so no sequence of stalls and re-anchors brings a
  period, a STEP low time or a DIR hold below the rules (host-tested with
  close re-anchors and a varying store delay). A restarted motor's first
  step can come up to one least period (1.5 us) later than the rule
  alone needs. No step is lost. TXSTALL and TXOVER are read and counted
  each tick. No fault is raised: D2's re-anchor (from SysTick) and its
  accounting replace this. The lock-out of section 9's D1 row is not
  built.
- **Halt** (fw-core's `discard_steps`, on a lock-out or `Shutdown`): one
  CTRL write disables the machines, `jmp 0 side 0` is executed on each
  (STEP low), FJOIN_TX is toggled (FIFOs emptied), the machines are
  restarted and the next tick arms again. A halt inside the high phase
  cuts that pulse short of 512 ns. The steps that were queued are
  neither played nor counted, so positions are exact only for runs
  without a halt. STEP and DIR stay on PIO0 for the life of the image:
  core 0 moves them there at boot, and nothing moves them back.
- **Ordinary stops and host loss** play out (at most about 300 us); then
  the machines go on with runs without steps. A guard trip stops the
  tick; the FIFOs drain and every machine stalls with STEP low.
- **Forces** are not changed (D2): the recoverable force's SIO writes do
  not reach the PIO pins (the drain bounds them, and ENABLE is never
  active in a bench image); the terminal force's OUTOVER covers STEP. The
  panic path's second force is not brought over, so every image but the
  bench one is unchanged.
- The arm offset is an estimate of 6 cycles (open point 2).
- `late` counts every step of a run whose last step is late.
- A printer config may name `precise-pio`; the simulator runs it as
  `burst`, and `cargo fw` refuses its build (D3 replaces the simulator's
  mapping).

**Counters on the `StepDma` page** (its fields, D1's meanings):
`steps` written, `moved` by a rule, `late`, `dir_changes`, `lost`,
`dropped` = TXOVER flags, `ahead_max` = most words one FIFO held after a
tick's writes (an upper bound; 8 after a two-sample tick), `gate_trips`
= halts, `rearms` = restarted stalls, `desyncs` = TXSTALL flags. `fill`
is the output's own work per tick: the tick's start (grid, flags,
levels), every sample's hand-over, encode and FIFO writes, and the end's
fills, timed with core 1's SysTick. The busy mask the end needs is
computed outside it (about 10 cycles per moving motor, 25 per idle one).

**Cycles counted from the linked bench image** (Cortex-M0+ table,
datasheet 2.4.3; loads and stores 2 cycles, peripheral wait states not
added; not measured):

| part | cycles | us |
|---|---|---|
| one sample, straight path (`push`: chord, `Filler::entry`, conversion, encoder, R and P), no tail / a tail run | 451 / 464 | 3.6 / 3.7 |
| of which the hand-over before the encoder (chord, entry, placement, timing) | 248 | 2.0 |
| a change of speed adds `recip_change`: the reciprocal kept / one Newton step / reseeded | 149 / 165 / 170 | 1.2 / 1.3 / 1.4 |
| a motor below 1/256 step per tick: the first crossing (`first_slow`, no helper call) | 221 | 1.8 |
| a reversal: the general path (after the straight path refuses, about 45), with a tail | 364 | 2.9 |
| tick start, armed, no flags (grid included) | 175 | 1.4 |
| tick end, four motors with streams, past their horizon | 276 | 2.2 |
| tick end, four idle motors (one fill word each) | 388 | 3.1 |

**What a tick costs, counted.** At 4 x 16 (and at 4 x 25: nothing
depends on the step count up to 31) the output's own work is 175 + 4 x
451 to 464 + 276, about 2 270 cycles or 18 us, and 23 us when every motor
accelerates.

**The longest tick, by construction.** A tick evaluates at most one
sample per motor, or two after a lost trigger or for a late stream (above).
A motor gets at most 8 words per tick (the FIFO room), so the general
path writes at most four runs for it. A sample of up to 31 steps, one
run, costs at most about 910 cycles (the hand-over 248, the slow motor's
first crossing 221 and the reciprocal's slow branch, the straight path's
refusal, the general path with a reversal and a tail). A further run or
a run without steps before a gap of more than 393 us adds about 150
cycles, within the eight words; the horizons above leave no such gap in
normal operation. The output's own work in a tick is therefore at most
about 4 x 910 + 175 + 388 = 4 200 cycles (34 us), and about 7 800 cycles
(63 us) in a tick with two samples for every motor, which only a lost
trigger (a tick that already overran) or a late stream brings.
With fw-core's evaluation of eight samples (about 20 to 24 us) and the
tail (7 us) such a tick body is about 92 to 96 us, above the overrun
guard's 87.5 us. In a bench image a guard trip locks out: the tick stops
and every machine drains and stalls with STEP low, which is safe. D2's
cost model has to bound this tick.

**Measured on the bare board** (four motors, limit 25, `ks-device
tick-bench`, against `burst` from the same tree):

| quantity | precise-pio | `burst` |
|---|---|---|
| whole tick, median of the running means, 4 motors | 36 to 37 us at every N | 38 us at N = 16, 46 us at N = 25 |
| whole tick, highest running mean | 43 us (37 us at N = 1) | the same as its median |
| longest tick, 4 motors, steady | 48 to 50 us at every N | 45 us at N = 16, 52 us at N = 25 |
| idle tick, typical | 14 us | 8 us |
| hand-over per moving motor (median) | 2.85 to 3.6 us | |

No tick was above 60 us in 200 runs; the longest was 59 us, on reversing
moves. Positions were bit-exact in every run, with no stall, no TXOVER, no
lost step and no halt.

Open: in steady runs from N = 2, one running-mean snapshot in five reads
about 6 us above the median at four motors (about 1.7 us per moving
motor). It does not appear at N = 1 or on reversing moves, and the cause
is unknown. Two other observations are open. The device dropped up to 76
replies and reports over a session, against 0 to 19 with `burst`. On
reversing moves the count of steps moved by a pulse rule was twice, per
N, what the build without the straight path and the grid showed.

