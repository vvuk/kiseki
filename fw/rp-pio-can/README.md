# rp-pio-can

A classic CAN controller for chips of the RP2040 family, which have none:
CAN 2.0A and 2.0B data and remote frames at up to 1 Mbit/s, with
arbitration, acknowledge, error signalling and bus-off. It takes one PIO
block, one interrupt and two DMA channels. A CAN transceiver connects to any
two pins.

## Use

The feature `rp2040` has the driver, on embassy-rp:

```rust,ignore
bind_interrupts!(struct Irqs {
    PIO1_IRQ_1 => InterruptHandler<PIO1>;
});

let dma = (p.DMA_CH0, p.DMA_CH1);
let can = Can::new(p.PIO1, p.PIN_1, p.PIN_0, dma, Irqs, 1_000_000, Config::default())?;
can.send(&Frame::new_data(id, &[1, 2, 3]).unwrap()).await?;
let frame = can.receive().await;
```

All methods take `&self`: one task can receive while others send. The
queues hold 4 frames to send and 64 received ones. Let only one task wait in
`receive`, and no more than 4 in `send` beyond the 4 whose frames are queued:
more than that wake each other without end. `defmt` is a feature.

Three things are up to the firmware:

- **The interrupt's priority.** Put it above all others, which start out
  equal to it.
- **Its code in RAM.** An interrupt that waits for the flash is late. The
  crate brings a linker script for it: link with `-Trp-pio-can.x`, before
  `-Tlink.x`. Firmware that runs from RAM anyway needs nothing. The script
  goes by names, so check the result with `rp-pio-can-example/check-ram.sh`.
  What wakes a task belongs to the executor and stays in flash; it runs after
  a frame's end, where there is time.
- **Critical sections of more than about 3 us**, on either core: the handler
  waits for them, and may then acknowledge a frame too late. Its sender
  repeats it. Sending has such a section itself (up to 9 us), so on a bus with
  only one other node expect a repeated frame now and then while both send.

The crate `rp-pio-can-example` beside this one has two images: `echo`, and
`bench`, which measures the handler and reports over the bus.

Without the feature the crate is the PIO programs and the protocol, for a
driver of your own: it implements the `Block` trait over the PIO's registers.

## How it works

Three PIO programs, which fill the instruction memory, do everything with a
deadline of a bit or less. `src/can.pio` explains them.

| state machine | job |
|---|---|
| 0, receive | recovers the bit clock from the bus and samples it, 4 bits to a word |
| 1, transmit | waits for a free bus, sends a frame, stops when it loses the arbitration or is acknowledged, signals a missing acknowledge |
| 2, acknowledge | checks the last 32 bits of a frame and drives the acknowledge bit |
| 3 | the timer that requests the interrupt |

A DMA channel writes the received words into a ring of 1024 bits, and a
second one starts the first again after every 2^32 bits. `Node::poll` does the
rest, from an interrupt that comes only where there is something to decide:
once the length of a frame is known, before its checksum, at its end, and
when a frame starts on a free bus. A free bus causes none. The bits in between
wait in the ring, so a late interrupt loses nothing. It never damages a bit on
the bus either, and a CPU that dies does not hold it:

| the interrupt is served, and has decoded the bits | what happens |
|---|---|
| within 11 bit times | everything |
| later | the acknowledge is not sent; without another node's, the sender repeats the frame |
| after more than about 800 bit times | the frames on the bus since then are lost, and counted as one overrun |

A frame there is no room for is not acknowledged either.

What the handler takes of a CPU at 125 MHz, on a bus at 1 Mbit/s. The numbers
come from an emulated CPU with approximate clock counts:

| bus | interrupts for each frame | share of the CPU | longest interrupt |
|---|---|---|---|
| full, frames of 8 bytes | 4 | 41 % | 31 us |
| full, frames of any length | 3.5 | 51 % | 34 us |
| full, frames without data | 2 | 67 % | 40 us |
| half full, frames of 8 bytes | 6 | 27 % | 18 us |
| full of this node's frames of 8 bytes | 2 | 24 % | 25 us |
| held dominant | | 33 % | 21 us |
| nothing but noise | | up to 65 % | 360 us |
| free | | none | |

On a full bus the acknowledge of an 8-byte frame is ready 3 to 9 bit times
before it is due. Short frames without a pause between them leave less: about
5 % of the frames of any length are acknowledged too late, and up to a third
of those without data. On any bus one frame in about 30 000 is not
acknowledged, because its bits look like a position to the acknowledge
machine. The same frame goes through when it is repeated.

A CPU that is slower than the emulated one, for example because a second core
uses the same memory, acknowledges more frames too late, but still receives
them all: down to 70 % of the speed none is lost.

All interrupts of the core are held up for as long as the handler runs, and so
is a critical section on the other core. `try_send` holds them up for up to
9 us. At 500 kbit/s there is twice the time for everything.

When the CPU cannot follow, as on a bus with nothing but noise, the handler
leaves out 160 bits and counts an overrun. So it always ends, at the latest
after about 2000 bit times.

## Limits

From the simulation, at 1 Mbit/s:

| quantity | limit |
|---|---|
| clock difference between two nodes | 1.5 % |
| delay from one node to another and back, transceivers included | 750 ns |

The CPU finds an error when it next looks at the bits, at the latest before
the checksum or at the end of the frame, where a conventional controller
signals it at the next bit. Three things follow:

- A frame that only this node reads wrong in about its last 25 bits, and
  another node acknowledges, is lost: an error flag would come too late to
  make the sender repeat it. The same goes for a short frame whose length
  this node reads wrong. While the bus looks like the end of a frame, no
  flag is sent, so that it does not hit the next one.
- After the acknowledge slot this node takes a pulse of less than 6 bits for
  noise and keeps the frame, where the standard has it signal an error.
- A pulse that starts or ends in the 75 ns between two reads of the pin
  during the checksum can lose a frame even with one receiver.

A frame can arrive twice after an error in its last bits, as with every CAN
controller, and also after an overrun at the sender.

The error counters differ from the standard in two rare cases: a stuff bit
that reads dominant during the arbitration counts as a transmit error, and
a dominant bit right after this node's own error flag does not count
further. The node sends no overload frames; it respects those of others.

After a frame of its own the node needs up to an interrupt's time to load
the next, so another node with a frame waiting goes first, whatever its
identifier.

CAN FD is not supported. FD frames of others are ignored without an error.

## Tests

`cargo test` runs the PIO programs instruction by instruction on a simulated
bus, against a second copy and against a conventional controller, with
clocks that differ, propagation delay, late interrupts and noise.

## Licence

Either of the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
or the MIT licence ([LICENSE-MIT](LICENSE-MIT)), at your option. Any
contribution you intentionally submit for inclusion is licensed as above,
without additional terms.
