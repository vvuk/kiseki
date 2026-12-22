# CAN on the RP2040 by PIO

Status: DECIDED design (user, 2026-12-21, K-1257), nothing built. The
constraints under "Given" and the four points under "Decisions" are the
user's; the rest is PROPOSED. Plan K-PLAN-36. Read
[../rp2040.md](../rp2040.md) "Two cores" and "Safe states", and
[../protocol.md](../protocol.md) "CAN firmware duties" first.

## What it is and is not

A classic CAN controller for chips that have none: one PIO block does
everything that has a deadline of a bit or less, an interrupt on one core
does framing, CRC and error handling. It is a standalone crate for
embassy-rp under MIT or Apache-2.0, and Kiseki is its first user, for
toolheads such as the Mellow Fly SHT36 V3 that have a CAN transceiver on
plain GPIOs.

| it is | it is not |
|---|---|
| CAN 2.0A and 2.0B data and remote frames, up to 1 Mbit/s | CAN FD |
| a full bus member: arbitration, acknowledge, error frames, error counters, bus-off | a listen-only tap (offered as a mode) |
| one PIO block, any RX and TX pin, no DMA | a user of a second PIO block |
| the RP2040 first, the RP2350 with the same programs | a change to Kiseki's wire format, evaluator or `SCHEMA_HASH` |

**Given (user, 2026-12-21):** at most one full PIO block; 1 Mbit/s;
correct synchronisation between nodes with slightly different clocks; a
standalone crate, licensed as Embassy is, that can be contributed.

**The MCP2518FD.** Some SHT36 V3 boards also carry this SPI controller
(Mellow documents it for the V3 Max only). It would leave the PIO free,
but it helps one variant of one board, needs the RP2040 SPI bus (K-1256),
and most RP2040 toolheads have only a transceiver. PIO serves them all.

## The rule the design follows

**The PIO owns every edge on the bus. The CPU can be late, never wrong.**

| the CPU is late with | what happens |
|---|---|
| an acknowledge | no acknowledge from us. Another node's counts just as well; if we are the only receiver, the sender repeats the frame |
| the next frame to send | the frame waits for the next gap |
| reading received bits, over 64 us | the frame is lost and counted, the receiver restarts at the next idle bus |

So a held-up interrupt costs a repeat or a delay, not a corrupted frame
for other nodes.

## State machines

All run at 40 PIO cycles per bit (25 ns each at 1 Mbit/s). The clock
divider makes the bit rate: 3.125 at 125 MHz, 3.75 at 150 MHz, both exact
in its 8 fractional bits (RP2040 datasheet 3.5.5, printed p. 327). Slower
rates use a larger divider.

| machine | job | words |
|---|---|---|
| 0 receive | recovers the bit clock, samples, pushes 8 raw bits at a time, raises a tick per bit | 10 |
| 1 transmit | waits for a free bus, sends, arbitrates | 12 |
| 2 acknowledge | checks the end of the frame and drives the ACK bit | 10 |
| 3 | unused | 0 |
| | **all of the 32 instruction words** | **32** |

One word is the receiver's glitch check and can go if a word is needed.

### Receive

```text
p2:    jmp x-- poll
hi:    in y, 1               ; a recessive bit (y = ~0)
       irq set 4             ; the bit tick
       set x, 17       [1]
poll:  jmp pin p2
       jmp pin p2            ; an edge counts when low twice, 25 ns apart
edge:  nop             [24]  ; <- wrap target
       jmp pin hi      [1]   ; the sample, 75 % into the bit
       in null, 1            ; a dominant bit
       irq set 4       [11]  ; -> wrap
```

**Synchronisation.** After a recessive sample the machine watches the
line for the whole next bit, and the falling edge restarts its bit clock.
That is CAN's rule (synchronise on recessive to dominant edges, once per
bit) with one difference: the correction is not limited to a jump width.
It has the effect of a hard synchronisation at every such edge. The gain
is tolerance to clock differences; the cost is that a noise pulse longer
than the 25 ns check moves one bit's sample point, which ends as a CRC
or stuff error and a repeat.

Every decision comes from a single read of the pin. An earlier version
sampled with one instruction and branched on another, and lost a
start-of-frame edge that fell between them.

