# 6a. DMA step output on the STM32H7

`firmware { step-output "precise-dma"; }` places every step at its own
microsecond inside the motion tick instead of in a burst at the tick's
start ([chapter 6](06-step-output-and-drivers.md)). The CPU never touches
a STEP or DIR pin at step time: it writes the pin changes into RAM ahead
of time, and a timer-paced DMA copies them to the GPIO ports.

This chapter explains how that works. The design, with its decisions and
the bench results, is
[`docs/h7-dma-step-output-proposal.md`](../h7-dma-step-output-proposal.md);
the firmware notes, sizes and limits per board are in `fw/README.md`
"Precise-dma step output".

| what | where |
|---|---|
| chip setup, arming, the per-tick checks, stops (H7 only) | [`fw/kiseki-fw-stm32/src/precise_dma.rs`](../../fw/kiseki-fw-stm32/src/precise_dma.rs): `take`, `arm_hw`, `stop`, `halt`, `DmaOut` |
| rendering steps into the rings, the exact drop count, the decoder, the limits (no hardware, host-tested) | [`fw/kiseki-fw-support/src/step_ring.rs`](../../fw/kiseki-fw-support/src/step_ring.rs): `Renderer`, `ring_offset`, `arm_tick`, `Decoder`, `h7_dma`, `reversal_limit` |
| a sample's steps as a first time and an interval | [`fw/kiseki-fw-support/src/step_interval.rs`](../../fw/kiseki-fw-support/src/step_interval.rs): `Filler::entry`, `Entry` |
| the build option, ring ports and pin words | `fw/kiseki-fw-stm32/build.rs`, `tables::precise_dma`, `tables::precise_dma_cross_port` (`board::DMA_RING_PORTS`, `board::DMA_PINS`) |
| the simulator back end | [`crates/kiseki-sim/src/precise_dma.rs`](../../crates/kiseki-sim/src/precise_dma.rs) (`SimStepOutput::PreciseDma`) |

Built for the H723 and the H750 only. The STM32G0's DMA cannot reach the
GPIO ports (RM0444 Rev 6 pp. 58-59), so `build.rs` refuses the option
there; the G0 has `precise-interrupt` instead.

## The idea in one paragraph

Every GPIO port that carries a STEP or DIR pin of a driven motor gets a
**ring**: 512 32-bit words in RAM. A timer ticks every **1 µs**, and at
each tick a DMA stream per ring copies that ring's next word into its
port's **BSRR** register. A word therefore says what that port's pins do
in that microsecond. The motion tick runs at 20 kHz (50 µs, so 50 slots
per tick); each tick it writes the coming steps into the rings, a few
slots ahead of where the DMA is reading, and clears the words the DMA has
already played.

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

**A slot is a unit of time**, not a memory location: slot `N` is the
`N`th microsecond since playback was armed. Slot `N` plays word
`N mod 512` of every ring at once. Because every ring is paced by the same
timer, slot numbers are one time line for all ports: a motor whose DIR pin
is on one port and STEP pin on another (the Sovol Zero's X: STEP PE1,
DIR PD7) is placed on that same line.

**A word is a raw BSRR value, and it lives at a fixed RAM address.** The
rings are a static, `precise_dma::RINGS: [Ring; P]` with
`Ring = [AtomicU32; 512]`, in the AXI SRAM (`.bss`, zero at reset). Slot
`N` of ring `k` is the word at `&RINGS[k][N % 512]`. The DMA stream of
ring `k` has that ring's base address in M0AR and its port's
`&GPIOx->BSRR` in PAR, and walks the 512 words in a circle.

On the STM32, writing BSRR sets the pins whose bits 0..15 are 1 and resets
the pins whose bits 16..31 are 1; a 0 bit leaves its pin alone, so a zero
word changes nothing. Most words are zero. A STEP pulse is two words, a
DIR change one:

```
slot:      s          s+1        ...   d
ring E:    1 << 1     1 << 17                 X STEP (PE1): set in s, reset in s+1 → 1 µs high
ring D:                                1 << 7 X DIR (PD7): set or reset only when it changes
```

