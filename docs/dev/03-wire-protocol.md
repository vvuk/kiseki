# 3. Wire protocol

The protocol carries requests, replies and one-way messages between the
host and one device over one link. The same messages run over USB serial
and over CAN; only the framing below them differs. The Rust types in
`kiseki-proto` are the schema. There is no separate interface description.

This chapter explains the structure. The reference for every message and
rule is [`docs/protocol.md`](../protocol.md).

## Layers

```mermaid
flowchart TB
    A["Message: Header + postcard body<br/>kiseki-proto"]:::wire
    B["Link: whole datagrams, in order<br/>kiseki_link::Link"]:::wire
    C1["Stream framing: COBS + CRC-16<br/>USB CDC-ACM, UART, pty"]:::wire
    C2["CAN framing: split and reassemble<br/>classic 8-byte frames"]:::wire
    A --> B
    B --> C1
    B --> C2
```

A link delivers each datagram whole and in order, or not at all. A link
that can lose data detects and counts the loss, and the protocol's own
sequence numbers decide what a loss means. Nothing in the link layer
retransmits.

## Message format

Every datagram is a header followed by a body.

| part | size | content |
|---|---|---|
| discriminant | 1 byte | key width and sequence-number width |
| key | 1 byte | which endpoint or topic (`WireKey`) |
| sequence number | 1, 2 or 4 bytes | set by the sender of a request; a reply echoes it |
| body | rest | the message type, encoded with `postcard` |

The host uses 1-byte sequence numbers, so the header is 3 bytes. The bytes
are those of a postcard-rpc `VarHeader` with a 1-byte key; a header with a
wider key is rejected. `decode` rejects trailing bytes after the body.

Code: [`crates/kiseki-proto/src/lib.rs`](../../crates/kiseki-proto/src/lib.rs),
`Header`, `encode`, `encode_with_header`, `split`, `decode`.

### Endpoints and topics

An **endpoint** is a request with a reply; both use the same key, travelling
in opposite directions. A **topic** is a one-way message. Keys are assigned
by hand next to each declaration in the `kiseki_endpoints!` and
`kiseki_topics!` tables, and a compile-time assertion (`KEYS_UNIQUE`) rejects
a duplicate within a direction.

| key range | use |
|---|---|
| `0x00` | error reply (`ERROR_KEY`): unknown key or undecodable body |
| `0x01`.. | endpoints |
| `0x40`.. | topics, device to host |
| `0x60`.. | topics, host to device |

The endpoints by area (the full table with types is `ENDPOINTS` in the code):

| area | endpoints |
|---|---|
| identity and system | `kiseki/identify`, `kiseki/describe`, `kiseki/clock`, `kiseki/system/info`, `kiseki/system/timing`, `kiseki/bootloader/enter`, `kiseki/host/timeout`, `kiseki/host/alive` |
| motion | `kiseki/motion/start`, `kiseki/motion/enq`, `kiseki/motion/end`, `kiseki/motion/pos`, `kiseki/halt`, `kiseki/fault/clear` |
| motors and drivers | `kiseki/motor/enable`, `kiseki/driver/info`, `kiseki/driver/reg`, `kiseki/driver/configured` |
| stop groups and inputs | `kiseki/group/join`, `kiseki/trigger/arm`, `kiseki/group/disarm`, `kiseki/group/list`, `kiseki/input/levels`, `kiseki/input/cfg` |
| pins and sensors | `kiseki/pin/toggle`, `kiseki/sensor/cfg` |
| thermal | `kiseki/thermal/info`, `kiseki/heater/cfg`, `kiseki/pwm/cfg` |
| eddy probe | `kiseki/eddy-probe/cfg`, `kiseki/eddy-probe/stream`, `kiseki/eddy-probe/stats` |
| LEDs | `kiseki/led/info` |

Topics:

| direction | topics |
|---|---|
| device to host | `kiseki/fault`, `kiseki/motion/credit`, `kiseki/sensor/batch`, `kiseki/trigger/fired`, `kiseki/trigger/alive`, `kiseki/group/stopped`, `kiseki/thermal/report`, `kiseki/eddy-probe/batch` |
| host to device | `kiseki/group/stop`, `kiseki/group/alive`, `kiseki/heater/set`, `kiseki/pwm/set`, `kiseki/led/write` |

Heater and fan commands are topics on purpose. A request would block the
control loop on a round trip, and the device's answer is in any case the
applied duty in its next thermal report.

Every fixed-size message fits in `MIN_LINK_MESSAGE` (64 bytes), which every
link and device must accept (unit test `max_messages_fit`).

## Schema hash and identify

`SCHEMA_HASH` is a 64-bit hash computed at compile time over
`PROTOCOL_VERSION` and, for every endpoint and topic, its path, its key
and its type schema. Any change to a type, a path or a key changes the
hash.

