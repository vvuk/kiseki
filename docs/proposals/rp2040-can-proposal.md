# CAN on the RP2040 by PIO

Status: DECIDED design (user, 2026-12-21, K-1257). Slices C1 to C3, the
crate with its driver and Kiseki's link, are built; nothing has run on an
RP2040. The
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
| reading received bits, 32 us or more | the frame is lost and counted, the receiver goes on at the next idle bus |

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
The programs are in `fw/rp-pio-can/src/can.pio`.

### Receive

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

**No load on an idle bus.** After three words of free bus the interrupt
parks the machine on a forced `wait 0 pin 0` (3.5.7, printed p. 330). The
next start of frame starts it with no CPU involved. To wake it for a frame
of our own the CPU overwrites the wait with a no-op, never with a jump: a
jump could skip a bit tick, and the acknowledge machine would count one bit
wrong from then on. Neither instruction is forced once an edge has been
seen: the datasheet does not say whether a forced instruction cuts a
running delay short, which would move the sample point. The CPU first
checks the pin's edge latch (`IO_BANK0` `INTR`, 2.19.3), so a start of
frame that has begun but not been pushed is never discarded.

### Transmit

- The CPU loads the whole stuffed frame before it starts the machine
  (5 words at most, the joined FIFO holds 8), so a late CPU cannot stall
  it with the bus held dominant.
- **Arbitration.** A recessive bit that reads dominant ends the
  transmission at that bit. The line is already recessive.
- **Synchronisation while sending.** Only an edge *earlier* than our own
  bit boundary moves the bit clock. Later ones are our own edges coming
  back through the transceiver; following them would stretch every bit by
  its delay. This is CAN's rule for a transmitting node.
- **After the CRC delimiter** the stream has the recessive acknowledge
  slot and then six dominant bits. An acknowledge reads as "dominant where
  we sent recessive" and stops the machine. Without one it sends the error
  flag at the bit the standard gives, with no CPU involved, so no receiver
  keeps a frame that will be repeated. Whether the frame went through is
  decided by the receiver, which reads our own frame back.
- **Other error flags** use the same machine, started by a forced jump to
  `bit`.
- **The words always end with a recessive bit**, because the machine
  stalls with the pin as the last bit left it.
- **One write stops the machine.** The CPU jumps it to the last instruction
  of the acknowledge program, `set pins, 1` at address 31, from which it
  wraps to its own parking place. So a CPU that dies at any moment leaves
  the bus free.
- **A frame starts early only on a free bus.** The machine counts 11 free
  bits itself. When the CPU knows that some have passed it shortens the
  count, and looks at the pin's edge latch directly before the start. A
  start of frame that comes after that look is still low when the machine
  begins to count, so it counts again. That holds while look and start are
  less than half a bit apart, and is the one place where the CPU's time
  matters to others: two register accesses, from RAM, with interrupts off.

### Acknowledge

The CPU cannot acknowledge by itself: from the last CRC bit's sample to
the ACK slot is 1.25 us. It does not have to. When the last data bit is
in, it computes the CRC and with it every bit up to the delimiter, and
hands the machine two things: the *position* of the delimiter and the
last 32 raw bits expected there. The machine acknowledges only if both
hold. A wrong CRC never matches, and a command that comes too late has a
position that has passed, so it does nothing.

The last data bit and the delimiter's sample are at least 16 bits apart
and the CPU sees bits in groups of 8, so it has **8.8 us** from the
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
| request to finished acknowledge command | 8.8 us | derived, confirmed in the simulation |
| of it, the handler's own work | about 8 us | emulated |
| left for critical sections and higher interrupts | about 1 us | from the two above |
| the handler, most words | 3 to 5 us | emulated |
| the handler, start and end of a frame | 13 to 14 us, at most 21 us | emulated |
| `try_send`, with interrupts off | at most 7.4 us | emulated |
| load on core 0, bus 100 % busy | about 75 % | emulated |
| load, bus idle | none | by design |