**No load on an idle bus.** After 11 recessive bits the interrupt parks
the machine on a forced `wait 0 pin 0` (3.5.7, printed p. 330). The next
start of frame starts it with no CPU involved. The CPU first checks the
pin's edge latch (`IO_BANK0` `INTR`, 2.19.3), so a start of frame that has
begun but not been pushed is never discarded.

### Transmit

```text
park:  wait 1 irq 5          ; <- wrap target
cnt:   jmp pin c2
       mov y, isr            ; dominant: count again
c2:    jmp y-- cnt           ; 11 recessive bits
rec:   set y, 2
p:     jmp pin p2            ; someone's edge: our next bit starts now
bit:   out x, 1
       mov pins, x     [29]
       jmp pin rec           ; bus recessive
       jmp !x bit      [7]   ; dominant and ours; else let go -> wrap
p2:    jmp y-- p
       jmp bit
```

- The CPU loads the whole stuffed frame before it starts the machine
  (5 words at most, the joined FIFO holds 8), so a late CPU cannot stall
  it with the bus held dominant.
- **Arbitration.** A recessive bit that reads dominant ends the
  transmission at that bit. The line is already recessive.
- **Synchronisation while sending.** Only an edge *earlier* than our own
  bit boundary moves the bit clock. Later ones are our own edges coming
  back through the transceiver; following them would stretch every bit by
  its delay. This is CAN's rule for a transmitting node.
- **After the CRC delimiter** the stream continues recessive. The
  acknowledge reads as "dominant where we sent recessive" and stops the
  machine, so the program knows nothing about frames. Whether the frame
  went through is decided by the receiver, which reads our own frame back.
- **Error flags** use the same machine: six dominant bits, started by a
  forced jump to `bit`.

### Acknowledge

```text
top:   wait 1 irq 4          ; <- wrap target; one tick per bit
       in pins, 1            ; the last 32 raw bits
       jmp x-- n             ; the position
n:     jmp x!=y top
       mov y, isr            ; at the CRC delimiter
       out x, 32             ; the 32 bits the CPU expects there
       jmp x!=y no
       set pins, 0     [31]  ; ACK, one bit long
no:    out x, 32       [7]   ; the position again
       set pins, 1           ; -> wrap
```

The CPU cannot acknowledge by itself: from the last CRC bit's sample to
the ACK slot is 1.25 us. It does not have to. When the last data bit is
in, it computes the CRC and with it every bit up to the delimiter, and
hands the machine two things: the *position* of the delimiter and the
last 32 raw bits expected there. The machine acknowledges only if both
hold. A wrong CRC never matches, and a command that comes too late has a
position that has passed, so it does nothing.

The last data bit and the delimiter's sample are at least 16 bits apart
and the CPU sees bits in groups of 8, so it has **9 us** from the
interrupt request to the finished command.

The crate acknowledges a frame only when its receive queue has room. A
frame that would be dropped is repeated by the sender instead (when no
other node acknowledges it). Kiseki needs this: a lost node frame stops a
print.

## The CPU's part

The PIO interrupt (`PIOx_IRQ_1`, so embassy-rp's own handler keeps
`IRQ_0`) runs every 8 us while the bus is busy: removes stuff bits, runs
the frame state machine, prepares the acknowledge, loads the next
transmission, keeps the error counters.

| budget | value | basis |
|---|---|---|
| request to finished acknowledge command | 9 us | derived, confirmed in the model |
| of it, the handler's own work | 3 to 4 us | ESTIMATE |
| left for critical sections and higher interrupts | about 5 us | from the two above |
| load on core 0, bus 100 % busy | about 25 % | ESTIMATE |
| load, bus idle | none | by design |
| flash and RAM of the crate | about 5 KB and 1.5 KB (64 frames queued) | ESTIMATE |

The handler must run from RAM; a cache miss in flash costs too much of
the 9 us. All of a Kiseki image does. In the crate it is a feature.

## Feasibility: what has been checked