Connecting to a device takes two requests:

1. `kiseki/identify` returns `Identity` (`identity.rs`): the schema hash,
   protocol version, device id and firmware version. Its key and layout
   are **frozen**, so a host can always read it, even from firmware built
   with a different schema.
2. If the hash and version match, `kiseki/describe` returns `DeviceInfo`:
   the build hash (field `board_hash`), the link kind, the `Capabilities`
   (tick rate, motion tick, motor count, queue depth, inputs, stop-group
   slots, message limit, step limit) and `uid_hash`, a hash of the chip's
   unique id.

A mismatch is `HostError::SchemaMismatch`. Its message names the device
and its firmware version and says to reflash. In practice it means that
the host program and the firmware were built from different trees.

`uid_hash` uses the same hash function as Katapult, so its low 6 bytes are
the chip's Katapult CAN UUID. The flash step relies on this to address a
CAN board's Katapult node and to check that a debug probe is wired to the
right board.

`PROTOCOL_VERSION` is not bumped for wire changes until a test version is
tagged. Until then the hash alone guards against mismatches.

Devices do not store the schema. For calls by name, `kiseki-device call`
uses the schema built into the tool when the device reports the same hash.

## Framing

### Stream framing (USB CDC-ACM, UART, pty)

Code: [`crates/kiseki-link/src/cobs.rs`](../../crates/kiseki-link/src/cobs.rs)
(`encode`, `Decoder`, `crc16`); host link `serial.rs` `SerialLink`.

```text
0x00  COBS(message ++ crc16_le(message))  0x00
```

COBS removes zero bytes from the body, so `0x00` appears only as a
delimiter. A receiver that starts mid-stream, or loses part of a frame,
resynchronises at the next zero. The CRC catches a truncated frame that
was glued to the next one. Dropped frames are counted and not
retransmitted.

The USB link is a standard CDC-ACM serial device, so it appears as a plain
serial port on every host OS. The firmware accepts messages up to 512 bytes
(`usb_link::MAX_MESSAGE`); the host side of a serial link accepts 4096
(`SERIAL_MTU`).

**Sessions.** A reply queued for one host session must not answer the next.
The firmware clears its transmit queue and decoder on a USB disconnect and
whenever DTR changes. The host starts its sequence numbers at a random value
per `Client` and drains stale input before `identify`.

### CAN framing

Code: [`crates/kiseki-link/src/can.rs`](../../crates/kiseki-link/src/can.rs)
(`Fragmenter`, `Reassembler`); host link `canlink.rs` `CanLink`.

Kiseki uses classic 8-byte frames with its own split and reassembly, not
ISO-TP. Byte 0 of every frame holds a START bit, an END bit and a 4-bit
frame counter. A message of at most 6 bytes fits in one frame. Longer
messages, up to 255 bytes, span several. A per-message sequence byte and
the frame counter detect lost and duplicated frames.

Each device has a pair of 11-bit identifiers: `0x100 + 2N` from the host
to node N and `0x101 + 2N` back, for N from 0 to 63. A device boots
without a node id and stays silent. The host's **discovery** assigns ids
at every start, addressing each device by a key derived from its unique
id. The identifier map and the discovery protocol are in
`docs/protocol.md`.

## Streams and credit

Motion data flows as one **stream** per motor.

```mermaid
sequenceDiagram
    participant H as Host
    participant D as Device
    H->>D: motion/start (seq n, start tick)
    D-->>H: EnqueueAck (free, completed)
    H->>D: motion/enq (seq n+1)
    D-->>H: EnqueueAck
    Note over H,D: host stops when free slots reach 0
    D-->>H: Credit topic (free, completed)
    H->>D: motion/enq ...
    H->>D: motion/end (last segment, ends at rest)
    D-->>H: EnqueueAck
    D-->>H: Credit topic when the motor stops
```

* The first segment goes to `kiseki/motion/start` with an absolute device
  tick at which the stream begins. Middle segments go to `kiseki/motion/enq`,
  the last to `kiseki/motion/end`. The position in the stream is carried by
  the endpoint, not by a body field.
* Each segment has a per-motor wrapping 8-bit sequence number that must be
  the previous one plus one. A gap raises a `SequenceGap` fault.
* **Credit** is the number of free slots in the motor's device queue
  (`Capabilities::queue_depth`, 64 on the STM32 firmware and the simulator).
  Every enqueue reply carries `free` and `completed`. The `Credit` topic is
  only a wake-up: it is sent when the free slots have grown by a quarter of
  the depth since the last report, or when the motor stops.
* The end segment must leave the motor at rest (within `END_D1_TOLERANCE`).
  An empty queue after an end segment is a clean stop; an empty queue without
  one is a `QueueUnderrun` fault.
