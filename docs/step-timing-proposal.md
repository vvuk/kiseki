# Precisely timed step output (proposal; G0 implemented behind a build option)

**Mechanism changed by user decision (2026-11-29): per-motor step
intervals replace the slot table of section 3(a).** Why: after rounds A
and B on the SKR Mini E3 V3.0 (G0B1, 64 MHz, 10 kHz tick) the slot table
(100 one-microsecond slots per tick, occupancy bitmaps, event budget,
regrid, burst tail, ring of eight frames) cost hundreds of instructions
per motor per tick in the motion tick, about 10 KiB of flash, and the
honest limit was 2 steps per tick for four motors with overruns in the
four-motor print mix; its per-frame analyser marker made the handler
pathologically busy. What replaces section 3(a)'s table: per motor
sample with steps the motion tick queues one entry (first step time,
interval `T / |d1|`, count with direction, window end) into that motor's
queue; the TIM2 compare interrupt emits the steps of every motor from
those entries and arms the earliest motor's next step. The chord, the
crossing convention, the incremental reciprocal and the rules (pulse
widths, DIR setup and hold, least period) are kept; the table, frames,
budget, regrid, tail, ring and player are removed. Implementation:
`fw/kiseki-fw-support/src/step_interval.rs`, `docs/motion.md` "Timed
step output", `docs/decisions.md` rows "Timed step output mechanism" and
after. The rest of this document is the proposal as accepted; where it
speaks of slots, frames and the event table, read the interval mechanism.

**Tick rate and handler (user decision 2026-11-30, after the SKR
measurements of #172):** the G0 timed motion tick is **5 kHz** (1600
device ticks), replacing the 10 kHz of section 4 and section 8 answer 3
(chord error at the aggressive case 0.016 step, 1.0 us at 100 mm/s, the
5 kHz row of the table in section 2; housekeeping at a quarter of the
burst build's rates: PWM edges 800 us, minimum sensor interval 1.6 ms);
and the event handler's hot path is hand-shaped (target about 200
cycles per step; reached about 385 on the QEMU bench, from 636; ksk-3380,
`docs/motion.md` "Handler cost"). Both built, not yet measured on
hardware (hwtest 173).