The three programs were run in a scratch model: the PIO's instructions,
FIFOs, input synchroniser and fractional divider at the cycle level, a
model of the CPU with a set interrupt latency, transceiver and cable
delays, and as the other node either a second copy or a conventional
controller with 16 quanta per bit. The model is in
`~/proj/kiseki-docs/notes/k1257-pio-can-model/`. **Nothing has run on an
RP2040.**

| question | result in the model |
|---|---|
| clock difference between two nodes | no errors to 1.75 % either way, errors from 2 %. Two crystals differ by about 0.01 %. The CAN formula allows 0.98 % per node at this sample point |
| propagation, there and back (transceivers and cable) | no errors to 820 ns, errors from 840 ns |
| interrupt latency | every frame acknowledged to 9 us; from 10 us some are missed, and no frame is corrupted |
| both nodes saturating the bus, clocks to 1 % apart, delays 60 to 230 ns, latency 1 to 8 us | 3 840 frames, all delivered in order, no errors |
| own frames back to back, 8 bytes | 128 us each, a conventional controller 114: we need the end of one frame to load the next |

What the model does not cover: noise, real transceiver asymmetry beyond
60 ns, error frames and bus-off, extended frames, and the real handler's
run time.

## The crate

Working name `rp-pio-can`.

| layer | contents | needs hardware |
|---|---|---|
| `frame`, `stuff`, `crc` | raw bits to frames and back | no |
| `node` | the protocol machine: receive states, transmit queue by priority, error counters, error passive, bus-off and recovery. Input: raw bits; output: commands | no |
| `programs` | the PIO words, divider choice, position arithmetic | no |
| `driver` | registers, interrupt handler, async API on embassy-rp | yes |

```rust
bind_interrupts!(struct Irqs {
    PIO1_IRQ_1 => rp_pio_can::InterruptHandler<PIO1>;
});
let can = Can::new(p.PIO1, p.PIN_1, p.PIN_0, Irqs, &STATE, Config::new(1_000_000))?;
let (mut tx, mut rx, ctl) = can.split();   // rx, tx: async; ctl: filters, abort, error state
```

- `embedded-can` frame and id types; `no_std`, no alloc, no panic on any
  bus input; `unsafe` only in the driver. `defmt` optional.
- It depends on nothing of Kiseki's, and says MIT OR Apache-2.0 in its
  own manifest and files.
- embassy-rp seals its PIO `Instance` trait, so the driver reaches the
  registers through the `unstable-pac` feature, as `kiseki-fw-rp` does.
  An upstream version could use a small accessor in embassy-rp instead.
- RP2350: same programs, divider 3.75 at 150 MHz, a third PIO block, and
  a faster core for the handler. Erratum RP2350-E9 (pull-down) means the
  RX pin takes a pull-up or none.

**Provenance.** The known software CAN for this chip, can2040, is GPL-3.0,
and so is its Rust port on crates.io. Neither may be read by anyone who
works on this, for Kiseki's clean-room rule and because the crate is to
be MIT/Apache. This design comes from the datasheet and the CAN bit rules.
A language model wrote it, though, and one cannot rule out that its
training included can2040. Hence the check in decision 2.

## In Kiseki

- **Board file**: `link "can" { can "PIO1" rx="GPIO1" tx="GPIO0" }` on the
  SHT36 V3, after `usb`, which stays the default link.
- **Firmware**: a third backend beside FDCAN and bxCAN under the existing
  `CanPort` glue (discovery, node ids, one frame in flight, 50 ms
  transmit limit). The receive and transmit loops of `can_link.rs` are
  written against embassy-stm32's types and get a small trait first.
- **Interrupts**: on core 0 above every other line. The motion tick is on
  core 1 and is not touched.
- **PIO use**: CAN takes PIO1 whole. An RP2040 CAN image has no neopixel
  driver; the step output and the driver's own line share PIO0 ("PIO0
  beside CAN" below).
- **Safe states**: CAN TX low holds the whole bus dominant. The pin joins
  the *safe levels* as high, in the boot code and in the terminal force.
  Until the boot code runs, and in the ROM bootloader, the pad's
  pull-down is on the transceiver's input; whether the board's
  transceiver stays recessive then has to be measured.
- **Host loss**: unchanged. CAN has no disconnect event, so the heater
  deadlines and the host-loss timeout act, as on the EBB36.
