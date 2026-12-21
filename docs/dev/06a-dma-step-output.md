# 6a. DMA step output on the STM32H7

`firmware { step-output "precise-dma"; }` places every step at its own
microsecond inside the motion tick, instead of in a burst at the tick's
start. The CPU never touches a STEP or DIR pin at step time. It writes
the pin changes into RAM ahead of time, and a timer-paced DMA copies them
to the GPIO ports. This chapter explains how that works, what the motion
tick does each time it runs, and what stops the motors when something
goes wrong. Read [chapter 6](06-step-output-and-drivers.md) first, and
"One motion tick" in
[chapter 5](05-firmware-architecture.md#one-motion-tick).

The option is built for the STM32H7 (H723, H743, H750). The build
refuses it elsewhere; on the STM32G0 the DMA cannot reach the GPIO ports (RM0444
Rev 6 pp. 58-59). It has run only on the Sovol Zero's main board, an
H750. Per-board notes and image sizes are in "Precise-dma step output" in
[`fw/README.md`](../../fw/README.md).

| what | where |
|---|---|
| chip setup, arming, the per-tick checks, stops (H7 only) | [`fw/kiseki-fw-stm32/src/precise_dma.rs`](../../fw/kiseki-fw-stm32/src/precise_dma.rs): `take`, `arm_hw`, `stop`, `halt`, `DmaOut` |
| rendering steps into the rings, the exact count of steps not played, the decoder, the limits (no hardware) | [`fw/kiseki-fw-support/src/step_ring.rs`](../../fw/kiseki-fw-support/src/step_ring.rs): `Renderer`, `ring_offset`, `arm_tick`, `Decoder`, `h7_dma`, `reversal_limit` |
| a sample's steps as a first time and an interval | [`fw/kiseki-fw-support/src/step_interval.rs`](../../fw/kiseki-fw-support/src/step_interval.rs): `Filler::entry`, `Entry` |
| the build option, the ring ports and the pin words | `fw/kiseki-fw-stm32/build.rs`; `tables::precise_dma` and `tables::precise_dma_cross_port`, which write `board::DMA_RING_PORTS` and `board::DMA_PINS` |
| the simulator's version | [`crates/kiseki-sim/src/precise_dma.rs`](../../crates/kiseki-sim/src/precise_dma.rs) (`SimStepOutput::PreciseDma`) |

## The idea

Every GPIO port that carries a STEP or DIR pin of a driven motor gets a
*ring*: 512 words of 32 bits in RAM. A timer ticks every microsecond.
At each of its ticks, a DMA stream per ring copies that ring's next word
into its port's BSRR register. A word therefore says what that port's
pins do in that microsecond.

The motion tick runs at 20 kHz, every 50 µs, so one tick spans 50 words.
Each tick writes the coming steps into the rings, a few words ahead of
where the DMA is reading, and clears the words the DMA has already
played. A second timer is a dead-man gate: if the motion tick stops
coming, the gate stops the pacing timer, and with it every DMA transfer.

```mermaid
flowchart LR
    T["motion tick (20 kHz)<br/>render steps into the rings"]:::device --> R["rings in AXI SRAM<br/>512 BSRR words per port"]:::device
    P["TIM5: one request per ring per 1 µs slot"]:::device --> D["DMA1 streams 0..4"]:::device
    R --> D
    D --> G["GPIOx->BSRR<br/>STEP and DIR pins"]:::device
    T -- "TIM8 CNT = 0 every tick" --> W["TIM8: 200 µs dead-man gate"]:::device
    W -- "TRGO gates TIM5" --> P
```

## Slots and words

**A slot is a unit of time**, not a place in memory. Slot `N` is the
`N`th microsecond since playback was armed, and it plays word `N mod 512`
of every ring at once. One timer paces every ring, so slot numbers are a
single time line for all ports. A motor whose DIR pin is on one port and
whose STEP pin is on another, like the Sovol Zero's X (STEP PE1, DIR
PD7), is placed on that same line.