"Emulated" is the compiled handler on an emulated Cortex-M0+ at 125 MHz with
approximate clock counts and a scripted bus. The bench image measures the
same on the chip.

The handler takes 8 bits at a time by table. The first version went bit by
bit and took 2 800 clocks for a word that comes every 1 000. The average has
to stay below 1 000; the FIFO absorbs single long ones, up to 32 us.

**What this means for Kiseki.** The handler runs with interrupts off and
holds embassy-rp's critical section, which core 1 waits for as well. C3 has
to show that nothing on core 1 with a deadline takes it. And an acknowledge
that finds a critical section of more than 1 us in its way is late: the host
adapter then repeats the frame and counts an error, which 8 good frames make
up for.

The handler must run from RAM; a cache miss in flash costs too much of
the 8.8 us. All of a Kiseki image does. The crate brings a linker script for
other firmware, and a check of the linked image.

### Late error flags

A conventional controller answers an error with an error flag at the next
bit. Ours learns of it up to 8 bits later, plus the interrupt. So:

- It sends a flag only while the frame, as far as it was understood, cannot
  have ended yet, and not when somebody else's flag is already on the bus.
- A length read wrong makes that a wrong guess: the error then shows in the
  six recessive bits where the real frame ends. So after five recessive bits
  the flag waits for a dominant one, which shows that the frame goes on, and
  after eight it is given up. In the simulation no flag hits the next frame
  then; without the rule 339 of 1 536 did.
- After the acknowledge slot no flag of ours could be in time. There six
  dominant bits count as an error flag, and fewer as noise: the frame is
  kept, as everybody else keeps it.
- **What remains:** a frame that only our node reads wrong in about its
  last 25 bits, and that another node acknowledges, is lost. In the
  simulation one pulse per frame at our receiver only, at every bit in
  turn, lost 17 of 77 frames that way. Without another node to acknowledge
  the sender repeats it.

## What has been checked

`cargo test` in the crate runs the PIO's words on an interpreter (FIFOs,
input synchroniser, fractional divider, forced instructions), with a set
interrupt latency, time that passes at every register access, transceiver
and cable delays, against a second copy or a conventional controller with
16 quanta per bit. **Nothing has run on an
RP2040.**

| question | result in the simulation |
|---|---|
| clock difference between two nodes | no errors to 1.6 % either way. Two crystals differ by about 0.01 %. The CAN formula allows 0.98 % per node at this sample point |
| propagation, there and back (transceivers and cable) | no errors to 750 ns, errors from 780 ns |
| interrupt latency | every frame acknowledged to 8.8 us; later some are missed, and no frame is damaged or taken twice |
| both nodes saturating the bus, clocks to 1 % apart, delays 60 to 220 ns, latency 0.5 to 8 us | 3 840 frames, all delivered once, no errors |
| two nodes starting within 3 us of each other, or while the CPU loads a frame at 10 to 500 ns per register access | no errors |
| the CPU held up by 0.3 to 25 us before any one of its register accesses | all frames delivered once, no errors but missing acknowledges |
| the CPU stopped for good before any one of them | the bus is free |
| one pulse of 0.6 or 2.5 us at the sender, the receiver or both, over every bit of a frame | none of 3 240 frames lost |
| pulses of 0.1 to 3 us at random, 12 per 50 frames | 7 of 30 000 frames lost, none damaged |
| a missing acknowledge, a dead receiver path, a bus held dominant | error passive, bus-off and recovery as the standard has them |
| own frames back to back, 8 bytes | 118 us each, a conventional controller 111: we need the end of one frame to load the next |

A frame can be lost to one pulse in a rare case: the acknowledge machine
reads the pin 75 ns after the receiver does. A pulse that starts or ends
between the two, in the CRC, can make us acknowledge a frame we then drop.

What the simulation does not cover: real transceiver asymmetry beyond
60 ns.

## The crate