`MotorPins::new` works out each motor's four words at compile time:
`step_on`, `step_off`, `dir_fwd` and `dir_rev`, with an active-low STEP and
an inverted DIR already folded in. Analyser mirror pins
(`stepper-mirror`) are ORed into the same words, so a mirror stays on its
pin's port.

Rings are numbered in the order their ports first appear among the driven
motors' pins (`tables::precise_dma`): on the Sovol Zero, ring 0 is port E
(X STEP), ring 1 port D (X DIR, Y STEP and DIR), ring 2 port A (Z). There
are **at most five rings**: the pacing timer has five DMA request sources.
A board whose driven motors use more ports is refused at build time.

## Chip setup at boot (`take`)

`take` runs before the first motion tick. It takes the `Peri` tokens of
TIM5, TIM8 and DMA1 streams 0..4, so nothing else in the image can claim
them, and TIM5 and TIM8 are on the H7's reserved-timer list in such a
build, so a `pwm=` on them is refused.

| block | setting | why |
|---|---|---|
| **TIM5** (the pacer) | PSC 0, ARR = timer clock / 1 MHz − 1 (199 at 200 MHz) | one period is one slot |
| | update event → DMA request of ring 0; CCR1..4 = 20, 40, 60, 80 clocks → requests of rings 1..4 | the rings are written 100 ns apart within a slot, always in the same order; the channels are frozen and drive no pin |
| | URS = counter overflow only | the software UG at setup raises no request |
| | slave mode **gated** on ITR1 (TIM8's TRGO) | counts only while the gate is open |
| **TIM8** (the gate) | one-pulse up-counter at 1 MHz, ARR = 199 | 200 µs = 4 motion ticks |
| | MMS = ENABLE: TRGO is its counter enable | TIM5 counts exactly while TIM8 runs |
| **DMAMUX1** | channel `k` → DMA1 stream `k`; request IDs 59 (TIM5_UP), 55..58 (TIM5_CH1..4) | RM0433 Rev 9 Table 124 p. 697, RM0468 Rev 3 Table 118 p. 673 |
| **DMA1 stream `k`** | memory to peripheral, 32-bit both sides, memory increment, circular, direct mode (no FIFO), priority very high; NDTR 512 | one word per request, forever around the ring |
| **DBGMCU** | DBG_TIM5 and DBG_TIM8 set | a debug halt freezes playback |

No DMA or timer interrupt is enabled: nothing here runs in an interrupt,
and the interrupt priorities of chapter 5 are unchanged. DMA1 reaches both
the AXI SRAM and the GPIO ports, and the H7 images run with the D-cache
off, so the rings need no cache maintenance. If the timer clocks give no
exact 1 µs slot or 1 MHz gate, `take` logs an error and playback never
arms; every step then counts as not placed (`StepRingOverflow` at the
first move).

## The dead-man gate

The last thing every motion tick does is `DmaOut::retrigger`: it writes
TIM8's counter to 0. It never sets TIM8's enable bit. If no tick does that
for 200 µs, TIM8 reaches its update, one-pulse mode clears its enable,
its TRGO drops, TIM5 stops counting, and no further DMA request is made.
Nothing in software has to run for playback to stop: a hung motion tick,
a tick stuck in a fault handler or a halted core all stop the pins within
four ticks. Only the board re-arms a closed gate.

## Arming (`arm_hw`)

1. `halt` (below), then the rings are zeroed (`step_ring::zero_rings`), so
   no stale word replays.
2. Each stream gets PAR, M0AR and NDTR; a DMB orders the zeroed words
   before the stream enables; the streams are enabled. They wait for
   requests.
3. TIM5's counter is set to ARR, so its first clock overflows into slot 0;
   its DMA requests are enabled and its enable bit set. It still does not
   count: the gate is closed.
4. TIM8's counter is cleared, and then, with interrupts masked, TIM8 is
   enabled and the device tick (8 MHz) and TIM5's counter are read back to
   back. `step_ring::arm_tick` turns those two reads into `t_s`, the device
   tick at which slot 0 began, biased up to two device ticks early and
   never late, so that any error places steps later, not earlier.

From then on the renderer maps time to slots with `slot_of(t) =
(t − t_s) / 8` (8 device ticks per slot).

## What the motion tick does

The motion tick (SysTick, chapter 5) calls `DmaOut` in this order:

1. **`begin`.** If the gate has closed (TIM8 or TIM5 stopped): `halt`, then
   look at what was left. Nothing pending and fw-core not streaming:
   re-arm silently (counted in `DmaStats::rearms`). Otherwise latch the
   lock-out `StepGateClosed` with the exact number of placed steps that
   were never played.

   Then the **position check**: each stream's next word is
   `(512 − NDTR) mod 512` and should be `slot_of(now) + 1`
   (`step_ring::ring_offset`). A stream more than 2 slots off, or with its
   EN bit cleared (a transfer error), stops playback and latches
   `StepStreamStopped` with the ring's port and the dropped count.

   Then `Renderer::advance` moves the renderer's present to the DMA's slot,
   and `Renderer::clear` zeroes the words played since the last tick, up to
   two slots behind the DMA (only the span written; an idle tick costs a
   few compares).
2. **`push`, once per motor sample.** fw-core's evaluator gives a signed
   step count. `Filler::entry` turns it, with the evaluator's chord, into
   an `Entry`: the first step's device tick (integer and Q.16 fraction),
   the Q.16 interval between steps, the end of the sample's window and the
   signed count. `Renderer::render` places it, with a device tick read
   **just before this sample** (the DMA keeps moving while the tick works)
   plus one slot for the DMA's read-ahead (below):

   | rule | value |
   |---|---|
   | earliest write | 2 slots (`AHEAD`) after the DMA's slot at the store |
   | horizon | `now + 512 − 200 − 2` slots (`Renderer::horizon`): a step beyond it is not placed and counts as lost |
   | STEP high | exactly 1 slot: set in slot `s`, reset in `s + 1` |
   | least period per motor | 2 slots (`MIN_PERIOD`) |
   | DIR change | written first when the direction changes, at least 2 slots after the motor's last STEP set; the next STEP set at least 1 slot after it |
   | DIR on another port than STEP | hold and setup each 3 slots (`SKEW`) longer |

   Step `i` goes to the later of its ideal slot
   (`first + i * interval`, in slots) and the clamps; `step_on` is ORed into
   word `s` and `step_off` into word `s + 1`. A step moved by a clamp keeps
   its count (`RingStats::moved`); one placed after its window counts late
   (`RingStats::late`). The usual entry takes `place_fast`, a tight loop in
   signed slot numbers; others take `place_steps`. Both give the same ring
   words on every input (`render_golden_digest` in `step_ring_tests.rs`).
3. **`tick_end`.** Steps that could not be placed this tick latch
   `StepRingOverflow`.
4. **`retrigger`.** TIM8's counter back to 0.

## Details the code has to get right

**DMA read-ahead.** In direct mode a memory-to-peripheral stream fetches
its next word from memory as soon as it is enabled and after each
transfer, before the request that writes it (RM0433 Rev 9 section 15.3.11,
RM0468 Rev 3 section 15.3.11). A word is thus read up to one slot before
it reaches its pin, which is why `push` adds `READ_AHEAD_TICKS` (one slot)
to the device tick it hands the renderer.

**Ring skew.** A stream that misses a pacing request (a request not served
before the next merges with it) plays one slot late for good; it can never
run ahead. The position check tolerates a ring that reads up to one slot
past the expected one (a slot boundary between the tick read and the NDTR
read) and two before it, so a ring can fall up to 3 slots (`SKEW`) behind
unseen. For a motor whose DIR and STEP are on different rings the renderer
makes DIR hold and setup 3 slots longer, so such a lag never puts a STEP
edge on the wrong side of a DIR change.

**Stops (`halt`).** Every stop of the playback (lock-out, gate trip, ring
out of step) and every arm goes through `halt`:

1. `stop`: TIM8 and TIM5 disabled, TIM5's DMA requests off, every stream's
   EN cleared, then each EN polled until it reads 0 (bounded at 1000
   reads), so the transfer in progress has finished and NDTR is final
   (RM0433 Rev 9 p. 654).
2. Wait one slot.
3. Write each ring's `STEP_OFF` word (every STEP pin on that port to
   inactive) to its port's BSRR by CPU. A stop between a step's set word
   and its reset word would otherwise leave STEP active, and the first step
   after the re-arm would make no rising edge.