**A word is a raw BSRR value at a fixed address.** The rings are a
static, `precise_dma::RINGS: [Ring; P]` with `Ring = [AtomicU32; 512]`,
in the AXI SRAM. Slot `N` of ring `k` is the word at
`&RINGS[k][N % 512]`. The DMA stream of ring `k` has the ring's base
address in M0AR and its port's `&GPIOx->BSRR` in PAR, and walks the 512
words in a circle.

Writing BSRR sets the pins whose bits 0..15 are 1 and resets the pins
whose bits 16..31 are 1. A 0 bit leaves its pin alone, so a zero word
changes nothing, and most words are zero. A STEP pulse is two words and a
DIR change is one:

```text
slot:      s          s+1        ...   d
ring E:    1 << 1     1 << 17                 X STEP (PE1): set in s, reset in s+1, 1 µs high
ring D:                                1 << 7 X DIR (PD7): written only when it changes
```

`MotorPins::new` works out each motor's four words at compile time:
`step_on`, `step_off`, `dir_fwd` and `dir_rev`, with an active-low STEP
and an inverted DIR already folded in. Analyser mirror pins
(`stepper-mirror`) are ORed into the same words, so a mirror must be on
its pin's port.

Rings are numbered in the order their ports first appear among the
driven motors' pins (`tables::precise_dma`). On the Sovol Zero, ring 0 is
port E (X STEP), ring 1 port D (X DIR, Y STEP and DIR), and ring 2 port A
(Z). There are **at most five rings**, because the pacing timer has five
DMA request sources. A board whose driven motors use more ports is
refused at build time.

## Chip setup at boot

`take` runs during boot, before the first motion tick. It takes the
`Peri` tokens of TIM5, TIM8 and DMA1 streams 0 to 4, so nothing else in
the image can claim them. In such a build TIM5 and TIM8 are also on the
H7's list of reserved timers, so a `pwm=` on them is refused.

| block | setting | why |
|---|---|---|
| **TIM5** (the pacer) | PSC 0, ARR = timer clock / 1 MHz − 1 (199 at 200 MHz) | one period is one slot |
| | the update event requests DMA for ring 0; CCR1..4 = 20, 40, 60, 80 clocks request it for rings 1..4 | the rings are written 100 ns apart within a slot, always in the same order; the channels are frozen and drive no pin |
| | URS: update requests on counter overflow only | the software update at setup raises no request |
| | slave mode **gated** on ITR1, which is TIM8's TRGO | TIM5 counts only while the gate is open |
| **TIM8** (the gate) | one-pulse up-counter at 1 MHz, ARR = 199 | 200 µs, four motion ticks |
| | MMS = ENABLE: TRGO is its counter enable | TIM5 counts exactly while TIM8 runs |
| **DMAMUX1** | channel `k` feeds DMA1 stream `k`; request IDs 59 (TIM5_UP) and 55..58 (TIM5_CH1..4) | RM0433 Rev 9 Table 124 p. 697, RM0468 Rev 3 Table 118 p. 673 |
| **DMA1 stream `k`** | memory to peripheral, 32 bits on both sides, memory increment, circular, direct mode (no FIFO), priority very high, NDTR 512 | one word per request, around the ring for ever |
| **DBGMCU** | DBG_TIM5 and DBG_TIM8 set | a debug halt freezes playback |

No DMA or timer interrupt is enabled. Nothing here runs in an interrupt,
and the interrupt priorities of chapter 5 are the burst build's. DMA1
reaches both the AXI SRAM and the GPIO ports, and the H7 images run with
the D-cache off, so the rings need no cache maintenance.

If the timer clocks give no exact 1 µs slot or 1 MHz gate, `take` logs an
error and playback never arms. Every step then counts as not placed, and
the first move latches `StepRingOverflow`.

## The dead-man gate

The last thing every motion tick does is `DmaOut::retrigger`, which
writes TIM8's counter to 0. It never sets TIM8's enable bit. If no tick
does that for 200 µs, TIM8 reaches its update, one-pulse mode clears its
enable, its TRGO drops, TIM5 stops counting, and no further DMA request
is made.

