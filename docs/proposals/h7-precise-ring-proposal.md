# Precise-ring step output on the STM32H7 (`step-output "precise-ring"`)

Status: **ACCEPTED** by the user on 2026-12-14: the recommendations of
section 14 are DECIDED, except decision 2, where the user chose a
**10 kHz** motion tick (not the recommended 20 kHz). Everything that
depends on the tick (sections 5, 6, 8, 9, 11, 13) is stated for 10 kHz.
Slices 1 and 2 are built (section 15, "As built") and landed; hwtest 394
(K-766) has run on the Sovol Zero bench in part (tick-bench, lateness,
analyser; stall and ClearFault not run) and its costs are refitted
(section 6). Lific: K-764 (feature), K-765 (slice 1), K-774 (slice 2), plan
K-PLAN-21; hardware tests 394 to 396 (K-766, K-767, K-768).

This extends the G0's precise-ring output (`docs/g0-precise-ring-
proposal.md`, K-736, read that first: this document only states what
differs) to the STM32H7, first on the Sovol Zero main board (H750,
`configs/boards/sovol-zero-main.board.kdl`, machine
`configs/machines/crankyfrank.kdl`), so that it can be compared on the
bench against `precise-dma` with the analyser on the step/dir mirrors
(user request, 2026-12-14). A separate document rather than a section of
the G0 proposal: the G0 proposal is ACCEPTED with its decisions and
as-built sections, and the H7 port changes a shared data format and adds
chip questions (memory, bus, priorities) the G0 never had.

References: RM0433 Rev 9 (STM32H742/743/750), RM0468 Rev 3 (H723),
DDI0403E.b (ARMv7-M ARM), all in `~/proj/kiseki-docs/`; the H7 facts of
`fw/README.md` "Precise-dma step output" and `fw/kiseki-fw-stm32/src/chip/
h7.rs` are reused, not re-derived.

## 1. What it is and is not

**Is:** `step-output "precise-ring"` accepted for STM32H7 boards (H750
and H723), with the same mechanism as the G0: the motion tick merges every
motor's steps into a sparse SPSC ring of ready-to-write BSRR events
(`step_event_ring::Merger`), a minimal TIM2 capture/compare 1 interrupt
plays them (`RingPlayer::service`). What changes:

* a STEP event carries **one BSRR word per STEP port** (section 3), so
  motors on different ports share an event (the Zero has one motor per
  port: X PE1, Y PD3, Z PA5);
* the player **settles** its GPIO stores (ODR read + DSB) before timing
  the pulse, as the H7 burst path does;
* ring, player state and statistics in the **DTCM**; the player's code
  from flash through the I-cache (ITCM only on the bench's word,
  decision 3);
* **10 kHz** motion tick (800 device ticks; DECIDED, decision 2), half
  the H7's burst and `precise-dma` rate;
* an H7 cost model `h7_ring(motors, tracks, step_ports)` (ESTIMATES).

**Is not:**

* A wire or evaluator change (`SCHEMA_HASH` unchanged; bench figures on
  the existing `StepEvents`/`StepFill` timing pages, as on the G0).
* A replacement for `precise-dma`: crankyfrank keeps `precise-dma` as its
  configured output (user decision 12 of the DMA proposal); precise-ring
  is a build option for the comparison.
* `precise-interrupt` on the H7 (stays G0 only).
* A fix for PRIMASK jitter: every lock in the firmware is a PRIMASK
  section (`chip/h7.rs` `set_interrupt_priorities`), so locks hold the
  player off as on the G0. BASEPRI exists on the M7 (DDI0403E.b B1.4.3,
  PDF p. 575: "BASEPRI changes the priority level required for exception
  preemption") but using it is a firmware-wide lock change (not now,
  decision 4).
* Anything for the F103 toolhead (section 10).

## 2. Chip facts (verified)

| fact | value | source |
|---|---|---|
| device tick | TIM2, 32-bit, 200 MHz / 25 = 8 MHz (125 ns = 50 CPU cycles at 400 MHz) | `chip/h7.rs` `TIM2_CLOCK_HZ`, RM0433 Rev 9 chapter 39 |
| TIM2 interrupt | NVIC position 28, "TIM2 global interrupt" | RM0433 Rev 9 Table 147, p. 754 (H723: from stm32-metapac's `Interrupt::TIM2`, not re-checked in RM0468) |
| TIM2_SR | UIF, CC1IF..CC4IF, TIF, CC1OF..CC4OF, rc_w0: the G0's `SR_BITS` 0x1E5F holds | RM0433 Rev 9 39.4.5, p. 1685 |
| CC1 free on the H7 | TIM2 is only read elsewhere (`TickTimer`, the crystal checks restore it before `init`); `precise-dma` uses TIM5/TIM8 | `chip/h7.rs` `before_init`, `after_init`; DMA proposal section 3 |
| TIM2 frozen in debug halt | set in `after_init` | `chip/h7.rs` |
| GPIO | ports A..K at 0x5802_0000.., on AHB4 (D3 domain) | RM0433 Rev 9 Table 8, p. 132 |
| DTCM | 128 KiB at 0x2000_0000, CPU (and MDMA) only, single cycle | RM0433 Rev 9 §2.4, p. 136; `chip/h7.rs` "RAM" |
| ITCM | 64 KiB at 0x0000_0000, "code for time-critical routines (such as interrupt handlers)" | RM0433 Rev 9 Table 7, p. 131; §2.4, p. 136 |
| caches | I-cache on, D-cache off (every AXI SRAM access uncached) | `chip/h7.rs` "Caches" |
| priority bits | 4 (16 levels; the scheme uses the top four) | `chip/h7.rs` `PRIO_BITS` |
| STEP ports of the H7 boards | Zero 3 (A, D, E), Octopus V1.1 4 (C, E, F, G), Manta M8P V2.0 5 (B, C, D, E, G) | board files |

**GPIO write latency.** A CPU store to a GPIO BSRR goes through the AXI
matrix and the D1-to-D3 bridge to AHB4 and is posted: the store retires
before the pin changes. The H7 burst path settles with a read of the last
port's ODR then a DSB (`chip/h7.rs` `settle_gpio`, its design argument
and hwtest 118). Costs, ESTIMATES (`step::H7_SLOT_COST`): counter read 40
cycles, port write 30, settle 45. Not measured on the H750.

## 3. Event format across STEP ports (fact 2)

Today `RingEvent { due, word, port, steps }` with `port = STEP_EVENT`
writes one STEP port; `build.rs` and `tables::precise_interrupt_bits`
refuse STEP on more than one port. Three options were weighed:

| option | slot | Zero, X+Y+Z due together | coarsening on the Zero | verdict |
|---|---|---|---|---|
| (a) per-port words: a STEP event holds W words, one per STEP port | 2 + W words | one event: 3 set writes, settle, high, 3 reset writes | merges all three motors | DECIDED (decision 1) |
| (b) one port per event (`port` = STEP port index) | 3 words | three events, each a full pulse: 0.75 us+ between ports | merges nothing (one motor per port) | rejected: coarsening is useless on the Zero and events triple |
| (c) variable-length events | 2 + k words | as (a) | as (a) | rejected: wrap handling in an SPSC ring, for RAM the H7 has |

**(a), DECIDED:** `EventRing<N, W>`, slots `[AtomicU32; 2 + W]`, meta
last so that W = 1 is today's slot. (As built, slice 1 differs in three
details below: no `MotorBits.step_port`, no port mask in meta, and
`step_port_word(port, w)` beside `step_word(w)`; see section 15,
"Deviations from section 3".)

| word | STEP event | DIR event |
|---|---|---|
| 0 | `due` | `due` |
| 1 .. 1+W | set word of STEP port k (0 when no motor of port k steps); reset word = halves swapped | word 1 the DIR word, the rest unused |
| 1+W | meta: bits 0..7 `STEP_EVENT`, 8..15 steps, 16..20 STEP port mask | meta: DIR port index |

* `MotorBits` gains `step_port: u8` (index into `board::STEP_PORTS`);
  `Merger::push_step` ORs each joined motor's bits into its port's word
  and sets the mask bit.
* `RingPlayer::write` (STEP): every masked port's set word in port order,
  `StepIo::settle()`, counter read, wait `high`, every reset word,
  `settle()`, counter read. `StepIo` gains `settle` (default no-op: G0)
  and `step_word(port, w)`.
* W = `STEP_PORTS.len()`, at most 5 (the Manta; `build.rs` refuses more,
  as `precise-dma` refuses a sixth ring).
* Mirrors: a mirror bit sits in its pin's port word (today's rule). With
  per-port words a mirror can also sit in the word of **another STEP
  port** of the same event (X STEP mirror on PA10, EXP1.3, in Z's port A
  word): DECIDED, decision 7 (slice 2, precise-ring images only).
* **G0 = W 1:** the same three words per slot in the same order (due,
  word, meta; the mask bits are new in meta), the same BSRR writes in
  the same order, `settle` a no-op. The G0 behaviour is unchanged and its tests must pass
  unchanged; its machine code changes slightly (mask test, one port loop
  of length 1). Shared code, not a second module: DECIDED, decision 1.

**Costs of (a).** Ring RAM `N * (2 + W) * 4`: N = 256, Zero 5 KiB,
Octopus 6 KiB, Manta 7 KiB (in the DTCM, section 4). Per event: W' set
and W' reset writes for the W' ports that step (at most 2W), two settles.
Push: 2 + W stores.

Grouped steps of different ports leave in port order, each a posted
store: the skew between the first and last port of one event is a few
AHB4 transfers (ESTIMATE tens of ns, against `precise-dma`'s designed
100 ns stagger); hwtest 394 measures D against A on the mirrors. X's
STEP mirror on PA10 (decision 7) shows X's step timing, but it is written
in port A's word, so port E's own edge and its skew stay unseen.

## 4. Memory placement, caches (fact 3)

| what | where | why |
|---|---|---|
| `RING` (`EventRing<256, W>`), `PLAYER` (`RingPlayer`), `PLAY_STATS` | DTCM, next to `motion::MOTION`, `MOTION_CTX`, `SHARED` | single-cycle, no bus contention with DMA (socket line, USB); CPU only, nothing else reads them. Added to `build.rs`'s `.kiseki_dtcm_bss` list by section-name pattern with an ASSERT each, as the three motion statics (no `#[link_section]`); `fw/check-h7-ram.sh` checks the placement |
| the merger (`TimedOut` in `BoardHal`) | where `BoardHal` already is (motion statics, DTCM) | unchanged |
| player and merger code | flash, I-cache on | DECIDED (decision 3); a cold entry (cache miss) adds flash wait states to the entry, which the `lead` covers (the write waits for `due`). ITCM only if hwtest 394 asks for it |
| stack of the handler | the DTCM stack (as every handler) | unchanged |

