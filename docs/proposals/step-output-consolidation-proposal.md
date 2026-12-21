# Step outputs consolidated: burst everywhere, precise-ring on every STM32, groups in every output

Status: **design.** The direction is DECIDED by the user (2026-12-20,
`docs/decisions.md` "Firmware and step output"): `burst` on every chip,
`precise-ring` on every STM32 family, `precise-dma` and `precise-pio`
kept, `precise-interrupt` removed, motor groups understood by every
output. Everything else in this document is **PROPOSED**; points still
open are marked **OPEN**. Section 13 lists the decisions the user still
has to take. Lific: design issue K-1230, plan K-PLAN-35; stages S0
K-1231 (hwtest 488), S1 K-1232, S2 K-1223, S2b K-1233, S3 K-1234, S4
K-1235, S5 K-1236, S6 K-1237.

As built, stage 1 (section 5): `precise-interrupt` is removed as the
table "What stays, what goes" lists, with three differences from the
plan: `QUEUE` and `QUIET` go too (only the removed player read them),
`RingTiming::play()` goes (its one use was `Filler::new`'s timing
argument; `Filler::new` takes the motion tick only), and `kiseki-gcode`
`integration/timed.rs` stays as the scenario harness the ring's
end-to-end tests run on.

As built, stage 2 (before hwtest 488, user decision 2026-12-21: the
stages are built on estimates, refitted when measured): `BurstCost` has
`slot_port` and `slot_ports` (`max(slot, slot_ports) + est(slot_port x
(ports - 1))` on two or more ports, `BurstCost::at_ports`) and
`step::F1_BURST_COST` takes every G0 term, 488 not having run, with
`slot_ports` 29 and `slot_port` 3 from K-1223's count (the G0 `slot_port`
10, a line through its `slot` and that count at four ports); the G0's and
F103's one-port refusals and `tables::f1_step_ports` are gone;
`fw/test-configs/sv08-main.kdl` drives all six motors (limit 1) and
`full/sv08-main-port-d.kdl` keeps the three-motor port D image for 488
(limit 24). The simulator keeps its own limit for a G0 board with STEP
on several ports (its mainboard). The limit rule is unchanged
(`BurstCost::advertised`).

As built, stage 2b: the F103's slot loop stores every port by constant
index and times its waits on TIM2's low 16 bits (`StepIo::EVERY_PORT`,
`StepIo::now_short`). `F1_BURST_COST` takes the counts of that loop: a
one-port `slot` of 12 and `slot_port` 2 (no intercept), so a slot costs
12, 15, 17 and 20 device ticks on one to four ports. The section 8 table
below is the plan; as built the SV08's six motors get 2 steps per tick
(not 1; the reversal tick at 1 196 of 1 200), the port D image's three
motors 16 (not 24), the toolheads stay at 25, and stage 3's figures are
at the four-port slot of 20 (not 23).

As built, stage 3 (section 4, burst only): `kiseki-fw-support`
`burst_group` (`BurstGroups`: the group masks, the joined and inversion
masks, `switch`, `fan_out`; `burst_grouping_limits`), `BurstCost`'s
`grouped_*` costs (`s` schedules, `d` driven motors; the old functions
are `s = d`), `cfg(burst_groups)` and `board::BURST_GROUP_LIMITS` from
`build.rs`, the fan-out in `hal.rs`'s `emit_pending`. The per-member
copy is not a cost term (a few cycles per member, inside the margin on
`plan`). The H7 and F4 tables are flat (`BurstModel::Slot`). `cargo fw`
derives `motor-groups` for burst on every STM32
(`firmware_options::carries_motor_groups`); an RP2040's burst and
precise-dma run a group ungrouped (stage 6), and `build.rs` refuses
`motor-groups` with precise-dma. ESTIMATED limits: SV08 main 2 split, 8
with Z joined; the Manta 17 for every grouping. The simulator runs the
firmware's buffer and fan-out (`configs/sim/sovol-sv08-burst-groups.kdl`,
`fw/test-configs/sv08-main-groups.kdl`). Section 9's SV08 burst joined
figure was 4; the built table (stage 2b's `F1_BURST_COST`, four ports,
a slot of 20) gives 8.

As built, stage 4 (section 3, the G0, H7 and F4): `step_event_ring`
has `RingCostTerms` (the old `H7RingCost` shape) and `RingFamily` (cost
terms, motion tick, minimum tracks, run cap, entry overhead, the group
merger's DIR cost and track reset) with `G0_RING`, `H7_RING` and
`F4_RING`; `motor_group::RingChip` is that family with the tracks and
STEP ports; the simulator's `SimTimedSpec` carries the family. The chip
module gives `RING_FAMILY` and `ring_mask_barrier` (DSB and ISB on the
H7 and the F4, nothing on the G0); `precise_ring.rs` keeps only the
H7's DTCM player start. `G0_RING_COST` is `event` 23 + 2 per STEP port
(25 at one, so every G0 limit stands; the per-port 2 an ESTIMATE), and
the G0's one-port refusal is gone. `F4_RING_COST` (ESTIMATES until
hwtest 491) splits section 3's `other` 85 into 26 + 15 per motor (the
G0 burst's per-motor evaluation, scaled), so eight motors are charged
eight evaluations; the limits in section 3's table stand (Octopus F446
four motors 4, eight 1; SV06 ACE main 4 split, 6 with Z joined). F4
priorities: TIM2 at NVIC position 28 (RM0090 Rev 23 Table 62, p. 375;
GD32F4xx User Manual Rev 3.0, p. 162) at level 0. The F4 ring runs from
flash.