Nothing in software has to run for playback to stop. A hung motion tick,
a tick stuck in a fault handler or a halted core all stop the pins within
four motion ticks. Only the board re-arms a closed gate.

## Arming

The first motion tick arms playback, and so does a tick that finds the
gate closed while nothing was moving (below). `DmaOut::arm` and `arm_hw`:

1. The rings are zeroed (`step_ring::zero_rings`), so that no stale word
   replays.
2. `halt` (below) stops whatever was running.
3. Each stream gets PAR, M0AR and NDTR. A DMB orders the zeroed words
   before the stream enables, and the streams are enabled. They wait for
   requests.
4. TIM5's counter is set to ARR, so its first clock overflows into slot
   0. Its DMA requests are enabled and its enable bit set. It still does
   not count, because the gate is closed.
5. TIM8's counter is cleared. Then, with interrupts masked, TIM8 is
   enabled and the device tick (8 MHz) and TIM5's counter are read back
   to back. `step_ring::arm_tick` turns those two reads into `t_s`, the
   device tick at which slot 0 began. The estimate is biased up to two
   device ticks early and never late, so any error places steps later,
   never earlier.

From then on the renderer maps device time to slots as
`slot_of(t) = (t − t_s) / 8`, eight device ticks per slot.

## What the motion tick does

fw-core evaluates each sample two motion ticks (100 µs) before its
instant and hands it to the step output with `step_timed`. The motion
tick calls `DmaOut` in this order:

1. **`begin`**, before fw-core's fast path.

   *The gate.* If TIM8 or TIM5 has stopped, `halt` runs and `begin` looks
   at what was left in the rings. With nothing pending and fw-core not
   streaming, it re-arms silently and counts it in `DmaStats::rearms`.
   Otherwise it latches the lock-out `StepGateClosed`, with the exact
   number of placed steps that were never played.

   *The position check.* Each stream's next word is
   `(512 − NDTR) mod 512`, and it should be `slot_of(now) + 1`
   (`step_ring::ring_offset`). A stream more than 2 slots off, or one
   whose EN bit has cleared after a transfer error, stops playback and
   latches `StepStreamStopped` with the ring's port and the count of
   steps dropped.

   *Housekeeping.* `Renderer::advance` moves the renderer's present to
   the DMA's slot, and `Renderer::clear` zeroes the words played since
   the last tick, up to two slots behind the DMA. It clears only the span
   that was written, so an idle tick costs a few comparisons. These two
   run on every tick, idle or not. That keeps every slot the renderer
   remembers near the present, so that no long idle can leave one that
   looks ahead when the slot count wraps, after 2^32 slots or 71 minutes.

2. **`push`**, once per motor sample. fw-core's evaluator gives a signed
   step count. `Filler::entry` turns it, with the evaluator's chord, into
   an `Entry`: the device tick of the first step (with a 16-bit
   fraction), the interval between steps (also with a 16-bit fraction),
   the end of the sample's window and the signed count.
   `Renderer::render` places it. It takes a device tick read **just
   before this sample**, since the DMA keeps moving while the tick works,
   plus one slot for the DMA's read-ahead (below):

   | rule | value |
   |---|---|
   | earliest write | 2 slots (`AHEAD`) after the DMA's slot when the word is stored |
   | horizon | `now + 512 − 200 − 2` slots (`Renderer::horizon`); a step beyond it is not placed and counts as lost |
   | STEP high | exactly 1 slot: set in slot `s`, reset in `s + 1` |
   | least period of one motor's steps | 2 slots (`MIN_PERIOD`) |
   | DIR change | written before the motor's next step when the direction changes, at least 2 slots after its last STEP set; the next STEP set at least 1 slot after the DIR change |
   | DIR on another port than STEP | the hold and the setup each 3 slots (`SKEW`) longer |

   Step `i` goes to the later of its ideal slot (`first + i * interval`,
   in slots) and the slot the rules allow. `step_on` is ORed into word
   `s` and `step_off` into word `s + 1`. A step moved by a rule keeps its
   count (`RingStats::moved`). A step placed after its window counts as
   late (`RingStats::late`); it is never dropped. The usual entry takes
   `place_fast`, a tight loop over signed slot numbers, and the others
   take `place_steps`. Both produce the same ring words for every input.