* A refused segment (`EnqueueError`) is not queued and ends the stream on the
  host: the next one could only be refused as a gap.

The errors a segment can be refused with (`BadStart`, `StartInPast`,
`BadSegment`, `QueueFull`, `MotorDisabled`, `DriverUnconfigured`,
`GroupStopped`, `GroupNotArmed`, `Faulted`, ...) are the variants of
`EnqueueError`.

## Replies and the transmit queue

Everything a device sends goes through one bounded transmit queue (8
datagrams on the STM32 firmware, `outbox::TX_SLOTS`). Two rules keep it from
losing what matters:

* **A reply is never dropped.** Topics are granted through
  `Outbox::grant_topic`, which refuses while no more than `REPLY_RESERVE` (2)
  slots are free. A firmware task that answers a request waits for a free
  slot before it handles the request; further requests back up on the link.
* **Topics the protocol relies on are retried.** A refused `Credit`, fault
  record, `Triggered`, `GroupStopped` or probe batch is sent again later.
  Thermal reports and sensor batches are periodic and may be dropped; the
  drop is counted.
* **A bulk stream holds one slot at most.** Accelerometer batches are
  granted through `Outbox::grant_stream`, which refuses while anything is
  queued (`STREAM_QUEUED_MAX`), so a stream the link cannot carry loses its
  own samples (counted) and never takes the slots of the other topics.

On the host, `kiseki_host::inflight::InFlight` matches replies to requests
in order, with at most 128 requests outstanding, so the 1-byte sequence
number cannot be ambiguous.

## Faults, halt and clear

A device reports an error condition as a `Fault { source, code, severity,
tick, detail }` on the `kiseki/fault` topic.

| severity | effect on the device |
|---|---|
| `Warning` | reported only (example: `HeaterDeadline`) |
| `Pause` | reported; the host should pause |
| `StopMotion` | all motion stops, queues are discarded, heaters go off and are disarmed, the fault **latches**; motion and pin requests answer `Faulted` |
| `Shutdown` | as `StopMotion`, and outputs are shut down (drivers released) |

* `kiseki/halt` stops all motion and discards queues. It does not clear a
  latched fault, so a halt cannot hide one.
* `kiseki/fault/clear` clears the latched fault and returns it. It clears
  nothing for a **lock-out** (`TickOverrun`, `BootCheck`,
  `InterruptPriority`, `InternalError`, and the DMA step playback's
  `StepGateClosed`, `StepStreamStopped`, `StepRingOverflow`): those hold
  until the device resets
  (chapter 5).
* A triggered stop (chapter 8) is not a fault.

`FaultCode` in `kiseki-proto` documents every code, its severity and what
`detail` holds.

## Host-loss watchdog

Each device runs a host-loss timer. Its default is 5 s, and
`kiseki/host/timeout` sets it between 1 s and 24 h or turns it off.

* Every command or configuration message restarts the timer. Reads never
  do: identify, describe, `kiseki/clock`, position, status and statistics.
  Each endpoint and topic declares which kind it is (`Liveness` in
  `kiseki-proto`).
* When the timer expires, the device halts and releases every driver. If
  anything was moving or enabled, it latches the fault `HostLost`.
* A host session keeps the timer running with a *lifeline*,
  `kiseki/host/alive`: a clock exchange that counts as a command. The
  machine layer sends it with every clock sample and at least every
  250 ms during long waits.
* A link-level disconnect, such as a closed USB port, stops motion at once
  but leaves the drivers enabled until the timeout. A quick reconnect
  therefore does not drop an unbraked axis.

## Invariants worth remembering

* The schema hash must match before anything but identify is exchanged.
* The host never sends more segments than it has credit for.
* A stream that is not explicitly ended must never run dry.
* A device never drops a reply; a new host session never sees an old reply.
* Position is never sent per segment: both sides compute it with the same
  integer arithmetic (chapter 4).

## Where the code is

| what | where |
|---|---|
| types, tables, hash, codec | `crates/kiseki-proto/src/lib.rs`; `identity.rs`; `boot_check.rs` |
| schema file for dynamic calls | `crates/kiseki-proto/src/schema_file.rs`, `bin/schema_dump.rs` |
| links and framing | `crates/kiseki-link/src/` (`lib.rs`, `cobs.rs`, `can.rs`, `can_discovery.rs`, `serial.rs`, `canlink.rs`, `mem.rs`, `vlink.rs`) |
| device request handling | `crates/kiseki-fw-core/src/link.rs` (`LinkCore`) |
| host client | `crates/kiseki-host/src/lib.rs` (`Client::identify`, `Client::request`), `inflight.rs` |
| firmware transmit queue | `fw/kiseki-fw-stm32/src/outbox.rs`, `usb_link.rs`, `can_link.rs` |