As built, stage 5 (section 3, the F103, both densities): `StepIo` has
`SHORT_MASK` and `now_short` (defaults: the whole counter, so the other
families' code is unchanged); the player reads the whole counter once
per entry and every in-run reading through `extend_short` from the
previous one, and waits on the short difference. `RingFamily` gains
`counter_mask` (0xFFFF on the F103) and `ring_events`: the F103's ring
holds 128 events, not 256 (the SV08 main board with its Z group did not
fit its 44 KiB of statics with 256; `ring_holds` checks each image's
lead at its event budget at build time), a ring sized per family where
section 11 left a ring sized per image for later. `chip/f1.rs` gives
the counter hooks (`ring_now`: the cascaded pair; `ring_now_short`:
TIM2's CNT; `ring_compare`: CCR1's 16 bits), `PRIO_SCHEME` (TIM2 at
NVIC position 28, RM0008 Rev 21 Table 63, p. 205, at level 0) and DSB
plus ISB after the stop's mask; the G0, H7 and F4 take theirs from
`chip/mod.rs`. On the F103 the merger is a static of its own
(`precise_ring::MERGER_CELL`): inside `BoardHal` it put the SV08's boot
frame over the 1 536-byte frame budget. `F1_RING_COST` (ESTIMATES
until hwtest 490) splits section 3's `other` 190 as stage 4 did for the
F4: 58 + 33 per motor (the G0's four-motor figure), event 37 + 2 per
port (an instruction count plus 25 %), step 5, step per track 2, push
6, fill 40; with it one motor gets 16 (section 3's table: 17) and the
SV08 main board 2 split, 6 with Z joined (section 9: 5). The Sovol Zero's toolhead does not fit (its link
refuses with the reason); the SV08 toolhead's ring image does (one
motor, 6.5 KiB of stack), and stays on burst in its printer.

As built, stage 6 (section 4, precise-dma, precise-pio and the
RP2040's burst; every stage of this proposal is now built):
`step_ring::GroupPins` (built at join: every member's STEP words per
ring, the DIR words for the leader's two directions, the cross-port skew;
`BadInvert` for a DIR word that would set and reset one pin) and
`Renderer::render_group`, which places the entry once and repeats the
placement into every STEP ring of the group; after each render every
member's track is the group's, so a join or split needs no idle-ring
condition and `pending` stays exact per member. `dma_group::DmaGroups`
reuses `BurstGroups` for the bytes and refusals;
`step_ring::h7_dma_grouped` adds `H7_DMA_GROUP_SAMPLE` (100 cycles, an
ESTIMATE) per joined group: the Octopus H723 gets 21 for every grouping
(the reversal rule binds). precise-pio: `pio_group::FanOut` writes the
leader's words into every member's FIFO (an R word's DIR bit flipped for
a member whose DIR level is the leader's opposite), `Encoder::mirror`
copies the leader's track to each member after every write, and
`Encoder::align` pads the members onto one cursor with step-less runs at
a join (`Busy` when a FIFO lacks room or a sample waits) or at the arm;
`PioCost::grouped_advertised` adds `PIO_MEMBER_COST` (an ESTIMATE, at
most a schedule's evaluation) per member: 25 for every grouping of the
SKR Pico. The host asks a join refused `Busy` again (at most four
requests, 5 ms apart), since precise-pio's `Busy` can outlast the
motion core's idle by a tick. The RP2040's burst takes
`BurstGroups` in `stepper.rs`. The switch runs on core 1 (the motion
intake) on the RP2040, in the motion interrupt on the H7. The simulator
runs precise-dma groups on its DMA model and the RP2040's (both outputs)
burst-shaped with burst's table, which a test pins equal to
precise-pio's.

Read first: `docs/motion.md` ("Step output and the step-rate limit" and
the sections after it), `docs/dev/06-step-output-and-drivers.md`,
`docs/proposals/h7-precise-ring-proposal.md` (sections 3 to 6),
`docs/proposals/motor-groups-proposal.md` (sections 5 and 7),
`fw/README.md` "Sovol SV08 boards".

References: RM0008 Rev 21 (STM32F10x), RM0090 Rev 23 (STM32F4), GD32F4xx
User Manual Rev 3.0, all in `~/proj/kiseki-docs/`. The F103 slot
cost is the count from the SV08 main image's disassembly recorded in
K-1223 (no hardware measurement exists).

## 1. What it is and is not

**Is:**

* One `burst` output for every chip, with a single cost model shape
  (`step::BurstCost`) extended by a per-STEP-port slot term, so the
  STM32F103 builds `burst` on several STEP ports (the Sovol SV08 main
  board's four) and the G0's one-port refusal goes.
* One `precise-ring` implementation for every STM32 family (G0, F103
  low and high density, F4 and its GD32F425 clone, H7). What stays
  per family is a handful of constants and two hooks (section 3).
* Motor groups in every output: one evaluation and one segment per
  joined group everywhere (fw-core already does this); one schedule in
  `burst` and `precise-ring`; in `precise-dma` and `precise-pio`, one
  entry and one render or encode per group, with only the per-pin
  writes repeated (section 4).
* `precise-interrupt` removed (section 5). No reason to keep it was
  found.
* The SV08 main board on six motors, stage by stage (section 8).

**Is not:**

* A wire or evaluator change. The stages change no wire type, except
  not even the exclusive split's error variant (decision 2: not built).
* A change of any default: every image keeps the output it has. Whether
  `precise-ring` should replace `burst` as the default is analysed
  (section 9); `burst` stays the default (decision 1).
* A cost-model refit. Every new term is an ESTIMATE until its hwtest
  runs; every limit of an image that exists today is unchanged (pinned
  by tests in each stage).
* A merger unification. The two precise-ring mergers (`Merger`,
  `GroupMerger`) stay as the motor-groups proposal decided, until the
  measurement it names.
* `precise-dma` on the F103. Its high-density DMA2 reaches the GPIO
  ports (the K-1216 lines use it), so the mechanism could be ported;
  that would be a second precise output on one family, against
  decision 2 of 2026-12-20. Not proposed.

## 2. Today

| output | chips | motion tick | limit model | groups |
|---|---|---|---|---|
| `burst` | G0 (one STEP port), F103 (one STEP port), F4, H7, RP2040 | 10 kHz; H7 20 kHz | `BurstCost` (G0 fitted, RP2040 fitted; the F103 borrows the G0's); `SlotCost` (H7, F4: slot loop only, no motor term) | run ungrouped |
| `precise-interrupt` | G0 | 5 kHz | `step_interval::g0_timed` (entry cost measured) | run ungrouped |
| `precise-ring` | G0 (one STEP port), H7 | G0 5 kHz, H7 10 kHz | `g0_ring` (estimates), `h7_ring` (event and fill fitted) | one schedule per group |
| `precise-dma` | H7 | 20 kHz | `step_ring::h7_dma` | run ungrouped |
| `precise-pio` | RP2040 | 10 kHz | `PioCost` (flat, the cap decides) | run ungrouped |

Two facts drive this proposal:

* **The F103 is held to one STEP port.** `build.rs` sends the F103
  through `step::max_steps_per_tick(h7 = false, ..)`, the G0's rule,
  which refuses more than one port. The SV08 main board (STM32F103VE)
  has STEP on ports E, B, D and C, so its image drives only the three Z
  motors on port D (`fw/test-configs/sv08-main.kdl`).
* **The burst model has no notion of a group.** Its worst tick is the
  reversal catch-up tick, which charges every motor two evaluations, two
  plans and a segment end and start (`2 motor + segment + 2 est(plan)`,
  about 125 device ticks or 15.6 us per motor with the G0's terms). Six
  motors therefore leave about one step per 10 kHz tick. Joined, the
  SV08's four Z motors are one schedule: three schedules instead of six.

## 3. precise-ring on every STM32 family

### What the output needs from a chip

| need | why |
|---|---|
| a compare channel on the device clock's counter | the player arms it `lead` before each event's due tick |
| that timer's interrupt at level 0, above SysTick | the player must preempt the motion tick (`irq_prio::Scheme`) |
| a motion tick period and the evaluation lead of two ticks | the merger works one tick ahead of the pins |
| the player and merger cheap enough for the period | the cost model; from RAM only where flash wait states hurt and RAM allows |
| STEP words per port (W) and a settle after each run of stores | an event writes every STEP port's BSRR; posted stores must reach the pins before the counter read that times the pulse |
| RAM for the ring (256 events of 2 + W words) and the player state | about 3 KiB at W = 1 |

### Per family

| | G0 (built) | H7 (built) | F4, GD32F425 | F103 low density (CB) | F103 high density (RE, VE) |
|---|---|---|---|---|---|
| compare | TIM2, 32-bit, CC1 | TIM2, 32-bit, CC1 | TIM2, 32-bit, CC1 (RM0090 Rev 23 section 18.1, p. 586); the GD32's TIMER1 is 32-bit too (User Manual Rev 3.0, Table 18-1, p. 365) | TIM2, the low 16 bits of the device clock, CC1 16-bit (RM0008 Rev 21 section 15.4.13, p. 419); TIM3 counts the high half | as CB |
| interrupt line | TIM2 | TIM2 | TIM2, position 28 (RM0090 Rev 23 Table 62, p. 375; GD32F4xx User Manual Rev 3.0, p. 162) | TIM2 global, position 28 (RM0008 Rev 21 Table 63, p. 205); status flags rc_w0 (section 15.4.5, pp. 410-411) | as CB |
| timers already taken | TIM4 time driver | TIM3 time driver; TIM5, TIM8 with `precise-dma` | TIM3 time driver; TIM1, TIM8 driver lines | TIM3 tick high half, TIM4 time driver, TIM1 `comm-pin` line | plus TIM6, TIM7 driver lines, TIM5 boot capture |
| new timer needed | none | none | none | none | none |
| motion tick | 5 kHz | 10 kHz | **10 kHz** (decision 4) | **5 kHz** (decision 3) | 5 kHz |
| tick from RAM | yes (default) | refused (I-cache) | no | no (refused on the F1 today; flash at 2 wait states above 48 MHz, RM0008 Rev 21 p. 60) | no |
| settle | none (IOPORT) | ODR read + DSB | ODR read + DSB (`chip/f4.rs` `settle_gpio`) | ODR read + DSB (`chip/f1.rs` `settle_gpio`) | as CB |
| counter read | one load | one load | one load | three APB1 loads (`TickTimer::now_raw`) | as CB |
| STEP ports (W) | 1 today; any up to 5 after stage 4 | up to 5 | up to 5 | up to 5 | up to 5 (SV08: 4) |
| RAM | 144 KiB | DTCM | 128 KiB or more | 20 KiB: tight (below) | 64 KiB |

### One implementation, a small per-family part

`fw/kiseki-fw-stm32/src/precise_ring.rs` already serves the G0 and the
H7 with `cfg(chip_family = "h7")` branches. PROPOSED: every chip
difference moves behind the chip module (`src/chip/*.rs`), and
`precise_ring.rs` has no family `cfg` left except the H7's DTCM player
initialisation.

| item | shared (`precise_ring.rs`, `step_event_ring`) | per family (`chip/*.rs`, a constant block in `step_event_ring`) |
|---|---|---|
| player, merger, ring, stops, discard, statistics | all | none |
| STEP words per port, settle | `Io` over `board::STEP_PORTS` for every family (the G0 gets W = 1 from the same code) | `chip::settle_gpio` (exists on every family) |
| period, timing | `RingTiming` from the period, the run cap and the entry overhead | `RING_PERIOD`, run cap, entry overhead |
| cost model | one `RingCostTerms` shape (today's `H7RingCost`: event + per port, per-motor other), `ring_limit(terms, motors, tracks, ports)` | `G0_RING_COST`, `F1_RING_COST`, `F4_RING_COST`, `H7_RING_COST`; the G0's and H7's chosen so that every existing image's limit is unchanged |
| counter | `StepIo::now` (32-bit) at each player entry | the F103's `now_short`: TIM2's low half for the waits inside one run (below) |
| priorities | the ring scheme (`irq_prio::Scheme`, renamed from `precise_interrupt`) | `PRIO_SCHEME` per chip (exists on every family) |
| placement | none | the H7's DTCM sections (unchanged) |
| motor groups | `GroupMerger`, `motor_group::grouping_limits` keyed by family | none (`motor_group::RingChip` becomes a family key) |

`motion.rs`'s `MOTION_HZ` under the ring becomes one table per family
instead of the G0/H7 pair. The simulator's `SimTimedSpec { h7: bool }`
becomes a family key (section 7).

### The F103's counter

The device clock is TIM2 (low half) cascaded into TIM3; a full read is
three APB1 loads and a retry rule (`chip/f1.rs` `TickTimer::now_raw`).
The player reads the counter about five times per event. PROPOSED:

* **At each entry** the player takes one full 32-bit read, as today.
* **Inside a run** (the high time, the low time, the wait for the next
  event's due tick when it is within `near`, 2 us) it waits on TIM2's
  low 16 bits alone, as differences from a low half read after the
  store. A run is at most a few tens of microseconds, so the difference
  never wraps (the low half wraps every 8.19 ms).
* **The compare** is CC1 of TIM2 with the low 16 bits of the armed tick.
  The player arms only events less than three motion ticks ahead (at
  most 600 us at 5 kHz), so the compare cannot match a wrap early.
  A match on a stale value would only enter the player, which finds
  nothing due and re-arms (today's rule for a spurious entry).

The same one-load wait is proposed for the F103's burst emitter (stage
2b); K-1223's count puts the three-load read at about 40 % of a slot.

### Cost models (ESTIMATES)

The F103 runs code from flash at two wait states with a prefetch
buffer and reads its counter over APB1; the M3 at 72 MHz does about
as much per cycle as the G0's M0+ from RAM at 64 MHz, or somewhat more.
`F1_RING_COST` takes the G0's terms (`step` 5, `step_track` 2, `push` 6,
`fill` 40, `other` 190) and a larger event: 36 + 2 per STEP port (44 at
four ports, against the G0's 25 at one), from the three-load reads at
each entry and the APB2 stores. With the one-load waits, 26 + 2 per
port. `F4_RING_COST` scales the G0's terms by the clock (144 MHz, an
M4): `event` 15 + 2 per port, `step` 3, `step_track` 1, `push` 3,
`fill` 18, `other` 85. Each is checked by a tick-bench run (section 10).

Limits from these terms (a replica of `RingLimits::derive`; steps per
motor per tick, every motor moving):

| board, output | schedules (tracks), STEP ports | tick | limit | per motor |
|---|---|---|---|---|
| SV08 main, joined (X, Y, Z group) | 3 (4 counted), 4 | 5 kHz | 5 | 25 000 steps/s |
| SV08 main, every motor its own schedule | 6, 4 | 5 kHz | 2 | 10 000 steps/s |
| SV08 main, joined, one-load waits | 3, 4 | 5 kHz | 6 | 30 000 steps/s |
| an F103CB toolhead, one motor, one port | 1, 1 | 5 kHz | 17 | 85 000 steps/s |
| Octopus F446, four motors, four ports | 4, 4 | 10 kHz | 4 | 40 000 steps/s |
| Octopus F446, eight motors | 8, 4 | 10 kHz | 1 | 10 000 steps/s |
| SV06 ACE main (GD32F425), X, Y, Z group of two | 3, 2 | 10 kHz | 6 | 60 000 steps/s |

At 10 kHz the same terms give the SV08 joined 2 steps per tick (20 000
steps/s, below the 25 000 at 5 kHz) and six schedules none: the build
would refuse the board ungrouped (decision 3).

### The F103CB: does it fit?

The ring adds code and RAM. Measured on the current images (flash =
vector table + text + rodata + data; RAM = data + bss; `arm-none-eabi-size
-A`, built from `main` at this proposal's base):

| image | flash | RAM (static) |
|---|---|---|
| `full/ebb36` (G0, burst) | 89 356 | 18 708 |
| `full/ebb36-precise-ring` | 93 048 (+3 692) | 24 336 (+5 628) |
| `skr` (G0, burst) | 136 840 | 34 920 |
| `skr-precise-ring` | 142 324 (+5 484) | 41 200 (+6 280) |
| `zero-toolhead-eddy-lis2dw` (F103CB) | 112 748 of the 113 049 window | 15 076 |
| `sv08-toolhead` (F103CB) | 89 888 | 12 052 |
| `full/zero-toolhead` (F103CB) | 83 984 | 13 536 |
| `f1-usb` (F103CB fixture) | 64 676 | 7 904 |

The F103CB has 20 KiB of RAM and keeps its stack below the statics
with a floor of 5 KiB (`build.rs` `STACK_MIN_BYTES`). With the EBB36's
deltas as the estimate (+3.7 KiB flash, +5.6 KiB RAM):

* `zero-toolhead-eddy-lis2dw` fits neither: about 300 bytes of flash and
  about 300 bytes of RAM above the stack floor are left.
* `sv08-toolhead` fits in flash and not in RAM: its stack would fall to
  about 2.8 KiB.
* A CB image with less than about 9 KiB of statics fits (the `f1-usb`
  fixture with a motor added).

So the CB builds `precise-ring` (the code is the family's), the link's
existing checks refuse an image that does not fit, and the toolhead
images keep `burst`. A smaller ring would help (a one-motor image needs
about 128 events by the bound `(LEAD_TICKS + 2) x (event budget +
COARSE_SLACK + 2 x schedules)`), but the 2.5 KiB of merger, player and
statistics besides the ring still leave `sv08-toolhead` near the floor.
PROPOSED: the ring stays 256 events in this proposal; sizing it per
image is a later issue if a CB image needs it (decision 7).

## 4. Motor groups in every output

### What "one schedule" and "no duplicated work" mean

fw-core already evaluates a joined group once and hands its sample to the
output under the leader's index (motor-groups proposal section 7: no
fan-out path in fw-core). What an output does with that sample:

| output | joined group | shared per group | per member |
|---|---|---|---|
| `burst` | one schedule | evaluation, segment end and start, the count in `StepBuffer` | its STEP bit in the slot words, its DIR store |
| `precise-ring` | one schedule (built) | evaluation, entry, merger track, events | its STEP bit in each event's port word, its DIR event per DIR port |
| `precise-dma` | one render per group | evaluation, entry, the slot positions | the words written into its port's ring (one OR per member on the leader's port; one more ring write per other port) |
| `precise-pio` | one encode per group | evaluation, entry, run words | the FIFO writes into its own state machine (DIR polarity flipped for an inverted member) |

The per-member column is the part that cannot be shared: a pin write
per port, or a state machine per motor (a PIO machine drives a
contiguous pin range, and no RP2040 board here has a group's pins
adjacent).

### burst: a fan-out at the flush

PROPOSED: `BoardHal::step` buffers the leader's count as today; at
`flush_steps`, before `emit`, each joined member's buffer slot gets the
leader's count, sign flipped for an inverted member. `emit` and the slot
loop are unchanged: members share the leader's count, so they add no run
of slots, and their bits ride in the same port words. A member's DIR
store follows from its own count's sign. The schedule table is a
build-time mask per group plus the invert mask of the join, so a join
or split rewrites two bytes. The group code is compiled only into images
whose config has a group (decision 6).

**Cost model with schedules.** `BurstCost` gains `s` (schedules) beside
`d` (driven motors): `motor` and `segment` are per schedule, `plan` per
driven motor, runs at most `min(s, n)`. Typical tick: `other + s motor +
emit + n slot(ports) + est(d plan + (r - 1) run + dir)`. The reversal
catch-up tick: `other + 2 s motor + s segment + 2 emit_cost`. The slot
term becomes `slot + slot_port x (ports - 1)` so that one function
serves every port count (the G0's one-port figure is unchanged).

**Limits per grouping**, as in the precise-ring group images: a
build-time table `LIMITS[1 << G]`, the reply to every join and split,
`Capabilities::max_steps_per_tick = LIMITS[0]` (boot: every group
split), the `Late` check against the grouping in force. The host side
(the limit in force per device, the joined limit for the config check,
Z tilt moves capped at the split limit) is built and output-blind.

**H7 and F4 burst.** Their `SlotCost` has no motor term, so a group
changes nothing in their limit (bigfoot stays at 17 per 50 us). They get
the fan-out and the halved evaluation, which only widens the margin. A
move of the H7 and F4 onto `BurstCost` is a later issue, after their
slot loops are measured.

### Which schedules move together (decision 2)

The limit of a grouping assumes every schedule moves at the limit. On
the SV08 the host splits Z only for Z tilt corrections, with X and Y
idle; a limit that knew this would count four schedules instead of six.

It can, with one condition: the device must not accept steps outside the
assumed set, because the limit is checked per sample and the cost is a
property of the whole tick. The design that would do it, not built:

* An **exclusive split**: a split of a joined group (not the boot state)
  makes the device accept streams only for that group's members until
  the group is joined again. An enqueue for any other motor is refused
  with a new `EnqueueError` variant (a wire change: new `SCHEMA_HASH`).
* The limit table gains the exclusive entries: the split group's members
  as schedules, nothing else moving.
* Safety: every tick the device runs contains only accepted samples, so
  the modelled tick bounds it; a model error is caught as today by
  `Late` (three overrunning ticks in a row) and the overrun guard's
  lock-out.

What it buys on the SV08 (burst, slot 37): the split limit rises from 1
to 3 steps per tick. Z needs little (Z tilt corrections are short and
slow), and the joined limit, which prints use, is unchanged. **It is
not built** (decision 2): it adds a refusal
path, a wire change and limit entries for a gain no current machine
needs.

## 5. Removing precise-interrupt

### Is there a reason to keep it?

None was found. What was weighed:

| argument for keeping | finding |
|---|---|
| it is the only G0 precise output measured on hardware (hwtests 172, 173) | the ring's G0 costs take its measured `fill` and `other` as copied constants; nothing else depends on it |
| it needs less RAM than the ring (SKR 37 908 against 41 200 bytes static) | only on the G0, which has 144 KiB; it was never ported to the F103 |
| hwtest 390 uses it as a comparison arm and checks its stop latch first | `burst` serves as the comparison; the stop latch is the ring's own and is checked on the ring image |
| its limit is measured | measured lower than the ring's estimate: SKR 2 steps per 5 kHz tick against 5, one motor 11 against 26 |
| a user config may use it | none in the repository; a user's config gets a clear refusal and a `breaking:` line |

### What stays, what goes

| stays (shared with the ring and `precise-dma`, `precise-pio`) | goes |
|---|---|
| `step_interval`: `Chord`, `Recip`, `recip_change`, `Entry`, `Filler`, `MotorBits`, `StepIo` (timed), `PlayTiming`, statistics types, `EventIrqStop`, `LEAD_TICKS`, `MAX_MOTORS` | `step_interval`: `Queues`, `Player`, `Arm`, `IntervalCost`, `Limits`, `G0_COST`, `g0_timed`, `QUEUE`, `QUIET`, `RingTiming::play()` (`Filler::new` takes the tick only) |
| `G0_TIMED_PERIOD` (the G0 ring's 5 kHz), renamed `G0_RING_PERIOD` | `fw/kiseki-fw-stm32/src/step_events.rs` and its `unsafe` register row |
| `cfg(step_event_irq)` merged into `cfg(step_precise_ring)`; the `step_irq` alias goes | `cfg(step_precise_interrupt)`, `RAMTEXT_TIMED`, `check-tick-code.sh`'s timed bounds |
| the timing page's `precise_interrupt` flag (the ring sets it): kept with its name, no wire change | `irq_prio::Scheme::precise_interrupt` renamed (the ring's scheme) |
| `fw/step-time-bench`'s fill scenarios | its handler scenarios |
| the `bench-precise-interrupt` feature's lean counters, renamed `bench-step-events` | `SimStepOutput::PreciseInterrupt`, `timed.rs`'s interval backend |
| `kiseki-gcode` `integration/timed.rs`, as the scenario harness of `precise_ring.rs` and `precise_ring_h7.rs` (its precise-interrupt cases run on the ring there) | |
| | test configs `skr-precise-interrupt.kdl`, `full/skr-precise-interrupt-mirror.kdl`, `full/skr-bench-precise-interrupt-mirror.kdl` and their `check-fw-config.sh` lines |
| | K-829 (its deviation question) closed as won't do |

`step-output "precise-interrupt"` is then refused by `kiseki-config`
and `build.rs` with "removed; use `precise-ring` (or `burst`)". The
stage's commit carries:

```
breaking: step-output "precise-interrupt" is removed; set step-output "precise-ring" or "burst" and rebuild the image
breaking: the firmware feature bench-precise-interrupt is renamed bench-step-events; use the new name in bench builds
```

## 6. Faults, stops, host loss, restart

Nothing changes in the rules of `docs/motion.md`; the new cases:

| condition | behaviour |
|---|---|
| ordinary stop (halt, triggered stop, host stop or loss) | `burst`: the tick's steps are already on the pins, every member's with the leader's; ring on the F103: the ring plays out (lead plus current tick, at most about 600 us at 5 kHz); on the F4 about 300 us at 10 kHz |
| lock-out, `Shutdown` | ring: `discard` under PRIMASK on every family, as built; DIR unknown afterwards, every schedule writes DIR first |
| terminal paths (panic, HardFault, guard trip, stall supervisor, bootloader entry) | `precise_ring::stop` before the STEP pins are forced, on every family (F1 and F4: the NVIC mask plus a DSB, as the H7) |
| F103 player held off for a long time | the entry read is a full 32-bit read, so a late entry is judged correctly however late; only waits inside a run use the low half |
| a join or split | only with every motor idle (built); `burst` rewrites its fan-out mask, nothing is in flight between ticks |
| host restart, device running | bring-up splits every group before reading positions (built); unchanged for `burst` group images |
| device reboot | split, positions 0, unhomed |

## 7. Testing on the simulator (virtual time)

| stage | tests |
|---|---|
| 1 | `precise-interrupt` refused by `kiseki-config` (text pinned) and `build.rs` (a refusal config); every remaining `step_interval` test passes; `kiseki-sim` builds without the interval backend; Miri filter updated |
| 2 | `BurstCost` with `slot_port`: every existing limit unchanged (G0 one port, RP2040); F103 limits pinned per board (SV08 main six motors, port D three, the toolheads); the multi-port slot loop property-tested on a test `StepIo` with four ports (counts, high, low, DIR setup per port) |
| 3 | burst fan-out: joined members get the leader's count and the inverted member the opposite DIR on the pins; a member's DIR change waits the setup; join and split between ticks; the grouping table pinned (SV08 shape: 1 split, the joined limit); `kiseki-sim` runs grouped `burst`, a six-motor F103 sim config with a Z group of four homes, prints and runs `Z_TILT_ADJUST` bit-exact; the burst images without groups compare identical (`scripts/compare-images.sh --allow-defmt-ids`) |
| 4 | the shared `precise_ring.rs`: the G0 and H7 images compare identical or differ only where the family table moved code (the stage says which); `F4_RING_COST` limits pinned; `SimTimedSpec` per family; an F4 ring end-to-end test (Octopus F446 config) |
| 5 | the F103 player's short waits on a 16-bit test counter that wraps inside a run and between runs; compare arming never more than three ticks ahead (property test); `F1_RING_COST` limits pinned; SV08 sim config on the ring joined and split |
| 6 | `precise-dma` and `precise-pio` with groups: every member's pins against the leader's on the simulated outputs; limits unchanged |

## 8. The SV08 main board to six motors

Need, for reference: the SV08 is a CoreXY with four Z motors. Its
steps per millimetre are not known here (the owner's config has not
been read); at 80 steps/mm on X and Y, 500 mm/s along an axis is 4
steps per 10 kHz tick per belt motor, 5.7 on the diagonal.

| stage | image | burst limit per 10 kHz tick (ESTIMATE unless measured) |
|---|---|---|
| 0, now (K-1216) | Z1, Z2, Z4 on port D, X, Y, Z3 unused | 24 (the G0's model at three motors; unmeasured on the F103) |
| 0, hwtest 488 | the same image, bench build: tick-bench sweep | measures `other`, `motor`, `emit` and the one-port slot on the F103 |
| 2 (K-1223) | all six motors, burst on four ports, every motor its own schedule | 1 (slot 37, K-1223's count; 1 also at slot 49, 2 at 18) |
| 2b | one-load waits and GPIO bases in registers in the F103 slot loop | 1 (six schedules stay the bound) |
| 3 | burst groups: X, Y and the Z group joined | 4 at slot 37, 7 at slot 23 (after 2b), 9 at slot 18; split (Z tilt) 1 |
| (decision 2) | exclusive split | split 3 at slot 37 |
| 5 | `precise-ring` on the F103 (5 kHz), joined | 5 per 5 kHz tick (25 000 steps/s); `burst` stays the SV08's output |

With these estimates the SV08 needs stages 2, 2b and 3 to print at
about 500 mm/s on `burst`; stage 2 alone brings the whole board up
(drivers, homing, slow moves) and unblocks hwtest 486 (K-1225, the six
driver lines).

## 9. Can precise-ring replace burst as the default? (decision 1)

By today's models, on every family the ring's limit is well below
`burst`'s:

| machine (device) | `burst` | `precise-ring` | need |
|---|---|---|---|
| Ender 3 (SKR, G0, four motors) | 12 per 10 kHz tick, 120 000 steps/s | 5 per 5 kHz tick, 25 000 steps/s (estimate) | about 24 000 steps/s at 300 mm/s and 80 steps/mm |
| EBB36 (one motor) | 25, 250 000 | 26 per 5 kHz, 130 000 (estimate) | an extruder: small |
| Sovol Zero main (H750, three motors) | 17 per 20 kHz, 340 000 (estimate) | 14 per 10 kHz, 140 000 (event and fill fitted) | 113 000 on the diagonal at 250 mm/s |
| Trident main (Manta, H723) | 17 per 20 kHz, 340 000 (estimate) | 13 per 10 kHz joined, 130 000 (estimate) | 68 000 on the belts |
| SV08 main (F103VE) | 4 joined, 40 000 (estimate, stage 3) | 5 per 5 kHz joined, 25 000 (estimate) | about 40 000 to 57 000 |
| Octopus F446 (four motors) | 25, 250 000 (estimate) | 4 per 10 kHz, 40 000 (estimate) | |

The ring gives each step its own time within the tick (no jitter of up
to one tick) at a fraction of the throughput, a longer play-out after a
stop (the two-tick lead) and, at its slower tick, a slower housekeeping
rotation. What would have to be measured before it could become the
default on a family:

1. Its tick-bench on that family (hwtests 390 and 394 for the G0 and
   the H7; new ones for the F103 and the F4) and the refit of its cost
   terms.
2. Its limit against each target printer's need with a margin of at
   least 1.25, at the printer's real steps per millimetre.
3. Its limit and coarsening sweep (391, 395) and the play-out and
   trigger travel after a stop (homing repeatability).
4. A print against `burst` on that printer (392, 396): surface,
   dimensions, motor noise.
5. Player lateness under USB and CAN load (the PRIMASK sections).
6. Heater PWM and sensor intervals at the slower housekeeping rate.

None of these has run on the G0 or the F-series; on the H7 only part of
394. `burst` stays the default; the question is asked again per family
once its items 1 to 4 have run (decision 1).

## 10. Costs

| cost | figure |
|---|---|
| flash, `precise-interrupt` removed | about 5 to 6 KiB less source in `fw-support` and `fw-stm32`; no shipped image changes (none uses it) |
| flash, burst on several ports (F103) | the multi-port slot loop is already compiled for the H7 and F4: about 0.3 KiB on F103 images with more than one STEP port (ESTIMATE) |
| flash and RAM, burst groups | the fan-out and the limit table: under 0.5 KiB flash, about 30 bytes RAM per image with groups (ESTIMATE); 0 on images without a group |
| flash and RAM, ring on the F103 and F4 | as the G0: about +3.7 to +5.5 KiB flash, +5.6 to +6.3 KiB RAM (measured on the EBB36 and the SKR above) |
| CPU, burst joined | per joined member and tick: `motor` 33 device ticks (measured on the G0), per reversal `segment` 37 (derived) |
| wire | none |
| gate time | about 6 more images in `check-fw` (below), 3 fewer |
| maintenance | 4 step-output mechanisms instead of 5; one ring code path for every STM32; one burst cost shape for G0, F103, RP2040 |

### Test and maintenance matrix

Before (images in `fw/test-configs/`, normal set + `full/`):

| output | G0 | F103 | F4 | H7 | RP2040 |
|---|---|---|---|---|---|
| `burst` | yes, one port | yes, one port | yes | yes | yes |
| `precise-interrupt` | 1 + 2 | - | - | - | - |
| `precise-ring` | 2 + 2 (one port) | - | - | 2 + 4 | - |
| `precise-dma` | - | - | - | 1 + 3 | - |
| `precise-pio` | - | - | - | - | 2 + 4 |
| groups | ring only | - | - | ring only | - |

After:

| output | G0 | F103 | F4 | H7 | RP2040 |
|---|---|---|---|---|---|
| `burst` | yes, any ports; groups (1 new full image) | yes, any ports; groups (`sv08-main` six motors, normal) | yes; groups (SV06 ACE main, full) | yes; groups (a Manta image, full) | yes; groups (no board needs them: host tests only) |
| `precise-ring` | as before, W generic | `sv08-main-precise-ring` (normal), CB fixture (full) | `octopus-f446-precise-ring` (normal), GD32F425 (full) | as before | - |
| `precise-dma` | - | - | - | as before; groups (Octopus groups, full) | - |
| `precise-pio` | - | - | - | - | as before |

Hardware measurements each stage needs (hwtest numbers from 488; only
488 is filed now, the stage that needs the others files them):

| hwtest | stage | board | what |
|---|---|---|---|
| 488 | 0 | SV08 main, three-motor port D image | tick-bench sweep (bench build, `steps-per-tick-limit 25`): `other`, `motor`, `emit`, one-port `slot` on the F103; the toolheads' F103 rule is checked from the same fit |
| 489 | 2, 2b, 3 | SV08 main, six motors | the four-port slot before and after 2b; the joined reversal tick; groups joined and split on the pins (analyser) |
| 490 | 5 | SV08 main | ring tick-bench: player event and fill on the F103, refit `F1_RING_COST` |
| 491 | 4 | an F4 board (Octopus F446 or the SV06 ACE main) | ring tick-bench, refit `F4_RING_COST` |
| 390 to 392, 394 to 396 | - | SKR, Sovol Zero | as filed (the G0 and H7 ring); 390's comparison arm becomes `burst` |

## 11. Staged build plan

Each stage is one landable change with its own review. "fw" and
"fw-full" are gate words.

| stage | content | crates | size | checks | hwtest |
|---|---|---|---|---|---|
| 0 | measure the F103 burst tick on the SV08 main three-motor image (K-1216's) | none (bench) | 1 session | - | 488 |
| 1 | remove `precise-interrupt` (section 5) | `kiseki-fw-support`, `fw/kiseki-fw-stm32`, `kiseki-config`, `kiseki-fwbuild`, `kiseki-sim`, `kiseki-machine` (sim), `kiseki-gcode` tests, `kiseki-device` (bench text), `fw/step-time-bench`, docs | M (mostly deletion, about -3 000 lines) | host, fw, fw-full, Miri | none |
| 2 (K-1223) | `BurstCost` with `slot_port`, `F1_BURST_COST` from hwtest 488, the G0's and F103's port refusals lifted, the SV08 main's six-motor image | `kiseki-fw-support` (`step.rs`), `build.rs`, `kiseki-sim`, test configs, `check-fw-config.sh` | S-M | host, fw, fw-full | 489 (part) |
| 2b | the F103 slot loop: one-load waits, GPIO bases in registers | `kiseki-fw-support` (`step.rs`, `StepIo`), `chip/f1.rs` | S | host, fw | 489 |
| 3 | burst motor groups: fan-out, `BurstCost` with schedules, the limit table, `cargo fw` deriving `motor-groups` for burst devices | `kiseki-fw-support` (`step.rs`, `motor_group.rs`), `hal.rs`, `build.rs`, `kiseki-fwbuild`, `kiseki-config` (the `check` note), `kiseki-sim`, docs | M | host, fw, fw-full; safety-critical review and delta review | 489 |
| 4 | precise-ring made chip-neutral and ported to the F4 and GD32F425 | `precise_ring.rs`, `chip/{g0,h7,f4}.rs`, `motion.rs`, `step_event_ring.rs`, `motor_group.rs`, `build.rs`, `kiseki-config`, `kiseki-fwbuild`, `kiseki-sim` | M | host, fw, fw-full, Miri; safety-critical review and delta review | 491 |
| 5 | precise-ring on the F103 (both densities): 16-bit compare, short waits, priorities, `F1_RING_COST` | `chip/f1.rs`, `precise_ring.rs`, `step_event_ring.rs`, `build.rs`, test configs | M | as 4 | 490 |
| 6 | groups in `precise-dma` and `precise-pio`: one entry and render or encode per group | `step_ring.rs`, `precise_dma.rs`, `pio_run.rs`, `fw/kiseki-fw-rp`, `kiseki-sim` | M | host, fw, fw-full, Miri; safety-critical review | none new (the H7 and RP2040 hwtests of a group image, when one exists) |

Stage 1 is independent of the others and goes first: it removes the
`cfg(step_event_irq)` split that stages 4 and 5 would otherwise carry.
Stage 3 changes the build hash of every burst image whose config has a
group (the main boards of `trident-manta-ebb36.kdl`, bigfoot and
`sovol-sv06-ace.kdl`), so its commit carries:

```
breaking: burst images whose printer config has a multi-motor kinematics role now carry motor groups (a new build hash); rebuild and reflash those devices
```

Later, not planned here: the H7 and F4 burst onto `BurstCost`; a ring
sized per image; the exclusive split (decision 2); the merger
unification of the motor-groups proposal.

**What becomes of K-1223.** It is retitled as stage 2 ("F103 and G0:
burst on several STEP ports with an F103 cost model from hwtest 488")
and keeps its comments (the slot count). It is blocked by hwtest 488
and still blocks hwtest 486 (K-1225).

## 12. Where older text disagrees

* `docs/proposals/motor-groups-proposal.md` section 1 ("precise-ring
  only ... carries groups in the first build") and section 7 "The other
  outputs": superseded by decision 5 of 2026-12-20; section 4 here
  replaces that table. A pointer is added there.
* `docs/proposals/h7-precise-ring-proposal.md` section 1 "Is not:
  `precise-interrupt` on the H7 (stays G0 only)" and section 10 (the
  F103 toolhead keeps burst): `precise-interrupt` is removed; the F103
  gets the ring, though its toolhead images keep burst. A pointer is
  added there.
* `docs/decisions.md` "Step outputs" (`precise-interrupt` experimental)
  and "Motor groups" ("Only precise-ring carries groups at first"):
  the 2026-12-20 entry records what changed; pointers are added on the
  old lines.
* `docs/dev/06-step-output-and-drivers.md` "Four step outputs" omits
  `precise-pio`; its table is rewritten when stage 1 lands.

## 13. Decisions

All seven decided by the user on 2026-12-20, each as recommended.

1. **precise-ring as the default.** (a) `burst` stays the default; ask
   again per family after its tick-bench, limit sweep and print
   comparison have run (section 9). (b) Switch a family as soon as its
   hwtests pass, without asking again. (c) Never: `burst` is the
   default for good. **Decided: (a)**, because by every current
   model the ring's limit is 1.6 to 6 times below `burst`'s, and none of
   the deciding measurements exists for the G0 or the F-series.
2. **Credit for idle schedules during a split.** (a) No credit: a
   split grouping's limit assumes every schedule moves. (b) An
   exclusive split enforced by the device (other motors' streams
   refused, a new error variant) with limits that count only the split
   members. (c) A host promise only. **Decided: (a)**, because on
   the SV08 it raises only the Z tilt limit (1 to 3) where Z needs
   little, and (b) adds a refusal path and a wire change; (c) is
   rejected because the limit would no longer bound every accepted tick.
3. **F103 precise-ring motion tick.** (a) 5 kHz, the G0's. (b) 10 kHz.
   **Decided: (a)**, because at 10 kHz the SV08 joined gets 20 000
   steps/s against 25 000 and cannot build with its six motors split
   (estimates); the main board and its toolhead then run different
   ticks, which is allowed.
4. **F4 precise-ring motion tick.** (a) 10 kHz, the H7's. (b) 5 kHz.
   **Decided: (a)**, because the M4 at 144 MHz keeps four motors at
   4 steps per tick there and 10 kHz keeps the shorter play-out after a
   stop.
5. **Group code in images.** (a) Compiled only into images whose config
   has a group, for every output. (b) In every image. **Decided: (a)**, because the F103CB toolheads have about 300 bytes of flash
   left and no group, and the byte-identity check of images without
   groups stays possible.
6. **Order: burst groups before the ring ports.** (a) Stages 2, 2b, 3
   (the SV08 on burst) before 4 and 5. (b) The ring ports first.
   **Decided: (a)**, because the SV08 prints on `burst` in every
   estimate and the ring ports serve no printer yet.
7. **precise-ring on the F103CB.** (a) Built for the family, gate-tested
   on a fixture image; the toolhead images keep `burst` and a ring
   image that does not fit is refused by the existing size checks.
   (b) Also shrink the ring and the statistics so that `sv08-toolhead`
   fits. **Decided: (a)**, because an extruder gains little from
   the ring and (b) needs a per-image ring size and a RAM pass for no
   current printer.