* `__pre_init` clears the whole DTCM, so the ring starts empty and idle
  (the G0 fix "idle = 0" keeps it `.bss`).
* D-cache off: nothing to maintain. With the ring in the DTCM the
  player's loads are single-cycle; in AXI SRAM each would be an uncached
  bus access (the reason K-665 moved the motion statics).
* No FP: the player and merger are integer code; `check-h7-ram.sh`'s VFP
  check (K-681) stays satisfied.
* `tick-in-ram` stays refused on the H7 (`build.rs`; `docs/decisions.md`
  OPEN "tick-in-ram on the H723"); the G0's "without tick-in-ram"
  warning is not printed for H7 ring images.

**ITCM (decision 3).** Placing `TIM2` (and `Merger::tick_end`) in the
ITCM needs a third memory region in `memory.x`, a load image copied by
`ramtext.rs` with whole 64-bit words (the ITCM's ECC covers 64-bit words,
RM0433 Rev 9 §2.4, p. 137), and the `RAMTEXT_*` lists generalised to it.
It removes cache-miss latency, not PRIMASK latency. DECIDED (decision 3): only if
hwtest 394 shows the cold-entry spread above about 0.5 us.

## 5. Priorities, critical sections, stops (fact 4)

**Priorities.** The G0's timed scheme (`irq_prio::Scheme::
precise_interrupt(line)`): TIM2 level 0, SysTick 1, every other line 2.
`chip/h7.rs` gains `PRIO_SCHEME` and writes it as `g0.rs` does (TIM2 not
unmasked until `precise_ring::start`); the boot and "after start"
read-back (`InterruptPriority` latch) compares against it. The CAN
bridge's FDCAN lines and DMA lines stay at the HAL level.

**Critical sections.** As on the G0: every lock is PRIMASK
(`cortex_m::interrupt::free`, the single-core `critical-section`), so the
player is held off by USB, the CAN bridge, embassy's executor and time
driver, defmt. On the M7 those sections are shorter in time than on the
M0+ (400 MHz); their length on the H750 is UNMEASURED (hwtest 394 records
the lateness spread under USB and CAN-bridge load). `arm_idle` and
`discard` hold the player off with a short PRIMASK section, unchanged.

BASEPRI option (decision 4): a `critical-section` implementation that
raises BASEPRI to level 1 instead of setting PRIMASK, in H7 ring images
only. TIM2 then preempts every lock; it may, because it touches only its
own state, the ring's atomics, TIM2 and GPIO BSRRs. Cost: every lock in
the firmware changes mechanism; the `NVIC::unmask` safety argument
("every lock masks this line") is replaced by an audit of what the
player touches; any GPIO ODR read-modify-write anywhere would race the
player (to check: embassy writes BSRR). DECIDED (decision 4): not in the first build; hwtest 394 measures the PRIMASK jitter first.

**Stops and faults.** The G0's table (`docs/motion.md` "Precise-ring step output") holds unchanged: the glue is chip-neutral (`cfg(step_event_
irq)` in `hal.rs`, `motion.rs`). H7 specifics:

| condition | behaviour |
|---|---|
| halt, triggered stop, host stop or loss | fw-core stops queuing; the ring plays out: at most the lead (2 ticks = 200 us at 10 kHz) plus the current tick (100 us), so up to about 300 us of steps (`precise-dma` at 20 kHz: about 150 us). Positions stay bit-exact, no host change (as on the G0); at 50 mm/s homing up to about 15 um more travel after the trigger than 0, against about 7.5 um at 20 kHz |
| lock-out, `Shutdown` (`discard_steps`) | O(1) drop under PRIMASK, count afterwards (as built on the G0); DIR unknown afterwards |
| `force_safe_levels`, `all_off` (panic, HardFault incl. the H7's stack-overflow entry, guard trip, refused tick, bootloader entry, stall supervisor) | `precise_ring::stop()` (latch, CC1IE off, NVIC mask, then DSB and ISB on the H7 so the mask holds before `stop` returns) before STEP is forced inactive, as on the G0. The player at level 0 is never preempted by a stop caller, so it never stops mid-pulse; a fault inside the player never returns to it and the safe levels lower STEP |
| stall + `ClearFault` | the stop latch makes it loud (`InternalError` at the first step, until reset), as on the G0 |
| IWDG reset | outputs at reset state, the ring gone with RAM init |

No hardware dead-man is needed: the ring holds only what the motion tick
pushed (at most about three ticks ahead), so a stalled tick lets the
player run dry within about 300 us and stop; `TickOverrun` and the stall
supervisor stay.

**Overrun guard.** Unchanged and chip-neutral: `motion.rs` takes the
player's busy time out of the tick's own cost (`PLAY_STATS.busy_at`),
the guard's budget is `tick_guard::budget(800)` = 700 device ticks.

## 6. Motion tick and cost model (fact 5)

**Tick (decision 2, DECIDED by the user: 10 kHz).** 800 device ticks,
T = 100 us; new constant `step_event_ring::H7_RING_PERIOD = 800`.
`motion.rs`'s `MOTION_HZ` under `step_event_irq` becomes per family (G0
`G0_TIMED_PERIOD` 1600, H7 `H7_RING_PERIOD` 800), reported as
`motion_tick_ticks` = 800; the host's planner reads it, as for the G0's
5 kHz.

| what follows from the tick | value at 10 kHz | H7 burst / precise-dma (20 kHz) |
|---|---|---|
| step lead (`LEAD` = `LEAD_TICKS` x period) | 2 ticks = 1 600 device ticks = 200 us | 100 us |
| play-out after a stop (lead + current tick) | up to about 300 us | about 150 us (dma: ring up to ~141 slots ahead) |
| ring occupancy at the limit | about 3 ticks x (22 events + DIRs) = about 75 of 256 | - |
| housekeeping rotation | every chore at half the H7 burst rate (the rotation's slots follow the motion tick, as the G0 timed build's quarter) | as today |
| chord error, aggressive case of the timed step output | about 250 ns (it grows with T squared: 63 ns at 20 kHz x 4) | 63 ns |
| overrun guard budget (`tick_guard::budget`) | 700 device ticks | 350 |
| toolhead (F103 burst) | 10 kHz: the same tick as the main board | main 20 kHz, toolhead 10 kHz |

**`H7_RING_COST`, ESTIMATES in device ticks of 50 cycles** (as first
built; refitted by hwtest 394, see "hwtest 394 refit" at the end of this
section, whose figures are the current ones):

| term | estimate | basis |
|---|---|---|
| `event` | 12 + 2 per STEP port (Zero 18 = 900 cycles) | entry/exit 30, counter reads 5 x 40, DTCM peek/pop with barriers 70, set and reset writes 2 x 3 x 30, two settles 90, high time 3 ticks 150, compare and SR writes 60, statistics 20: about 830 at three ports, rounded up |
| `step` + `step_track` | 1 + 1 per track (Zero 4 = 200 cycles) | the G0's three passes over the tracks, about 50 M7 cycles per track pass: deliberately coarse (one tick is the unit) |
| `push` | 1 | 2 + W DTCM stores and a barrier |
| `fill` | 10 (500 cycles) | `H7_DMA_COST`'s measured per-sample term (entry and render setup, hwtest 380), an upper bound for the entry alone |
| `other` | 20 + 6 per moving motor | `H7_DMA_COST`'s fit (rest of tick 1000, evaluation 300 per motor; K-703) |

`h7_ring(motors, tracks, ports)` = `RingLimits::derive` with these terms,
`period` 800, player share 4/8 (400 device ticks), tick 7/8 (700),
catch-up 3/2 (1 200), least period 16 ticks (2 us: at most 50 steps per
tick), tracks counted at least 3. Results **as first built (superseded by the
refit note below; history)** (a Python replica of `derive`; slice 1 pinned
them in tests):

| board (motors, ports) | event budget per tick (per second) | limit per motor per tick (steps/s) | at the limit: player / tick / catch-up (device ticks) | coarsens above (steps per motor per tick, all moving) |
|---|---|---|---|---|
| **Sovol Zero (3, 3)** | **18 (180 k events/s)** | **17 (170 000)** | 396/400, 690/700, 984/1 200 | 6 |
| Zero without X (2, 2) | 21 | 21 (210 000) | 400/400, 645/700 | 10 |
| one motor | 24 | 24 (240 000) | 336/400, 492/700 | never (one motor's steps are never merged) |
| four motors, three ports | 18 | 9 (90 000) | 396/400, 682/700 | 4 |
| Octopus (8, 4) | 16 | 2 (20 000) | 320/400, 628/700 | 2 |
| Manta (8, 5) | 14 | 2 (20 000) | 352/400, 660/700 | 1 |

(Event budget = player share / event cost less `COARSE_SLACK` 4: the
Zero's raw 22 events per tick, 220 000 events/s, at half the core.)

**crankyfrank's need at 10 kHz.** 250 mm/s travel; on the CoreXY
diagonal one belt runs at 354 mm/s x 320 steps/mm = 113 300 steps/s =
**11.3 steps per 100 us tick**, against the limit **17** (170 000
steps/s; **superseded: 14 after the refit**): 1.5 times margin (1.24 after). Along X both belts run 250 mm/s = 8 steps
per tick each. For any CoreXY direction the two belts together make at
most 2 x 250 mm/s = 160 000 steps/s = 16 per tick, plus Z (20 mm/s x 800
steps/mm = 1.6 per tick when it moves with them): at most 17.6 staged
steps per tick, within the event budget of 18 **(superseded: the refit's
budget is 14, so those ticks coarsen; see below)** (outside catch-up
ticks). For
reference: `precise-dma` advertises 21 per 50 us tick (420 000 steps/s).

**hwtest 394 refit (2026-12-14, K-766, K-803; user decision to apply
it).** Measured on the H750 (Sovol Zero main board, `RESULTS-394.md`
section 4): the player's busy per STEP write 19.5 device ticks with one
port written, 22.0 with three; the fill per tick 21.6 (median) to 26.4
(maximum) per motor entry plus 1.4 to 1.6 per merged step. `H7_RING_COST`
is now `event` 16 + 2 per port (Zero 22) and `fill` 26, both fitted to
that; `step` 1 and `step_track` 1 are the estimate's, unchanged: the
measured 1.4 to 1.6 per step at three tracks is covered by their 4, the
split between step and track was not resolvable, and keeping the
per-track term stops boards with more motor slots from getting a limit
above their pre-refit one on a shape nothing was measured on. (`fill` 26
is under the fitted maximum 26.4; with the 4 per step at three tracks the
pair covers both measured maxima for any entry with at least one step.)
`push` 1 and `other` 20 + 6 per motor stay estimates (not separable
without a debug probe: the tick wall includes the player's preemptions;
measured tick wall at the old limit: maximum 432, typical 317 to 330
device ticks, against the model's 690). Results:

| board (motors, tracks, ports) | event budget | limit per motor per tick (steps/s) | at the limit: player / tick / catch-up | before the refit |
|---|---|---|---|---|
| **Sovol Zero (3, 3, 3)** | **14 (140 k events/s)** | **14 (140 000)** | 396/400, 698/700, 1 000/1 200 | 17 (budget 18) |
| Zero without X (2, 3, 2) | 16 | 16 (160 000) | 400/400, 632/700 | 21 |
| one motor (1, 3, 1) | 18 | 18 (180 000) | 324/400, 466/700 | 24 |
| four motors, three ports (4, 4, 3) | 14 | 6 (60 000) | 396/400, 682/700 | 9 |
| (4, 8, 4), (3, 8, 3), (6, 8, 4) | 12, 14, 12 | 4, 6, 2 | | 5, 7, 3 |
| Octopus (8, 8, 4) / Manta (8, 8, 5), all eight motors moving | 12 / 11 | 1 (10 000) | | 2 |

No shape of the compile-time assert's range (165 combinations) has a
limit above its pre-refit one (an earlier draft of the refit took
`step` 2 and `step_track` 0, which raised 94 of them, e.g. Octopus with
four motors from 5 to 12; reverted in the fix round). The Zero's tick at
its limit is 698 of 700: the model has no margin left there, which is
what the fit gives (the measured tick wall is far below it).

The hardware itself held 17 events per tick on three motors (player at
47 % of the core) in the bench; the refit's costs are the measured ones
at the lead they were measured at (below), with the model's own
margins. crankyfrank's need, 11.3 steps per tick on the diagonal at
250 mm/s, still fits under 14 (margin 1.24 instead of 1.5); its worst
case of 17.6 staged steps per tick (both belts at their maximum plus Z)
is now above the event budget, so those ticks coarsen: steps early by at
most the widened window T / budget = 800 / 14 = **57 device ticks, about
7.1 us** (was 44 ticks, 5.5 us), positions exact. The player run cap 8
and entry overhead 1 are kept: a capped run at 22 is 22 us at level 0
(computed from the measured event: no run was capped in any profile, run
maximum 10.1 us). The compile-time assert on a capped run now states its
requirement: at the widest event (5 ports, 26 ticks) plus one DIR write
per motor (6 ticks each, an estimate) and the entry overhead, the run
stays under 40 us (320 ticks): shorter than the shortest classic CAN
frame at 1 Mbit/s (about 47 us), so no CAN frame waits for a whole frame
in the FDCAN FIFO, and USB endpoints NAK until serviced. The widest
shape's run is 8 x 26 + 8 x 6 + 1 = 257 ticks (32 us); the Zero's
195 (24 us).

**The lead stays at 5 device ticks (user decision, 2026-12-14).** The
hwtest 394 fit was taken at lead 5, and the lead is part of `event`: the
player's busy time includes the spin from the compare (lead before due)
to due, so every isolated entry (those more than `near` ahead of their
predecessor) spins up to the lead less its entry latency. Raising the
lead to 8 on the fitted `event` would understate it by 1 to 3 ticks per
event (the host model: +2.7 ticks per entry when the latency is under 5
ticks), enough to put the player over its share at the new limit. With 5,
isolated steps (cold entry) were more than 0.25 us late 0.6 % of the time
(at most 1.12 us). The lead and `event` move together: raise the lead
(candidate 8 ticks, 1 us) only after the hwtest 394 re-run (K-766)
measures the busy per write at the new lead (profiles a and c) and
`event` is refitted.

* **Coarsening acts within the advertised limit**: above 14 events per
  tick, i.e. above 4.67 steps per motor with all three motors at the same
  rate (was 6 per motor). The window is T / event budget = 57 device
  ticks, **about 7.1 us early at most** (was 44 ticks, 5.5 us); steps
  are grouped, positions and counts exact. The G0's decision 3 is met on
  the H7. crankyfrank's diagonal (11.3 on one belt pair at 250 mm/s) and
  its 17.6 worst case are above 4.67 per motor, so the precise-ring
  image coarsens within crankyfrank's own travel limits (the
  precise-dma image does not); hwtests 391 and 395 judge it. The
  end-to-end bound in `precise_ring_h7.rs` is `EARLY` = T / 14 + 1 us.
* **Compile-time asserts** (`step_event_ring.rs`, as for `g0_ring`): for
  1..=8 motors, tracks from max(motors, 3) to 8, 1..=5 ports at
  `H7_RING_PERIOD`: limit >= 1 (the replica gives at least 2 as first built, **1
  after the refit**), limit <= event budget, tick <= `tick_guard::budget(800)`,
  catch-up <= 1 200, handler <= share, `limit * min_period <= 800`. In
  the firmware (`precise_ring.rs`): `MAX_STEPS_PER_TICK ==
  h7_ring(...).steps_per_tick` outside bench images,
  `MOTION_TICK_TICKS == H7_RING_PERIOD` on the H7 (`G0_TIMED_PERIOD` on
  the G0), `LEAD == 2 * MOTION_TICK_TICKS`, `TIMING.valid()`, at most 5
  STEP ports.
* Eight-motor H7 boards now build, with a limit of 2 as first built (**1 with
  all eight motors moving after the refit**, 10 000 steps/s; fewer moving
  motors get more): usable for tests, not for printing, until measured
  costs raise it.
  (PROPOSED elsewhere: in images with motor groups,
  `docs/proposals/motor-groups-proposal.md` counts schedules as live merger tracks
  instead of motor slots; images without a group keep this, K-809.)
* **Player run cap and entry overhead** (added in the slice 1 fix round,
  review findings 2 and 4). The G0's `RingTiming::for_tick` caps a run
  at 4 STEP writes (`max_events`) and charges 5 device ticks per entry
  (`overhead`: M0+ exception entry and exit at 8 cycles per tick). On
  the H7 `RingTiming::for_h7` uses 8 and 1: at this section's event cost
  (18 device ticks on the Zero, 22 on the Manta; 22 and 26 after the
  refit) 8 writes are a run of about 22 to 26 us at level 0 (bound and
  requirement: see the refit note). Entry and exit are about 30 M7
  cycles, under one device tick; the overhead is kept, not measured. Why
  the cap matters: a player held off at *every* entry plays at most
  `max_events` writes per entry and re-arms. With 4 (the M0+'s) it keeps
  up at the refitted event budget of 14 while it is 20 us late, but
  loses steps at 25 us late (host model; as first built, at the
  estimates' budget 18, it lost them at 20 us late: about 13 events per
  tick); with 8 it keeps up at the event budget up to 40 us late at every
  entry and loses steps at 50 us (`h7_late_player_keeps_up_at_the_event_budget`;
  the bench measured at most 2.1 us late).

## 7. Build and config surface (fact 6)

| place | change |
|---|---|
| `kiseki-config` (`parse.rs`, docs of `lib.rs`) | `precise-ring` text: "STM32G0 and STM32H7" |
| `kiseki-fwbuild` (`printer.rs`) | precise-ring accepted on the H7 at plan time; still refused on F1/RP2040; no-driven-motor refusal shared |
| `build.rs` | `event_irq` split: `precise_interrupt` G0 only (message unchanged), `precise_ring` G0 or H7; refusals: more than 5 STEP ports, no driven motor, `h7_ring` limit 0 (kept for safety; no H7 board reaches it at 10 kHz, section 6); `MAX_STEPS_PER_TICK` from `h7_ring(driven, motors, step ports)`; `tables::precise_ring_bits` (new, per-port words; given `step_mirror`'s parsed STEP and DIR mirrors, it puts them all in the ring's words, so `DIR_MIRROR_BITS` is not used by ring images) for precise-ring on both families; the H7 `Io` declares `STEP_PORTS` and uses `RingTiming::for_h7`; DTCM patterns for the three statics; no `RAMTEXT_RING` on the H7 |
| `fw/kiseki-fw-stm32` | `precise_ring.rs` chip-neutral (STEP GPIO array, `settle` from `chip::settle_gpio` on the H7, register citations per chip); `chip/h7.rs` `PRIO_SCHEME`, the boot warning; `motion.rs` tick per family (H7 ring 10 kHz, `H7_RING_PERIOD`); the X STEP mirror on another STEP port's word (decision 7) in `tables::precise_ring_bits` and `kiseki-config`'s `stepper_mirror.rs` (precise-ring images only); `hal.rs` unchanged glue |
| refusals | `fw/test-configs/refusals/h7-precise-ring.options.kdl` replaced by `f1-precise-ring.options.kdl` (the Sovol Zero toolhead, STM32F103: refused); no H7 board is refused at 10 kHz |
| test configs | `zero-main-precise-ring.kdl` (normal set: the Zero main image with the drivers' SPI bus, the CAN bridge); `full/zero-main-precise-ring-mirror.kdl` (bench stream, crankyfrank's mirrors plus X STEP on PA10); `full/zero-main-precise-ring-limit.kdl` (K-697 `steps-per-tick-limit`); `full/octopus-precise-ring.kdl` (H723, eight motors, four STEP ports: limit 2, so the H723 and W = 4 build) |
| `scripts/check-fw-config.sh` | `--print` lines for the three Zero configs and the H723 one, and the refusal |
| `fw/check-tick-code.sh` | no H7 bound (no RAM code); unchanged |
| docs | `fw/README.md` "Precise-ring step output" (H7 section), `docs/motion.md`, `docs/config.md`, `docs/user/04`, `14-hardware-status.md`, `docs/dev/12-status.md`, the `unsafe` register row of `precise_ring.rs` (same `unsafe`, now on two families: the coordinator words it) |

**Sizes (ESTIMATE).** The G0 ring added about 4.9 KiB over burst (SKR
137 660 against 132 744 bytes); the H7 adds the same code plus the port
loop: about 5-7 KiB over the Zero's burst image (150 064 bytes), so
about 155-157 KiB, of 917 504. RAM: ring 5 KiB plus about 0.5 KiB of
merger and player, in the DTCM (the stack below shrinks by as much; it
is about 120 KiB today).

## 8. Hardware tests (fact 8)

Drafted as Lific issues (backlog, module `hardware-test`, label
`hwtest`, steps of K-PLAN-11 under the H750 main board), each naming
K-764; the baseline is `precise-dma` on the same mirrors in the same
session:

**The ticks differ** (decision 2): precise-ring runs at 10 kHz,
`precise-dma` at 20 kHz. So the comparison also measures the tick, and
no third arm separates it (there is no H7 build of another output at
10 kHz): per-tick figures are compared in steps/s and in share of the
core per second, not per tick; the ring's longer lead (200 us against
100 us) shows in the play-out after a stop and the travel after a
trigger; the chord (about 250 ns against 63 ns in the aggressive case)
shows in step placement against the ideal curve; the halved housekeeping
rate shows in heater PWM and fan edges. The hwtests record each of these
separately from the output's own timing (latency, spread, port skew).

| hwtest | issue | pattern of | content |
|---|---|---|---|
| 394 | K-766 | 390 (K-739) | cold-boot move (identify: `motion_tick_ticks` 800, limit 14 after the refit; 17 as first built); priorities read back; stall + `ClearFault` -> `InternalError`; panic/bootloader STEP low; tick-bench all profiles (player and fill cost, refit `H7_RING_COST`); `lead` against cold entries; lateness spread under USB + CAN-bridge load; STEP high, D-A port skew, X STEP via its PA10 mirror, cross-port DIR setup/hold; masked drop time; the same profiles on precise-dma (20 kHz), compared per second |
| 395 | K-767 | 391 (K-740) | `steps-per-tick-limit` sweep at 10 kHz (14 after the refit, then 16, 18, 20, 25: the K-697 override stops at 25 = 250 000 steps/s) steady and reversing; coarsened ticks on the analyser; where `Late` and the guard trip; the coarsening question; precise-dma at 21 per 50 us (420 000 steps/s) as reference |
| 396 | K-768 | 392 (K-741) | crankyfrank driven: homing (repeatability and travel after the trigger with the 200 us lead), jogs, 50/150/250 mm/s moves (250 mm/s diagonal = 11.3 steps per tick) with interval histograms and placement against the ideal curve, against precise-dma; halt, triggered stop, lock-out; Z socket line during motion; heater PWM at the halved rate; sound and accelerometer spectra (as hwtest 377); a print with both |

Order: 394 blocks 395 and 396; 395 blocks 396.

## 9. Testing on the simulator (virtual time)

* Host (`step_event_ring_tests.rs`): every existing test unchanged at
  W = 1 (the G0 is bit-identical on the pins); new at W = 3 (the Zero
  map) and W = 5 (the Manta map): decoded per motor, every count and
  direction exact; STEP high >= 3 and low >= 3 ticks, least period, DIR
  setup and hold 1 us for a motor whose DIR and STEP are on different
  ports (the Zero's X); a grouped event writes every port's set word
  before the high time and every reset word after it; coarsening across
  ports; lock-out drop counts; ring order at every push; the `ring_`
  Miri tests at W = 3 (Miri filter, landing gate).
* `h7_ring` limits pinned per board (as `tables::precise_dma_limit_
  per_board`); `tables::precise_ring_bits` against the Zero, Octopus and
  Manta pin maps.
* Simulator: `SimStepOutput::PreciseRing` given to STM32H7 devices too
  (`firmware_step_output` drops the G0-only rule for it),
  `SimTimedSpec::H7` (10 kHz, the H7 event budget and run cap; as
  built no per-write time, section 15),
  `firmware_step_limit` from `h7_ring`.
* End to end (`kiseki-gcode`, Sovol Zero config with precise-ring on the
  main device, `motion_tick_ticks` 800, limit 17 as first built, 14 after the refit): bit-exact positions; every step in its window or within
  the coarse window; cruise intervals within a device tick when not
  coarsened; halt plays out; lock-out drops exactly; a 20 us late player.

## 10. The F103 toolhead (fact 7)

Later direction (user, 2026-12-20): `precise-ring` is to be built for
every STM32 family, the F103 included, and `precise-interrupt` is
removed; `docs/proposals/step-output-consolidation-proposal.md`
section 3. The F103 toolhead images keep `burst` there too.

The extruder's stepper is on the toolhead (F103, CAN), which keeps burst
at its 10 kHz tick in every arm (with precise-ring the main board runs the
same 10 kHz; with precise-dma it runs 20 kHz). So:

* bench tests 394 and 395 involve the main board only;
* every print comparison (396) runs the same extruder steps in both arms:
  differences in a print come from X, Y and Z only;
* pressure advance and extrusion smoothness are outside the comparison;
* no toolhead image is rebuilt; no change to its 120 KiB budget.

## 11. Staged build plan

| slice | content | crates / files | size | checks |
|---|---|---|---|---|
| 1 (K-765) | per-port STEP words (`EventRing<N, W>`, `MotorBits.step_port`, `StepIo::settle`/`step_word(port)`, merger and player), `H7_RING_PERIOD` (800), `H7_RING_COST`, `h7_ring` at 800 + asserts (section 6), `tables::precise_ring_bits` with the other-STEP-port mirror, tests; `SimStepOutput::PreciseRing` on the H7 at 10 kHz, `kiseki-gcode` Zero integration | `kiseki-fw-support`, `kiseki-sim`, `kiseki-machine` (sim option), `kiseki-gcode` tests | M (700-900 lines with tests) | `check-host.sh`; `check-fw.sh skr-precise-ring` (the G0 image still builds, size within a few bytes) |
| 2 | H7 firmware and build surface (section 7): the 10 kHz tick per family, the 200 us lead, the halved housekeeping rotation on H7 ring images, the X STEP mirror on PA10 (`kiseki-config` mirror rule, crankyfrank's bench config) | `fw/kiseki-fw-stm32` (`precise_ring.rs`, `chip/h7.rs`, `motion.rs`, `build.rs`), `kiseki-config`, `kiseki-fwbuild`, `fw/test-configs/`, `scripts/check-fw-config.sh`, docs | M (400-600 lines) | `check-host.sh`, `check-fw-config.sh`, `check-fw.sh` (Zero, SKR, EBB36 ring images); safety-critical review and delta review |
| 3 | hwtests 394-396 on crankyfrank (bench agent) | hardware | 1-2 sessions | refit `H7_RING_COST`, `lead` |
| 4 (only on the bench's word) | ITCM placement, BASEPRI locks | `build.rs`, `ramtext.rs`, `chip/h7.rs` | S-M each | as slice 2 |

Slice 1 changes shared G0 code before hwtests 390-392 (K-739..741) have
run on the SKR, as decision 8 allows.

## 12. Where older text disagrees

* The G0 precise-ring design's "Is not: For STM32H7
  (which has precise-dma)": this proposal adds the H7; its "STEP pins sit on one GPIO port (build.rs
  enforced)" becomes a G0 case of section 3 here.
* `docs/decisions.md` (step output row): it said "precise-ring ... G0
  only"; the user's decision of 2026-12-14 (H7 allowed, 10 kHz) is
  recorded there.
* `build.rs`'s refusal message for precise-ring on the H7 ("its precise
  output is step-output precise-dma") and `refusals/h7-precise-ring.
  options.kdl` change in slice 2.
* `motion.rs` comment "timed step output: 5 kHz" becomes per family.

## 13. Is the port wise?

No blocker found. What the estimates say to expect, so the comparison is
read right:

* Headroom (as first built; **14 per tick, 140 000 steps/s after the
  refit**): 17 steps per 100 us tick (170 000 steps/s) on the Zero
  against `precise-dma`'s 21 per 50 us tick (420 000 steps/s); enough for
  crankyfrank's 250 mm/s (11.3 per tick on the diagonal), not for the
  stock 700 mm/s (31.7 per tick).
* Timing: `precise-dma` has no CPU in the step path (every edge on the
  1 us grid); the ring writes at `due` plus a constant, but late by up to
  the longest PRIMASK section, and coarsened groups up to about 5.5 us
  early above 6 steps per tick on all three motors (as first built;
  **after the refit up to about 7.1 us early above 4.67 per motor**, and
  crankyfrank's own worst case does coarsen). The 10 kHz tick adds a longer lead
  (200 us) and chord (about 250 ns in the aggressive case).
* What the ring could win: no DMA, no TIM5/TIM8, less bus traffic at low
  rates, sub-microsecond placement when not coarsened (the 125 ns device
  tick against the 1 us slot), less RAM (5 KiB against 6 KiB).
* Eight-motor H7 boards build at 10 kHz with a limit of 2 (as first
  built; 1 after the refit, all eight moving; 10 000
  steps/s): not useful for printing with these estimates.

## 14. Decisions (user, 2026-12-14: every recommendation accepted except decision 2)

1. **Event format across STEP ports.** (a) Per-port words in one shared
   `EventRing<N, W>`, the G0 as W = 1 (same pin writes); (b) one port per
   event, the G0 format unchanged; (c) a separate H7 ring module, G0 code
   untouched. **DECIDED (a):** on the Zero every motor is on its own
   port, so only (a) lets steps share events (and coarsening work), and
   one tested code path serves both families.
2. **Motion tick on the H7 for precise-ring.** (a) 20 kHz; (b) 10 kHz;
   (c) 5 kHz as the G0. The draft recommended (a) (the same tick as burst
   and precise-dma would isolate the output; 6 per tick would cover
   crankyfrank). **DECIDED (b), 10 kHz, by the user:** limit 17 per tick
   (170 000 steps/s; 14 after the refit) against crankyfrank's 11.3; the comparison with
   precise-dma then also measures the tick (section 8).
3. **Player code placement.** (a) Flash through the I-cache, ITCM only
   if hwtest 394 shows a cold-entry spread above about 0.5 us; (b) ITCM
   in slice 2. **DECIDED (a):** the `lead` absorbs a constant miss cost,
   and ITCM is a new memory-layout mechanism to build only if measured
   to matter.
4. **Critical sections.** (a) PRIMASK as today (locks hold the player
   off); (b) a BASEPRI lock implementation in H7 ring images (TIM2 above
   every lock). **DECIDED (a):** (b) changes every lock in the firmware
   for a jitter not yet measured on the M7; hwtest 394 measures it first.
5. **Boards.** (a) Every H7 board the cost model admits; (b) the Zero
   (H750) only. **DECIDED (a):** the code is chip-family code anyway.
   At 10 kHz the model admits every H7 board: the eight-motor Octopus and
   Manta build with a limit of 2 (1 after the refit; the draft's reason, that they would be
   refused, no longer holds; section 6).
6. **Coarsening on the H7.** (a) As on the G0; (b) off on the H7.
   **DECIDED (a).** At 10 kHz: it acts within the limit above 6 steps per
   tick with all three Zero motors moving (window about 5.5 us; **above 4.67
   and about 7.1 us after the refit**); without
   it the limit would be the event budget over three motors, 6 per tick
   (60 000 steps/s), below crankyfrank's 11.3. Within crankyfrank's own
   travel limits no tick coarsens as first built (at most 17.6 staged
   steps against a budget of 18; **after the refit's budget of 14 the
   worst case coarsens**). hwtests 391 and 395 decide whether it stays.
7. **X STEP mirror.** (a) Allow a precise-ring mirror on another STEP
   port's word, and mirror X STEP on PA10 (EXP1.3, port A) in
   crankyfrank's bench image; (b) keep the same-port rule. **DECIDED
   (a):** the comparison then sees all three motors' step timing (not
   port E's own edge: the mirror is written in port A's word);
   precise-dma's mirrors stay as they are.
8. **G0 code before the G0 hwtests.** (a) Land slice 1 when ready (the
   G0's pin writes and tests unchanged; hwtests 390-392 then run on the
   shared code); (b) hold slice 1 until K-739 to K-741 have run.
   **DECIDED (a):** the G0 behaviour is pinned by its unchanged tests,
   and the G0 bench measures the code that will ship.

## 15. As built

### Slice 1 (K-765): shared code, cost model, tables, simulator

Host and simulator only; no firmware file changed. The G0 image is the
`W = 1` case of the same code.

* `kiseki-fw-support::step_event_ring`:
  * `EventRing<N, W = 1>`: a slot is `#[repr(C)]` due, `W` words, meta
    (2 + W words; `W = 1` is the G0's three-word slot, the size test
    pinned). `W` is 1..=`MAX_STEP_PORTS` (5), a compile-time assert.
  * `RingEvent<W = 1>`: `words: [u32; W]` (a STEP event's set word per
    STEP port; a DIR event's word in `words[0]`). Meta stays bits 0..7
    port field and 8..15 steps.
  * `Merger<M, W = 1>`: `Merger::new` (one port: each motor's
    `MotorBits::step` as its port-0 word, the G0's call unchanged) and
    `Merger::with_ports(bits, step_words, ...)`, where `step_words[motor]
    [port]` is the motor's set word in each STEP port (its STEP bit in
    its port's word, mirror bits in theirs). `push_step` ORs each joined
    motor's words into the event's words.
  * `RingPlayer<W = 1>`: a STEP event writes every non-zero set word in
    port order (with `W = 1` its one word always, as before), `settle`,
    the counter read, the high time, every reset word, `settle`, the
    counter read.
  * `StepIo` (in `step_interval`) gains `STEP_PORTS` (default 1),
    `step_port_word(port, w)` (default: `step_word(w)`, the one-port
    case) and `settle()` (default: nothing). The G0 firmware, the
    precise-interrupt player and the bench keep their `StepIo`
    implementations as they were. The type system refuses the wrong
    pins (review finding 1): `RingPlayer::<W>::service` does not compile
    with an I/O of fewer than `W` STEP ports, and the two defaults do not
    compile in an I/O that declares more than one port (two
    `compile_fail` doc-tests on `StepIo`). Slice 2's H7 `Io` declares
    its ports and implements both.
  * `RingTiming::for_h7`: the G0's rules with the H7's run cap
    (`H7_RING_MAX_EVENTS` = 8) and entry overhead (1), section 6; the
    simulator's H7 model and the host tests on the Zero and Manta maps use
    it.
  * `H7_RING_PERIOD` = 800, `H7_RING_COST` (an `H7RingCost`: `event` 12 +
    2 per port, `step` 1, `step_track` 1, `push` 1, `fill` 10, `other` 20
    + 6 per motor (as first built: `event` 12, `fill` 10; refitted: `event` 16, `fill` 26,
    `step` and `step_track` unchanged); `H7RingCost::at(motors, ports)` gives the
    `RingCost`), `H7_RING_MIN_TRACKS` = 3, `h7_ring(motors, tracks,
    step_ports)`, and the compile-time asserts of section 6 for 1..=8
    motors, tracks max(motors, 3)..=8 and 1..=5 ports. The section 6
    figures are reproduced exactly (as first built: Zero 17, budget 18,
    396 / 690 / 984; two motors 21; one motor 24; four motors on three
    ports 9; Octopus and Manta 2; after the refit: Zero 14, budget 14,
    396 / 698 / 1 000; two motors 16; one motor 18; four motors on
    three ports 6; Octopus and Manta 1 with all eight moving).
* `kiseki-fw-support::tables::precise_ring_bits(r, mirrors)`: renders
  `DIR_PORTS`, `RING_STEP_WORDS: [[u32; W]; M]` and `RING_BITS: [(STEP
  port index, DIR port index, DIR forward, DIR backward); M]`. `mirrors`
  is every analyser mirror as (motor, is DIR, pin), the entries
  `step_mirror` parses (review finding 3: one mirror path): STEP mirrors
  go in the STEP words (on any STEP port, decision 7), DIR mirrors in
  both DIR words of their motor (on its DIR port), so a ring image takes
  no other mirror table for its pins. It refuses no driven motor, more
  than five STEP ports, a mirror of an unknown or unused motor, a STEP
  mirror off the STEP ports and a DIR mirror off its motor's DIR port.
  Not called by `build.rs` yet (slice 2: it passes `step_mirror`'s
  parsed list, which checks the pins are free), nor is `step_mirror`'s
  same-port STEP rule relaxed (slice 2, with the `kiseki-config` mirror
  rule). `precise_interrupt_bits` keeps its one-port refusal.
* `kiseki-sim`: `SimTimedSpec` gains `h7` (and `SimTimedSpec::H7`,
  `H7_MOTION_TICK_TICKS` = 1000 at the simulator's 10 MHz,
  `motion_tick_ticks()`); `firmware_step_output` gives precise-ring to
  STM32G0 and STM32H7 devices with that family's spec; the ring back end
  is `W = 5` with each motor's STEP bit in its STEP port's word (the
  driven motors' ports from the board's pins); its event budget is
  `h7_ring`'s on the H7; `firmware_step_limit` gives `h7_ring` (Zero 17,
  without X 21, Manta 2 as first built; 14, 16, 1 after the refit). `kiseki-machine`'s simulated printer runs an H7
  ring device at 10 kHz.

**Deviations from section 3.** (1) `MotorBits` is unchanged: instead
of a `step_port` field, the merger takes per-motor, per-port STEP words
(`with_ports`). The same information, and it carries a mirror in another
port's word (decision 7) without a second (port, word) pair per motor.
The precise-interrupt output and the G0 firmware, which share
`MotorBits`, are untouched. (2) No STEP port mask in meta: the player
tests each word for non-zero (the mask would duplicate that). (3)
`StepIo::step_word(w)` keeps its signature, and the per-port write is a
new `step_port_word(port, w)` with a one-port default, so the G0 and
precise-interrupt implementations need no change. The H7 firmware must
implement it and `settle` (slice 2); the compiler enforces this through
`StepIo::STEP_PORTS`.

**Tests (host).** The 20 existing `step_event_ring` tests run on a rig
now generic over motors and ports (the G0 rig is `Merger::new`, one
port; assertions unchanged). New: `ring_w3_*` (model queue across the
index wrap, two threads; in the Miri filter `step_event_ring::tests::
ring_`, run by the landing gate); `h7_ring_limits_per_board`;
`step_ports_in_range_and_slot_size`; on the Zero map at 800 ticks:
grouped events on three ports (every set word before the high time,
every reset word after it, port order, settles), seeded runs to the
limit with reversals (X's DIR on D, STEP on E: DIR setup and hold across
ports), a 20 us late player, coarsening (events per tick within the
budget plus `COARSE_SLACK`), lock-out drop counts, X's mirror on PA10 in
port A's word; the Manta's five ports at and above its limit; a one-port
`StepIo` with only `step_word` (the G0 firmware's) writing through the
default. `tables`: `precise_ring_bits_on_the_zero_octopus_and_manta`.
`kiseki-sim`: the H7 limits and spec in `firmware_step_limit_per_board`
and `plays_every_step_in_order` on three ports. Added by the fix round:
the two `compile_fail` doc-tests on `StepIo`,
`h7_late_player_keeps_up_at_the_event_budget` (sustained lateness, the
threshold of section 6), the late seeded runs at up to 8 steps per motor
and tick (was 3.5), `zero_seeded_runs_with_costly_port_writes_keep_
every_rule` (each port write and settle 1, 2 or 4 device ticks; the rig's
`wcost`), and crankyfrank's mirrors in `precise_ring_bits_on_the_zero_
octopus_and_manta`.

**End to end** (`kiseki-gcode` `precise_ring_h7::*`, the Sovol Zero
config, its main board on precise-ring): the device reports
`motion_tick_ticks` 1000 (10 kHz) and limit 17 (14 after the refit); homing and moves at 100
and 300 mm/s and Z at 20 mm/s bit-exact and equal to burst, every step in
its sample's window, and against its ideal time on the sample's cubic at
most the coarse window early beyond the chord's error bound (533 656
steps checked; worst early 16 simulator ticks, 1.6 us), X cruise at 100 mm/s within
0.5 device ticks of 312.5, nothing lost (the 300 mm/s moves coarsen: 3
189 coarsened ticks, above crankyfrank's 250 mm/s); a halt plays out; a
lock-out drops with an exact count; every player entry 20 us late (250
mm/s diagonal) loses nothing.

**Observed, for slice 3.** A player entered late at *every* entry plays
at most `max_events` STEP writes per entry and then re-arms. With the
M0+'s 4 and 20 us late it keeps up to about 13 events per 100 us tick on
the host model; above that the backlog grows until the ring is full, the
merger counts lost steps and the board latches `InternalError` (review
finding 2: at 15 events per tick, inside crankyfrank's travel envelope,
2 553 steps lost in 2 000 ticks). Hence the H7's own cap of 8 (section
6): it kept up at the event budget of 18 up to about 25 us late at
every entry, and lost steps at 35 us (after the refit, budget 14: the
M0+'s 4 loses steps at 25 us late, the H7's 8 still keeps up at 40 us
and loses at 50 us). An occasional held-off entry (a
PRIMASK section) does not cause this: the re-armed compare tail-chains.
Hwtest 394 (K-766) has the pass criterion: the measured per-entry
lateness under USB and CAN-bridge load stays below 20 us, and a sustained
run at the event budget (14 after the refit) loses nothing.

### Slice 2 (K-774): the H7 firmware and the build surface

Not run on hardware; built and checked on the host (`check-fw.sh`, the
plan lines, the RAM placement check).

* `fw/kiseki-fw-stm32/src/precise_ring.rs` is chip-neutral: `W` =
  `board::STEP_PORTS.len()` (the G0 asserts 1), `LIMITS` from `g0_ring`
  or `h7_ring(available motors, motor slots, W)`, `TIMING` from
  `RingTiming::for_tick` or `for_h7`, the motion period asserted per
  family (`G0_TIMED_PERIOD`, `H7_RING_PERIOD`), `LEAD` = two ticks
  asserted. The merger is `Merger::with_ports(BITS, board::RING_STEP_WORDS,
  ...)` on both families (the G0's `Merger::new` was the same call with
  one port), its words from `tables::precise_ring_bits`, which `build.rs`
  now calls for every precise-ring image with `step_mirror`'s parsed
  list; `TIMED_BITS` and `MIRROR_BITS` are no longer read by a ring
  image. The H7 `Io` declares `STEP_PORTS = W`, writes `step_port_word`
  to each STEP port's BSRR and settles with `chip::settle_gpio` on the
  **last STEP port** (the burst path's choice; the last port *written* may
  be another one: the design argument of `settle_gpio`, in-order handling
  through the one AXI to AHB4 bridge, covers every earlier store; hwtest
  394 measures the D-A skew).
* **G0 unchanged:** `skr-precise-ring` at `main` and on this change have
  the same section sizes (text 137 596, data 184, bss 29 804) and the
  same code in `TIM2` and every other function (the disassemblies
  compared per function, addresses and crate hashes masked).
* `chip/h7.rs`: `PRIO_SCHEME` (burst and precise-dma `Scheme::BURST`,
  precise-ring `Scheme::precise_interrupt(TIM2)`, TIM2 asserted at NVIC
  position 28), written by `set_interrupt_priorities` per line and read
  back by `read_priorities` against it; the boot warning (experimental,
  10 kHz, the limit).
* `motion.rs`: `MOTION_HZ` per family under `step_event_irq` (H7 10 kHz);
  the housekeeping rotation follows it, so every chore runs at half the
  20 kHz images' rate. Nothing else changed in the glue (`hal.rs`'s stop,
  discard and statistics paths are already `cfg(step_event_irq)`).
* **DTCM** (`build.rs`): `precise_ring::RING`, `PLAYER` and `PLAY_STATS`
  in `.kiseki_dtcm_bss` after the motion statics, by section name with
  an `ASSERT` each; the pattern also takes a static LLVM splits by field
  (outside the bench only `PLAY_STATS`'s busy word is used: the symbol is
  `PLAY_STATS.0`). `fw/check-h7-ram.sh` allows the three and requires all
  three in the DTCM in an image that has them.
* **Deviation: the H7 player's first value.** A DTCM static must be
  `.bss` (`__pre_init` zeroes the DTCM, which has no load image), and
  `RingPlayer::new(TIMING)` is not all zero. So on the H7 `PLAYER` is
  initialised with `RingPlayer::new` of an all-zero `RingTiming`, and
  `precise_ring::start` writes `RingPlayer::new(TIMING)` under PRIMASK
  before it unmasks TIM2: the handler never sees the zero timing.
  `discard` before `start` only moves the ring's head. One more call site
  of the existing `unsafe fn player()` (its contract: PRIMASK held); the
  `unsafe` register row says so. The G0 keeps its `const` initialiser.
* **Mirrors** (decision 7): `tables::step_mirror_with(.., any_step_port)`
  (precise-ring images) accepts a STEP mirror on any STEP port of the
  image and returns the parsed list (`MirrorPin`); such a mirror has no
  `MIRROR_BITS` entry and no `MIRROR_PAIRS` pair. `MIRROR_OUTPUTS` gained
  the followed pin's port (`(port, pin, followed port, followed pin)`),
  so `hal::mirror_init` starts the PA10 mirror at PE1's level. The
  config's rule (`kiseki-config` `stepper_mirror.rs`): on a device with
  `step-output "precise-ring"`, a STEP mirror may be on the port of any
  STEP pin of that device's configured steppers.
* **Build surface.** `build.rs`: precise-interrupt G0 only (its H7
  message now names both H7 outputs), precise-ring G0 or H7; the "without
  tick-in-ram" warning only on the G0; the H7 ring skips the burst's
  one-port check (`precise_ring_bits` refuses more than five ports) and
  takes `h7_ring`'s limit (limit 0 still refused). `kiseki-fwbuild`:
  the same family rule at plan time, and a precise-ring check of the
  STEP ports (G0: one; H7: at most five). `kiseki-config`: the
  `step-output` doc. The F103 is refused (the old H7 refusal file is
  replaced by `refusals/f1-precise-ring.options.kdl`).
* **Test configs:** `zero-main-precise-ring` (normal set: drivers' SPI
  bus, CAN bridge), `full/zero-main-precise-ring-mirror` (bench stream,
  crankyfrank's mirrors plus X STEP on PA10),
  `full/zero-main-precise-ring-limit` (`steps-per-tick-limit` 25),
  `full/octopus-precise-ring` (H723, eight motors, four STEP ports, limit
  2); `cargo fw plan` lines for each, the board-mode Zero, the F103
  refusal and the mirror refusal. `fw/check-tick-code.sh` unchanged (no
  RAM code on the H7).
* **Sizes** (bytes; `fw/README.md` "On the STM32H7"): the Zero's normal
  image 156 788 flash (17.1 % of 917 504), AXI RAM 18 292, DTCM statics
  19 576, against 157 568 / 24 440 / 14 032 for precise-dma with the same
  options; the Octopus H723 140 512 flash.
* **Tests:** `tables::precise_ring_step_mirror_on_another_step_port`
  (fw-support), `stepper_mirror_on_another_step_port_with_precise_ring`
  (`kiseki-config`), `precise_ring_is_a_g0_and_h7_option`
  (`kiseki-fwbuild`, replacing `precise_ring_is_a_g0_option`), the
  existing mirror tests updated for `MIRROR_OUTPUTS`, the pinned
  test-config options (four new configs). The firmware glue itself is
  not unit-tested: the simulator runs the shared code (slice 1), and the
  firmware's compile-time asserts pin the limit, period, lead and port
  count.
* **Review fix round** (`~/proj/kiseki-docs/notes/review-h7-ring-s2.md`):
  * `precise_ring::stop` ends with DSB and ISB on the H7 after the NVIC
    mask: on the M7 a pending TIM2 request could otherwise be taken for
    a few instructions after the `ICER` store, so a stop caller below
    TIM2 (the overrun guard, a refused tick, the stall supervisor) could
    see one more capped run before its first safe-level write. "No step
    event once `stop` returns" now holds for every caller. The G0's code
    is unchanged (compared against `main`: sections and the `TIM2` and
    `stop` disassembly).
  * The boot warning (both families) prints the image's limit
    (`board::MAX_STEPS_PER_TICK`, a bench `steps-per-tick-limit`
    included) and the fitted one when they differ.
  * The DIR store is not settled before `dir_setup` is timed (the
    posted-store delay comes off the 1 us setup); left as is. **DECIDED
    by the user, 2026-12-14, after hwtest 394: no DIR settle (no read-back
    in `Io::dir_word`), DIR setup stays 1 us.** Reason: the analyser
    measured 992 ns minimum on Z (DIR and STEP on port A), 8 ns under the
    bound at 4 ns sampling, and precise-dma shows 996 ns at the same bound,
    so it is the analyser's resolution and threshold, not a short setup;
    the other ports measured 1 284 ns and more. Hwtest 394 also checks that the CAN bridge
    loses no received frame under the sustained load.
