# 3. Wire protocol

The protocol carries requests, replies and one-way messages between the host
and one device over one link. It is transport-abstract: the same messages run
over USB serial and over CAN, and only the framing below them differs. The
Rust types in `kiseki-proto` are the schema; there is no separate interface
description.

The reference for every message and rule is
[`docs/protocol.md`](../protocol.md). This chapter explains the structure.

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

A link delivers datagrams up to its maximum size whole and in order, or not
at all. A lossy link detects and counts loss; the protocol's own sequence
numbers decide what a loss means. There is no retransmission anywhere in the
link layer.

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
| motors and drivers | `kiseki/motor/enable`, `kiseki/driver/info`, `kiseki/driver/reg`, `kiseki/driver/configured`, `kiseki/driver/attach` |
| stop groups and inputs | `kiseki/group/join`, `kiseki/trigger/arm`, `kiseki/group/disarm`, `kiseki/group/list`, `kiseki/input/levels`, `kiseki/input/cfg` |
| pins and sensors | `kiseki/pin/toggle`, `kiseki/sensor/cfg` |
| thermal | `kiseki/thermal/info`, `kiseki/heater/cfg`, `kiseki/pwm/cfg`, `kiseki/heater/release` |
| eddy probe | `kiseki/eddy-probe/cfg`, `kiseki/eddy-probe/stream`, `kiseki/eddy-probe/stats` |
| LEDs | `kiseki/led/info` |

Topics:

| direction | topics |
|---|---|
| device to host | `kiseki/fault`, `kiseki/motion/credit`, `kiseki/sensor/batch`, `kiseki/trigger/fired`, `kiseki/trigger/alive`, `kiseki/group/stopped`, `kiseki/thermal/report`, `kiseki/eddy-probe/batch` |
| host to device | `kiseki/group/stop`, `kiseki/group/alive`, `kiseki/heater/set`, `kiseki/pwm/set`, `kiseki/led/write` |

Heater and fan commands are topics on purpose: the device's answer is the
applied duty in its next thermal report, and a request would block the
control loop on a round trip.

Every fixed-size message fits in `MIN_LINK_MESSAGE` (64 bytes), which every
link and device must accept (unit test `max_messages_fit`).

## Schema hash and identify

`SCHEMA_HASH` is an FNV-1a-64 hash computed at compile time over
`PROTOCOL_VERSION` and, for every endpoint and topic in declaration order,
its path, its key and its type schema. Any change to a type, a path or a key
changes the hash.

Connecting to a device takes two requests:

1. `kiseki/identify` returns `Identity` (`identity.rs`): schema hash,
   protocol version, device id and firmware version. Its key, request and
   reply layout are **frozen**, so a host can always read it, even from
   firmware built with a different schema.
2. If the hash and version match, `kiseki/describe` returns `DeviceInfo`:
   the device build hash (field `board_hash`), link kind and `Capabilities` (tick rate, motion tick, motor
   count, queue depth, inputs, stop-group slots, message limit, step limit)
   and a hash of the chip's unique id (`uid_hash`: fasthash64 with seed
   `0xA16231A7`, Katapult's own hash, so its low 6 bytes are the chip's
   Katapult CAN UUID; checked by the flash step against the UID read
   through the debug probe, and used to address the Katapult node of a
   CAN board). The meaning is folded into the schema hash by
   `SEMANTIC_REVISION`.

A mismatch is `HostError::SchemaMismatch`, with a message naming the device
and its firmware version and saying to reflash. In practice a schema-hash
mismatch means the host tool and the firmware were built from different
trees.

`PROTOCOL_VERSION` is 12 and, by the owner's decision, is not bumped for wire
changes until a test version is tagged; the hash guards mismatches meanwhile.

Small devices do not store the schema. For calls by name (`kiseki-device call`)
`kiseki-device` uses the schema built into it (`SchemaFile::current()`) when the
device reports the same hash; for any other hash it loads
`schema-out/kiseki-schema-<hash>.json`, written by `kiseki-schema-dump`.