- **Simulator**: a device on CAN works as today. Bit timing is tested in
  the crate, not in the printer simulator.

### PIO0 beside CAN

Without CAN nothing moves: the LED chain and the driver's own line are on
PIO1, the step output on PIO0. Every RP2040 image with a CAN link, whatever
its step output, has this layout instead:

| PIO0 | words | machines |
|---|---|---|
| step program (`precise-pio` only) | 0 to 16 | one per motor, from 0 |
| the driver's own line | 17 to 31 | 3 |

The neopixel driver is not built into it (decision 3): the data line stays
low, and the build says so in a warning. A printer config that names the
chain still comes up, with a warning.

The step program and its machines stay where they are, so its cycle
accounting and exact halt do not change; the driver line's program is
loaded at 17 instead of 4. A board with more than three motors has no
machine left for a driver line; no such board with CAN is known. The
RP2350's third PIO block needs none of this.

Analyser mirrors and the bench pulse counter of a `precise-pio` image run
on PIO1, so a CAN image has neither.

**Sharing PIO0's `CTRL` register.** This is the one safety-relevant change.
Today core 1 writes the whole register to arm and halt the step machines,
and the driver line, on core 0, changes its enable bit by reading and
writing back. On one PIO block, core 0 could write back an enable bit
that core 1 has just cleared, and a halted step machine would run again.
So:

- each side changes only its own machines' bits, through the register's
  atomic set and clear addresses (RP2040 datasheet 2.1.2), never by a read
  and a write;
- the terminal force still stops every machine of the block;
- the boot check of PIO0's pins expects the driver line's pin as well;
- the change gets a delta review, and the exact halt is tested again on
  hardware with driver traffic running.

## Testing

| where | what |
|---|---|
| host, in the crate | the PIO words themselves on an interpreter, against a conventional controller model: the sweeps above, plus noise pulses, error frames, bus-off, extended frames; every frame length and stuffing pattern through encode and decode; fuzzed raw bits never panic |
| bench, crate only | two RP2040s, then one against a USB-CAN adapter: error counters stay 0 over millions of frames, handler time, bit timing on the analyser |
| bench, clock tolerance | one node's divider detuned in steps, to see where errors start |
| bench, `precise-pio` | the exact halt and the arm while the driver line is busy on the same PIO block |
| bench, Kiseki | discovery, a print-shaped stream, cable pulled, bus shorted, two nodes on one bus |

## Build plan

| slice | what | size | depends on |
|---|---|---|---|
| C1 | the crate without hardware: programs, interpreter, reference node, protocol machine with error handling, host tests | about 2 500 lines, over half tests | |
| C2 | the embassy-rp driver, an example, a bench image; handler time measured | about 800 lines | C1 |
| | **gate: C2 on the bench against a real CAN adapter. Only then C3** | | |
| C3 | Kiseki's link: board file, build options, backend, safe level, PIO0 shared by the step output and the driver line, `cargo fw plan` lines, test configs for `burst` and `precise-pio`, docs | about 900 lines | C2 |
| C4 | flashing over CAN (K-828), directly after C3 | own design first | C3 |
| C5 | RP2350 | about 200 lines | a board to test on |
| C6 | the similarity check (decision 2), API review, then publish or offer to Embassy | | C2, the user's word |

**The main risk** is the 9 us. If the measured handler is too slow or
critical sections on core 0 too long, the remedies in order are: faster
destuffing by table, a shorter group of bits near the end of a frame, and
the unused state machine for a second, offset group.

## Decisions

By the user, 2026-12-21:

1. **The crate lives in this repository**, as `fw/rp-pio-can`, under its
   own MIT OR Apache-2.0 licence, and moves out when it is published.
2. **Before it is published, a separate agent compares it with can2040**
   (`AGENTS.md`, clean-room exception 5). It reports which parts of ours are
   too close, and nothing about how can2040 works. Nobody who builds or
   reviews the crate reads can2040.
3. **An RP2040 image with CAN has no neopixel driver.** `precise-pio`
   stays usable in it.
4. **Flashing over CAN comes right after the link works** (C4 after C3).
