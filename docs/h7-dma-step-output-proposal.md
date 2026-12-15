# Precise step output by DMA playback on the STM32H7 (`step-output "precise-dma"`)

Status: **ACCEPTED** by the user on 2026-12-11 with all eight
recommendations of the "Decisions" list at the end (DECIDED there and at
each place below). Slice 1 (the renderer and the simulator back end) and
slice 2 (the H7 firmware) are built, see "As built: slice 1" and "As
built: slice 2". On hardware, slice 3 ran in part on the Sovol Zero's
H750 (bench tests 374 to 376, then 380: "On hardware" and the cost
sections below; X across rings not measured), and the Zero's config uses
it; slices 4 and 5 (driven-motor and print comparison, the Octopus H723)
have not run. How it works, for readers of the code:
`docs/dev/06a-dma-step-output.md`. Other choices marked PROPOSED
are the designer's; OPEN points are listed where they arise. Lific: K-643 (this work), K-367
(the earlier timed-output rounds, which link here).

**DECIDED (user, 2026-12-11): the `step-output` values are named by
mechanism.** `"burst"` (the default, unchanged), `"precise-interrupt"` (the
G0's per-step compare interrupt, today's `"timed"`), `"precise-dma"` (this
document). `"timed"` is removed outright, with no refused alias and no hint
(standing rule in `docs/decisions.md`: nothing is released, renames happen
at once). Slice 0 below does the rename.

This document refines option 3(b) of `docs/step-timing-proposal.md`
(accepted 2026-11-29) for the H7 family and replaces its resource choices
(section 13 lists every difference). The placement maths (chord, crossing
convention, incremental reciprocal) and the stop rules decided for the
interval mechanism are reused unchanged.

Documents (in `~/proj/kiseki-docs/`, printed page numbers): RM0433 Rev 9
(STM32H742/743/753/750, the H750's manual; saved there by this pass as
`STM32H742-743-753-750_reference-manual_RM0433-rev9.pdf`), RM0468 Rev 3
(STM32H723/733/725/735/730). TMC2209 timing from `docs/tmc2209.md`
(datasheet Rev. 1.09 p. 63); the TMC5160 datasheet `docs/tmc5160.md` cites
is not in `~/proj/kiseki-docs/` (section 13), so its STEP/DIR figures are
UNVERIFIED here.

## 1. What it is and is not

**Is:** a third step-output mechanism for STM32H7 images. The motion tick
(SysTick, the M context) writes each step as a set bit and a reset bit into
per-GPIO-port rings of BSRR words, one word per 1 us slot; one timer's DMA
requests make DMA1 copy one word per slot to each port's BSRR. No interrupt
per step, no busy-wait in the tick. A second timer, retriggered by every
motion tick, gates the pacing timer: if the motion tick stops, playback
stops within a bounded time (the dead-man gate, section 5).

**Is not:** a change to the evaluator, the wire protocol for motion, the
host planner, fw-core, or what a sample's step count is. Positions stay
tick-exact and bit-exact with the host. It does not shorten triggered-stop
latency (steps already placed play out, as decided for the interval
mechanism), and it does not by itself improve homing accuracy (the host's
trigger-position convention is the burst staircase; `docs/step-timing-
proposal.md` section 5, still OPEN). Not for the G0 (its DMA cannot reach
the GPIO ports, RM0444 Rev 6 pp. 58-59) or the F1 (not built), nor the
RP2040 (PIO, separate).

## 2. Chip facts that decide the resources

| fact | H750 (RM0433 Rev 9) | H723 (RM0468 Rev 3) |
|---|---|---|
| TIM23 / TIM24 | **absent** (no mention in the manual; DMAMUX1 inputs 116-127 reserved, Table 124 p. 697) | present, DMAMUX1 inputs 126-137 (Table 118 pp. 673-674) |
| TIM5 DMA requests (32-bit GP timer) | CH1..CH4 = 55..58, UP = 59, TRIG = 60 (Table 124 p. 697) | the same numbers (Table 118 p. 673) |
| TIM5 internal triggers | ITR0 TIM1, **ITR1 TIM8**, ITR2 TIM3, ITR3 TIM4 (Table 341 p. 1684) | the same, plus ITR12 TIM23, ITR13 TIM24 (Table 355 p. 1712) |
| gated slave mode | counts only while the trigger is high; does not start with CEN = 0 (p. 1669) | the same (p. 1697) |
| TIM8 one-pulse mode, TRGO = CNT_EN | OPM clears CEN at the update event (p. 1589); MMS = 001 puts CNT_EN on TRGO (p. 1591) | p. 1616, p. 1618 |
| DMA1/DMA2 reach the GPIO ports (AHB4) and the AXI SRAM | yes, both ports of both controllers (Table 3 p. 104) | yes (Table 2 p. 106) |
| DMAMUX1 channels 0-7 feed DMA1 streams 0-7, 8-15 DMA2 | p. 696 | p. 672 |
| one request ID on two DMAMUX channels | not allowed (caution, p. 704) | not allowed (p. 679) |
| circular mode | NDTR reloads, requests keep being served (section 15.3.10 p. 647) | p. 622 |
| debug freeze | DBG_TIM5 (APB1LFZ1 bit 3, p. 3198), DBG_TIM8 (APB2FZ1 bit 1, p. 3199) | same registers |

So TIM23, which `docs/step-timing-proposal.md` 3(b) chose, cannot serve
the H750. **TIM5 paces and TIM8 gates, on both chips** (PROPOSED,
DECIDED, user 2026-12-11, decision 1): one code path, the same DMAMUX numbers, the same ITR wiring.

## 3. Resource allocation

Existing users on the H7 images (code as of this pass):

| resource | user | source |
|---|---|---|
| TIM2 | device tick (8 MHz, 32-bit) | `hal.rs` `TickTimer` |
| TIM3 | Embassy time driver | `Cargo.toml` chip features `time-driver-tim3` |
| TIM6, TIM7, DMA2 streams 0/1, DMAMUX1 ch 8/9 | socket lines (Zero: Z TMC2209 on PA6) | `socket_bus.rs` |
| LPTIM1 | crystal check at boot only | `chip/h7.rs` |
| TIM1, TIM4, TIM8, TIM15-17 | hardware PWM when a board file names `pwm=` (Octopus: FAN0-3 on TIM1, TIM15, TIM4; the Zero: none, software PWM) | `tables::hw_pwm`, `build.rs` |
| TIM16 | not used on the H7 (G0: boot entropy) | `entropy.rs` |
| DMA1 | nothing on the H7 images today (the G0's sensor and LED DMA is G0 code) | `build.rs`, `neopixel.rs` |
| FDCAN1, OTG_FS, ADC1 | CAN bridge, USB link, thermistors (no DMA) | `can_bridge.rs`, `usb_link.rs`, `chip/h7/adc1.rs` |

Allocation for `precise-dma` (PROPOSED):

| resource | use | per chip |
|---|---|---|
| TIM5 | pacer: PSC 0, ARR 199 at the 200 MHz APB1 timer clock = one 1 us slot per period; gated slave mode, TS = ITR1 (TIM8) | both |
| TIM5 requests | one per ring: UP (59), CH1..CH4 (55..58), channels in frozen output-compare mode (no pin), CCRk staggered 20 timer clocks (100 ns) apart so the port order within a slot is fixed by time, not by arbitration | Zero 3 (UP, CH1, CH2); Octopus 5 (all) |
| TIM8 | dead-man gate: one-pulse up-counter, PSC 199 (1 MHz), ARR = G - 1, MMS = 001 (TRGO = CNT_EN) | both |
| DMA1 streams 0..P-1, DMAMUX1 channels 0..P-1 | one stream per ring: memory to BSRR, 32-bit, memory increment, circular, direct mode (no FIFO), priority very high | Zero P = 3, Octopus P = 5 |
| AXI SRAM | rings, `[AtomicU32; R]` statics in the image's RAM (0x2400_0000 region, DMA-reachable; D-cache off) | both |

DMA1 rather than DMA2 keeps the step streams off the socket line's
controller (separate arbiters; they still meet on AHB4, section 7). TIM8
becomes unavailable for `pwm=` in a `precise-dma` image (build refusal,
section 8); no repo board uses it today. The Peri tokens (`TIM5`, `TIM8`,
`DMA1_CH0..`) are taken at boot as `socket_bus.rs` does, so nothing else
can claim them.

**Rings on the Sovol Zero** (`configs/boards/sovol-zero-main.board.kdl`):

| motor | STEP | DIR | ENABLE |
|---|---|---|---|
| X (A belt, TMC5160) | PE1 | PD7 | PD5 |
| Y (B belt, TMC5160) | PD3 | PD2 | PD0 |
| Z (TMC2209) | PA5 | PA4 | PA7 |

**One ring per GPIO port that holds any STEP or DIR pin of a played
motor; each ring writes that port's BSRR.** ENABLE stays a CPU write. On
the Zero that gives three rings:

| motor | pin | signal | port | written by ring |
|---|---|---|---|---|
| X | PE1 | STEP | E | E |
| X | PD7 | DIR | D | D |
| Y | PD3 | STEP | D | D |
| Y | PD2 | DIR | D | D |
| Z | PA5 | STEP | A | A |
| Z | PA4 | DIR | A | A |

Ring E carries X STEP only; ring D carries Y STEP, X DIR and Y DIR; ring
A carries Z STEP and Z DIR. X is the one motor whose DIR and STEP are on
different rings (section 4, "DIR across rings"). Other
CPU and DMA writers of the same ports (heater PD12, LED PD13, chip selects
PE0/PD4, the socket line on PA6) are unaffected: BSRR bits that are 0 change
nothing, so two writers of one BSRR never disturb each other's pins.

## 4. Mechanism

**Time base.** Slot = 1 us = 8 device ticks exactly (TIM2: 200 MHz / 25;
TIM5: 200 MHz / 200). Slot `N` (counted from the arm instant `t_s`, a
device tick measured at arm time) plays ring word `N mod R` on every ring;
port `k`'s write lands at `t_s + 8 N + c_k` with `c_k` a constant (the
compare stagger plus DMA latency, measured on the bench, slice 3). TIM5 has
no ITR from TIM2, so it is started by software: with interrupts masked,
open the gate, then read TIM2 CNT and TIM5 CNT back to back; `t_s` follows
to within one device tick (125 ns, below the slot). The relation holds as
long as TIM5 never stops; any stop (gate trip, lock-out) re-arms from
scratch.