3. **`tick_end`**, after the fast path. Steps that could not be placed in
   this tick latch `StepRingOverflow`.

4. **`retrigger`**, the last thing in the tick: TIM8's counter back to 0.

## Motor groups

An image built with `motor-groups` (`docs/config.md` "Motor groups")
runs a joined group as one schedule (`kiseki_fw_support::dma_group`,
`step_ring::GroupPins` and `Renderer::render_group`; `precise_dma.rs`
under `cfg(dma_groups)`).

* **One render.** fw-core evaluates a joined group's stream once and
  hands the sample to `push` under the leader's index; a joined member
  never gets one of its own (one would count as lost).
  `Renderer::render_group` takes the leader's entry once and places its
  steps with the group's words, computed at join: every member's
  `step_on` and `step_off` per ring, and per ring the DIR words for the
  leader's two directions, each member's own DIR level (an inverted
  member the other one). The ring writes stay per ring: the same slots go
  into every STEP ring of the group, since the placement does not depend
  on the ring.
* **DIR.** The group changes DIR when any member's DIR differs from what
  the sample needs, and writes every member's DIR word in the same slot.
  The hold after the last STEP set and the setup before the next take
  the latest of the members' last steps, and the `SKEW` slots when any
  member has its DIR on another port than its STEP. A join that would
  set and reset the same DIR pin in one word (two members on one pin,
  one inverted) is refused `BadInvert`.