| layer | contents | needs hardware |
|---|---|---|
| `frame`, `codec` | raw bits to frames and back | no |
| `node` | the protocol machine: receive states, transmit queue by priority, error counters, error passive, bus-off and recovery. It works on the PIO's registers through the trait `Block` | no |
| `programs` | the PIO words, the state machines' setup, divider choice | no |
| `driver` | registers, interrupt handler, async API on embassy-rp | yes |

The API and its use are in the crate's README. Its shape:

- `Can` has `&self` methods, so no split into halves is needed: `send` waits
  for the acknowledge and takes the frame back when its future is dropped,
  `try_send` queues.
- 4 frames to send and 64 received ones fit.
- The state is in one static for each PIO block, inside the crate.

- `embedded-can` frame and id types; `no_std`, no alloc, no panic on any
  bus input. `unsafe` only to enable the interrupt, and in the signature of
  its handler. `defmt` optional.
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

*As built.* [../rp2040.md](../rp2040.md) "CAN link", "A driver's own line"
and "Safe states" describe it. Where it differs from the above or adds to
it:

- The linker script of the crate is not used: a Kiseki image runs from RAM
  as a whole. `fw/check-rp-ram.sh` proves that core 1 takes no critical
  section.
- The driver line and its pin are set up before core 1 starts, so that the
  step output's boot check covers them.
- `step-mirror`'s motion-tick marker is still there in a `precise-pio`
  image, because it needs no state machine.
- `ks-fw flash` refuses the device and names the way over USB; a run over
  every device skips it.
- The image refuses to enter the ROM bootloader, which has USB only.
- The terminal force also releases the driver line's pin, whose machine it
  stops.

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
| host, in the crate | built: the sweeps above, every frame length and stuffing pattern through encode and decode, fuzzed raw bits and registers |
| bench, crate only | two RP2040s, then one against a USB-CAN adapter: error counters stay 0 over millions of frames, handler time, bit timing on the analyser |
| bench, forced instructions | whether one cuts a running delay short |
| bench, clock tolerance | one node's divider detuned in steps, to see where errors start |
| bench, `precise-pio` | the exact halt and the arm while the driver line is busy on the same PIO block |
| bench, Kiseki | discovery, a print-shaped stream, cable pulled, bus shorted, two nodes on one bus |

## Build plan

| slice | what | size | depends on |
|---|---|---|---|
| C1 | built: the crate without hardware: programs, interpreter, reference node, protocol machine with error handling, host tests | 3 800 lines, over half tests | |
| C2 | built: the embassy-rp driver, an example, a bench image; handler time emulated, not measured | 800 lines | C1 |
| C3 | built: Kiseki's link: board file, build options, backend, safe level, PIO0 shared by the step output and the driver line, `cargo fw plan` lines, test configs for `burst` and `precise-pio`, docs | about 900 lines | C2 |
| C4 | flashing over CAN (K-828), directly after C3 | own design: [rp2040-can-flash-proposal.md](rp2040-can-flash-proposal.md) | C3 |
| C5 | RP2350 | about 200 lines | a board to test on |
| C6 | the similarity check (decision 2), API review, then publish or offer to Embassy | | C2, the user's word |

C3 was built before C2 has run on a bench (user, 2026-12-21), so it may need
rework after it.

**The main risk** is the 8.8 us, of which the handler leaves about 1. If
that is too little on the chip, the remedies in order are: a faster system
clock, a shorter group of bits near the end of a frame, and the unused state
machine for a second, offset group.

## Decisions

By the user, 2026-12-21:

1. **The crate lives in this repository**, as `fw/rp-pio-can`, under its
   own MIT OR Apache-2.0 licence, and moves out when it is published.
2. **Before it is published, a separate agent compares it with can2040.**
   It reports which parts of ours are
   too close, and nothing about how can2040 works. Nobody who builds or
   reviews the crate reads can2040.
3. **An RP2040 image with CAN has no neopixel driver.** `precise-pio`
   stays usable in it.
4. **Flashing over CAN comes right after the link works** (C4 after C3).