**Ring size.** `R` = 512 slots (PROPOSED: a power of two, 2 KiB per ring).
It must exceed the gate time plus the placing horizon (section 5): 512 us
against G = 200 us and a horizon of at most about 3 motion ticks plus clamps.

**Motion tick.** 20 kHz (400 device ticks, T = 50 us, 50 slots per tick),
the H7's burst rate, unchanged (DECIDED, user 2026-12-11, decision 5): no housekeeping
rate change, `motion_tick_ticks` stays 400. Chord error at 20 kHz in the
proposal's aggressive case is 63 ns (`step-timing-proposal.md` section 2),
far below a slot.

**From sample to slots** (fw-support, new module `step_ring`, pure and
host-tested; PROPOSED name). fw-core already calls the board with every
sample `LEAD_TICKS` = 2 ticks ahead (`StepOutput::step_lead` /
`step_timed` with the window start `at` and the evaluator), as for the G0.
For each sample with `n != 0` steps the board takes the same `Entry` the
interval mechanism makes (`step_interval::Filler::entry`: first step time
and fraction, Q.16 interval from the incremental reciprocal; O(1)), then
renders its `|n|` steps: step `i` at `first + i * interval`, slot =
`(t - t_s) >> 3`, subject to per-motor clamps, and ORs the STEP bit into
the set half of word `s` and the reset half of word `s + 1`. Rules (in
slots, every one at least the 1 us slot, against the drivers' ~20 ns DIR
setup/hold and ~100 ns STEP high/low, `docs/tmc2209.md` p. 63; TMC5160
UNVERIFIED here, expected of the same order):

| rule | value |
|---|---|
| STEP high | exactly 1 slot (set in `s`, reset in `s + 1`) |
| least period per motor | 2 slots (low >= 1 slot): at most 500 000 steps/s per motor, 25 per tick |
| DIR change | in slot `d >= s_last + 2` (>= 1 us after the last falling edge), bit in the DIR port's ring; DIR and STEP on different rings: `SKEW` = 3 slots more (below) |
| DIR setup | first new step at `>= d + 1`; DIR and STEP on different rings: `>= d + 1 + SKEW` |
| not in the past | every write at `>= N_now + 2` (two slots ahead of the DMA), `N_now` the DMA's slot **at the store**: the board reads TIM2 before each sample it renders, not once at the tick's start (the tick's earlier samples and its checks take microseconds, the margin is 2 us) |
| horizon | every write at `< N_now + R - G_slots - 2`; beyond it the steps count as lost and the board latches a lock-out (`StepRingOverflow`: the user's rule of 2026-12-11, a fault kind of its own for each condition; this section first said `InternalError`, as the interval mechanism's `lost`) |

A step moved by a clamp keeps its count; a step written after its window
end counts as late (statistics), never dropped. Reversals happen near
zero speed, so the DIR clamps almost never bind.

**DIR across rings.** X's DIR change goes out on ring D (PD7), its steps
on ring E (PE1). The rules hold across the two rings because one pacing
timer clocks every ring: all rings index by the same slot number `N`,
every stream advances one word per TIM5 period, and none can run ahead
of another (each needs its own request from that period). A stream can
fall behind: a request not served before the next one merges with it,
and that stream plays one slot late for good. The position check
(below) finds a ring more than 2 slots off; a ring in step reads from 2
slots before to 1 after the expected slot, so a lag of up to `SKEW` = 3
slots can pass it. For a motor whose DIR and STEP are on different rings
the renderer therefore keeps the DIR hold and setup `SKEW` slots longer,
so such a lag on either ring never moves a DIR change onto or past the
STEP edge it must follow or precede (slice 2 review finding 7); decision 10). Within a slot,
ring `k`'s write lands at offset `c_k` (the compare stagger, 100 ns
steps, plus DMA latency); the offsets are constants under 1 us. So a DIR
bit in slot `d` on ring D is on the pin before the STEP set bit in slot
`d + 1` on ring E by at least 1 us minus the difference of the two
offsets (about 0.8 us at the PROPOSED stagger, against the drivers'
~20 ns), and likewise for the hold after the last step. The renderer
needs nothing port-specific: it applies the slot rules per motor whatever
ring a bit lands in. Slice 3 measures the offsets on the analyser. A
gate trip stops all rings together (section 5). A transfer error stops
one stream only: until the next tick's position check (below) finds it,
up to one tick plus the check's 2-slot tolerance, the other rings play
on. If the stopped ring carries a motor's DIR pin (the Zero's X on ring
D), the steps of that motor on another ring in that time play with the
stale DIR level, so the pins' position can be off by those steps in the
wrong sign. That error is bounded and moot after the lock-out (which
needs re-homing); the fault detail counts the commanded steps not played,
not the position error.

**Clearing.** Each tick, before or after rendering (the ranges are
disjoint), the tick zeroes the words already played since the last tick:
per ring the dirty span from `cleared_to` up to `N_now - 2`. Only dirty
words are touched (a tracked span per ring), so an idle tick costs a few
loads.

**Sanity check.** Each tick reads every ring's stream NDTR (at most five
register reads): each position must be within 2 slots of `N_now mod R`.
A mismatch on any of them (a stream stopped by a transfer error, a
desynchronised arm) stops playback and latches a lock-out
(`StepStreamStopped`, with the stream's port: the user's rule of
2026-12-11; this section first said `InternalError`). One stream is not enough: a stopped DIR ring (above) or a
silent STEP ring that is not the one checked would never be found.

**Retrigger.** Last thing in the tick (after rendering and clearing): one
store, TIM8 CNT = 0. It never sets CEN, so a gate that has closed stays
closed (section 5).

**Mirror pins** (`step-mirror`, analyser builds): a mirror bit is ORed into
the same slot word as its STEP or DIR bit, on any port that has a ring. On
the Zero that lifts today's limit that X STEP (port E, no free pin) cannot
be mirrored: X STEP's mirror can go to PA10 (EXP1.3) in the port A ring,
skewed from PE1 by the stagger only.

## 5. The dead-man gate (safety-critical)

**Hazard.** Circular DMA replays whatever is in the ring. A motion tick
that stops (a hang with interrupts masked, a fault loop, a lockup) would
replay old steps forever with the motors energised.

**Mechanism.** TIM5 counts only while TIM8's TRGO is high; TRGO is
TIM8's CNT_EN, high while TIM8 runs its one pulse of G us. Every motion
tick writes TIM8 CNT = 0, restarting the pulse. If no tick does so for G,
TIM8 stops itself (OPM clears CEN at the update), TRGO falls, TIM5 stops,
no further DMA request is made: at most the one request already issued
completes. Nothing in software needs to run for this to happen.

**Bound (DECIDED, user 2026-12-11, decision 3).** G = 4 motion ticks = 200 us. Legitimate
gaps between fills: one tick late (the lead covers it), a lost SysTick
trigger caught up (up to 2T), thread-mode masked sections (measured up to
11.5 us on the G0). 4T leaves margin. After the last fill at slot `p`:
slots `[p, p + horizon)` hold placed steps (legitimate), everything after
is zero up to `p + R - 2`; old words are first replayed at `p + R - 2`,
i.e. 510 us later, while the gate closes at 200 us. Worst uncommanded
motion: none; worst commanded-but-late motion: the steps already placed
(at most about 3 ticks of travel, 0.15 ms), the same as an ordinary stop.

**Trip handling** (the next tick that runs reads TIM8 CEN = 0, or the
lock-out path finds it):