`Renderer::pending` then scans each ring from its stream's stop position
to the furthest word written, counting each motor's STEP set bits with
the sign the DIR words give: the exact number of steps placed and not
played. Lock-outs and `Shutdown` faults (`DmaOut::discard`) drop them;
after a lock-out playback stays stopped until the device resets (user
decision 2026-12-11). Ordinary stops (halt, triggered stops, host loss)
let the placed steps play out.

The safe-level paths (panic, hard fault, overrun guard trip, refused tick,
bootloader entry) call `stop` alone and then drive STEP low at once,
without the one-slot wait: the board is faulted and must re-home anyway.

**Only one writer of DIR.** The burst path, which writes DIR by CPU, is not
built in a precise-dma image, and the safe levels touch STEP only, so the
rings are the only writer of the DIR pins while playback runs.

## Limits

* **Pulse rule:** 50 slots per tick and a least period of 2 slots give 25
  steps per tick per motor (500 000 steps per second).
* **Reversal rule** (`step_ring::reversal_limit`, user decision
  2026-12-12): a tick at the limit must also hold one reversal, which costs
  the DIR hold and setup. That gives 21 when any driven motor has DIR on
  another port than STEP (the Sovol Zero, the Octopus H723 with every
  motor, the Manta M8P V2.0), 24 otherwise.