Status (history): ACCEPTED by the user on 2026-11-29 with every recommendation of
section 8 (answers there); implementation in bean ksk-3kkc. **Round A done
(2026-11-29, migration steps 2 and 3, host and simulator only):** the
shared placement, the reciprocal, the G0 event frames and player, merging,
budget, DIR clamps and late fill (`fw/kiseki-fw-support/src/step_time.rs`),
fw-core's timed hand-over, the simulator's timed back end and 10 kHz
end-to-end tests; results and what changed against this text in
`docs/motion.md` "Timed step placement". Changes found while building:
sample windows are not aligned with the output ticks (each stream starts
at the host's tick), so a window straddles two frames and the output is a
ring of four frames with a lead of two ticks, not two halves one tick
ahead; stop latency is up to three ticks of travel, not two; the DIR hold
clamp (old steps at or before slot S-2) is replaced by "DIR changes at
the first frame after the last old step", which holds the same margins
without knowing the next tick, but a reversal can then delay its first
step by up to one tick; the measured fill cost is several times the
estimate (ksk-3380); with timed steps the host's trigger-position
convention (the burst staircase) is no longer the physical position, so
the claimed homing improvement needs a host change (section 5). **Round A
fixes (2026-11-29, after review):** a player lagging 0-2 frames (unit
tests, simulator `player_lag`) exposed four count/direction bugs, now
fixed: `clear` keeps sealed frames sealed (the player passes through) and
forgets DIR; tail rounds follow the frame's existing ones and a full tail
latches `InternalError`; the ring is eight frames (four were enough only
with an on-time player) with `clamped`/`seal_waits` statistics and
refuse-and-latch when full; the player holds DIR setup when late. Stops
(DECIDED by the user, 2026-11-29): ordinary halt, host stop, session end
and triggered stops let placed frames play out (at most 3 ticks, 300 us);
steps are dropped only on lock-outs (overrun guard, internal error),
`Shutdown` faults and hard faults. Cost cut with a 32-bit reciprocal,
cached increments, a clamp-free fast path and a seal-time regrid for the
budget: typical tick (3 motors x 2 steps) 2 763 -> 1 230 instructions,
per motor about 600 -> 250, per step 75 -> 40, over budget (4 x 10) 24 900
-> 6 200 (`docs/motion.md`; still above this text's estimate, ksk-3380).
**Round B built (2026-11-29, not run on hardware, #169):** the G0's TIM2
compare interrupt behind `step-output "precise-interrupt"` (10 kHz tick,
priorities 0 events / 1 SysTick / 2 the rest, handler and placement in
SRAM, `fw/README.md` "Precise-interrupt step output"), the handler's logic host-tested
in `fw-support::step_play`, bench statistics (`kiseki/system/timing`
pages 3-4) and analyser mirror pins (`step-mirror`). Changes
against section 3(a): the handler also holds a 3-tick low time before
the next write; `force_safe_levels` stops the event interrupt for good
(also after a motion stall). Remaining:
C (driven-motor comparison, timed default, 10
kHz), D (H723 DMA playback with the dead-man gate, EBB36). Nothing runs
on hardware yet. Measurements made after this was written (2026-11-29,
SKR, tick in SRAM, contexts step 3) change some inputs: four motors
typically cost 188 of 400 device ticks at 20 kHz (the section 4 table says
96 %); the device lock is gone, yet the longest interrupt-masked stretch
in thread mode is still about 92 device ticks (11.5 us: Embassy's own
critical sections and logging), so that, not 1 us, is the worst-case event
lateness until those sections stop masking the step timer; running the
handler from RAM is available (`tick-in-ram`); necessary `unsafe` is
allowed. The user
verdict of 2026-11-29 is the input: per-tick bursts are not good enough;
steps must be timed precisely by the firmware while the host keeps sending
polynomial segments.

Evidence labels used throughout:

* **measured**: measured on hardware, with date.
* **source**: from a document or crate, cited.
* **assumed**: not checked; each one is either a gate in the migration plan
  or a question in section 8.
* **public knowledge**: general knowledge of how per-step scheduling works in
  principle; no other firmware project was consulted.

Documents (in `~/proj/kiseki-docs/`, not in the repo): RM0444 Rev 6
(STM32G0x1 reference manual), DS13560 Rev 6 (STM32G0B1 datasheet), RM0468
Rev 3 (STM32H723/733/725/735/730 reference manual), DS13313 Rev 5
(STM32H723 datasheet), TMC2209 datasheet Rev. 1.09. Pages are the printed
page numbers of the PDFs. Crate sources: stm32-metapac 21.0.0 (used by
embassy-stm32 0.6.0), cortex-m 0.7.10.

Terms:

* **device tick**: 125 ns, the TIM2 count (8 MHz) and the protocol time unit.
* **motion tick** (T): the evaluator period, today 400 device ticks = 50 us
  (20 kHz).
* **sample**: the evaluator's output for one motion tick: a whole step count
  (at most `max_steps_per_tick`, today 25) and the Q.55 position.
* **slot**: the sub-tick time quantum of the step output.
* **step event**: one point in time at which one or more STEP pins rise
  (all steps of all motors that fall into the same slot).
* **playback**: hardware emitting a precomputed per-tick sequence of GPIO
  words at the slot rate without the CPU.

**The finding that shapes this proposal.** On the STM32G0 the GPIO ports
are on the Cortex-M0+ single-cycle IOPORT only; the DMA reaches flash,
SRAM and the AHB/APB peripherals through the bus matrix, and the GPIO
ports are not among them (source: RM0444 Rev 6, section 2.1 and Figure 1
"System architecture", pp. 58-59: masters are the core and the DMA, slaves
are SRAM, flash and the AHB-to-APB bridge, GPIO hangs off the IOPORT
only; Table 6 "peripheral register boundary addresses", p. 64, lists the GPIO ports on the IOPORT bus; DMA
features, section 10.2, p. 275: "flash memory, SRAM, and AHB and APB
peripherals"). **DMA playback to BSRR is therefore impossible on the G0
boards (SKR Mini E3 V3.0, EBB36).** On the H723 it is possible: DMA1 and
DMA2 reach the AHB4 peripherals, where the GPIO ports are (source: RM0468
Rev 3, Table 2 "Bus-master-to-bus-slave interconnect", p. 106). The
recommendation is therefore different per chip family.

## 1. Problem

Today every sample's steps leave as a burst at the start of the motion tick
(`fw/kiseki-fw-stm32/src/hal.rs` `flush_steps` -> `emit_pending`; slot about
1.1 us by cycle count, `docs/motion.md` "Step output"). A step whose ideal
time lies anywhere in a tick comes out at the tick's start plus its burst
position. So:

* **timing error per step**: 0 .. T (50 us), roughly uniform when the step
  rate is not a multiple of the tick rate;
* **intervals**: every interval between steps is a multiple of T, except
  inside a burst where it is one burst slot (about 1.1 us);
* **position error between ticks**: up to one tick of travel, v * T.

Worked examples at 20 kHz (T = 50 us). Ender 3: 80 steps/mm (16 microsteps).
Trident: 32 microsteps, 40 mm rotation distance, 200 full steps:
6400 / 40 = 160 steps/mm (the Trident figure is assumed from the usual
belt and pulley; the config is the truth).

| printer, speed | step rate | steps per tick | ideal interval | intervals emitted | interval error | position error between ticks |
|---|---|---|---|---|---|---|
| Ender 3, 20 mm/s | 1 600 /s | 0.08 | 625 us | 600 or 650 us | +-8 % | 1 um (0.08 step) |
| Ender 3, 100 mm/s | 8 000 /s | 0.4 | 125 us | 100 or 150 us | +-20 % | 5 um (0.4 step) |
| Ender 3, 300 mm/s | 24 000 /s | 1.2 | 41.7 us | 50 us, and 1.1 us inside each two-step burst (one tick in five) | -97 % .. +20 % | 15 um (1.2 steps) |
| Trident, 20 mm/s | 3 200 /s | 0.16 | 312 us | 300 or 350 us | +-12 % | 1 um (0.16 step) |
| Trident, 100 mm/s | 16 000 /s | 0.8 | 62.5 us | 50 or 100 us | -20 % .. +60 % | 5 um (0.8 step) |
| Trident, 300 mm/s | 48 000 /s | 2.4 | 20.8 us | 1.1 us (in bursts of 2-3) and ~48 us | -95 % .. +130 % | 15 um (2.4 steps) |

The pattern repeats at the beat frequency between the step rate and the
tick rate (for 8 000 /s against 20 kHz: 4 kHz; for 24 000 /s: 4 kHz), which
moves through the audible band as speed changes.

**What the TMC2209 sees** (source: TMC2209 datasheet Rev. 1.09, section
13.3 "MicroPlyer Step Interpolator", PDF page 65): with interpolation on,
for each STEP edge the driver produces up to 256 microsteps "based on the
last step interval", evenly spread over that interval, and the datasheet
warns "MicroPlyer only works perfectly with a jitter-free STEP frequency".
With burst output the interval it measured is 50 us or 1.1 us, never the
real one. After a 1.1 us interval it spreads the next 16 interpolated
microsteps over 1.1 us, then stands still until the next edge; after a long
interval it is still stepping when the next edge arrives. The current
waveform therefore gets a sawtooth phase error of up to one input microstep
at the beat frequency.

**Expected consequences (expectation, not measured):** audible tones at the
beat frequency and its harmonics, worst in StealthChop at medium speeds
where the motor is otherwise quiet; torque ripple and mid-band vibration
that shows on prints as fine ribbing (VFA-like patterns) with a period of
speed / beat frequency; slightly reduced torque margin at high speed where
two steps arrive 1.1 us apart. Hardware test #71 (bunched steps, driver
response) is the planned measurement; this proposal makes it a comparison
(burst image against timed image, same G-code, microphone and analyser).

## 2. Computing step times inside the device

### What the device knows per tick

At the start of tick k the evaluator holds the Q.55 position p(k) and the
forward differences d1, d2, d3 (`crates/kiseki-motion-eval/src/lib.rs`,
`State`, `Evaluator::tick`). One `tick()` gives p(k+1) = p(k) + d1. The
steps of the tick are the integers crossed between p(k) and p(k+1).

The host's continuous trajectory between the two samples is a cubic in the
tick fraction u in [0, 1]. The device can place steps on:

1. **the chord** (linear interpolation between p(k) and p(k+1));
2. **the parabola or cubic** through the samples using d2 and d3;
3. **a DDA at the slot rate**: add d1/S per slot and emit on carry.

### Error bound of the chord (derived)

Let x(t) be the true position over one tick of length T with velocity v,
acceleration a and jerk j. The chord through x(0) and x(T) deviates from
x(t) by the interpolation remainder:

* quadratic part: |x - chord| = (a/2) t (T - t), maximum **a T^2 / 8** at
  t = T/2;
* cubic part: (j/6) t (T - t)(T + t) at most, whose maximum over [0, T] is
  **j T^3 / (9 sqrt 3)** = 0.064 j T^3 (at t = T/sqrt 3).

A position error dp becomes a step-time error dt = dp / v. Near v = 0 the
time error is not bounded by this formula, but the step stays inside its
own tick (the samples are exact), so the time error is at most T and the
position error stays tiny. Numbers (aggressive case: Trident 160 steps/mm,
a = 20 000 mm/s^2 = 3.2e6 steps/s^2, j = 1e6 mm/s^3 = 1.6e8 steps/s^3,
both assumed upper ends for a printer):

| tick rate | T | a T^2 / 8 | 0.064 j T^3 | at 100 mm/s (16 000 steps/s) as time |
|---|---|---|---|---|
| 20 kHz | 50 us | 0.0010 step | 1.3e-6 step | 63 ns |
| 10 kHz | 100 us | 0.0040 step | 1.0e-5 step | 250 ns |
| 5 kHz | 200 us | 0.016 step | 8.2e-5 step | 1.0 us |
| 2 kHz | 500 us | 0.10 step | 1.3e-3 step | 6.3 us |

At 10 kHz and above the chord error is below one 1 us slot, so it is below
the output quantisation and options 2 and 3 buy nothing. **Recommendation:
the chord.** Option 2 needs a square root or a Newton iteration per step;
option 3 costs S additions per moving motor per tick (100 x 4 motors at
10 kHz is about 2 400 cycles per tick on the M0+, more than the whole
evaluation).

### Arithmetic on the Cortex-M0+

For a positive step count n with start fraction f = frac(p(k)) and per-tick
increment d1 (in steps), the chord crosses integer i (i = 1 .. n) at

    u_i = (i - f) / d1,    slot s_i = floor(u_i * S).

(Negative direction: f' = 1 - f, same formula on |d1|; the exact crossing
convention follows `Evaluator`'s floor, to be fixed in the test suite.)

The M0+ has no divider and only a 32 x 32 -> 32 multiply (public knowledge
for ARMv6-M; assumed single-cycle on the G0B1). Per motor per tick:

* Take d1 to 32 bits: |d1| <= 127 steps (`D1_LIMIT`), so Q.24 fits in 31
  bits (d1 >> 31 from Q.55).
* Reciprocal r = S / d1 in Q.16. One software 32/32 division costs about
  30..100 cycles (assumed, compiler-builtins `__aeabi_uidiv`). Avoid it on
  most ticks by one Newton step from last tick's reciprocal,
  r' = r (2 - d1' r) (two multiplies, shifts): d1 changes by d2 per tick, a
  relative change far below 1 %, and Newton doubles the correct bits. A
  division reseeds r at segment start, after rest, and whenever the residual
  |d1' r - S| exceeds a bound (checked, so correctness does not depend on the
  seed). Accuracy needed: the slot of the last step must be right to one
  slot, i.e. relative error below 1 / (2 n S), 2^-13 for n = 50, S = 100;
  Q.16 with one Newton step gives about 2^-15 or better (to be shown in the
  host tests).
* Per step: s_i = ((i << 16) - f16) * r >> 32-ish: one multiply, one shift,
  then the buffer writes (below). Incremental form: s_(i+1) = s_i + r,
  accumulated in Q.16 (one add per step, no multiply).
* Ticks with n = 0 cost nothing beyond today's evaluation. At low speed
  (most ticks empty) the extra cost is per step only.

Estimated cost (assumed, to be counted from the disassembly as for
`pulse_run_one`): about 30 cycles per motor per tick with steps (Newton),
plus about 15..20 cycles per step (accumulate, word index, two ORs into the
set and reset words, the spacing clamp below).

### Bit-exact and device-local

* **Bit-exact (unchanged):** the evaluator, the samples and so the step
  count of every tick. When tick k's playback has finished, the number of
  steps on the pins equals the evaluator's whole-step position, exactly as
  today. Positions reported to the host, the host mirror, the
  periodic position check and the trigger computations are untouched.
* **Device-local (new):** where inside the tick each step lands. It depends
  on the slot length, the reciprocal and the clamps, none of which the host
  sees. This is acceptable because the host never observes sub-tick
  positions: every position it reads is at a tick boundary, and the
  sub-tick placement can only move a step within its own tick. The only
  sub-tick quantity the host uses is the trigger instant (section 5), and
  there timed steps make the physical position closer to the host's
  interpolation, not further.

## 3. Emitting pulses at those times

### Board and chip facts

| board | chip | STEP pins | DIR pins | STEP ports | STEP+DIR ports | source |
|---|---|---|---|---|---|---|
| SKR Mini E3 V3.0 | G0B1, 64 MHz | PB13, PB10, PB0, PB3 | PB12, PB2, PC5, PB4 | B | B, C | `configs/boards/btt-skr-mini-e3-v3.0.board.kdl` |
| EBB36 CAN V1.2 | G0B1 | PD0 | PD1 | D | D | `configs/boards/btt-ebb36-v1.2.board.kdl` |
| Octopus V1.1 (H723) | H723, 400 MHz | PF13, PG0, PF11, PG4, PF9, PC13, PE2, PE6 | PF12, PG1, PG3, PC1, PF10, PF0, PE3, PA14 | C, E, F, G | A, C, E, F, G | `configs/boards/btt-octopus-v1.1.board.kdl` |

| | G0B1 | H723 |
|---|---|---|
| timers | TIM1-4, 6, 7, 14-17, LPTIM1-2 (RM0444 Rev 6 Figure 1, p. 58) | TIM1-8, 12-17, 23, 24, LPTIM1-5 (stm32-metapac 21.0.0 `metadata_0422.rs`) |
| DMA | DMA1 7 channels, DMA2 5 channels (RM0444 Rev 6 section 10.3, p. 276) through DMAMUX; **cannot reach GPIO** (above) | DMA1 and DMA2 with 8 streams each, BDMA, DMAMUX1 with 8 request generator channels (RM0468 Rev 3 p. 672); DMA1/2 reach AHB4 (GPIO), not the DTCM (Table 2, p. 106) |
| same DMA request on two channels | not allowed unless never active together (RM0444 Rev 6 section 11.4.4 caution, p. 301) | same rule (RM0468 Rev 3 caution, p. 679) |
| used by Kiseki / embassy | TIM2 device clock (counter only, no interrupt, compare channels unused: `hal.rs` `TickTimer`), TIM4 embassy time driver on the G0B1 (`Cargo.toml` chip feature, `time-driver-tim4`), TIM16 at boot only (`entropy.rs`), DMA1 CH1/CH2 for the probe I2C (`probe.rs`) | TIM2, TIM3 as on the G0; LPTIM1 at boot (`chip/h7.rs`) |
| flash wait states at the clock used | 2 WS at 64 MHz (RM0444 Rev 6 Table 13, p. 75) | ITCM/flash per `chip/h7.rs` |

Timer outputs on STEP pins (source: DS13560 Rev 6 alternate-function
tables pp. 58-61; DS13313 Rev 5 pin tables pp. 57-84; cross-checked with
the stm32-metapac pin tables):

* SKR Mini E3 V3.0: PB13 TIM1_CH1N / TIM15_CH1N, PB10 TIM2_CH3 (TIM2 is
  the device clock), PB0 TIM1_CH2N / TIM3_CH3 (TIM3 was the time driver until ksk-8syf, now TIM4),
  PB3 TIM1_CH2 / TIM2_CH2. No four independent timers.
* EBB36: PD0 TIM16_CH1 (one motor).
* Octopus H723: only PF9 (TIM14_CH1, TIM17_CH1N, TIM23_CH4), PE6
  (TIM15_CH2), PF11 (TIM24_CH1), PF13 (TIM24_CH3); four of eight, two on
  one timer.

### (a) One timer-compare interrupt per step event (recommended for the G0)

> **Superseded table (2026-11-29, user decision):** the per-tick slot
> table below was built (rounds A and B) and replaced by per-motor step
> intervals: one entry {first, interval, count, direction} per motor
> sample, O(1) in the motion tick; the compare interrupt keeps per motor
> the next step time and advances it by the interval, raising every motor
> due within 0.5 us in one BSRR write. Cost per step event about 300
> instructions (QEMU), so the four-motor limit is set by events per
> second times that cost (PROPOSED: 1 step per tick for four motors, 6
> for one; `docs/decisions.md`). The text below is kept as the accepted
> proposal.

**How it works** (public knowledge, specialised here). The motion
interrupt evaluates one tick ahead and writes the next tick's step events
into a per-tick table; a compare interrupt on **TIM2 channel 1** (the
device clock itself, so event times are device ticks and need no
synchronisation) plays them: at each event it raises every due STEP pin
in one BSRR write, waits the pulse width, lowers them, and programs CCR1
with the next event time.

* **Table.** Per half (two halves, ping-pong like a ring): an array of S
  set-words indexed by slot (one STEP port on the G0, so one word), a
  bitmap of occupied slots (S = 100 needs four 32-bit words), a DIR word
  for the tick boundary and a `ready` flag (an `AtomicBool`/`AtomicU32`
  with release/acquire). The motion interrupt ORs each step's bit into
  word[slot] and sets the bitmap bit (per step about 15..20 cycles, no
  sort: coincident steps merge by construction).
* **Handler.** Write set-word to BSRR; read TIM2 until 3 device ticks have
  passed (>= 250 ns high, the same rule as `emit_pending` today); write
  the reset word; clear the bitmap bit; find the next set bit (the M0+ has
  no CLZ or CTZ: a de Bruijn multiply and a 32-entry table, about 10
  cycles); write CCR1 = half start + 8 x slot. If the next event is due
  within about 2 us, loop instead of returning (saves exit and re-entry).
  At the end of a half, switch to the other half if its `ready` flag is
  set, apply its DIR word first, clear the flag; if it is not set, emit
  nothing for that tick and count a late fill.
* **Cost per event** (assumed until counted): entry and exit about 16
  cycles each at zero wait states (public knowledge, ARM's figure for the
  Cortex-M0+), more with the 2 flash wait states at 64 MHz (prefetch on,
  ksk-2823); handler about 60..80 cycles plus the 250 ns wait (16 cycles):
  about 120..150 cycles, about 2 us per event. Coincident steps share an
  event.
* **CPU at 64 MHz**: 10 k events/s about 2 %; 100 k about 20 %; 500 k
  does not fit (about 100 %). Realistic printing on the G0 boards is far
  below 500 k: an Ender 3 at 300 mm/s on X and Y is 2 x 24 k steps/s plus
  the extruder (tens of k in total), about 10 % of the core.
* **Event budget.** A per-tick cap E_max (PROPOSED: 30 events per 100 us
  tick, about 60 % of the core at the limit) bounds the worst case. When a
  tick's steps would need more events, the fill merges them on a coarser
  grid for that tick (2, 4, 8 us ... up to the whole tick, which is
  today's burst), keeping the count exact. Merged ticks are counted in the
  statistics. So timing degrades gracefully at very high step rates
  instead of starving the core, and `max_steps_per_tick` keeps today's
  meaning (the count a tick can carry, emitted as fast pulses in the worst
  case).
  *As built (fix round B, 2026-11-29; PROPOSED):* the cap is applied at
  the fill and the overflow goes to the frame's burst tail (shared rounds),
  which guarantees the bound; the handler plays at most 2 pulses per entry
  and then re-arms 3 us later (a bounded run; a pend would tail-chain
  before SysTick). With the estimated entry cost (about 4.5 us, SRAM code
  at 2 cycles per instruction) the event interrupt's 3/8 share of a frame
  holds 3 slot events plus 6 tail rounds, so a timed G0 build advertises
  4 steps per tick (40 k steps/s per motor, any motor count), not the
  burst's 25 (`step_play::G0_TIMED`; `docs/motion.md` "Timed step
  placement"). Measured costs on hardware re-derive it.
* **Steps of one motor in one event slot.** At most one step per motor per
  slot event; a motor that needs more steps than free slots in a tick (only
  above S/2 steps per tick) takes the coarse path for that tick.
* **Remembered instants and idle time** (*as built, K-808, 2026-12-14*).
  The handler keeps per motor the device tick of its last STEP set, for
  the least period and the DIR hold across entries, and treats it as
  fresh while it is within 2^30 ticks (134 s at 8 MHz) of the new
  entry's first step. Device ticks wrap every 2^32, and the handler
  cannot age that value itself: it does not run while the motor has
  nothing to play. So the motion tick ages it, from a path that runs
  whether or not anything moves: `Filler::tick_end` counts the device
  ticks since the last checkpoint and which motors had an entry in that
  window; at each checkpoint (every `QUIET` = 2^29 ticks) it bumps the
  quiet epoch of the motors that had none in the shared
  queues (one plain store, the filler the only writer); the handler
  compares the epoch when it starts an idle motor again
  (`Player::refill`, the only path by which a motor with no action takes
  an entry) and forgets the instant when it changed. The freshness
  window misjudges a gap only above 3 * 2^30 ticks, which contains at
  least five whole quiet windows (a window is `QUIET` plus one tick), so
  the epoch is bumped; a kept instant is at most 2 * (`QUIET` + one tick)
  old, which the window already calls stale. This needs tick ends much
  closer together than `QUIET` (SysTick never stops); a shorter gap the
  freshness window judges correctly. Before this, an
  idle of 2^32 - 2^30 to 2^32 ticks (403 to 537 s, and every 537 s
  after) left the stale instant looking up to 2^30 ticks ahead: the next
  move was held back by that much, its queues filled and its steps were
  lost (`InternalError`). It is per motor: a motor idle that long while
  others keep stepping had the same stale instant. The ring merger had
  the same bug and the same shape of cure (K-802); the precise-dma
  renderer re-anchors its slots at every motion tick already and is safe
  (audited under K-808, with a host test).
* **Jitter.** The event interrupt must preempt the motion interrupt (whose
  body is up to 546 device ticks, measured 2026-11-29). New priority order
  on the M0+ (four levels): **0 step events, 1 M (SysTick), 2 H and the HAL
  interrupts, 3 spare** (today: 0 M, 1 H, 2 HAL; `docs/firmware-contexts-
  proposal.md` section 2). Each event is short (2 us), so M is delayed by
  at most E_max x 2 us per tick, which the fill deadline (a whole tick,
  below) absorbs. What still delays an event: any PRIMASK critical section
  (the M0+ has no BASEPRI). Today the device lock between M and L is a
  critical-section mutex (`motion.rs`), so a long `Device::handle` in L
  delays events by its length (tens of us). The lock removal planned in
  the contexts proposal becomes a prerequisite for good timing on the G0;
  until then the jitter is the longest critical section. The handler
  records its entry lateness (TIM2 CNT minus CCR1, exact, a few cycles)
  for the statistics, so the jitter is measured on every event.
* **Late fill, stale steps, stop, fault.** Stale output cannot happen: the
  handler consumes (clears) the table as it plays and never replays a
  half without a fresh `ready`. A motion interrupt that hangs leaves no
  events: the motors stop within one tick. A late fill sets `ready` after
  the half began; the handler then starts it at its first slot still in
  the future, and steps whose slots have passed move to the first free
  future slots (count exact, today's burst behaviour for that tick); the
  overrun guard counts it. A triggered stop lets the playing half finish
  (one tick of travel at most, positions tick-exact as today) and fills
  nothing after it. A halt or fault clears both halves and disables the
  compare interrupt before forcing safe levels. The hard-fault handler runs
  at a higher priority than any interrupt, so no step event runs after a
  hard fault (architecture fact, public knowledge).
* **DIR.** Direction changes at a tick boundary: the handler writes the
  DIR word before the first set of the half. DIR may be on another port
  (SKR: PC5), so the DIR word is a list of (port, BSRR word) pairs, at most
  two on the SKR. The fill keeps a reversing motor's last old step at or
  before slot S-2 (DIR hold >= 1 us) and its first new step at or after
  slot 1 (DIR setup >= 1 us); the datasheet needs 20 ns
  (`docs/tmc2209.md`). Reversals happen near zero speed, so the clamp
  never binds in practice. The same per-motor clamp keeps two steps of one
  motor at least two slots apart across a tick boundary.
* **unsafe.** Unmasking the TIM2 interrupt line (`NVIC::unmask` is
  `unsafe`, cortex-m 0.7.10 `src/peripheral/nvic.rs`, as cited in the
  contexts proposal) and setting its priority, the same class as the
  priority stores already in `chip/g0.rs`. Needs a user decision (section
  8). Everything else (TIM2 CCR1 and DIER through `embassy_stm32::pac`,
  the tables as atomics) is safe.
* **RAM**: two halves x (100 words + 4 bitmap words + DIR pairs) about
  850 B at S = 100.
* **H723**: the same scheme works (about 0.3..0.5 us per event, dominated
  by AHB4/APB1 latency, assumed from the `docs/motion.md` cost model), but
  (b) is better there.
* **EBB36**: same code as the SKR (one port, D).

### (b) Timer-paced DMA playback of BSRR words (recommended for the H723)

> **Refined for both H7 parts (2026-12-11, proposal):**
> `docs/h7-dma-step-output-proposal.md` (`step-output "precise-dma"`,
> K-643). TIM23 below does not exist on the H750 and TIM4 is a PWM timer
> on the Octopus; there TIM5 paces and TIM8 gates, and the ring is a
> 512-slot timeline filled from the interval mechanism's entries. The
> text below is kept as accepted.

Not possible on the G0 (DMA cannot reach the IOPORT GPIO, above). On the
H723:

* **Rings.** One ring per GPIO port that carries STEP or DIR: ports A, C,
  E, F, G on the Octopus. Each ring has 2 S words (two halves, one per
  motion tick), circular mode (RM0468 Rev 3 section 15.3.10, p. 622),
  memory increment, peripheral address = that port's BSRR. A step in slot
  s puts the STEP bit into word s (set) and word s+1 (reset half-word); the
  DIR bits of a tick go into word 0 of its half; a zero word changes
  nothing. Pulse high one slot, low at least one slot.
* **Requests.** The same DMAMUX request must not drive two channels at
  once (RM0468 Rev 3 p. 679), so each ring needs its own request. TIM23
  (32-bit) provides five at the same period: TIM23_UP and TIM23_CH1..CH4
  (DMAMUX1 inputs 130 and 126..129, RM0468 Rev 3 p. 673), the compare
  values staggered a few timer clocks apart inside the slot. Five streams
  on DMA2 (DMA1 or 2: 16 streams in total).
* **Alignment.** TIM23 can be slaved to TIM2 (ITR1 = TIM2, RM0468 Rev 3
  Table 355, p. 1712), started by TIM2's trigger output, with the same 8 MHz
  prescaled clock and ARR = 7 for 1 us slots: slot boundaries at a fixed
  TIM2 phase, no drift. A step in slot j of tick k goes out at
  t_k + j us + a constant DMA latency (assumed tens of ns; measured).
* **Fill deadline.** SysTick stays the motion interrupt; it evaluates one
  tick ahead and fills the half that plays from the next tick boundary;
  first it clears the dirty words (it keeps their indices) of the half
  that just finished. Deadline: a whole tick.
* **Stale steps and a hung CPU.** Circular playback replays whatever is in
  the ring. CPU clearing handles the normal case; a motion interrupt that
  stops entirely would replay the last two halves forever (an energised
  motor moving on its own until the 100 ms layer-2 supervisor check). That
  is a safety defect, so the design needs a hardware dead-man: TIM4 in
  one-pulse mode, retriggered by the motion interrupt every tick with a
  pulse of two ticks, gates TIM23 (gated slave mode, RM0468 Rev 3 Figure
  473, p. 1697; TIM4 is TIM23's ITR3, Table 355). TIM23's single slave input
  then cannot also take TIM2's trigger, so the phase is set by starting
  TIM23 from software at a computed TIM2 count with interrupts masked and
  reading both counters back (same clock, so the measured offset is
  constant); re-measured whenever the gate closed. To verify on the bench;
  until it works the H723 uses (a).
* **Late fill.** On entry and after filling, read the stream's NDTR
  (remaining transfers): if the player is already inside the half being
  filled, steps whose slots passed move to the first slot at least two
  ahead of the player (count exact), and the overrun guard counts it.
* **Several ports and skew.** Five transfers per slot, staggered by the
  compare offsets (a few timer clocks, assumed < 100 ns): skew between
  ports, no effect on any pulse width.
* **Bus load (assumed, measured in step 7 of the plan).** 5 M transfers/s
  from AXI SRAM to AHB4 through the D2-to-D3 bridge (RM0468 Rev 3 p. 106);
  the CPU uses AXI and AHB4 for its own GPIO and timer reads (the
  `docs/motion.md` cost model), so step output and CPU contend on AHB4.
* **RAM**: 5 rings x 2 x 50 words (20 kHz, 1 us) = 2 KB, in the AXI SRAM
  at 0x2400_0000 where the firmware's RAM is (`kiseki-fw-support/src/
  chip.rs`), reachable by DMA1/2 (Table 2, p. 106); D-cache off
  (`chip/h7.rs`), so no coherency work.
* **CPU**: fill about 20 cycles per step at 400 MHz: under 3 % at 500 k
  steps/s; no interrupt per step.
* **unsafe**: none for the DMA (registers through `embassy_stm32::pac`, the
  rings as `AtomicU32` statics whose address is handed over as an integer).
* **Halt and hard fault**: disable the streams before forcing safe levels;
  the hard-fault handler must do the same (new item for `panic.rs`).

### (c) Timer output channels on STEP pins

Not general on these boards (pin facts above). The EBB36 could drive PD0
from TIM16, but (a) is the same code as the SKR's. Not proposed.

### (d) RP2040 PIO (outline, unverified)

Public knowledge about the RP2040: PIO state machines are paced by a
fractional clock divider, take words from a FIFO fed by DMA, drive up to
32 consecutive pins per `out`, and the SIO has a hardware divider. A state
machine looping "`out pins, N` then a fixed delay" plays the same per-slot
words as (b) (one bit per pin instead of BSRR halves), DMA-fed, with M on
core 1 (contexts proposal section 2). STEP pins must be consecutive for one
`out` instruction (board-dependent). The placement code is shared with the
STM32 builds.

### (e) Hybrids

(a) on the G0 already contains the hybrid that matters: precise events up
to an event budget, coarser merging (down to today's burst) above it. A
separate run-time switch between mechanisms is not proposed. The burst
emitter stays for the simulator-equivalent path, for builds without the
new output, and as the comparison image.

### Summary

| | resolution | jitter | CPU @ 10k / 100k / 500k steps/s | RAM | chips | unsafe | verdict |
|---|---|---|---|---|---|---|---|
| burst (today) | 50 us | 0..T | G0 ~1 / 10-20 / 15-55 % | small | all | no | replace |
| (a) event interrupt, 1 us grid | 1 us (125 ns possible) | longest critical section; measured per event | G0 ~2 / ~20 % / capped (merged) | ~0.85 KB | all | NVIC unmask | **G0** |
| (b) DMA playback, 1 us | 1 us | DMA arbitration (assumed < 0.1 us) | H7 < 1 / < 1 / ~3 % | 2 KB | H7 (not G0) | no | **H723**, after the dead-man works |
| (c) timer outputs | 125 ns | none | ~0 | none | not on these boards | no | no |
| (d) PIO | 1 clock | none | fill only | ~(b) | RP2040 | rp HAL | RP2040 |

## 4. The tick rate once timing is decoupled

With steps placed inside the tick, the tick rate trades evaluation cost
against:

* **Chord error** (section 2): below one 1 us slot at 10 kHz in the
  aggressive case.
* **Steps per tick**: at most `D1_LIMIT` = 127 and the `u8` capability;
  precise timing up to S/2 per motor per tick and the event budget.
* **Stop latency**: a trigger acts at the next tick boundary plus the
  playing half, up to 2 T: 200 us at 10 kHz, 1 um at 5 mm/s homing speed.
  The trigger instant itself is latched in device ticks
  (`docs/triggered-stops.md` "Key idea").
* **Credit, queue and stream dynamics**: milliseconds; fewer segments per
  second at a lower rate.
* **Fixed point and durations** (`docs/motion.md` "Limits"):
  `MAX_DURATION` 2^24 ticks = 28 min at 10 kHz, `MAX_CUBIC_DURATION` 2^18 =
  26 s; wire fractional bits shrink by one per term. No range problem.
* **Host**: it reads `Capabilities::motion_tick_ticks`
  (`crates/kiseki-machine/src/homing.rs`, `crates/kiseki-host/src/
  trigger.rs`, telemetry, bench); no 20 kHz constant in `kiseki-machine`
  or `kiseki-host`. Planner phases round to 100 us instead of 50 us.
* **Housekeeping rotation** (8 slots per motion tick): rates halve at 10
  kHz (PWM edge resolution 200 -> 400 us, credit latency 200 -> 400 us,
  minimum sensor interval 400 -> 800 us; split-tick row of
  `docs/decisions.md`). Inside every thermal bound, but the sensor
  minimum is user-visible: PROPOSED.

**CPU budget, G0** (measured 2026-11-29: idle 53, one moving motor about
136 of 400 device ticks, so about 83 per moving motor before ksk-t9n3; one
device tick = 8 cycles):

| tick | 4 motors evaluating | + events at 100 k steps/s | total |
|---|---|---|---|
| 20 kHz (400) | 385 / 400 = 96 % | ~20 % | does not fit |
| 10 kHz (800) | 48 % | ~20 % | ~68 % |
| 5 kHz (1600) | 24 % | ~20 % | ~44 % |

H723 (estimate, `docs/motion.md` budget table): 8 motors at 20 kHz are
about 2..6 us of evaluation per tick, about 10 %; DMA fill under 3 %.

**Recommended (PROPOSED):** G0B1 10 kHz (800 device ticks), 1 us event
grid (S = 100); H723 20 kHz, 1 us slots (S = 50); RP2040 10 kHz to start.
ksk-t9n3 lowers the per-motor cost; the recommendation does not depend on
it.

## 5. Effects on the rest of the system

* **Triggered stops and homing**: the trigger tick is latched as today; the
  host computes the position at the trigger instant from the mirror. With
  bursts the motor was up to one tick of travel away from that
  interpolation at the instant; with timed steps it is within one slot.
  Homing and probing improve without host changes. Steps after a trigger:
  at most the rest of the playing half (one tick of travel).
* **Overrun guard** (`motion.rs`): same meaning, plus late fills and merged
  (coarsened) ticks as counters.
* **Contexts**: the fill is M's (it owns STEP/DIR). On the G0 the event
  interrupt becomes a fourth, tiny context above M (level 0) that owns
  nothing but the table halves it consumes; M moves to level 1, H shares
  level 2 with the HAL interrupts. The lock removal for M is a
  prerequisite for low jitter. M's deadline becomes "before the next tick
  boundary", which relaxes M. On the RP2040 core 1 runs M; PIO plays.
* **Bit-exact position reporting**: unchanged (section 2).
* **Bench stream**: add event lateness (max, histogram), late fills,
  merged ticks, events per tick; an analyser comparison profile.
* **`max_steps_per_tick`**: keeps its meaning (count per tick), up to
  `D1_LIMIT`; the precise-timing limit (S/2, event budget) is a device
  statistic, not a wire field.
* **Wire and host**: no wire change, no `SCHEMA_HASH` change, no host
  change beyond the reported `motion_tick_ticks`. The simulator should
  report the tick rate of the firmware it stands for (section 8).
* **fw-core**: `StepOutput::step(motor, steps)` grows the start fraction
  and the 32-bit d1 (or takes the `Sample`), fw-core evaluates one tick
  ahead, and the simulator records a sub-tick time per step (virtual time,
  deterministic) so e2e tests can check step times against the ideal
  trajectory.
* **Safety**: steps now leave after the motion interrupt returns. On the
  G0 a hung M leaves no events (motors stop within a tick). On the H723 the
  dead-man gate is required before (b) ships.

## 6. Recommendation

* **G0B1 (SKR Mini E3 V3.0, EBB36): (a)**, one TIM2-compare interrupt per
  step event on a 1 us grid, events merged across motors, an event budget
  per tick with coarser merging above it, the motion tick at 10 kHz,
  priorities 0 events / 1 M / 2 H + HAL. Needs one new `unsafe` (NVIC
  unmask) and the M lock removal for low jitter.
* **H723 (Octopus): (b)**, TIM23-paced DMA playback, five rings (ports A,
  C, E, F, G), 1 us slots, 20 kHz, with the TIM4 dead-man gate; (a) until
  the gate is shown to work.
* **RP2040: (d)** PIO with the same slot words.
* **All**: chord placement with an incrementally maintained reciprocal,
  evaluation one tick ahead, positions tick-exact and bit-exact as today.

What would change it: event cost on the G0 well above 2 us or entry
jitter above about 2 us after the lock removal (then a coarser grid, or
precise timing only below a rate); DMA bus contention on the H723 above
about 10 % of the motion tick (then (a) there too); the dead-man gate not
working (then (a) on the H723).

**Smallest de-risking experiment (SKR Mini, bench image, drivers never
enabled):** a TIM2-CC1 event interrupt at level 0 playing a fixed table
(pulses on PB13 at known slots, including clusters 1 us apart and a marker
pin at each half start) while the normal motion tick and USB run. Measure
with a logic analyser: event time against the table (lateness
distribution), pulse widths, behaviour while the host streams (USB
critical sections) and while L holds the device lock; and from the bench
statistics the handler's cycles per event and the motion tick cost with
events running. About 150 lines in the bench image, one hardware session.
The H723 equivalent (TIM23 + one DMA ring + the gate) follows before step 7.

## 7. Migration plan

| step | content | gate | size |
|---|---|---|---|
| 1 | G0 bench experiment above | hardware: cycles per event, lateness distribution, widths; entries in `docs/hardware-test-queue.md` | S |
| 2 | fw-support: placement (chord, reciprocal with Newton and check), per-tick event table, merging and budget, DIR clamps, late-fill rule; host property tests | host tests | M |
| 3 | fw-core: evaluate one tick ahead; `StepOutput` carries fraction and d1; simulator records sub-tick step times; e2e checks against ideal times | `cargo test` | M |
| 4 | G0 production: event interrupt behind a build option (`step-output "precise-interrupt"`), priorities moved, bench-stream profiles a-d with an analyser comparison script | hardware: edges within 1 us + measured lateness of ideal, no lost steps over a long profile | M |
| 5 | Driven motors on the SKR (TMC2209, StealthChop and SpreadCycle): burst image against timed image, same G-code, microphone and analyser | hardware (extends #71) | S |
| 6 | Timed output the G0 default; tick 10 kHz; docs for the halved housekeeping rates | hardware: tick + events under 70 % at 4 motors, 100 k steps/s | S |
| 7 | H723: TIM23 + DMA rings + dead-man gate, bench first, then production | Octopus hardware: per-port widths and skew, gate stops playback within 2 ticks of a stalled M, contention | M |
| 8 | EBB36 (same G0 code, port D); RP2040 PIO when that port exists | hardware each | S / L |

Prerequisite: the M lock removal (contexts proposal) before step 6 for
low jitter; the scheme works without it, with jitter equal to the longest
critical section (measured from step 1).

Risks: event cost on the M0+ higher than estimated (flash wait states;
mitigation: run the handler from RAM, which needs a linker-section
attribute that is `unsafe` in edition 2024, so a user decision); critical
sections in embassy (USB, FDCAN on the EBB36) larger than expected;
H723 bus contention; the dead-man gate (safety-critical: steps 4 and 7
reviewed as safety-critical code).

## 8. Open questions for the user

**Answered 2026-11-29: the recommended option in every question** (1
accept; 2 as listed; 3 G0 to 10 kHz; 4 about 30 events per 100 us tick,
merged above; 5 finish the playing half; 6 keep the burst path as
comparison and fallback; 7 simulator reports the target's rate,
selectable). The bench experiment of section 6 may run after or in
parallel with the implementation; it is not a gate.

1. **New `unsafe` for the G0 event interrupt** (NVIC unmask and priority
   of TIM2): accept as a listed exception like the hard-fault handler
   (recommended: there is no safe API and the G0 has no alternative), or
   keep bursts on the G0?
2. **Priority order on the M0+**: 0 step events, 1 motion tick, 2
   housekeeping and HAL interrupts (recommended), which changes the
   contexts proposal's table.
3. **Tick rate**: G0 to 10 kHz with timed steps (recommended), which halves
   the housekeeping rates and doubles the minimum sensor interval to 800
   us; or keep 20 kHz and accept a tighter budget until ksk-t9n3?
4. **Event budget**: precise up to about 30 events per 100 us tick
   (300 k events/s peak, about 60 % of the G0 core), merged above
   (recommended), or a lower cap that leaves more for thread mode?
5. **Trigger stops**: finish the playing half (recommended: one tick of
   travel at most, positions stay tick-exact), or cancel mid-half for
   one-slot latency with a sub-tick stop position the host must read back?
6. **Burst path**: keep as the comparison and fallback build
   (recommended), or remove once timed output is proven?
7. **Simulator tick rate**: report the target firmware's tick rate,
   selectable (recommended), or keep 20 kHz for all simulations?