* **No handover.** After each group render every member's track holds
  the group's last step and its own DIR, so a member's track is always
  its pins' state: a join or split changes only the grouping bytes
  (fw-core's intake, every motor idle) and the words already in the rings
  play out unchanged. `pending` and `drop_all` count each member's own
  steps, so a halt, a lock-out or a gate trip counts every member exactly:
  every member stops when the pacer stops, each at its own ring's
  position (a ring may lag the others by up to `SKEW` slots, "Ring
  skew" below).
* **Limits.** `step_ring::h7_dma_grouped` costs a grouping of `s`
  schedules: per schedule the motor and sample terms, per joined group
  `H7_DMA_GROUP_SAMPLE` (100 cycles, an ESTIMATE: `render_group`'s pass
  over the members' tracks, its DIR words per ring and the members'
  tracks set afterwards), and the step term per STEP ring placed (which
  charges the placement repeated per ring); capped by the
  pulse and reversal rules. `dma_group::dma_grouping_limits` writes the
  table of the 16 groupings at build time; entry 0 is the image's
  `MAX_STEPS_PER_TICK` and a const assert checks it. On the Octopus H723
  the reversal rule binds: 21 for every grouping.

## Details the code has to get right

**DMA read-ahead.** In direct mode, a memory-to-peripheral stream fetches
its next word from memory as soon as it is enabled and after each
transfer, before the request that writes it (section 15.3.11 of RM0433
Rev 9 and of RM0468 Rev 3). A word is therefore read up to one slot
before it reaches its pin. That is why `push` adds `READ_AHEAD_TICKS`,
one slot, to the device tick it hands the renderer.

**Ring skew.** A stream that misses a pacing request, because the
request was not served before the next one merged with it, plays one slot
late for good. It can never run ahead. The position check lets a ring
read up to one slot past the expected one (a slot boundary can fall
between the tick read and the NDTR read) and two slots before it. A ring
can therefore fall up to 3 slots (`SKEW`) behind without being noticed.
For a motor whose DIR and STEP pins are on different rings, the renderer
makes the DIR hold and setup 3 slots longer, so such a lag never puts a
STEP edge on the wrong side of a DIR change.

**Stops.** Every stop of the playback (a lock-out, a gate trip, a ring
out of step) and every arm goes through `halt`:

1. `stop` disables TIM8 and TIM5, turns TIM5's DMA requests off and
   clears every stream's EN bit. It then polls each EN bit until it reads
   0, at most 1000 reads, so the transfer in progress has finished and
   NDTR is final (RM0433 Rev 9 p. 654).
2. `halt` waits until one slot has passed.
3. It writes each ring's `STEP_OFF` word (every STEP pin on that port
   inactive) to the port's BSRR by CPU. A stop between a step's set word
   and its reset word would otherwise leave STEP active, and the first
   step after the re-arm would make no rising edge. The wait in step 2
   keeps a pulse that the stop cut short at least 1 µs long.

`Renderer::pending` then scans each ring from its stream's stop position
to the furthest word written. It counts each motor's STEP set bits, with
the sign that the DIR words give, which is the exact number of steps
placed and not played.

What happens to those steps depends on the stop:

* A **lock-out** drops them (`DmaOut::discard`). Playback stays stopped
  until the device is reset; no tick arms it again.
* A **`Shutdown` fault** that is not a lock-out also drops them. The next
  tick re-arms with zeroed rings.
* An **ordinary stop** (a halt, a triggered stop, the loss of the host)
  does not touch the playback. The placed steps play out.

The safe-level paths (panic, hard fault, an overrun guard trip, a
refused tick, bootloader entry) call `stop` alone and then drive STEP low
at once, without the one-slot wait. A pulse they cut short does not
matter: the board is then faulted and must be homed again.

**One writer of DIR.** The burst path, which writes DIR by CPU, is not
built in a `precise-dma` image, and the safe levels touch STEP only. The
rings are therefore the only writer of the DIR pins while playback runs.

## Limits

Three rules bound the steps a motor may take in one tick. The build
takes the lowest:

* **The pulse rule.** 50 slots per tick and a least period of 2 slots
  give 25 steps per tick per motor, 500 000 steps per second.
* **The reversal rule** (`step_ring::reversal_limit`). A tick at the
  limit must also hold one reversal, which costs the DIR hold and setup.
  That gives 21 when any driven motor has its DIR on another port than
  its STEP, and 24 otherwise. The Sovol Zero, the Octopus H723 with every
  motor and the Manta M8P V2.0 all have such a motor, so their limit is
  21.
* **The CPU cost** (`step_ring::H7_DMA_COST`): 45 cycles per step, 500
  per sample, 300 per moving motor and 1000 for the rest of the tick,
  fitted to measurements on the Sovol Zero's H750. Under the rule that
  the tick stays within 3/4 of its period, the model allows 25 for one to
  seven motors and 21 for eight. The eight-motor figure is an
  extrapolation beyond what was measured.

`step_ring::h7_dma` computes the result. The build advertises it as
`board::MAX_STEPS_PER_TICK`, and a const assert in `precise_dma.rs`
checks it. Bench images may set any limit up to 25 with
`steps-per-tick-limit`; above the reversal rule, a stream that reverses
every tick then ends in `StepRingOverflow`.

## Tests

The renderer is tested on the host, in
`fw/kiseki-fw-support/src/step_ring_tests.rs`. The tests drive the real
renderer and replay the rings through `step_ring::Decoder`, which applies
each word as BSRR would and counts every breach of the slot rules.
`render_golden_digest` pins the ring contents across refactors, so that
`place_fast` and `place_steps` stay equal. The reversal tests pin the
limit, and `a_long_idle_leaves_no_stale_slot` pins the idle-tick rule.
`dma_group_tests.rs` checks a group's pins against its leader's (random
streams, joins and splits, lock-outs), a group of one against the plain
render word for word, and a lagging ring within `SKEW` with a cross-port
member.

The simulator (`kiseki_sim::precise_dma`) runs the same renderer with a
simulated pacer that plays one word per slot in virtual time. It has
switches for a late tick, a skipped retrigger (the gate) and a stopped
stream. `crates/kiseki-gcode/tests/integration/precise_dma.rs` runs the
Sovol Zero's config end to end on it; `kiseki-sim`'s `sim_group_dma_*`
and `kiseki-machine`'s `four_z_group_dma` and the dma host-loss and reset
tests run a joined group on it.