* **CPU cost:** `step_ring::H7_DMA_COST` (45 cycles per step, 500 per
  sample, 300 per moving motor, 1000 for the rest of the tick), fitted to
  hardware test 380 on the Sovol Zero's H750. The cost model gives 25 for
  one to seven motors and 21 for eight under the rule that the tick stays
  within 3/4 of its period; the eight-motor figure is an extrapolation
  (hardware test 388).

`step_ring::h7_dma` takes the lowest of these. The build advertises it as
`board::MAX_STEPS_PER_TICK`, and a const assert in `precise_dma.rs`
checks it. Bench images may set up to 25 (`steps-per-tick-limit`).

## How it is tested

* **Host:** `step_ring_tests.rs` drives the real renderer and replays the
  rings through `step_ring::Decoder`, which applies each word as BSRR
  would and counts every violation of the slot rules; the golden digest
  pins the ring contents across refactors; the reversal tests pin the
  limit.
* **Simulator:** `kiseki_sim::precise_dma` runs the same renderer with a
  simulated pacer that plays one word per slot in virtual time, with
  switches for a late tick, a skipped fill (the gate) and a stopped stream;
  `crates/kiseki-gcode/tests/integration/precise_dma.rs` runs the Sovol
  Zero config end to end.
* **Hardware:** only the Sovol Zero's main board (STM32H750) has run it.
  Bench tests 374 to 376 (drivers released, analyser on mirror pins)
  measured 1 µs pulses on the slot grid, DIR setup and hold on a shared
  port, exact counts on Y and Z, the gate, lock-outs and stops; hardware
  test 380 measured the fill cost. The Zero's config
  (`configs/printers/sovol-zero.kdl`) uses precise-dma, and the owner has
  printed with it (an early X/Y shift, K-673, was host-side queue
  underruns, fixed by K-699). Not measured: X's DIR and STEP across
  rings, and the side-by-side comparison with burst (hardware tests 374,
  377, 378, still open). The Octopus H723 image has never run.