## Framing

### Stream framing (USB CDC-ACM, UART, pty)

Code: [`crates/kiseki-link/src/cobs.rs`](../../crates/kiseki-link/src/cobs.rs)
(`encode`, `Decoder`, `crc16`); host link `serial.rs` `SerialLink`.

```text
0x00  COBS(message ++ crc16_le(message))  0x00
```

COBS removes zero bytes from the body, so `0x00` only ever delimits. A
receiver that starts mid-stream, or loses part of a frame, resynchronises at
the next zero. The CRC (CRC-16/CCITT-FALSE) catches a truncated frame glued
to the next one. Dropped frames are counted and not retransmitted.

The USB link is a standard CDC-ACM serial device, which gives a plain serial
port on every host OS. The firmware accepts messages up to 512 bytes
(`usb_link::MAX_MESSAGE`); the host side of a serial link accepts 4096
(`SERIAL_MTU`).

**Sessions.** A reply queued for one host session must not answer the next.
The firmware clears its transmit queue and decoder on a USB disconnect and
whenever DTR changes. The host starts its sequence numbers at a random value
per `Client` and drains stale input before `identify`.

### CAN framing

Code: [`crates/kiseki-link/src/can.rs`](../../crates/kiseki-link/src/can.rs)
(`Fragmenter`, `Reassembler`); host link `canlink.rs` `CanLink`.

Classic 8-byte frames with Kiseki's own split and reassembly (not ISO-TP).
Byte 0 of every frame holds a START bit, an END bit and a 4-bit frame
counter. A message of at most 6 bytes (`SINGLE_MAX`) fits one frame; longer
ones, up to 255 bytes (`MAX_MESSAGE`), span several. A per-message sequence
byte and the frame counter detect lost and duplicated frames.

Each device has a pair of 11-bit identifiers, `0x100 + 2N` (host to node N)
and `0x101 + 2N` (node N to host), for N in 0..=63. A device boots without a
node id and stays silent; the host's **discovery** assigns ids at every
start, addressing devices by a key derived from their unique id
(`kiseki_link::can_discovery`, host side `kiseki_host::can_discovery`,
device side `kiseki_fw_core::can_port`). The identifier map and the
discovery protocol are in `docs/protocol.md`, "CAN identifier map" and "CAN
discovery". A stop broadcast on identifier `0x000` is reserved and not
implemented.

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

On the host, `kiseki_host::inflight::InFlight` matches replies to requests
in order, so the 1-byte sequence number cannot alias: at most 128 tracked
requests are outstanding. These rules came out of a failure found on
hardware (four motors streaming over USB); the account is in
`docs/protocol.md`, "Transmit queue and reply matching".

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
  `InterruptPriority`, `InternalError`): those hold until the device resets
  (chapter 5).
* A triggered stop (chapter 8) is not a fault.

`FaultCode` in `kiseki-proto` documents every code, its severity and what
`detail` holds.

## Host-loss watchdog

Every command or configuration message restarts the device's host-loss
timer (`kiseki/host/timeout`; default `HOST_TIMEOUT_DEFAULT_MS` = 5 s,
settable from 1 s to 24 h, or off); reads never do (identify, describe,
`kiseki/clock`, position, status, statistics). Each endpoint and topic
declares which in its row in `kiseki-proto` (`Liveness`; the table is in
`docs/protocol.md` "Host liveness"). When it expires the device halts and
releases every driver, latching `HostLost` (`Shutdown`) if anything was
moving or enabled. A session's lifeline is `kiseki/host/alive`, a clock
exchange that counts: the machine layer's clients send it for every clock
sample (100 ms idle) and as a fire-and-forget request every
`HOST_ALIVE_INTERVAL` (250 ms) in long waits; every lifeline period is at
most a quarter of the 1 s minimum timeout (`LIFELINE_MAX_PERIOD`). A link-level disconnect (USB port closed)
stops motion at once but leaves the drivers enabled until the timeout, so a
quick reconnect does not drop an unbraked axis.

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