| state at the trip | action (DECIDED, user 2026-12-11, decision 2) |
|---|---|
| nothing placed and unplayed (idle) | re-arm silently (zero rings, restart streams and TIM5, measure `t_s`), count it in the statistics |
| steps placed and unplayed | stop (TIM5 CEN = 0, streams EN = 0), count the unplayed steps exactly (below), zero the rings, latch a lock-out (`StepGateClosed`: the user's rule of 2026-12-11; first written `InternalError`), `StopMotion` faults on every busy motor as today |

Rationale: a stall of four ticks with motion in flight is already outside
what the overrun guard tolerates; continuing with relocated steps would
need the whole lateness path for a case that means the firmware is not
keeping time.

**Every other way playback stops:**

| event | what stops it |
|---|---|
| lock-out (overrun guard, `InternalError`, the playback's own), `Shutdown` fault (`discard_steps`) | TIM8 CEN = 0, TIM5 CEN = 0, streams EN = 0 (waited for), then every STEP pin written inactive by CPU, by the stop path itself |
| panic, hard fault, bootloader entry | the same register writes, first thing (`precise_dma::stop()`, like `step_events::stop`, called from `panic.rs` and the hard-fault handler) |
| CPU locked up, hard-fault handler never runs | the gate, within G |
| debug halt | DBG_TIM5 / DBG_TIM8 freeze both timers (set at arm, so a probe halt on the Zero or the Octopus stops playback) |
| reset (IWDG, pin, software) | everything stops; pins revert to reset state |

A pulse cut by a stop can leave STEP high. Every stop path lowers it by
a CPU write once the streams have stopped (a rising edge already
counted, no extra step), the gate trips and the idle re-arm included:
left high, the first step after the re-arm would make no rising edge
(slice 2 review finding 1). The panic, fault and bootloader paths lower
it through the safe levels that follow `stop()`, without the 1 us wait
(decision 11): the board is then faulted and must re-home. The stop path needs no new
`unsafe` (register writes through `embassy_stm32::pac`).

## 6. Stops and exact step counts

**Accounting.** A step is on the pins exactly when its set word's slot
precedes the ring's DMA position. At any stop the board knows per ring the
position (NDTR) and the frontier (the last word written), and scans the
unplayed words for each motor's STEP set bit, with DIR words giving the
sign: an exact count of the steps not played, at most a few hundred words
per ring, on the stop path only.

| event | behaviour |
|---|---|
| triggered stop, halt, host stop, session end, `StopMotion` fault, host loss (keepalive) | fw-core stops evaluating; placed steps play out (at most lead + T = 150 us). Unchanged rule (DECIDED for the interval mechanism, `docs/decisions.md`); positions tick-exact, no host change |
| lock-out, `Shutdown` | playback stopped at once; unplayed steps dropped and counted exactly (statistics and the fault detail). As on the G0, the reported position is not corrected: a lock-out means the firmware is not trusted and the machine re-homes |
| dead-man trip | section 5 |
| restart | a lock-out holds until reset (decided rule); at boot the rings are zero and playback is armed before the first motion tick |

Cancelling playback mid-ring on a trigger (one-slot stop latency with an
exact sub-tick position) would now be cheap on the device, but needs the
host to read the position back. Not proposed (OPEN, a later host change).

## 7. The socket line and bus contention

The Z TMC2209's socket line (TIM6/TIM7, DMA2 streams 0/1) writes PA6 via
GPIOA's BSRR and samples GPIOA's IDR at 16x the bit rate. It is a rare
co-user: writes are refused while its motor is enabled or moving; during
motion only the StallGuard tuning helper (`crates/kiseki-machine/src/
stall.rs`), manual status reads and the post-trigger DRV_STATUS check use
it. Both DMA controllers then meet on the D2-to-D3 path to AHB4. Effects
(estimates, slice 3 measures): a line sample or bit delayed by one AHB4
transfer (tens of ns) against a 16x sample period of about 0.5 us at
115 200 bit/s; a step word delayed likewise, against a 1 us slot. Neither
should matter.

**DECIDED (user 2026-12-11, decision 6): allow both.** Refusing line jobs while playback
is active would make the StallGuard tuner and status reads on Z unusable
whenever a motor moves (playback runs whenever motion is in flight), for
no gain the estimate shows. If slice 3 measures line errors under
playback, the refusal is the fallback.

CPU and DMA also share the AXI SRAM (CPU stack and data, ring reads) and
AHB4 (the CPU's own GPIO writes). The step streams make 3 reads and 3
writes per microsecond on the Zero (5 and 5 on the Octopus). Share
UNMEASURED; slice 3 compares the motion tick's cost with playback running
and stopped.

## 8. Config and build surface

| value | chips | motion tick | what `build.rs` refuses |
|---|---|---|---|
| `burst` (default) | all | G0 10 kHz, H7 20 kHz, F1 as today | - |
| `precise-interrupt` | G0 | 5 kHz | every other family ("precise-dma on the STM32H7") |
| `precise-dma` | H7 (H723, H750) | 20 kHz | G0 ("its DMA cannot reach the GPIO ports, RM0444 Rev 6 pp. 58-59; use precise-interrupt"), F1 (not built); more than 5 ports carrying STEP or DIR of an available motor; a `pwm=` on TIM5 or TIM8 (added to the H7's reserved timers in such a build); a mirror pin on a port without a ring when that would make a sixth ring |

The same checks sit in `kiseki-config` / `kiseki-fwbuild` (`printer.rs`'s
G0 check today) so a printer config fails before cargo. cfg names follow
the values: `step_precise_interrupt`, `step_precise_dma`, and
`step_precise` for what both share (PROPOSED).

**Advertised limit** (`Capabilities::max_steps_per_tick`, DECIDED,
user 2026-12-11, decision 7): the pulse rule's 25 per tick, kept only if a fill cost model
(`step_ring::h7_dma(motors)`, ESTIMATE until slice 3; K-660 fitted it to
the bench of hardware tests 374 and 376, three motors 16; K-703 refitted
it to hardware test 380, "Cost refit after K-665 (K-703)") puts the tick
at the limit within 3/4 of the period. Amended 2026-12-12 (user, K-702,
K-703) by the reversal rule: the limit is also at most
`step_ring::reversal_limit` (21 when a driven motor has DIR on another
port than STEP, 24 otherwise), computed at build time from the driven
motors' pins; the refitted cost model alone gives 25 ("The reversal
rule (K-702)").
The pre-bench estimate for the Zero (3 motors x 25 steps x 40-60 cycles
per step = 7.5-11 us of 50 us, the Octopus with 8 motors 20-30 us) was
too low by about three for the old fill: the bench gave 175 cycles per
step (see "Fill cost rework (K-660)"); the reworked fill with K-665's
DTCM costs about 45 (hardware test 380).

**Bench limit override** (K-697): `--set steps-per-tick-limit=N` (1..=25,
bench-stream images only; the former `burst-limit`, renamed because it now
applies to every step output) is advertised as the image's limit,
so `tick-bench --profile s/c` sweeps above the fitted `h7_dma` limit to find
where `TickOverrun` (the motion tick's cost guard) trips; the guard is unchanged, normal images and
their build hash are unaffected (`full/zero-main-precise-dma-limit.kdl`).

**Test configs** (`fw/test-configs/`): `zero-main-precise-dma.kdl` in the
normal set (the Zero main image with the DRV-SPI bus and the bridge);
`full/zero-main-precise-dma-mirror.kdl` (bench, mirrors on Y/Z STEP and
DIR, X DIR, X STEP on PA10) and `full/octopus-precise-dma.kdl` (5 rings).
`check-fw-config.sh` gets the `--print` lines. The refusals go in
`fw/test-configs/refusals/`.

**Rename footprint (slice 0, DECIDED, mechanical):** `build.rs` (value
match, cfg `step_timed`), `kiseki-board` build options and their tests,
`kiseki-config` (`firmware_options.rs`, `parse.rs`, tests),
`kiseki-fwbuild` (`printer.rs`, `args.rs` help text, `testcfg.rs`, tests,
`tests/test-configs.pinned`), `fw/test-configs/skr-timed.kdl` and
`full/skr-timed-mirror.kdl`, `full/skr-bench-timed-mirror.kdl` (renamed to
`*-precise-interrupt*`), `fw/check-tick-code.sh`, `scripts/check-fw.sh`,
`scripts/check-fw-config.sh`, the firmware's `cfg(step_timed)` sites
(`main.rs`, `motion.rs`, `hal.rs`, `step_events.rs`, `chip/g0.rs`,
`Cargo.toml` comments), `kiseki-fw-support` (`tables.rs` `timed_bits`,
`irq_prio.rs`), `fw/step-time-bench`, `kiseki-sim` (`SimStepOutput::Timed`
-> `PreciseInterrupt`), `kiseki-machine`'s sim option, `kiseki-proto`'s
bench timing page field `timed` (a field rename; SCHEMA_HASH if names are
hashed), and the docs (`fw/README.md`, `docs/motion.md`, `docs/config.md`,
`docs/user/04-building-firmware.md`, `docs/dev/02`, `04`, `06`, `11`, `12`,
`docs/dev/README.md`, `docs/step-timing-proposal.md`, and the
`docs/decisions.md` row, which the coordinator words). Historical handoff
notes under `docs/handoff/` stay as written. fw-core's
`StepOutput::step_timed` / `step_lead` describe either precise mechanism and
can keep their names (PROPOSED; renaming them to `step_precise` is equally
mechanical).

## 9. Host, fw-core, simulator, wire

| part | change |
|---|---|
| fw-core | none: `step_lead`, `step_timed`, `flush_steps`, `discard_steps` already carry everything |
| host (`kiseki-host`, `kiseki-machine` planner) | none: `motion_tick_ticks` stays 400; the limit is read from `Capabilities` |
| simulator | `SimStepOutput::PreciseDma`: the firmware's `step_ring` renderer fed by the same hand-over, a simulated pacer that plays one ring word per slot in virtual time and decodes STEP/DIR edges into the step log with their slot times; switches for a late tick, a skipped fill (dead-man), a stream stopped. `kiseki_sim::firmware_step_limit` learns the precise-dma limit (K-132 is the same gap for the interval mechanism) |
| wire | motion protocol unchanged. The bench timing pages (`kiseki-proto` `TimingPage`) get a precise-dma page: fill cost, late steps, clamp moves, gate trips and re-arms, NDTR desyncs, horizon high-water. A wire change, so `SCHEMA_HASH` changes; `PROTOCOL_VERSION` is not bumped |

## 10. Does it matter on the Sovol Zero?

Rates from `configs/printers/sovol-zero.kdl`: X/Y belts 40 mm, 200 full
steps, 64 microsteps = 320 steps/mm per motor, CoreXY (a = x + y, b = x - y,
so a motor runs at up to sqrt 2 times the toolhead speed on a diagonal);
`max-velocity 300` (the stock setup ran 700); X/Y homing 50 mm/s; Z 4 mm
lead, 16 microsteps = 800 steps/mm, Z `max-velocity 20`, homing 5 mm/s.
`interpolate #false` and SpreadCycle on all three: each STEP edge is one
1/64 microstep (3.1 um), no MicroPlyer. Burst output on the H750 at 20 kHz,
limit 17 steps per tick (`step::H7_SLOT_COST` at three STEP ports, an
estimate), about 1.95 us per burst slot (`H7_SLOT_COST.slot_ns(3)`, upper-end
estimate).

| case | steps/s per motor | per 50 us tick | burst: what the motor gets | burst: busy-wait per tick | lag between tick ends (v T) |
|---|---|---|---|---|---|
| Z homing 5 mm/s | 4 000 | 0.2 | one step every 5 ticks (exact here by coincidence) | ~2 us | 0.2 microstep |
| Z 20 mm/s | 16 000 | 0.8 | intervals 50 or 100 us for 62.5 | ~2 us | 0.8 microstep |
| X/Y 50 mm/s along X | 16 000 | 0.8 | the same | ~2 us | 0.8 microstep (2.5 um) |
| 100 mm/s along X | 32 000 | 1.6 | 1-2 steps 2 us apart, then ~48 us still | ~4 us (8 %) | 1.6 microsteps (5 um) |
| 300 mm/s along X | 96 000 | 4.8 | clumps of 4-5 in ~10 us, a 5,5,5,5,4 pattern (4 kHz) | ~10 us (19 %) | 4.8 (15 um) |
| 300 mm/s diagonal | 135 800 | 6.8 | clumps of 6-7 in ~13 us | ~13 us (26 %) | 6.8 (21 um) |
| 700 mm/s diagonal (stock limit) | 316 800 | 15.8 | clumps of 15-16 in ~31 us (a quarter full step at once) | ~31 us (62 %) | 15.8 (50 um) |

**What precise-dma buys here:**

* **Even intervals.** Every step within one slot (1 us) of its chord time
  instead of 0..50 us; no clump-and-gap pattern, so no beat tones at
  kHz frequencies from the clump sizes. With interpolation off, the
  coil current follows each STEP edge; bursts make it jump several
  microsteps at once at high speed. Whether that is audible or visible in
  a print on this machine is NOT KNOWN: the lag between ticks at the
  config's 300 mm/s is at most 15-21 um, of the order of a belt printer's
  other errors. The comparison is a hardware test (slice 4).
* **CPU.** The burst loop busy-waits 19-62 % of the core at 300-700 mm/s;
  the fill costs an estimated 1-4 % there. On the Zero this MCU also
  forwards the toolhead's CAN bus to the host (the gs_usb bridge, thread
  mode), which gets that time back.
* **Headroom.** 25 steps per tick (500 000 steps/s) against burst's
  estimated 17; the stock 700 mm/s diagonal (15.8) sits near the burst
  limit.

**What it does not buy:** positions at tick ends (already exact), homing
accuracy (needs the host change in section 1), anything for Z at its
speeds. Net: modest at today's 300 mm/s, more at the stock limits; the
bench and driven tests decide whether it becomes the H7 default (decision 8: yes once the bench tests pass,
confirmed after the comparison slice).

## 11. Costs

| item | figure | basis |
|---|---|---|
| RAM | 2 KiB per ring: Zero 6 KiB, Octopus 10 KiB, plus about 32 B per motor | R = 512 words; the H750 image's RAM region is 128 KiB |
| flash | about 3-5 KiB (renderer, setup, stop paths, statistics) | ESTIMATE; the H750 image is 134 824 of 917 504 bytes (`fw/README.md`) |
| CPU, motion tick | per step 40-60 cycles (0.10-0.15 us at 400 MHz); per tick clearing about 1 store per dirty word; per sample the existing O(1) entry | ESTIMATE from the `docs/motion.md` H7 cost figures; measured in slice 3 |
| CPU, other | none: no new interrupt, no new context, no priority change | the fill runs in M |
| bus | Zero 3 M words/s AXI SRAM to AHB4; Octopus 5 M | UNMEASURED share |
| wire | one new bench timing page (SCHEMA_HASH) | section 9 |
| `unsafe` | none new: registers through `embassy_stm32::pac`, rings as `AtomicU32` statics whose address goes to the stream as an integer (as `socket_bus.rs` `TX_BUF`) | |

## 12. Testing on the simulator (virtual time)

Host tests in `fw-support::step_ring` (pure): every step exactly once per
motor; slot = chord time within one slot plus clamp moves; STEP high one
slot, least period, DIR hold and setup across ports, with the Zero's and
the Octopus's pin maps; clamps at reversals; late fill relocation (count
exact); horizon refusal latches lost; clearing never touches an unplayed
word; the accounting scan equals the steps not yet played at every stop
position (property test over random entries and positions); ring wrap.

Simulator back end and end to end (`kiseki-gcode` integration, the Sovol
Zero config with `precise-dma` on the main device): moves at the speeds of
section 10, counts and final positions bit-exact against burst, cruise
intervals within one slot of ideal, homing and probing (play-out on
trigger), halt and host loss (play-out), a lock-out mid-move (exact drop
count), a skipped fill of more than G (dead-man: no step after `t + G`, the
trip latched), an idle stall (silent re-arm), late ticks within the lead
(no late steps) and beyond it (late steps counted, none lost). All in
virtual time, deterministic.

## 13. Where older text disagrees

* `docs/step-timing-proposal.md` 3(b) chose TIM23 to pace and TIM4 to gate.
  TIM23 does not exist on the H750 (RM0433 Rev 9 has no TIM23; its DMAMUX1
  inputs 116-127 are reserved, Table 124 p. 697), and TIM4 is a PWM timer
  on the Octopus (FAN PWM, `tables.rs` test `hw_pwm_per_board`). Here:
  TIM5 paces, TIM8 gates, on both chips. Its ring was "two halves, one per
  motion tick" filled a tick ahead; here a 512-slot timeline ring filled
  `LEAD_TICKS` ahead from the interval mechanism's entries, with per-tick
  clearing. Its "(a) on the H723 until the gate works" is moot: the
  interrupt mechanism is built for the G0 only. A pointer from 3(b) to this
  document is added; its text is left as accepted.
* The same document's chip table says the H723 uses "TIM2, TIM3 as on the
  G0"; the G0's time driver has been TIM4 since ksk-8syf (TIM3 is the H7's).
* `fw/README.md` "STM32H750 (Sovol Zero main board) -- not run on
  hardware": the Zero main board has run (hardware tests 324, 359, 362;
  `configs/printers/sovol-zero.kdl` header). The heading is stale.
* `fw/README.md` (Zero mirror table): "X STEP cannot be mirrored" holds for
  burst; with precise-dma a mirror can sit on any ringed port (section 4).
* `docs/tmc5160.md` names `~/proj/kiseki-docs/tmc5160a_datasheet_rev1.17.pdf`,
  and `docs/step-timing-proposal.md` the TMC2209 datasheet Rev. 1.09; neither
  PDF is in `~/proj/kiseki-docs/` (this pass's download attempt failed).
* `socket_bus.rs` module doc lists TIM8 among the PWM timers; a precise-dma
  image reserves it.
* `docs/motion.md` ("Cost model and limits per chip", H723) writes the
  slot as "750 ns of waits + 2 x (107.5 + 75 P) ns"; the code
  (`step::H7_SLOT_COST`) gives an edge overhead of (149 + 30 P) cycles =
  372.5 + 75 P ns. The limits and slot times quoted there (1.65 us, 2.10
  us; 20/19/17/16) match the code; only the formula's constant is wrong.

## 14. Build plan

| slice | content | crates / files | size | gate |
|---|---|---|---|---|
| 0 | Rename `timed` to `precise-interrupt` everywhere (section 8 list), no behaviour change | board, config, fwbuild, sim, machine, proto (field), fw (build.rs, stm32, support, step-time-bench), test configs, scripts, docs | S, mechanical (~40 files) | everyday checks, `check-fw.sh` |
| 1 | `fw-support::step_ring` (renderer, clamps, clearing, horizon, accounting, cost model and limit) with host tests; simulator back end `PreciseDma`; end-to-end tests on the Zero config | `kiseki-fw-support`, `kiseki-sim`, `kiseki-machine` (sim option), `kiseki-gcode` tests | M (~1 200 lines with tests) | host checks; slow tests of the area |
| 2 | H7 firmware: `precise_dma.rs` (TIM5, TIM8, DMA1, DMAMUX1 setup; arm with `t_s`; fill hook; retrigger; trip; stop; discard; NDTR check), `build.rs` option and refusals, reserved timers, config/fwbuild checks, test configs and `--print` lines, panic/hard-fault/bootloader stop, the bench timing page | `fw/kiseki-fw-stm32`, `kiseki-fw-support` (tables), `kiseki-board`, `kiseki-config`, `kiseki-fwbuild`, `kiseki-proto` | M (~800 lines) | safety-critical review and delta review (keeps motors energised) |
| 3 | Bench on the Zero, drivers released (bench agent) | - | 1-2 sessions | hwtests a-c below |
| 4 | Driven motors on the Zero: burst against precise-dma | - | 1-2 sessions | hwtests d-e; then decision 8 |
| 5 | Octopus H723 bench (image built in slice 2) | - | 1 session | hwtest f |

Hardware tests the slices need (filed with slice 2: (a) to (f) are
hardware tests 374 to 379, K-651 to K-656; none run):

* (a) precise-dma playback on the Zero main board, drivers released:
  pulse widths, slot times against plan (`c_k`), port skew, DIR setup and
  hold across ports, counts exact over a long profile, late steps while
  USB and the CAN bridge are busy.
* (b) dead-man gate: a bench-only stall of the motion tick stops playback
  within G + 1 slot of the last tick marker, no edge after; trip with
  steps in flight latches the lock-out with the exact unplayed count; idle
  stall re-arms; panic and bootloader entry stop playback.
* (c) bus contention: Z socket-line reads in a loop during full-rate
  playback (no line errors, step timing unchanged); motion tick cost with
  playback running and stopped.
* (d) driven motors: homing repeatability, constant-speed moves at 50,
  100, 300 mm/s (and higher if the user raises the limit), burst against
  precise-dma, microphone and the toolhead's LIS2DW12 spectra, positions
  exact after a long profile.
* (e) a print both ways (the cube that the Ender printed) for a visual
  comparison.
* (f) Octopus H723 bench, five rings (Octopus plan, no printer).

**Bench on the Zero:** the board has an SWD header (in the board file
since K-646), so a probe gives the defmt/RTT log
and probe-rs access to registers and memory (TIM5/TIM8 state, NDTR, the
rings) alongside the USB bench statistics (`bench-stream`). It matters
for flashing: probe-rs knows the H750's flash as 0x0800_0000..0x0801_FFFF
only and cannot write an image linked at 0x0802_0000 (`fw/README.md`;
the flash plan refuses it), so images still go in by Katapult and the probe attaches to the running
image (RTT, reads, halts; a halt freezes TIM5 and TIM8, section 5).
Hardware test 323 (the way back to stock) is done. Logic analyser of at least 8
channels at 24 MS/s or more (100 MS/s to see the port skew), ground on
EXP1.9 or PRESSURE.2; unplug the display (EXP1) and the pressure sensor
(PRESSURE) before using their pins. Mirrors (`full/zero-main-precise-dma-
mirror.kdl`): marker PC9 (EXP1.2), Y STEP PD8 (EXP1.7), Y DIR PD9
(PRESSURE.6), Z STEP PA8 (EXP1.1), Z DIR PA9 (EXP1.4), X DIR PD10
(PRESSURE.5), X STEP PA10 (EXP1.3). Slice 2 adds the bench-only stall
command for (b).

## As built: slice 1 (K-645, simulator only)

Built: `kiseki-fw-support::step_ring` (no_std, no alloc, no panics,
host-tested) and the simulator back end `kiseki_sim::precise_dma`
(`SimStepOutput::PreciseDma`), end to end on `configs/printers/sovol-zero.kdl`
in virtual time (`crates/kiseki-gcode/tests/integration/precise_dma.rs`).
Not built: the H7 firmware, the `step-output "precise-dma"` config value
and its build refusals, the bench timing page (slice 2). Nothing has run on
hardware.

**`step_ring`.** `Renderer<M, P, ST>` takes the pin map (`MotorPins`: ring and
BSRR bits of each motor's STEP and DIR, active-low STEP and inverted DIR
supported), the device ticks per slot as the constant `ST` (H7 8, the
simulator 10; K-660) and the slots per motion tick (H7 50). Per tick the board calls `advance(now)` (the DMA's slot, kept on a
wrapping 32-bit slot line rebased each tick, so the 8 MHz tick counter's
wrap is harmless), `clear(rings)`, then `render(rings, motor, &entry, now)`
per sample with the `step_interval::Filler::entry` of that sample and the
device tick read just before it: the earliest slot a write may take is
`slot_of(now) + 2`, the DMA's slot at the store, not at the tick's start
(the samples before it took time; the board's TIM2 read before the first
store must take under one slot). `new` refuses a slot of more than
`i32::MAX` device ticks (the slot arithmetic is signed). The entry's
first step and interval are converted to Q.16 slots once per entry (a
division by the constant `ST` each, a multiply), so a step costs an add,
the clamps and two read-modify-writes (the per-step loop since K-660:
"Fill cost rework" below). `pending(rings, pos)` scans backwards from the frontier
to the per-ring DMA positions (the DIR words give each step's sign);
`drop_all` counts, zeroes every ring and forgets every motor's state.
`Decoder` is the pins as the DMA leaves them (BSRR semantics, STEP edges
with the DIR level, rule violations counted); the host tests and the
simulator's pacer both play it. Cost model `RingCost` / `RingLimit::derive`,
`H7_DMA_COST` (step 60, sample 150, moving motor 200, rest of tick 2000
cycles at 400 MHz; ESTIMATE), `h7_dma(motors)`: 25 for one to seven motors,
21 for eight (the Octopus with every motor driven). Refitted to the bench
by K-660 (step 175, sample 1000, motor 400, rest 2000: 25, 25, 16, 10, 6,
4, 2, 1 for one to eight motors; "Fill cost rework (K-660)"), and by
K-703 to hardware test 380 (step 45, sample 500, motor 300, rest 1000:
the model 25 for one to seven motors and 21 for eight; "Cost refit after
K-665 (K-703)"), lowered to the reversal rule (21 cross-port, 24
same-port; "The reversal rule (K-702)").

**Choices made here where the design was open or did not fit:**

* **A gate trip finds motion "in flight" from fw-core, not only from the
  rings.** With G = 4 ticks and the steps placed at most lead + window = 3
  ticks ahead, every placed step has played before the gate closes, so a
  ring scan alone would call almost every trip idle and re-arm silently in
  the middle of a move (the evaluator then catches up with relocated
  steps: what decision 2 rejected). The board therefore treats a trip as
  in flight when steps are placed and unplayed **or** fw-core's motion hint
  (`MotionCtx::motion_hint`, a motor may be streaming) is set; only then
  the lock-out, with the exact count of placed-unplayed steps (often 0).
  Idle (no stream, nothing placed): the silent re-arm. This reading of
  decision 2 was confirmed by the user on 2026-12-11.
* **Order in the tick:** play/position check, then the gate and NDTR
  checks (every ring's position), then clearing, then rendering (TIM2 read
  before each sample), then the retrigger. The checks come before the
  clearing so a stopped stream's unplayed words are still there to count
  (a stream that stops within 2 slots of one tick's check is found at the
  next, before that tick clears anything at or after its position).
* **Fault kinds** (user decision 2026-12-11: a specific kind for each
  condition that can be told apart; `kiseki-proto` `FaultCode`, a wire
  change): `StepGateClosed` (gate trip with motion in flight, `detail`
  the steps dropped), `StepStreamStopped` (a stream out of step,
  `detail` the stream's GPIO port in bits 31..24, A = 0, and the steps
  dropped in 23..0) and `StepRingOverflow` (steps the renderer could not
  place: beyond the horizon, or a sample above one entry's 0x7FFF;
  `detail` the steps). All `System`, `Shutdown`, latched like
  `InternalError`. The host names each (`lock_out_cause`, with the port
  and the counts), and a move that ends on a device lock-out names the
  cause in its error.
* **Clearing is by span, not by word:** per ring, every word from the last
  clear up to `now - 2` while the frontier is ahead (about 50 stores per
  ring per tick during motion, counted in the model's "rest of tick"); an
  idle tick stores nothing. `H7_DMA_COST` does not yet scale this with
  the number of rings (about 50 words per ring per tick: 150 stores on the
  Zero, 250 on the Octopus); slice 3 adds a per-ring clearing term when
  it re-derives the model from the bench, which may lower the Octopus's
  eight-motor 21. K-660's refit measured three rings (the Zero): their
  clearing is inside the fitted terms; a per-ring term is still not
  modelled (the Octopus's five rings).
* **An idle ages every remembered slot** (*K-808 audit, 2026-12-14*).
  `advance` and `clear` run at every motion tick, idle ones too, before
  anything is rendered: `advance` moves the present with the device tick
  (so its 32-bit difference never wraps), and `clear` moves each ring's
  cleared span and frontier to the present and forgets the last STEP set
  of any motor whose own is a ring's length behind it. Every slot the
  renderer remembers is therefore within a ring's length of the present
  at every tick, and an idle of any length -- the whole board's, or one
  motor's while others step -- cannot leave one looking ahead when the
  slot line wraps (2^32 slots, 71 minutes at 1 us). Without the expiry
  in `clear` the move after such an idle is clamped past the horizon and
  lost, which a host test shows
  (`step_ring_tests::a_long_idle_leaves_no_stale_slot`, both cases). The
  rest of the state is levels or counters, and `DmaOut` keeps only the
  last retrigger, rewritten every tick; every path that skips
  `advance`/`clear` re-arms (`rebase` forgets all of it) or stops
  playback. This is the bug the other two outputs had (K-802 in the ring
  merger, K-808 in the interval player), where nothing ran while idle.
* **A DIR change goes as early as the hold allows** (`last STEP + 2`, at
  least `now + 2`), the first step of the new direction at least one slot
  later; the first step after arming always writes its DIR (the level
  is unknown then). For a motor whose DIR and STEP pins are on different
  rings (the Zero's X) both are `SKEW` = 3 slots longer (slice 2 review
  finding 7): a stream that lost pacing requests plays late for good, and
  the board's position check (`step_ring::ring_offset`, more than 2 slots
  off) cannot see a lag of up to 3 slots (a ring in step reads from 2
  slots before to 1 after the expected slot); with the longer hold and
  setup such a lag on either ring still never puts a DIR change at or
  after the STEP edge it must precede or follow. Costs 3 us at a
  reversal of such a motor; same-ring motors are unchanged.
* **STEP at a stop** (slice 2 review finding 1): a stop between a
  step's set word and its reset word leaves STEP active, and the first
  step after the re-arm would then make no rising edge (lost, silently).
  The board writes every STEP pin inactive by CPU
  (`step_ring::step_off_words`, one BSRR word per ring) after every stop
  once the streams have stopped, and before every arm; the simulator does
  exactly that, nowhere else (its decoder's slot line runs on across
  re-arms, so the slot rules span them).
* **Helpers for the board, host-tested:** `zero_rings` (one out-of-line
  loop; `Renderer::rebase` re-arms without zeroing), `ring_offset` (one
  ring's position check) and `arm_tick` (`t_s` from the two counters,
  never late). "Late" counts a step placed in a slot after its
  window's end slot.
* **After a dropping stop:** after a lock-out playback stays stopped
  until reset (pacer, gate and streams off, STEP low, rings zero; no
  tick arms it; user decision 2026-12-11, "Decisions" 9). After a
  `Shutdown` fault that is not a lock-out (fw-core's latch not set) the
  next tick re-arms. The simulator follows fw-core's latch the same way
  (`DmaSim::begin`'s `locked`, `Begin::Stopped`).
* **Simulator:** 1 us slots are 10 device ticks on its 10 MHz clock; the
  fill takes time as on the hardware (`SimDmaSpec`: 2 us before the first
  sample, 0.9 us per sample, 0.2 us per step, from `H7_DMA_COST`; since
  K-660 3.5 us per sample and 0.5 us per step, since K-703 1 us before the
  first sample, 2 us per sample and 0.2 us per step), the
  pacer plays on to each store's instant, and the gate's retrigger is at
  the end of the modelled fill, so the gate closes G after the tick's
  last store (four motion ticks between two tick starts do not trip it,
  five do); a
  simulated printer gives `PreciseDma` to its STM32H7 devices only (the
  Zero's F103 toolhead keeps burst), at the H7's 20 kHz, with the
  `h7_dma` limit (`firmware_step_limit` now takes the step output;
  precise-interrupt is still not modelled there, K-132). Switches on
  `SimHandle::dma()`: `skip_ticks(n)` (motion ticks that do not run at all:
  no evaluation, fill or retrigger, the pacer plays on to the gate),
  `late_tick(t)` (the next tick enters `t` device ticks late) and
  `stop_stream(ring)` (that ring halts where the pacer is; the others
  play on until a tick's check finds it more than 2 slots behind; on the
  Zero ring 0 is E, 1 is D, 2 is A); `SimDmaSpec::tick_late` makes every
  tick late. A device whose STEP/DIR pins need more than five ports, or
  whose motion tick does not fit the ring, is refused at spawn
  (`kiseki_sim::check_step_output`), as the firmware build would be. Played steps go to
  `SimOutputs::timed_log` at their slot's tick and count in
  `SimOutputs::steps` when played (the simulated endstops read that);
  statistics in `SimOutputs::dma_stats`.

**Tests.** `step_ring` (19): every step once within one slot at constant
speed, 25 per tick at the least period, X's DIR on port D against its STEP
on port E across a slow and an abrupt reversal, a late fill (moved and
late counted, none lost), a late sample stored after the DMA has played
on (earliest slot from the store), the horizon (lost counted, nothing written
beyond it), clearing never touching an unplayed word, ring and tick
wrap, the accounting scan against played steps at random stops over
seeded runs with late ticks (Zero and an eight-motor, five-port map with
an active-low STEP and an inverted DIR), per-ring stop positions, pin
polarity, refused maps (and a slot above `i32::MAX`), the limits; a stop
between a step's set and reset words (the next step after the re-arm
has its edge only with the stop's STEP write: the reviewer's
reproduction), the STEP-off words per ring, the zeroing, a ring 0 to 3
slots late on X's STEP ring or its DIR ring across reversals (every step
in its direction, no rule broken; 4 slots is out of step), `t_s` never
late.
Simulator unit tests (8 in `precise_dma`, 1 in `lib`): a lock-out and an
idle re-arm between a step's set and reset words (STEP inactive after,
every later step on the pins; both fail without the STEP write), playback, gate
trip (nothing after the close, exact drop) and idle re-arm, the gate
counted from the end of the fill (3 lost ticks no trip, 4 a trip), a gate
trip that drops a clamped backlog (a non-zero count checked against the
STEP words after the close), a stopped stream on each of the Zero's three
rings, X's DIR ring D stopped mid-reversal while its STEP ring E plays on
(steps with the stale DIR bounded by the next tick's check, the count the
commanded steps not played), refusal of a map that does not fit. End to
end on the Zero (8, about 3 s together): homing (switches
and eddy Z) and moves at 100 and 300 mm/s along X, the 300 mm/s diagonal
and Z at 20 mm/s bit-exact and equal to burst, no slot rule broken, X
cruise intervals within one slot; halt plays out; overrun lock-out,
stopped stream (ring E, then ring D) and the dead-man gate drop with
exact counts (nothing on
the pins after the gate closed); an idle stall re-arms silently; every
tick 30 us late places nothing late, two skipped ticks and a 40 us late
third (190 us between fills, under the gate) count late steps and lose
none; the device reports 20 kHz and 25 steps per tick. With the fill
taking time in the simulator, the old rule (earliest slot from the tick's
start) fails every end-to-end test, homing included: a DIR change or a
first step clamped to `now + 2` was stored after the DMA had passed that
slot.

Not built from section 12: host loss (keepalive) play-out end to end
(only a halt; the same play-out path), probing other than homing, an end
to end run on the Octopus map (its eight-motor, five-port map runs in the
`step_ring` tests only). A gate trip with motion in flight usually
reports 0 steps dropped (every placed step has played by the close; the
lock-out comes from fw-core's motion hint), a non-zero count only when a
clamped backlog reaches past the close. A segment the host enqueues during
the stall has not been scanned when the trip is found, so such a trip
re-arms silently and that segment starts late with relocated steps
(positions exact, as burst after a late start).

**For slice 2** (from the review of slice 1): the board reads TIM2 before
each sample it renders and checks every ring's NDTR each tick (section
4); it counts `|steps| - |entry.steps|` as lost when `Filler::entry`
clamps a sample to 0x7FFF steps (unreachable under the advertised limit;
the simulator does); and the renderer must stay the only writer of the
DIR pins while playback is armed (it writes DIR only on a change it
tracks): no CPU write to a DIR pin (`force_safe_levels` touches STEP
only) and no `set_dir` left on the burst path.

## As built: slice 2 (K-650, firmware; not run on hardware)

Built: `fw/kiseki-fw-stm32/src/precise_dma.rs` and its hooks (`hal.rs`,
`motion.rs`, `main.rs`), the `step-output "precise-dma"` value through
`kiseki-config`, `kiseki-fwbuild` and `build.rs` with the refusals of
section 8 (H7 only, with the G0 hint; at most five ports; TIM5 and TIM8
reserved, so a `pwm=` or LED chain on them is refused;
`tables::precise_dma` and `tables::precise_dma_timers`, host-tested), the
test configs (`zero-main-precise-dma.kdl` in the normal set,
`full/zero-main-precise-dma-mirror.kdl`, `full/octopus-precise-dma.kdl`,
the G0 refusal in `refusals/`), the bench timing page
(`TimingPage::StepDma`, page 5; `SCHEMA_HASH` changes) and its
`ks-device bench` lines, and the `gate-stall-test` feature for
hardware test (b). `fw/README.md` "Precise-dma step output" has the
summary. Nothing has run on hardware: hardware tests 374 to 379.

As designed: TIM5 PSC 0 / ARR 199, update and CH1..CH4 requests 100 ns
apart; TIM8 one pulse of 200 us at 1 MHz, TRGO = CNT_EN, retriggered by
CNT = 0 as the last thing in the tick; DMA1 streams 0..P-1 via DMAMUX1
channels 0..P-1, circular, direct, very high priority; rings in AXI SRAM;
20 kHz tick; the trip table of section 5 with the confirmed "in flight";
every ring's NDTR read each tick; DBG_TIM5 and DBG_TIM8 set; `stop()` in
`hal::force_safe_levels` and `BoardHal::all_off` (panic, hard fault,
guard trip, refused tick, bootloader entry); no interrupt and no priority
change; no new `unsafe`.

**Choices made here:**

* **DMA read-ahead.** In direct mode a memory-to-peripheral stream reads
  its next word from memory right after each transfer, so a ring word is
  read up to one slot before it reaches the pin. The device tick handed to
  `Renderer::render` is the TIM2 read plus one slot (8 device ticks): the
  earliest word written is then at least two slots past the word the
  stream may already hold. A step clamped to the earliest slot plays up to
  1 us later than slice 1's rule would place it. NDTR still counts the
  word read ahead as remaining (RM0433 Rev 9 p. 641: NDTR is decremented
  at each transfer's storage; p. 653: the preload; p. 654: NDTR at
  disable is what was not transferred), so the drop count is exact
  provided NDTR is read once the stream's EN reads 0 (below).
* **Every stop waits for the streams and lowers STEP** (slice 2 review
  findings 1 and 2). `stop()` clears TIM8 CEN, TIM5 CEN and every
  stream's EN, then reads each EN until it is 0 (at most 1000 reads per
  stream: the transfer in progress completes first, RM0433 p. 654) and
  issues a fence: after it no DMA write reaches a pin and NDTR is final.
  `halt()`, used by every stop path of the playback (lock-out `discard`,
  the gate trip, the desync, and every arm, so the idle re-arm too), then
  waits until one slot has passed since it began (a pulse the stop cut
  short stays at least 1 us long; bounded the same way; DECIDED, user
  2026-12-11, decision 11) and writes each
  ring's port BSRR with `step_ring::step_off_words`: every STEP pin of
  that port inactive, mirror bits included. Before this, only the safe
  levels lowered STEP, and a stop between a step's set and reset words
  left it active: harmless after a lock-out (outputs shut down), but at
  an idle re-arm the next step then made no rising edge, one step lost
  silently. The safe-level paths keep calling `stop()` (now with its
  bounded wait), so their STEP write also follows the last DMA write.
* **`t_s` is never late** (review note 9): `step_ring::arm_tick` takes one
  device tick off the TIM2/TIM5 derivation, so `t_s` is up to two device
  ticks early, never late, and a TIM5 count still at ARR (not yet
  counted) is read as slot 0 about to begin.
* **Arming.** The first motion tick arms (rings zeroed, streams enabled,
  TIM5 enabled at CNT = ARR so the first clock after the gate opens is
  slot 0's update, then the gate opened with interrupts masked and TIM2
  and TIM5 read back to back: `t_s` within one device tick). The rings are
  zeroed before the streams start, so a word played but not yet cleared
  never replays after a re-arm.
* **After a lock-out** (DECIDED, user 2026-12-11, decision 9): playback
  stops and the unplayed steps are dropped and counted
  (`RingStats::dropped`), STEP is written low, and it stays stopped until
  reset: `DmaOut::begin` takes fw-core's lock-out latch and arms nothing
  while it is set (the gate is never retriggered, no ring word is
  written). A `Shutdown` fault that is not a lock-out (the latch not
  set) still re-arms at the next tick with zeroed rings, so it can be
  cleared and motion resumed.
* **Ring check.** A ring is out of step when its stream's position is more
  than `AHEAD` (2) slots from the slot the next word should be
  (`step_ring::ring_offset`; the device tick is read again just before
  each ring's NDTR), or its stream's EN reads 0 (a transfer error clears
  it). Playback is stopped first (`halt()`), then every ring's position
  read for the count. With the gate closed the expected position is the
  gate's close (last retrigger plus 200 us), not the present. A ring
  that lags by up to `step_ring::SKEW` (3) slots passes the check (a
  ring in step reads from 2 slots before to 1 after the expected slot);
  slice 1's renderer keeps a cross-ring motor's DIR hold and setup that
  much longer, so such a lag never reorders DIR and STEP (review finding
  7; DECIDED, user 2026-12-11, decision 10). A check of each ring against ring 0 instead was not built: within
  a slot the rings' requests are 100 ns apart and the DMA's service time
  is not measured, so telling a lag of one slot from the stagger needs
  the timer's phase and a margin that hardware test 376 has yet to
  give. hwtest 376 also looks for a lost request (FEIF set in direct
  mode, RM0433 p. 657, flags a request that found its word not yet
  loaded).
* **Not placed.** Steps the renderer cannot place (horizon), an entry's
  cut above 0x7FFF, steps handed over while not armed, and any call of the
  burst `step()` in such an image (fw-core never makes one: the lead is
  non-zero) count as not placed and latch `StepRingOverflow`.
* **Clocks.** `take()` derives TIM5's ARR and TIM8's PSC from the timer
  clocks (200 MHz on both chips); a clock that gives no exact 1 us slot
  leaves playback off, and the first move then latches `StepRingOverflow`
  (logged at boot).
* **Mirrors** stay on their pin's port (the existing `stepper-mirror`
  rule): the mirror bits go into the same ring words. The X STEP mirror on
  PA10 of section 4 (a mirror on another ring's port) is not built.
* **Statistics** are counters since boot except the fill cost (maximum
  since the device's previous statistics snapshot, running mean);
  `ks-device bench` prints the profile's difference.
* **Resources**: all five DMA1 stream tokens are taken whatever the ring
  count.
* **Sizes** (Sovol Zero main image with the drivers' SPI bus and the CAN
  bridge): 156 924 bytes of flash (text 144 836, rodata 11 060) against
  150 064 for the same image with burst output (about 6.7 KiB more,
  above section 11's 3-5 KiB estimate: the interval entry, the renderer
  and the scan), `.bss` 38 108 against 31 520 (the 6 KiB of rings). The
  first build was 162 796 bytes (12.4 KiB more): the ring zeroing was
  unrolled (128 stores in a row) into the arm, `SysTick` and fw-core's
  `raise`, and `stop()` with its wait was inlined into nine safe-level
  paths; both are now one out-of-line function each.

## On hardware: bench tests 374 to 376 (Sovol Zero, 2026-12-11, K-659)

Run on crankyfrank's main board with the mirrors and the CAN bridge, the
drivers released (bench images), except 376 (a), which used real Y moves.
Results and captures are kept outside the repo
(`bench-results/precise-dma-374-376/`).

* Pulses and slots: STEP high 1 us (988..1012 ns at 4 ns sampling), low
  at least one slot; every STEP and DIR edge on the 1 us grid within one
  or two analyser samples; ring A's requests 100 ns after ring D's in the
  same slot (c_A - c_D = 100 ns as designed; c_E and the absolute offsets
  not measured: X STEP was not on the analyser, no probe).
* DIR setup and hold on a shared port at least 1 us. X's cross-ring rule
  was not measured.
* Counts: the mirrors saw exactly the steps placed, over 180 s and under
  USB and CAN-bridge load. Late 0; moved counted.
* Gate and stops: an idle stall re-arms silently; a stall in a move
  latches `StepGateClosed` with the exact count (0 dropped: the ring is
  never more than ~141 slots ahead, so placed steps play out inside the
  200 us gate), and playback stays stopped until reset; panic, bootloader
  entry and the overrun guard stop playback with STEP low; the board cold
  boots.
* Socket line: 4 306 Z TMC2209 reads during playback, no error.
* **Cost:** fill per tick about 170 CPU cycles per step (three motors,
  steady), plus ~2 900 cycles fixed: `H7_DMA_COST`'s 60 per step is about
  2.8 times low. The advertised 25 steps per tick trips the overrun guard;
  the highest clean pass is 20 (steady) or 21 (reversing) on three motors,
  and decision 7's 3/4-period rule gives about 16. The tick costs ~1.6 us
  more than burst at idle and less above ~11 steps per tick. K-660
  refitted `H7_DMA_COST` to these numbers and reworked the fill
  ("Fill cost rework (K-660)").

## Fill cost rework (K-660)

The bench's fill (finding 374-1) cost about 170 cycles per step and 970
per sample. Every RAM access of the H7 images is to uncached AXI SRAM
(`fw/kiseki-fw-stm32/src/chip/h7.rs`, "Caches"; the stack too), and the
renderer was inlined into fw-core's `step_timed_out`: its per-step loop
reloaded seven loop invariants from the stack and read and wrote the
frontier and three statistics through `self` every step, and its setup
divided by the run-time slot length three times with a panic path for
each. The rework changes the cost only: the same ring words, statistics
and returns on every input.

* **Slot length a constant** (`Renderer<M, P, ST>`): the divisions by it
  are multiplies, with no panic path; nothing in the fill path can reach
  a panic symbol.
* **`place_fast`**, out of line, takes an entry when every slot it
  compares is within 2^20 slots of the present (earliest slot, horizon,
  window end, the motor's last step, the ring's frontier), the steps'
  Q.16 times fit an `i32`, the entry has at most 1023 steps and the STEP
  reset word is the set word with its halves swapped (every real map,
  mirrors included). The loop then works in signed slot numbers counted
  from the ring boundary before the present: no wrapping compares, the
  ring index is the slot itself, the step count, moved and late counts
  share one register, and the frontier, the motor's last step and the
  furthest write are taken from the last step after the loop (placed
  slots rise by at least `MIN_PERIOD`, and none is before the present).
* **`place_steps`**, out of line, is the previous loop for every other
  entry (a cold method builds its arguments, so the motion tick's code
  carries only the fast path's setup), with its statistics, last step
  and frontier folded in locals.
* **Equivalence.** `step_ring_tests.rs` `render_golden_digest` drives six
  pseudo-random runs (fixed seeds; the Zero and Octopus maps, 8 and 10
  device ticks per slot, a slot line wrapping, a map that takes the
  general loop, entries over 1023 steps; reversals, clamps to the
  earliest slot, intervals under the least period, late windows, steps
  beyond the horizon, a motor out of range, stops and re-arms) and pins
  a digest of every ring word after every tick, the statistics, the
  returns, the frontier and the pending scan; the digests were taken with
  the renderer before the rework and hold after it.
* **Code** (Sovol Zero precise-dma bench image,
  `fw/test-configs/full/zero-main-precise-dma-mirror.kdl`, `llvm-objdump`):
  the per-step loop went from 72 instructions with 16 loads (10 of them
  stack reloads) and 6 stores to 32 instructions with 4 loads and 2 stores:
  the two ring read-modify-writes and two argument reloads (`on`,
  `step_q`: the loop needs 14 registers, 13 are free with the frame
  pointer). The motion tick's function lost its three `sdiv` and three
  panic calls (517 instructions, 97 loads, 50 stores before; 457, 86 and
  57 after, plus `place_fast`'s 48; counted statically, not along the
  path a sample takes). Not measured on hardware: hardware test 380
  re-measures the fill and the tick.
* **Cost model refitted** (`H7_DMA_COST`), from the bench of the fill
  before the rework, three motors steady, device ticks of 125 ns
  (50 cycles): the typical tick at 5, 10, 15, 16 and 17 steps per tick
  176, 230, 279, 291 and 302 (8 800 to 15 100 cycles; slope about 173
  cycles per step, 6 230 at none); the fill alone at 5, 10, 15 and 20:
  109, 158, 209 and 261 (169 cycles per step, about 960 per sample); one
  motor at 1000 steps per second 46 (2 300 cycles). Fit: step 175,
  sample 1000 (the entry and the render's setup), moving motor 400 (its
  evaluation), rest of the tick 2000; the model is within 1 % of the
  typical tick at 5 to 17 steps per tick and above it at 16 and 17.
  Under decision 7's 3/4 rule (15 000 cycles) `h7_dma` gives 25, 25, 16,
  10, 6, 4, 2 and 1 for one to eight motors: the Zero 16 (the bench's
  figure), the Octopus with eight motors 1 (its test image still
  builds). The numbers are those of the old fill, used as a conservative
  figure for the reworked one, not a shown upper bound: the per-step
  loop is cheaper, but the per-sample term is not shown to be lower
  (the function has more stores). Hardware test 380 (K-671) measures it
  and refits (upward if it is lower). The simulator's fill timing
  (`SimDmaSpec::H7`) follows the refit: 3.5 us per sample, 0.5 us per
  step. Superseded by "Cost refit after K-665 (K-703)".

## Cost refit after K-665 (K-703)

Hardware test 380 (K-671) measured the reworked fill on the Sovol Zero's
H750 with K-665's stack and motion statics in the DTCM: three motors,
steady and reversing every 20 ms, 5 to 25 steps per tick (a bench image
with `steps-per-tick-limit=25`, K-697), device ticks of 125 ns (50
cycles). Results:
`~/proj/kiseki-docs/bench-results/k671-k679-fill-cost/RESULTS-k671-k679.md`.

| steps per tick | 5 | 10 | 16 | 21 | 25 |
|---|---|---|---|---|---|
| typical tick, steady (device ticks) | 81 | 92 | 108 | 123 | 129 |
| model (`H7_DMA_COST`, 3 motors) | 81.5 | 95 | 111.2 | 124.7 | 135.5 |

* **Measured.** Typical tick 42 to 44 cycles per step per motor and
  about 3 370 cycles at none (1 120 per motor); the fill's maximum 44
  cycles per step and 390 (reversing) to 500 (steady) per motor-sample at
  none; one motor at 1000 steps per second about 1 200 cycles a tick.
* **Fit**: step 45 cycles (measured 42 to 44, rounded up), sample 500
  (the fill maximum's intercept, measured 502), moving motor 300, rest of
  the tick 1000. The model is at or above every measured typical tick at
  three motors. The model is within 1 % of the typical tick at 5 and up
  to 5 % above it at 25 (the curve bends down slightly above 16). Under
  decision 7's 3/4 rule (15 000 cycles) `h7_dma_model` gives 25 for one
  to seven motors and 21 for eight; the Zero's three motors at 25 model
  6 775 cycles, a third of the period.
* **Reversals** bound the limit below the model: see "The reversal
  rule (K-702)".
* **Simulator** (`SimDmaSpec::H7`): 1 us before the first sample, 2 us
  per sample (evaluation 300 + entry and setup 500 cycles), 0.2 us per
  step (45 cycles rounded up).
* **The split is not pinned** (review of K-703): the bench has two
  zero-step figures (one motor ~1 200 cycles = other + motor; three
  motors ~3 366 = other + 3 * (motor + sample)), two equations for three
  unknowns. The fit assumes motor 300, other 1000, sample 500. Splits
  that fit both (sample 500: motor 333, other 867; sample 390: motor 500,
  other 700) give eight motors at none 7 530 to 7 810 cycles against the
  model's 7 400, and at 21 steps per tick 15 100 to 15 400 against 14 960,
  i.e. over decision 7's 3/4 line (15 000) by 100 to 400 cycles; the
  most cautious split (other 700, motor 500, sample 500) would give 17
  to 18 for eight motors. So the Octopus's 21 at eight motors is an
  extrapolation at the line, not shown. Safety is not at stake: the
  maximum tick is about 30 device ticks above the typical (eight motors
  at 21: roughly 300 to 345 of the 400-tick period) and `TickOverrun`
  stays. The user accepted the extrapolation; hwtest 388 (K-710) measures it.
* Not measured: a normal (non-bench) image at 21 driving real motion
  (hardware test 387: the Zero's machine limits reach only about 7 steps
  per tick, so it is a smoke test; the limit itself is covered by the
  tick-bench), and any board but the Zero's H750 (the Octopus's H723
  has never run).

## The reversal rule (K-702)

Hardware test 380's upper sweep reversed three motors every 20 ms at
22, 23 and 24 steps per tick: 50, 100 and 297 steps late (positions
exact); at 25 `StepRingOverflow` (Shutdown). Steady runs were clean to
25. The analysis (K-702,
`bench-results/k671-k679-fill-cost/k702-analysis.md`): a reversal costs
a motor more slots than a step in one direction, and the pulse rule left
none for it.

* **What a reversal costs** (`Renderer::render`): the DIR change at
  least `DIR_HOLD` = `MIN_PERIOD` = 2 slots after the last STEP set, the
  next STEP set at least `DIR_SETUP` = 1 slot after the DIR change, each
  `SKEW` = 3 slots longer when DIR and STEP are on different rings:
  `reversal_gap` = 3 slots on one port, 9 across ports (the Zero's X:
  STEP PE1, DIR PD7), against 2 in one direction. The renderer has no
  queue: a step goes to the later of its ideal slot and the floor, so a
  delay drains only by the tick's slack (`50 - 2n` slots at n steps per
  tick); a reversal every tick that costs more than the slack builds a
  backlog until steps pass the window end (late) and then the horizon
  (lost: `StepRingOverflow`).
* **The rule** (user decision 2026-12-12, amending decision 7): n steps
  and one reversal must fit a tick, `(n - 1) * MIN_PERIOD +
  reversal_gap <= slots per tick`, so `reversal_limit = floor((slots -
  (reversal_gap - MIN_PERIOD)) / MIN_PERIOD)`: on 50 slots **21** with a
  cross-port driven motor, **24** with every DIR on its STEP's port. It
  is derived from the renderer's constants (`MIN_PERIOD`, `SKEW`,
  `DIR_HOLD`, `DIR_SETUP`), not written as numbers; motor count does not
  enter (each motor has its own slot line), only whether any driven
  motor is cross-port. `h7_dma(motors, cross_port)` = the cost model
  (`h7_dma_model`) lowered to it. The build script computes `cross_port`
  from the board's driven motors (`tables::precise_dma_cross_port`), the
  firmware's const assert recomputes it from `board::DMA_PINS`, and a
  normal image's capability must equal the result; bench images
  (`steps-per-tick-limit`, K-697) may still set up to 25. The simulator
  (`firmware_step_limit`) derives it from the board file the same way.
* **Tests** (host, the real renderer): `reversal_gap_is_the_renderers`
  pins the gap against `render`; `zigzag_at_the_reversal_limit_is_never_late`
  reverses every 1, 2 and 3 ticks at 21 cross-port and 24 same-port over
  window fractions and slot phases (and the Zero's three motors at 21):
  every step placed, none late or lost, the lead bounded;
  `zigzag_one_above_the_reversal_limit_overflows`: at 22 and 25, a
  reversal every tick loses steps within 600 ticks. Late 0 at the limit
  is shown on these streams, not proved for every stream.
* **Per board** (every motor of the board driven unless named; the cost
  model gives 25 up to seven motors, 21 for eight):

  | board / config | cross-port motors | limit |
  |---|---|---|
  | Sovol Zero main (`configs/printers/sovol-zero.kdl`, crankyfrank; `zero-main-precise-dma`) | X (STEP PE1, DIR PD7) | 21 (was 16) |
  | Sovol Zero main without X | none | 24 |
  | Octopus V1.1 H723, eight motors (`full/octopus-precise-dma`) | MOTOR2, 3, 5, 7 | 21 (was 1) |
  | Octopus V1.1 H723, MOTOR0, 1, 4, 6 only | none | 24 |
  | Manta M8P V2.0 (no precise-dma config in the repo; the Trident uses burst) | M6 (STEP PG9, DIR PD7) | 21 |
  | Manta M8P V2.0 without M6 | none | 24 |

  Tested in `tables::precise_dma_limit_per_board` (the build's path) and
  kiseki-sim's `firmware_step_limit_per_board`.
* Not changed: the renderer. Making reversals cheaper (a shorter skew
  pad, splitting the shift around a reversal) would raise the rule's
  value and is design work (K-702's analysis, section 5).

## Decisions (user, 2026-12-11: every recommendation accepted)

1. **Pacer and gate timers.** (a) TIM5 paces, TIM8 gates, on both H7
   parts, and TIM8 cannot be a `pwm=` timer in precise-dma images; (b) per
   chip: TIM23 on the H723, TIM5 on the H750. **DECIDED (a):** one code
   path; TIM23 does not exist on the H750 and no repo board uses TIM8.
2. **Gate trip with steps in flight.** (a) Lock-out with the exact
   unplayed count, an idle trip re-arms silently; (b) relocate the steps
   late and continue. **DECIDED (a):** a 4-tick stall with motion in
   flight means the firmware is not keeping time. **Confirmed by the
   user 2026-12-11:** "in flight" means any motor streaming (fw-core's
   motion hint) or steps placed and unplayed, so a gate trip while a
   motor streams is a lock-out that usually reports 0 steps dropped
   ("As built: slice 1").
3. **Gate time G.** (a) 4 motion ticks (200 us); (b) 2 ticks (tighter,
   trips on a caught-up lost tick); (c) 8 ticks. **DECIDED (a):** above
   every legitimate gap, well under the 512 us before any stale word
   could replay.
4. **Slot length.** (a) 1 us; (b) 0.5 us (twice the ring RAM and DMA
   traffic). **DECIDED (a):** 1 us is below the chord error that
   matters with interpolation off, and halves bus load.
5. **Motion tick for precise-dma.** (a) 20 kHz as the H7 burst build;
   (b) 10 kHz. **DECIDED (a):** no housekeeping change and the H7 has the
   CPU.
6. **Socket line during playback.** (a) Allow both, measure in hwtest (c);
   (b) refuse line jobs while playback runs (no StallGuard tuning or
   status reads on Z during motion). **DECIDED (a):** the estimated
   contention is tens of ns against a 0.5 us sample period.
7. **Advertised limit.** (a) 25 steps per tick from the pulse rule, held
   only if the fill cost model allows it, re-derived from slice 3;
   (b) keep the burst estimate (17 on the Zero) until measured.
   **DECIDED (a):** the pulse rule, not the CPU, is the bound on the
   Zero. **Amended (user, 2026-12-12):** the limit is also at most the
   reversal rule's (`step_ring::reversal_limit`: 21 with a driven motor's
   DIR on another port than its STEP, 24 otherwise; "The reversal rule
   (K-702)").
8. **Default.** (a) precise-dma becomes the H7 default once hwtests a-d
   pass; (b) it stays an opt-in build option like precise-interrupt.
   **DECIDED (a):** the switch is made after slice 4's comparison; if (d)
   shows no difference, the CPU and headroom gains still favour it.

Later decisions (user, 2026-12-11, on the slice 2 review's fix round):

9. **After a lock-out.** Playback does not re-arm: the pacer, the gate
   and the streams stay off and STEP low until reset. The silent re-arm
   of an idle gate trip (decision 2) is unchanged, and so is the re-arm
   after a `Shutdown` fault that is not a lock-out. **DECIDED.**
10. **A ring lagging the pacer.** For a motor whose DIR and STEP pins
    are on different rings the renderer keeps the DIR hold and setup
    `SKEW` = 3 slots longer, so a lag the position check cannot see (up
    to 3 slots) never reorders DIR and STEP; a lag of 4 or more is
    caught (`StepStreamStopped`). **DECIDED.**
11. **STEP at a stop.** Every playback stop and every arm waits 1 us
    (one slot) after stopping the streams, then writes every STEP pin
    inactive, so a pulse cut short is still at least 1 us long. This
    covers the playback stops of the motion path (lock-out, gate and
    stream stops, arm). The emergency paths (panic, hard fault,
    bootloader entry, refused tick) stop playback and write the safe
    levels at once, without the wait: a pulse they shorten does not
    matter, because the board is then faulted and must re-home.
    **DECIDED.**
12. **The Sovol Zero's default.** `configs/printers/sovol-zero.kdl` uses
    `precise-dma` on its main board after the bench tests 374 to 376,
    ahead of decision 8's H7-wide switch. **DECIDED** (2026-12-11).
