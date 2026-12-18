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
15. As built (D2, part 1)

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
| **D** | **28 to 35** | **0** | **8 ns resolution, at most 100 ns rounding at 25 steps, skew at most 1 cycle, STEP high 512 ns** | **300 us after the last tick entry for words the encoder makes (as built: up to 800 us, section 15); about 85 ms for any words** | **4 SM, no DMA** | **6 and 7 changed** |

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
  tick's entry** (as built: up to 800 us with a carried delay, about
  303 us with ticks on time; section 15). The as-built gate gives at most 287.6 us after the same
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
| ordinary stop (halt, triggered stop, host loss, `StopMotion`) | nothing: the queued samples play, at most the lead plus the current window (300 us; as built up to 800 us with a carried delay, section 15) | exact: every counted step plays |
| lock-out or `Shutdown` (core 1) | exact halt (below), drop the queued samples | exact: played counted, the rest dropped and counted |
| stall of the stream (`FDEBUG.TXSTALL`) | re-anchor, section 13 decision 4 | exact either way |
| stall layer 2 (core 0: core 1 stopped) | recoverable force: STEP and DIR to SIO, STEP low. The FIFOs have already drained (6.6) | position no longer trusted. On `burst` today a cleared `MotionStalled` lets motion resume (when core 1 recovered within the watchdog's 500 ms, or always with `watchdog "off"`); precise-pio locks out at the next move and stays off until reset (section 15) |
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
(last edge at most 300 us after the last tick marker; as built 800 us, section 15); lock-out counts
against counted edges; a provoked late tick of 250 us (re-anchor); the
mirrors. As rewritten (hwtests 453 to 456): the waveform on the mirror
pins against `burst`; the dead-man with core 1 halted through a debug
probe (last edge within the 800 us bound, about 303 us with ticks on
time); a triggered stop's and a lock-out's last edge and position;
underrun, late ticks, slips and `Late`.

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
| D2 stops and faults | exact halt, forces, re-anchor, ordinary stops, the rest of 7.1, `RP2040_PIO_COST`, mirrors on PIO1, the option for printer configs, docs, hwtests rewritten. Safety-critical: opus build, review and delta review | fw-support, fw-rp, kiseki-fw-core (one read-only accessor, section 15), kiseki-config, kiseki-device (the halt's self-test report), docs | about 900 |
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

Not landed. Its bookmark and workspace were kept as a reference until
D2 landed, then deleted and its changes abandoned (the operation log
still has them). The D1 builder started from `main` and copied what
survived with `jj restore --from <change> <paths>`:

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
   words (as built: up to 800 us with a carried delay, section 15),
   about 85 ms for any words. It replaces the PIO countdown gate
   of decision 7. No gate state machine and no DMA.
4. **A stalled stream while moving** (a tick more than about 1.5 periods
   late): re-anchor on the device clock, count the late steps and one
   slip, motion continues. An isolated slip never stops motion, so there
   is no lock-out. As built, slips whose delay builds up past 400 us
   raise `Late` (an ordinary stop, position exact; section 15).
5. **The branch `pico-pio-step`** is not landed. Its bookmark stayed as
   a reference until D2 landed, then was deleted.
6. **Mirrors:** PIO1 copy state machines on GPIO0, GPIO1 and GPIO29 keep
   the analyser mirror pins in a precise-pio image.

## 14. As built (D1)

Section 15 replaces this section's halt, forces, fill horizon of a
running stream and the `StepDma` meanings of `dropped` and `desyncs`.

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
- **Ordinary stops and host loss** play out (at most about 300 us; as
  built up to 800 us with a carried delay, section 15); then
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


## 15. As built (D2)

D2 is built: the exact halt, the gate that decides when the output runs,
the forces, the fill horizon of a running stream, lost steps latched as
a fault, the dead-man bound enforced by the encoder (part 1); the
software queue, slips, `Late` at a carried delay, the boot check, the
mirrors, the cost model and the bench lock-out during motion (part 2).
A printer config on an RP2040 board selects it with `firmware {
step-output "precise-pio"; }` (at most four motors, one PIO0 state
machine each; refused on a device without motors and on an STM32);
`burst` stays the default. The simulator runs it `burst`-shaped until
D3.

**Exact halt** (`Encoder::unplayed`, `Steps::halt`). It replaces 6.7's
SysTick bracket: no time enters the count, so the arm offset and a
re-anchor's estimate cannot make it wrong.

1. One `CTRL` write stops every machine in the same cycle. A disabled
   machine executes nothing further (3.7, Table 377, printed p. 356).
2. It waits `HALT_SETTLE` (at least 8 cycles, 27 in the image) before
   any read: there is a register stage between a state machine and the
   pins (3.5.6.1, printed p. 330), and on the part a PIO register read
   by the very next load after a store shows the value from before the
   store (below). The settle is what makes the halt's reads valid. Then
   it reads `FLEVEL` once, and `DBG_PADOUT` (the levels PIO0 drives, a
   register of 3.7) once.
3. Per machine it reads `SMx_ADDR`, then clears `FJOIN_TX`, which gives
   the RX FIFO its four words back (3.5.3, printed p. 323; Table 392,
   printed p. 362). It then executes `mov isr, y` and `push noblock`
   through `SMx_INSTR` with the side-set bit at the STEP level read, so
   no edge, and reads Y from `RXF` only if the RX FIFO then holds exactly
   one word (`FLEVEL`, Table 380, printed p. 358): empty means the `push`
   did not land, more means a word was there before it. This read has no
   settle before it, only a literal load between the `push` store and
   the `FLEVEL` load in the image. A stale read gives level 0, which
   counts the run unknown and locks out, never a wrong count; the
   self-test's 22 731 halts per boot read 1 every time. Otherwise the
   run in progress is counted unknown (`Unplayed::unknown`, nothing of
   it guessed; the FIFO's words are still exact), the RX FIFO is read
   away, a counter records it, and `InternalError`
   `INTERNAL_STEPS_LOST` with the count 0xFFFF ("not known") is latched:
   a lock-out until reset, drivers released. That is the conservative
   choice for the position: it is not trusted, and a reset and homing are
   needed, rather than a guess of which half of the run played. An
   unknown count in a halt that a guard trip caused is not latched as
   that value: the guard's `TickOverrun` lock-out is latched already,
   with the same consequence.
4. The encoder keeps a tag per word written (R: steps and DIR level; P),
   16 per motor. The FIFO level says which words the machine had not
   taken: their steps are unplayed. The run in progress is the last word
   taken (addresses 1 to 7) or the one before it (8 to 16); at 0 the last
   run has ended. Within the run, nothing is out before address 10. At 11
   to 16, step `n - Y` has risen. At 10, it has risen exactly when STEP
   is high.
5. A pulse left high is held `HALT_HOLD` (72) cycles more, at least the
   64 of `HIGH` (512 ns); the firmware waits it with
   `cortex_m::asm::delay`, which waits at least the cycles it is given
   (73 iterations of a 3-cycle loop: 219 cycles). Then `jmp 0 side 0`
   drives STEP low, `FJOIN_TX` is set again and `SM_RESTART` clears the
   machines' internal state (Table 377). Nothing relies on the change of
   `FJOIN_TX` emptying the FIFOs, though on the part it does (below).
   The next arm empties every TX FIFO with eight
   forced `pull noblock` (3.4.7, printed p. 317) and arms only when every
   FIFO reads back empty (`FSTAT`); the host model runs a part whose join
   change flushes nothing.

The rising edge is the step a driver sees, and the PIO's own STEP level
shows whether it left the machine. A step is therefore counted emitted
if and only if its edge is out, and every counted step is a whole
pulse. Whether `SMx_ADDR` shows an instruction or its successor during
its delay cycles is not in the datasheet. The count is the same either
way: the host tests run both readings. No rising edge follows the `CTRL`
write. The last edge is the fall of a held pulse, at the closing `jmp 0
side 0` of its machine, after every machine's reads, the hold and the
closing stores before it. Counted from the bench image's disassembly of
`Steps::halt`, the longest path from the `CTRL` store to the return is
2 492 cycles (every load and store 2 cycles, every taken branch 3, the
FIFO's eight tags each walked, every machine on its longest branch; the
bus fabric adds no wait state to PIO0, 2.1, printed p. 15), plus the
settle's 27, the bench image's second settle 27 and the hold's 219: at
most 2 765 cycles, about 22 us, without bus contention (USB and DMA
traffic can add a few us). The part measured 11 us at the longest in
22 731 halts. Part 2 adds a settle per machine and the waiting samples'
walk: its count is below. A pulse caught at the stop is therefore longer,
never shorter. DIR keeps its level, and the next arm latches it from the pad. The
dropped steps are counted (`StepDma` `dropped`; per motor signed in
`Steps::dropped_motor`, readable over SWD). fw-core's position keeps
them, as on every timed output: played plus dropped is what was handed
over.

**Ordinary and triggered stops** are unchanged: the steps placed play
out (at most the lead plus the current window, 300 us, when the stream
carries no delay; with a carried delay up to the dead-man bound below). The position at
a triggered stop is the evaluator's, which the host mirrors bit-exactly.
The pins reach it within 300 us of the trigger tick when the stream
carries no delay, as on the other
timed outputs (`docs/triggered-stops.md` "Precisely timed step output").

**When the output runs** (`kiseki_fw_support::pio_gate`). A small state
machine, core 1's, decides; `pio_step` does the register work it names.
Its states: `Idle` (machines stopped, armable: after boot, and after a
halt without a force), `Armed`, `Off` (until reset). A tick's start arms
from `Idle` (drain, words, wait, the force note read again, enable),
reads the FIFO levels when `Armed`, and halts exactly and goes `Off` when
a force is noted; fw-core's discard halts an armed output and returns it
to `Idle` (or `Off` once a force is noted). Samples are written only
while `Armed`. The host tests run boot then a first move; a move, a
lock-out and the next move; both forces before and during moves; and a
force from the other core at every interleaving of its stores with the
arm.

The boot's safe levels (`safe::after_init`) are not a force. The first
build of this part had them call the recoverable force, which noted it:
the output never armed, and the first sample after every boot locked
out (found on the part). No test reached the boot sequence then;
the gate's tests and the self-test's boot check now do.

**Forces.** Both forces note it (`ForceNote`, one byte store, either
core).

- Core 1's next tick halts exactly if the output is armed, and never
  arms again. The arm reads the note again right before its `CTRL`
  enable.
- A step handed over afterwards is not written. It is counted lost and
  latches `InternalError` (`INTERNAL_STEPS_LOST`), as on the STM32 timed
  outputs, so on precise-pio the next move after any force locks out
  until reset. On `burst` a cleared `MotionStalled` lets motion resume;
  precise-pio keeps the lock-out (below, "After a real force").
- The recoverable force leaves STEP and DIR on PIO0. When stall layer 2
  forces, at least 100 ms without a tick have passed, so the dead-man
  has already stalled every machine with STEP low (800 us for encoder
  words, below; 85 ms for any). Core 1's own forces (guard trip, refused tick)
  are followed by its exact halt. ENABLE is on SIO and forced inactive
  as before.
- The terminal force's pad overrides drive STEP low whatever PIO0
  drives (2.19.6.1). It then stops the machines with one `CTRL` store.
- The panic, HardFault and unhandled-exception paths on core 0 force a
  second time once core 1 is held in reset. Core 1 writes no IO_BANK0
  register after boot, so the only write it can make while the first
  force runs is an arm's PIO0 `CTRL` enable, which the pad overrides
  already make harmless; the second force stops those machines again.
  It closes nothing else today and applies to every RP2040 image (16
  bytes more stack in the handlers: core 1's bound is 1 056 bytes in the
  SKR Pico image). The bootloader entry forces once, before core 1 is
  stopped; the ROM's reset follows.
- 6.8's "core 0 never writes PIO0" no longer holds: the terminal force
  writes PIO0 `CTRL` = 0 from either core. Both cores write `CTRL` with a
  plain full store, never a read-modify-write, so the later store wins.
  The race is with core 1's arm, between its second read of the note
  and its enable store: in the bench image a byte load, a compare and
  branch, four loads and the store, about a dozen cycles. A terminal
  force landing there is held by the pad overrides (STEP low) and ended
  by core 1's next tick start, which halts and goes `Off`; after a core 0
  panic, by the reset hold and the second `CTRL` = 0. A recoverable
  force landing there leaves STEP on PIO0. The samples written in that
  tick start at the newest window's start, 200 us after the tick's
  scheduled time, and the next tick start, 100 us after it, halts them,
  so a step plays only if that tick is more than about 100 us late. If
  core 1 stops instead, the dead-man bound (about 800 us, below) ends
  them. The same force has already driven ENABLE inactive. A compiler
  fence keeps the note's second read after the arm's spin; it emits no
  instruction.
- Neither force writes `GPIOn_CTRL` other than the terminal overrides,
  so no read-modify-write of those registers runs on two cores at once.

**Lost steps.** A sample without FIFO room (part 2: a full queue), a run
past the late limit (below), a step after a force, a `TXOVER` flag (a word the hardware
dropped) and a halt whose count is unknown latch `InternalError` with
`INTERNAL_STEPS_LOST` and the count (0xFFFF for the last two: not
known; `pio_gate::LostWatch`). After a `TXOVER` the tags name a
word the hardware dropped, so that halt's `dropped` is off; the fault is
latched already. `desyncs` on the `StepDma` page now counts `TXSTALL`
and `TXOVER` flags together (the host still labels it for precise-dma).

A sample is lost more readily than the first build of this section
said. The review's event model (this branch's fill, 4 motors, 20 000
ticks, one tick in three late) lost none up to 200 us late without
short-lead streams, and every run lost samples at 300 us. With streams
arriving within the lead and stores up to 3.6 us late, samples were
lost with ticks only 100 us late (31 steps, 2 seeds of 4) and 150 us
late (48 steps). Each was a lock-out in the first build. Part 2's
software queue keeps those steps: they wait and play late, a carried
delay past 400 us raises `Late`, and only a run past the write limit is
lost (counted, `InternalError`).

**Fill horizon** (open input (a) of section 9). fw-core has a
read-only accessor, `MotionCtx::next_sample`: the instant of a motor's
next sample, `Some` from the moment its stream's start is taken in, so
also for a stream queued for later, for which it is the stream's start
however far ahead. Samples without steps are not handed over. The tick's
end fills each machine with runs without steps up to its horizon
(`Encoder::horizon`): for a motor with a stream, that instant less one
DIR setup, so a step due at the window's very start keeps its time even
on a reversal; never past the newest window's end, which is also where a
motor without a stream is filled to. A slow motor's machine then holds
work as long as an idle one's: a tick 160 us late stalls neither
(host-tested). A stream queued for later is filled exactly as far as an
idle motor (host-tested at every tick); the first build filled it up to
its start less 135 cycles, about 2 ms of runs without steps ahead, which
the accessor's contract, stated wrongly then, hid. A stream that reaches
fw-core just as its motor was judged idle and starts within the lead can
still find runs without steps ahead of its first steps: they come later,
counted (`moved`, `late`), never dropped (host-tested at leads 0 to
700 us and every phase; none later with a lead above 300 us).

**Dead-man bound.** A tick's newest window ends three periods (300 us)
after its scheduled time, which is at or before its entry. Runs without
steps end 10 cycles before their horizon, never past it. A run with
steps has its last rising edge within its sample's window, plus the
rounding (13 cycles), unless a rule moved it. A stall's re-anchor, a late
store or a stream that reached fw-core inside the lead moves a run whole,
keeping its period, so in a dense stream the delay carries into the
following runs until a gap: the first build's "300 us plus 1.6 us" did
not hold (the delta review's model reached 0.58 ms after the last tick
with ticks up to 300 us late). The FIFO's 8 words bound it structurally
to about 5 periods; the encoder now enforces a tighter bound: it does not
write a run whose last step would come more than `LATE_LIMIT_US` (500
us) after the tick's newest window's end (counted lost: `InternalError`;
part 2 moved the reference from the sample's own window to the newest
one, and stops motion with `Late` at 400 us of carried delay first). The
largest delay of a legitimate case is about 300 us (291 to 298 us on the
review's event model, for a stream reaching fw-core at its very start),
so the limit locks out nothing the first build played. Once core 1
stops writing, every machine's last rising edge is therefore at most
300 + 500 = 800 us plus a few us (rounding, a DIR setup, the re-anchor's
estimate) after the last tick's scheduled time (the newest window ends
300 us after it, the limit adds 500), STEP falls 512 ns later and the
machine stalls there; with ticks on time and streams with their full
lead it is 300 us plus about 3 us. On the review's models the last edge
came at most 191 us past the newest window's end, never near the limit. Both are host-tested
(`dead_man_last_edge_bound`, with a queued stream;
`dead_man_bound_with_late_ticks_and_streams_inside_the_lead`, ticks one
in three up to 300 us late and streams from 0 to 290 us inside the
lead, which also shows runs past the old bound). Malformed words, which
the encoder never writes, are bounded at about 85 ms (6.6).

**The two-sample tick** (open input (b)). A single long tick does not
trip the overrun guard: it trips on 8 ticks in a row at 7/8 of the
period, or a 64-tick window at 7/8 duty
(`kiseki_fw_support::tick_guard`). A tick evaluates two samples for a
motor only when a trigger was lost (the tick before already overran) or
for a stream that arrived less than the lead before its start. It
catches the motor up, so the next tick has one sample again. One
92 to 96 us tick among ticks of about 37 us is far from either rule
(64-tick duty about 40 %). The machines hold work until at least the
newest window's start, 200 us after the tick's scheduled time, so the
long body stalls nothing. The guard trips only on a sustained overload,
which is its intended reaction. No deferral is built.

**From the datasheet, and what the hardware settles.** Taken from the
RP2040 datasheet (build 4c5ccacb2c2f) and used by the halt as facts:

- a disabled machine executes nothing but what is written to
  `SMx_INSTR` (Table 377, printed p. 356), and a forced instruction
  executes at once, its delay ignored, the program counter moved only by
  a jump (3.5.7, printed p. 331);
- every instruction carries a side-set when there is no enable bit
  (3.5.1, printed p. 321): the forced reads keep STEP at its level;
- changing `FJOIN_TX` flushes both FIFOs (3.5.3, printed p. 323; Table
  392, printed p. 362), and an unjoined RX FIFO has four words;
- a disabled machine's last pin value stays latched (3.5.6.1, printed
  p. 330), and `DBG_PADOUT` reads what PIO drives (Table 386, printed
  p. 360);
- the input is always connected, so PIO1 sees a pin PIO0 drives (2.19.2,
  Table 281, printed p. 232), through the two-flip-flop synchroniser
  (3.5.6.3, printed p. 330).

Not in the datasheet: which instruction `SMx_ADDR` shows during a delay
(the count holds under both readings, host-tested), whether a forced
instruction executes while the machine's own delay counter runs, how
soon a forced `push`'s word is in `RXF`, and how soon a write shows in
`DBG_PADOUT` and `FLEVEL`. The bench image's boot self-test
(`docs/rp2040.md`, "Tick statistics and the bench image"; hwtest 463,
K-PLAN-29) settles them on the part. Measured on the SKR Pico, the same
on every boot:

- A PIO register read by the very next load after a store still shows
  the value from before the store. `DBG_PADOUT` read so after a forced
  side-set showed the old level on both edges, while `GPIO_IN`, read
  after it, already showed the new one. The RX level read so after a
  forced `push` was 0, with the pushed word in `RXF` two loads later.
  After the settle, and 64 cycles later, both read the new value. The
  halt's level read agreed with a later read and with the pad at every
  one of 22 731 halts.
- Clearing `FJOIN_TX` flushes the TX FIFO, late: the TX level reads the
  old value (3) at the next load and 0 after the settle.
- `SMx_ADDR` shows the next instruction during a delay (addresses with
  STEP high 11 to 14 and 0).
- A forced instruction executes at once, also against a running delay:
  no unknown count at any of the 17 addresses.
- The count is exact: 22 731 halts per boot at every address, every
  cycle of a pulse and every cycle around each edge, 0 mismatches
  against the PIO1 pulse counter and 0 unknown, on four boots (one
  flash, three ROM round trips). The longest halt was 11 us.

The exact halt is therefore verified on hardware by the self-test's
halts, and since part 2 also by a lock-out during real motion (below,
"Measured on the part").

**Measured on the bench, part 1** (`bench-stream` image, limit 25,
tick-bench sweep on the bare SKR Pico, against the D1 image of section
14; part 2's figures are under "Measured on the part" below). Every
run bit-exact, no lost or refused run, no lock-out, no unknown halt.

| figure | D2 part 1 | D1 |
|---|---|---|
| 4 motors x 16 steps: median / typical / longest, us | 40 / 47 / 52 | 36 / 43 / 48 |
| idle, typical, us | 17 | 14 |
| fast path, more than D1 | about 2 us | |
| longest tick in the sweep | 61 to 66 us in 6 or 7 rev4 runs per sweep (segment-start ticks) | none above 60 us |
| profile b: longest / typical / median, us; fill max | 41 / 28 / 26; 18 | 37 / 25 / 23; 16 |
| `ahead_max` after the sweep | 7 (never 8) | not judged (counter fault) |
| `ahead_max` at idle after boot | 2 or 3: real fill words (one word per idle tick, the machine 200 to 300 us ahead) | |
| `desyncs` | 4 from boot, constant | 0 |

The whole tick is 3 to 4 us longer at every motor count and N. Where the
time went (the gate, the horizon, the lost-step watch, the halt's
bookkeeping) is not yet known, nor where `desyncs`' four flags come
from.

**Part 2:**

- **Queue.** A sample whose FIFO lacks room for all its words (3 for a
  common sample) waits in its motor's queue of four samples in core 1's
  RAM, and so does every later sample of that motor; no fill goes ahead
  of it. The motor's first write in a later tick (a sample or the fill)
  writes the waiting samples first, in order, encoded then from the
  cursor and the present cycle, so the pulse rules, the re-anchor and the
  late limit hold for them as for any sample, and their words enter no
  FIFO before that (the dead-man bound is unchanged). A full queue is a
  counted loss (`InternalError`). The halt counts waiting samples as not
  emitted. The review's case of ticks 100 to 300 us late with a stream
  inside the lead loses nothing on the model. The queue fills only while
  ticks keep coming late; before that the stream's delay passes the
  `Late` threshold below, which stops motion. A sample waits when its
  FIFO lacks room for its words: usually behind earlier samples' runs,
  but a FIFO of moved runs without tails can hold only a few
  microseconds of work. The queue costs about 700 bytes of RAM: about
  350 in core 1's motion state and as much in the link half's inert
  copy of the output (`LinkHal`), which core 0 never drives.
- **Slips.** A re-anchor made for a sample with steps is a slip,
  counted (the bench page's `rearms` field). One slip delays the stream
  by the stall, plus at most about 0.6 us of restart estimate: the
  re-anchor takes the present cycle from the device tick (1 us), not from
  SysTick (about 0.2 us), which would change no rule or bound; each
  re-anchor replaces the error, so it does not accumulate, and two motors
  that slipped apart differ by at most about 1.2 us. The delay is a time
  error of the motor against the planned motion and against motors that
  did not slip; positions stay exact. It is not shed at once: a moved run
  starts at the earliest the rules allow after the previous one, so each
  sample boundary takes back at most the step period less 2 us, the
  shortened step interval being 2 us (about 2.2 us per window at 24 steps
  per tick: a 400 us delay lasts about 18 ms of dense stream); a gap in
  the stream longer than the delay ends it at once. Slips spaced so that
  neither the overrun monitor (three in a row) nor the guard sees them
  (the review's case: a tick 330 us late every 20 ticks at 24 steps per
  tick) make it grow faster than the boundaries take it back.
- **`Late` at a carried delay** (decision 4 as built). A run written with
  its last step more than 400 us (`pio_run::LATE_STOP_US`) after its own
  window's end is overdue: it is written, and core 1 raises `Late`
  (`StopMotion`, from the motor; `detail` bit 31 and the microseconds,
  `pio_run::LATE_DETAIL_OVERDUE`) through the same `raise_fault` the
  overrun monitor uses. fw-core then hands over no further sample, and
  everything handed over plays (an ordinary stop: the reported position
  stays exact; no `InternalError`, no lock-out). The run limit that keeps
  the dead-man bound counts from the tick's newest window's end
  (`Encoder::deadline`, set at every tick's start): no run is written
  whose last step would come more than 500 us after it. Before, it
  counted from each sample's own window, which refused a late sample of a
  backlog whose run still ended far inside the bound.
  - The threshold. The largest delay of a legitimate case is about
    300 us (291 to 298 us on the review's model: a stream reaching
    fw-core at its very start, its runs waiting behind the fill already
    written). The first build's 300 us left 2 to 10 us for a store's
    latency or a catch-up tick on top, so a late start could stop a
    print that `burst` plays; 400 us leaves a period. A stream reaching
    fw-core at its start or up to 100 us after it plays without `Late`
    at every phase and step rate; on the host rig the first `Late` comes
    about 120 us after the start (`pio_run` test
    `a_stream_reaching_fw_core_at_its_start_plays_without_late`).
  - What it bounds. A step written without `Late` is at most about
    400 us late against its plan (a step before its run's end a few
    microseconds more), so that is the time error the host is not told
    about: 0.1 mm at 250 mm/s between an axis that slipped and one that
    did not, shed within about 18 ms of dense stream or at once by a gap.
    The run that raises `Late`, and waiting samples written after it,
    can be later against their own windows, past 500 us too: their
    windows can be older than the tick's newest by the queue's wait and
    fw-core's catch-up lag (unbounded across a gap in the stream, the
    open question `catch_up_capped` of `docs/decisions.md`, where `burst`
    plays the same lag silently). The deadline still bounds them.
  - One carried delay can raise several `Late` messages: the samples
    queued behind the first overdue run are drained over the next ticks
    and are mostly overdue too. fw-core latches the first; the host sees
    the rest as further fault reports of the same stop.
  - On the models, with motion stopped at `Late` as fw-core does: the
    review's spaced case ends in `Late` with nothing lost; random runs
    with ticks up to 700 us late lose no step; the dead-man overshoot
    stays at most 191 us past the newest window's end. The review ran its
    models at 400 / 500 as well: clean, `Late` first about 140 us after
    the start. `InternalError` stays for real accounting failures: a full
    queue, an unknown halt count, a TXOVER, a step after a force, and a
    run past the newest window's end plus 500 us (not seen on the
    models).
- **The halt's RX-level read** waits the settle after each forced
  `push`; the host model reads the level from before the `push` without
  it (as the part does), which counts unknown, never wrong.
  `fw/check-rp-ram.sh` requires them by position in the linked halt: the
  settle after the stop before the machine loop (with the level check's,
  two in a bench image), the settle after the push inside it, the hold
  (count 73) after it; an image with precise-pio code but no halt symbol
  fails.
- **The halt's worst case** (counted from the linked images: loads and
  stores 2 cycles, a taken branch 3, every loop head allowed four passes,
  4 machines with 8 FIFO words and 4 waiting samples each, the settles
  and the hold included): at most 3 888 cycles (31.1 us) in the printer
  image, 4 164 (33.3 us) in the bench image. These are upper bounds, not
  tight: five of the printer image's nine loop heads are the unrolled tag
  walk, reached about once each. The self-test's halts have
  no waiting sample: about 2 900 cycles (23 us), measured 12 us, so its
  24 us line holds for them only.
- **`desyncs` from boot.** The arm's drain clears the TXSTALL flags while
  the machines are stopped. The bench read 4 at the first armed tick of
  every boot before the clear and 0 since; which step sets them is not
  established (the datasheet sets TXSTALL for a blocking `pull`, 3.7,
  Table 379, and the drain's forced `pull`s do not block).

- **Cost model** (`kiseki_fw_support::step::RP2040_PIO_COST`, the
  precise-pio build's limit): flat in the steps per tick, and like the
  burst model above every measured typical tick. `other` 22 us and
  `motor` 7.5 us per moving motor are a line over the second cut's bench
  run, the highest running mean of every steady run at N of 2 or more at
  its largest per motor count (29, 37, 44, 51 us for one to four motors;
  the model 29.5, 37, 44.5, 52; the medians 27, 33, 38, 44; idle 19 us);
  `segment` 5 us per motor is taken from whole ticks, the reversing run's
  longest (70 us) over the four-motor typical tick; a second sample per
  motor (the catch-up tick) is estimated from the code at 10.75 us plus
  25 %. Four motors: typical 52 us within 3/4 of the period, the
  segment-start tick 72 us and the catch-up tick with every segment
  starting 126 us within 3/2 of it, so the advertised limit is the cap,
  25, for one to four motors. Checked against the bench run after the
  tick cost pass (below): it over-predicts every run's highest running
  mean by 2 to 3.5 us (measured at most 27, 35, 42, 49 us for one to four
  motors) and every longest tick (33, 41, 48, 56 us against 34.5, 47,
  59.5, 72; the reversing run's 60 to 70 us against 72, 2 us to spare),
  so the values are kept. The pulse rules alone (a step period of at
  least 2 us) would allow 50 per 100 us sample. The simulator runs a
  precise-pio printer burst-shaped and advertises burst's limit, equal
  for one to four motors (a test pins it).
- **Where the tick's time went** (counted from the linked bench image).
  Per motor and tick, the fill gained the horizon (about 14
  instructions), the queue's check (4) and the halt's tag of the word
  written (about 10): about 37 cycles; the gate adds about 12 cycles to
  the tick's start. Outside the output's work, the horizon's inputs from
  fw-core (`next_sample`, `motor_busy` with two barriers each: about 30
  cycles per motor) and the lost-step watch. In all about 1.4 us in the
  output's work and 1 us beside it at four motors, as measured (fill +2,
  whole +3 to +4). Recovered: `motor_busy` is asked only for a motor
  without a next sample (about 0.8 us at four moving motors), and a
  printer image compiles out the bench's SysTick reads of its own work.
  The gate, the horizon, the queue and the tags stay.
- **The longest tick by construction.** A segment-start tick of a
  reversing move: the output's work at most about 4 400 cycles (35 us:
  section 14's 4 200 plus the tags and the queue's checks), fw-core's
  evaluation of four samples 10 to 12 us, four segment starts about 10 us
  (measured: fast path 44 to 47 us against 36 to 37), the tail 8 us: 63
  to 65 us, as measured (61 to 66 us). The worst two-sample tick: 8 200
  cycles (66 us) of output work, eight evaluations 20 to 24 us, the tail
  8 us: 94 to 98 us, above the guard's 87.5 us. The guard trips on 8
  overrunning ticks in a row or a 64-tick duty of 7/8, and a catch-up
  tick is followed by single-sample ticks, so it does not trip; the next
  tick is entered at most about 10 us late and the machines hold work to
  the newest window's start (200 us), so nothing stalls.
- **K-1098, the high snapshot** (one window in five, N of 2 or more,
  steady runs only, 2 us per motor). The cycle count does not explain it:
  nothing on the output's path depends on N or on the place in a steady
  segment, and D1 showed it the same. Ruled out: the step count (flat),
  the queue (it came before it), the gate and the tags (added since).
  Left open, as are the reversing run's `moved` counts that differ from
  the run before (N = 1: 124 against 248; N = 24: 8 952 against 11 904).
- **The tick's cost since D1** (4 motors moving: median 36, 40, 44 us
  for D1, part 1 and the second cut), counted path by path from the
  linked bench image (cycles; D1 / before this pass / now): a sample
  handed over on the straight path, no tail / a tail, 448 / 462, 581 /
  610, 530 / 559; the tick's end with four busy motors 276, 511, 450,
  four idle 388, 859, 771 (fw-core's `next_sample` and `motor_busy`
  included since D2); the tick's start 175, 240, 240. The common sample
  now takes one call (`Encoder::quick`: the waiting check, the re-anchor
  and the straight path, register-relative), the tick's end one loop
  over the tracks (`Encoder::fill_each`), and fw-core's accessors are
  read inside the tick's end, all writing exactly what they wrote before
  (a host test runs the replaced code against them). What is left above
  D1 is mostly the tags, the queue and late checks and the spills around
  them (about 80 cycles per sample, 45 per busy motor at the tick's end),
  and the gate, the deadline and the level fold at the tick's start.
- **The lock-out during motion** (bench images): the last timing page
  without and then with the reset (`pio_gate::Knock`; a reader asks for
  the pages in order and never sends this pair) asks for it; core 1
  raises `InternalError` with `INTERNAL_BENCH_LOCKOUT` 2 000 ticks after
  the first tick that wrote steps since the request (`pio_gate::Provoke`;
  counting from a queued stream fired before the first step, K-1132),
  which halts the output exactly. `ks-device` fails a run in which no
  step was handed over or none was dropped.
  PIO1's pulse counter of the self-test counts motor 0's STEP pulses from
  the request; `ks-device halt-test --during-motion` moves motor 0 one
  way and checks the change of its position against the pulses plus the
  steps the halt dropped (motor 0 alone: one free state machine and the
  pages' room). Host-tested on the model at every phase of a tick.
- **Mirrors**: in a mirror image each STEP or DIR mirror is a PIO1 state
  machine running `mov pins, pins` (address 27; `IN_BASE` the pad,
  `OUT_BASE` the mirror pin): SM1 and SM2, SM3 too outside bench images.
  The bench mirror image uses 8 of PIO1's 32 instructions (the LED
  chain's 4, the mirror's 1, the counter's 3). The input reads a pad
  whatever drives it (2.19.2, Table 281, printed p. 232), through the
  2-flip-flop synchroniser (3.5.6.3, printed p. 330): the mirror follows
  3 to 4 cycles late. The tick marker stays on SIO.
- **Boot check** (`pio_step::init`, every precise-pio image; the
  decisions in `pio_gate::check_before` and `check_after`, host-tested):
  before the set-up, a force noted or a STEP pin high on its pad (the
  set-up then does not run); after it, a STEP pin high on its pad or in
  PIO0's latch, any pin but the driven STEP and DIR pins on PIO0 or one
  of them not, or a driver ENABLE pin off SIO or its output changed.
  Any failure locks out (`BootCheck`, cause `STEP_OUTPUT`, the check and
  the GPIO in the detail, named by the host), the gate is `Off` before
  core 1 starts (`Gate::refuse`), and a bench image skips its self-test:
  the machines never run.
- **The printer image**: `fw/test-configs/skr-pico-precise-pio.kdl` is
  its most complete image (the LED chain, log on); `full/` adds the
  mirrors, log off and software PWM. Before the opening a test-config
  switch built it, so `fw/check-rp-ram.sh` and the size budget ran on it
  first; the opening removed the switch (one way in: the option). Its
  code is the same either way (function names and sizes). On the SKR
  Pico:
  145 688 bytes of code in SRAM (burst 130 840), 252 of `.data`, 36 652 of
  `.bss`, core 0's stack 79 104 bytes (floor 16 384), core 1's bound 1 056
  of 8 192, flash about 146 500 bytes (`fw/check-rp-ram.sh` prints the
  current figures).
- **After a real force** the output stays off until reset (`burst`
  resumes after a cleared `MotionStalled`): kept as the default.

**Measured on the part** (part 2 after its fix round and the tick cost
pass; bench image, bare SKR Pico over USB, no driver power, no analyser;
22 boots, the flash and 21 ROM round trips, no power-on boot):

- The self-test: every line passes on every boot, 22 731 halts of
  22 731, 0 mismatched, 0 unknown, the longest halt 12 us, all 17
  addresses, the RX level after the settle 1.
- The exact halt by a fault during real motion (the bench lock-out,
  `halt-test --during-motion`): 21 runs at 1, 7, 16 and 25 steps per
  tick, four of them as the first move after boot. In every run the
  steps handed over (2 001 ticks' worth) equal PIO1's pulses plus the
  halt's dropped steps (for example 14 007 = 13 991 + 16 and 50 025 =
  49 966 + 59), with 2 to 64 steps dropped (1.8 to 3 ticks' worth), one
  halt, nothing lost or unknown; a move ran after every reset. The
  halt's duration during motion is not shown by any page; its bound by
  count stands.
- The sweep: 200 runs, each bit-exact, every output counter 0 (lost,
  dropped, halts, slips, stall and overflow flags, waiting, unknown,
  overdue), no `Late`; FIFO words at most 7 of 8.
- The tick (whole body; median / highest running mean / longest, us):

  | figure | D2 | D1 | `burst` |
  |---|---|---|---|
  | 4 motors x 16 steps | 41 / 48 / 53 | 36 / 43 / 48 | 38 typical, 45 longest |
  | 4 motors x 25 steps | 41 / 48 / 55 | 36 / 43 / 49 | 46 typical, 52 longest |
  | medians over N of 2 or more, 1 to 4 motors | 25, 31, 36, 41 | 22, 27, 32, 36 | |
  | idle, typical | 18 | 14 | 8 |
  | longest tick (reversing run, segment starts) | 60 to 70 (24 runs above 60) | up to 59 | |
  | profile b: longest / typical / median | 42 / 29 / 26 | 37 / 25 / 23 | |

  The cost statement this mode carries: about 41 us median and 48 us
  typical at four motors, flat in the step count, against `burst`'s
  38 us typical at 16 steps per tick and 46 at 25; idle 18 against 8.
  The printer image is about 1.4 us cheaper by count (no bench
  statistics). Nothing above the guard's 87.5 us.

**Verified on silicon, and not.** Verified: the halt's datasheet
readings and its count (above), the arm after every boot of the bench
image and the first move after it, the boot check passing on the bench
image, the queue never needed on a clean bench (waiting at most 0),
`TXSTALL` and `TXOVER` 0 from boot, the lock-out during motion exact,
the PIO1 counter running beside the mirrors in the bench mirror image.
Not verified: the STEP and DIR waveform and the mirrors' copy on an
analyser; a motor; a power-on boot (every boot so far is a flash or a
ROM round trip); the printer-shaped image's boot glue (the driver UART
set-up, ENABLE writes, `power::init` and the LED chain on PIO1 with a
first move), which needs driver power; `Late` at a carried delay and a
force on the part (host-tested only); the halt's duration during
motion.

**Deviations from sections 6 and 7.** The halt counts by the machines'
own state, not by a SysTick bracket (above). The re-anchor takes the
present cycle from the device tick, not from SysTick: about 0.6 us of
restart estimate instead of 0.2, which changes no rule or bound. Decision
4's slips are counted, and a delay they carry past 400 us stops motion
with `Late` rather than locking out. After a real force the output stays
off until reset, where `burst` resumes after a cleared `MotionStalled`.
The tick is about 5 us above D1 at four motors (the tags of the exact
halt, the queue and late checks, the horizon's inputs from fw-core and
the spills around them); about 1 to 1.5 us more might come from a
different tag record, nothing structural.

**Still open** (none of these holds up opening the option):

- The one-in-five high running-mean snapshot at N of 2 or more (2, 3, 5,
  7 us above the median for one to four motors), present since D1. Ruled
  out by count and by the runs: the step count (the path is flat in N),
  the queue (the snapshot came before it), the gate and the tags (added
  after it), anything on the straight path that runs once per N samples.
  Not yet looked at: how the bench statistics take their running mean
  and snapshot (a beat against the tick). The reversing run's `moved`
  counts changed between part 1's run and the second cut's (N = 1: 124
  against 248; N = 24: 8 952 against 11 904) and have stayed since;
  no counter changed meaning that was found. The dropped device replies
  are fewer than in D1 and still rise in the reversing run.
- The reversing run's longest ticks (60 to 70 us) did not get cheaper
  with the cost pass, as the count said; inside the model's 72 us.
- The host prints the overdue `Late`'s detail as a number (bit 31 plus
  the microseconds); it does not yet name it.

**What D3 (the simulator back end) still needs.** The simulator runs a
precise-pio printer `burst`-shaped: same positions, same limit (a test
pins that the limits agree for one to four motors), none of this mode's
timing. D3 gives `kiseki-sim` the encoder and a PIO model (the host
tests' interpreter is the start) so a simulated printer has the sub-tick
step times, the queue, slips, `Late` at a carried delay, the exact halt
and the dead-man, in virtual time.

**The opening.** The option is accepted for printer configs on RP2040
boards of at most four steppers. The config refuses it on a device whose
image drives no motor (the Eddy USB), on an STM32, and on a board with
an active-low STEP pin or more than four steppers: the state machines
are indexed by the board's stepper, used or not (`pio_step`'s set-up),
so the count is of the board's steppers, not of the motors a config
uses. `fw/kiseki-fw-rp/build.rs` refuses the same cases again, the
backstop for an options file made by hand. It enters the build hash as
any option: configs without it keep their hashes.
`configs/sim/cartesian-skr-pico-precise-pio.kdl` selects it under the
simulator (`burst`-shaped; a test pins that it loads, hashes differently
and runs a homed move with device, mirror and targets equal). The
printer-shaped image's first move on the bare board with driver power
(hwtest 463 step 6), the analyser hwtests (453 to 456), a motor and a
power-on boot remain open hardware tests.
