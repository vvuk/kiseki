# rp-pio-can

A classic CAN controller for chips of the RP2040 family, which have none:
CAN 2.0A and 2.0B data and remote frames at up to 1 Mbit/s, with
arbitration, acknowledge, error signalling and bus-off. It takes one PIO
block and an interrupt, and no DMA. A CAN transceiver connects to any two
pins.

The crate has no driver yet: it holds the PIO programs and the protocol,
and a driver implements the `Block` trait over the PIO's registers. It has
run on a simulated PIO only, not on a chip.

## How it works

Three PIO programs, which fill the instruction memory, do everything with a
deadline of a bit or less. `src/can.pio` explains them.

| state machine | job |
|---|---|
| 0, receive | recovers the bit clock from the bus and samples it, 8 bits to a word |
| 1, transmit | waits for a free bus, sends a frame, stops when it loses the arbitration or is acknowledged, signals a missing acknowledge |
| 2, acknowledge | checks the last 32 bits of a frame and drives the acknowledge bit |
| 3 | unused |

`Node::poll` does the rest, from the receiver's interrupt: one every 8 bits
while the bus is in use or held dominant, none while it is free. A late
interrupt never damages a bit on the bus, and a CPU that dies does not hold
it:

| the interrupt is served | what happens |
|---|---|
| within 8.8 bit times | everything |
| later | the acknowledge is not sent; without another node's, the sender repeats the frame |
| after 32 bit times | the frame on the bus is lost and counted |

A frame there is no room for is not acknowledged either.

## Limits

From the simulation, at 1 Mbit/s:

| quantity | limit |
|---|---|
| clock difference between two nodes | 1.5 % |
| delay from one node to another and back, transceivers included | 750 ns |

The CPU signals an error up to 18 bits after it happened, where a
conventional controller does it at the next bit. Three things follow:

- A frame that only this node reads wrong in about its last 25 bits, and
  another node acknowledges, is lost: an error flag would come too late to
  make the sender repeat it.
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
