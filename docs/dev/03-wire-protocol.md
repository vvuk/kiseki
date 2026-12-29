# 3. Wire protocol

The wire protocol carries requests, replies and one-way messages between
the host and one device over one link. This chapter explains how it is
built and why: the message format, how host and device agree that they
speak the same protocol, how messages are framed on USB and on CAN, how
motion is streamed under credit, and how a device reports faults. Read
[chapter 1](01-overview.md) first.

This chapter is a guide. The reference for every message, field and
rule is [`docs/protocol.md`](../protocol.md).

## The shape of the protocol

Five decisions shape everything below.

**The Rust types are the schema.** Every message is a Rust type in
`kiseki-proto`, encoded with `postcard`. There is no separate interface
description to keep in step with the code. Host and firmware compile the
same crate, so a message cannot be read differently at the two ends. One
firmware, for a chip too small for the code `serde` generates, has its own
encoder and decoder for these types, which tests hold to `postcard`
([protocol.md](../protocol.md#the-sensor-only-devices-codec)).

**Compatibility is checked, not negotiated.** A hash of the whole schema
is compiled into both sides. On connecting, the host reads the device's
hash and refuses to go further if it differs. There are no optional
features to discover and no version ranges to support: host and firmware
built from different trees simply do not talk, and the message says to
reflash.

**Nothing is retransmitted.** A link delivers each message whole and in
order, or loses it. A lost motion segment cannot be repaired by sending
it again later, because by then its moment has passed. So the protocol
detects loss with sequence numbers and treats it as a fault.

**The device never holds more than it has room for.** Motion travels as
one stream of segments per motor. The device tells the host how many
free slots each motor's queue has, and the host never sends more. This
*credit* replaces flow control in the link.

**A device is safe on its own.** Faults are typed, and the serious ones
latch on the device until the host clears them. A device that stops
hearing from its host stops its motors without being told.

## Layers

```mermaid
flowchart TB
    A["Message: header + postcard body<br/>kiseki-proto"]:::wire
    B["Link: whole datagrams, in order<br/>kiseki_link::Link"]:::wire
    C1["Stream framing: COBS + CRC-16<br/>USB CDC-ACM, UART, pty"]:::wire
    C2["CAN framing: split and reassemble<br/>classic 8-byte frames"]:::wire
    A --> B
    B --> C1
    B --> C2
```

The same messages run over USB and over CAN; only the framing below them
differs. The `Link` trait in `kiseki-link` hides the difference: it
sends and receives whole datagrams. A link that can lose data detects
and counts the loss, and the protocol's own sequence numbers decide what
the loss means.

## Messages

Every datagram is a header followed by a body.

| part | size | content |
|---|---|---|
| discriminant | 1 byte | the key width and the sequence number width |
| key | 1 byte | which endpoint or topic (`WireKey`) |
| sequence number | 1, 2 or 4 bytes | chosen by the sender of a request; the reply echoes it |
| body | the rest | the message type, encoded with `postcard` |

The host always sends 1-byte sequence numbers, so its header is 3 bytes.
Devices accept all three widths. The header bytes are those of a
postcard-rpc `VarHeader` with a 1-byte key; a header with a wider key is
rejected. `decode` also rejects trailing bytes after the body.

The code is in
[`crates/kiseki-proto/src/lib.rs`](../../crates/kiseki-proto/src/lib.rs):
`Header`, `encode`, `encode_with_header`, `split` and `decode`.

### Endpoints and topics

An *endpoint* is a request with a reply. The request and the reply use
the same key, travelling in opposite directions. A *topic* is a one-way
message.

Keys are assigned by hand, next to each declaration in the
`kiseki_endpoints!` and `kiseki_topics!` tables. A key never depends on
a path or a type, so renaming a message never moves it. A compile-time
check, `KEYS_UNIQUE`, rejects two messages with the same key in one
direction.

| keys | use |
|---|---|
| `0x00` | the error reply (`ERROR_KEY`), for an unknown key or a body that does not decode |
| from `0x01` | endpoints; the highest assigned today is `0x3d` |
| from `0x40` | topics from device to host; the highest today is `0x50` |
| from `0x60` | topics from host to device |

The tables state only where each range starts. A retired key, such as
`0x16`, is never given to another message.

The endpoints by area, as declared in `ENDPOINTS`:

| area | endpoints |
|---|---|
| identity and system | `kiseki/identify`, `kiseki/describe`, `kiseki/chip-id`, `kiseki/clock`, `kiseki/host/alive`, `kiseki/host/timeout`, `kiseki/system/info`, `kiseki/system/timing`, `kiseki/link/stats`, `kiseki/bootloader/enter` |
| motion | `kiseki/motion/start`, `kiseki/motion/enq`, `kiseki/motion/end`, `kiseki/motion/pos`, `kiseki/halt`, `kiseki/fault/clear` |
| motors and drivers | `kiseki/motor/enable`, `kiseki/motor-group/set`, `kiseki/motor-group/get`, `kiseki/driver/info`, `kiseki/driver/reg`, `kiseki/driver/configured` |
| stop groups and inputs | `kiseki/group/join`, `kiseki/trigger/arm`, `kiseki/group/disarm`, `kiseki/group/list`, `kiseki/input/levels`, `kiseki/input/cfg` |
| pins and sensors | `kiseki/pin/toggle`, `kiseki/sensor/cfg` |
| thermal | `kiseki/thermal/info`, `kiseki/heater/cfg`, `kiseki/pwm/cfg` |
| eddy probe | `kiseki/eddy-probe/cfg`, `kiseki/eddy-probe/stream`, `kiseki/eddy-probe/stats` |
| load cell | `kiseki/load-cell/cfg`, `kiseki/load-cell/stream` |
| accelerometer | `kiseki/accel/cfg`, `kiseki/accel/stream` |
| LEDs | `kiseki/led/info` |

The topics, as declared in `TOPICS_OUT` and `TOPICS_IN`:

| direction | topics |
|---|---|
| device to host | `kiseki/fault`, `kiseki/motion/credit`, `kiseki/sensor/batch`, `kiseki/trigger/fired`, `kiseki/trigger/alive`, `kiseki/group/stopped`, `kiseki/thermal/report`, `kiseki/eddy-probe/batch`, `kiseki/accel/batch` |
| host to device | `kiseki/group/stop`, `kiseki/group/alive`, `kiseki/heater/set`, `kiseki/pwm/set`, `kiseki/led/write` |

Heater and fan commands are topics on purpose. A request would hold the
control loop for a round trip, and the device's answer, the duty it
applied, arrives anyway in its next thermal report.

### Message size

Every message of fixed size fits in `MIN_LINK_MESSAGE`, 64 bytes, which
every link and every device must accept; a unit test checks it. A device
reports the largest message it accepts in `Capabilities::max_message`.
The host sizes variable traffic, such as dynamic calls, to the smaller
of that and the link's own limit (`Link::mtu`).

## Connecting: identify and the schema hash

`SCHEMA_HASH` is a 64-bit FNV-1a hash computed at compile time. It
covers `PROTOCOL_VERSION`, a `SEMANTIC_REVISION` for meanings the types
cannot show, and, for every endpoint and topic, its path, its key and its
type schema. Any change to a type, a path or a key changes the hash.

`PROTOCOL_VERSION` is not raised for wire changes until a test version
is tagged. Until then the hash alone tells two schemas apart.

A host connects to a device in two steps (`kiseki_host::Client::identify`):

1. It sends `kiseki/identify`. The reply, `Identity`, carries the
   protocol version, the schema hash, the build hash, the device id, the
   firmware version and the image id.
2. If the schema hash and the protocol version match its own, the host
   sends `kiseki/describe`. The reply, `DeviceInfo`, carries the link
   the image was built for, the `Capabilities` and `uid_hash`, a hash of
   the chip's unique id. The capabilities include the tick rate, the
   motion tick, the motor count, the queue depth, the inputs, the
   stop-group slots, the message limit and the step limit.

A hash mismatch is `HostError::SchemaMismatch`. Its message names the
device and its firmware version and says to reflash: the host program
and the firmware were built from different trees. A version mismatch is
`HostError::VersionMismatch`.

The machine layer then compares the build hash with the one it computes
from the printer config, and refuses a device built from another board
file, for another link or with other options (`BoardMismatch`,
`LinkMismatch`).

### The frozen surface

Identify must work across schemas, or a host could not even say which
device needs reflashing. So the header format, the stream and CAN
framing, and three exchanges never change, whatever the schema:

* `kiseki/identify`, key `0x01`. Its reply may gain fields only at the
  end, and a host ignores the ones it does not know.
* `kiseki/bootloader/enter`, key `0x1e`, so that `ks-fw flash` can send
  a board on any schema to its bootloader.
* `kiseki/chip-id`, key `0x1d`, which returns `uid_hash` on any schema.

The module documentation of `kiseki_proto::identity` and "Identify: the
stable part" in `docs/protocol.md` give the exact bytes.

`uid_hash` uses Katapult's hash function, so its low 6 bytes are the
chip's Katapult CAN UUID. The flash step uses it to address a CAN board's
Katapult node, and to check that a debug probe is wired to the board it
means to flash.

Devices do not store their schema. For calls by name, `ks-device call`
uses a schema file, `kiseki-schema-<hash>.json`, written by
`ks-schema-dump`.

## Framing

### Stream framing

USB CDC-ACM, UART and the simulator's pty carry a byte stream, which the
stream framing cuts into datagrams:

```text
0x00  COBS(message ++ crc16_le(message))  0x00
```

COBS removes every zero byte from the body, so `0x00` appears only as a
delimiter. A receiver that starts in the middle of a stream, or loses
part of a frame, finds its place again at the next zero. The CRC catches
a truncated frame that was joined to the next one. Bad frames are
counted and dropped.

The USB link is a standard CDC-ACM serial device, so every host
operating system sees it as a plain serial port. The STM32 firmware
accepts messages of up to 512 bytes (`usb_link::MAX_MESSAGE`). The host
side of a serial link accepts 4096 (`SERIAL_MTU`).

A reply queued for one host session must never answer the next. The
firmware therefore starts a new session, clearing its decoder and the
old session's replies, when USB is reconfigured or reset and whenever
DTR changes. The host starts its sequence numbers at a random value for
each `Client`, and drains stale input before it sends identify.

The code is in
[`crates/kiseki-link/src/cobs.rs`](../../crates/kiseki-link/src/cobs.rs)
(`encode`, `Decoder`, `crc16`); the host's serial link is `SerialLink`
in `serial.rs`.

### CAN framing

Kiseki uses classic CAN frames of 8 data bytes, and splits and
reassembles messages itself rather than using ISO-TP. Byte 0 of every
frame holds a START bit, an END bit and a 4-bit frame counter. A message
of at most 6 bytes fits in one frame; longer messages, up to 255 bytes,
span several. Each message also carries a sequence byte in its first
frame. Together with the frame counter it detects lost and duplicated
frames.

Each device uses a pair of 11-bit identifiers: `0x100 + 2N` from the
host to node `N` and `0x101 + 2N` back, for `N` from 0 to 63. A device
boots without a node number and stays silent. At every start the host
runs *discovery*: it finds each device by a key derived from its unique
id and assigns its node number. The identifier map and the discovery
protocol are in `docs/protocol.md`.

The code is in
[`crates/kiseki-link/src/can.rs`](../../crates/kiseki-link/src/can.rs)
(`Fragmenter`, `Reassembler`) and `can_discovery.rs`; the host's CAN link
is `CanLink` in `canlink.rs`.

## Streams and credit

Motion travels as one *stream* per motor.

```mermaid
sequenceDiagram
    participant H as Host
    participant D as Device
    H->>D: motion/start (seq n, start tick)
    D-->>H: EnqueueAck (free, completed)
    H->>D: motion/enq (seq n+1)
    D-->>H: EnqueueAck
    Note over H,D: the host stops when free slots reach 0
    D-->>H: Credit topic (free, completed)
    H->>D: motion/enq ...
    H->>D: motion/end (last segment, ends at rest)
    D-->>H: EnqueueAck
    D-->>H: Credit topic when the motor stops
```

* The first segment goes to `kiseki/motion/start`, with the absolute
  device tick at which the stream begins. Middle segments go to
  `kiseki/motion/enq` and the last to `kiseki/motion/end`. The endpoint
  says where a segment stands in its stream; no field in the body does.
* Each segment carries an 8-bit sequence number, per motor, which must
  be the previous one plus one. Any other is refused with the number the
  device expects, and the queue runs on. The host sends from that number
  again ([protocol.md](../protocol.md), "Lost segments").
* *Credit* is the number of free slots in the motor's queue on the
  device. Its size is `Capabilities::queue_depth`: 127 on the STM32 and
  RP2040 firmware and in the simulator, 64 on the STM32F103, 2 on an
  RP2040 without motors (the Eddy USB).
  Every enqueue reply carries `free` and `completed`. The `Credit` topic
  only wakes the host up. The device sends it when the free slots have
  grown by a quarter of the queue since its last report, and when the
  motor stops.
* The end segment must leave the motor at rest, within
  `END_D1_TOLERANCE`. A queue that runs empty after an end segment is a
  clean stop; one that runs empty without it raises `QueueUnderrun`.
* A segment refused for any other reason ends the stream on the host. The
  reasons for a refusal are the variants of `EnqueueError`, such as
  `BadStart`, `StartInPast`, `BadSegment`, `QueueFull`, `MotorDisabled`,
  `DriverUnconfigured`, `GroupStopped` and `Faulted`.

Position is never sent with a segment. Both sides compute it with the
same integer arithmetic ([chapter 4](04-motion.md)), and the host's
mirror predicts the device exactly.

## Replies and the transmit queue

Everything a device sends passes through one bounded transmit queue: 8
datagrams on the STM32 firmware (`outbox::TX_SLOTS`). Three rules decide
what happens when it fills.

* **A reply is never dropped.** Topics are queued through
  `Outbox::grant_topic`, which refuses while only `REPLY_RESERVE` (2)
  slots remain free. A firmware task that answers a request waits for a
  free slot before it handles the request, so further requests wait on
  the link.
* **Topics the protocol relies on are sent again.** A refused `Credit`,
  fault record, trigger report, group-stopped report or eddy probe batch
  is retried later. Thermal reports and sensor batches are periodic, so a
  refused one is dropped and counted (`Outbox::grant_topic` in
  `kiseki-fw-core`).
* **A bulk stream holds at most one slot.** Accelerometer batches are
  queued through `Outbox::grant_stream`, which refuses while anything
  else is queued (`STREAM_QUEUED_MAX`). A stream the link cannot carry
  loses its own samples, counted, and never takes the other topics'
  slots.

On the host, `kiseki_host::inflight::InFlight` matches replies to
requests in order. At most 128 requests are outstanding
(`MAX_IN_FLIGHT`), so a 1-byte sequence number is never ambiguous.

## Faults, halt and clear

A device reports an error as a `Fault` on the `kiseki/fault` topic. A
fault has a source, a code (`FaultCode`), a severity, the device tick at
which it was raised, and a `detail` word whose meaning depends on the
code.

| severity | effect on the device |
|---|---|
| `Warning` | reported only; for example `HeaterDeadline` |
| `Pause` | reported; the host should pause the job |
| `StopMotion` | all motion stops, the queues are discarded, the heaters go off, and the fault latches; motion and pin requests are refused with `Faulted` |
| `Shutdown` | as `StopMotion`, and the drivers are released |

`kiseki/halt` stops all motion and discards the queues. It does not
clear a latched fault, so a halt cannot hide one.

`kiseki/fault/clear` clears the latched fault and returns it. It clears
nothing while the device is in a *lock-out*: a fault that holds until the
device resets. The lock-out faults are `TickOverrun`, `BootCheck`,
`InterruptPriority` and `InternalError`, and, for the DMA step output,
`StepGateClosed`, `StepStreamStopped` and `StepRingOverflow`.
[Chapter 5](05-firmware-architecture.md) explains each.

A triggered stop is not a fault ([chapter 8](08-triggered-stops.md)).

`FaultCode` in `kiseki-proto` documents every code, its severity and the
meaning of `detail`.

## The host-loss timer

Each device runs a timer that notices when its host has gone. It boots
at 5 s (`HOST_TIMEOUT_DEFAULT_MS`). `kiseki/host/timeout` sets it to any
value from 1 s to 24 h, or turns it off.

Only a message that commands or configures the device restarts the
timer. A read never does: identify, describe, the clock, position,
inputs, status and statistics. Otherwise a program that only watched a
board could keep a dead host's drivers energised. Each endpoint and
topic declares which kind it is in its table row, as a `Liveness`:

| `Liveness` | meaning |
|---|---|
| `Counts` | a command; it restarts the timer |
| `Never` | a read; it never does |
| `OnWrite` | a read-or-write request, such as a driver register access; it restarts the timer only when it writes |

A host session keeps the timer from expiring with its *lifeline*,
`kiseki/host/alive`. This is a clock exchange, like `kiseki/clock`, that
counts as a command. A session's clock samples go through it
(`Client::clock_sample`), and during a long wait the host sends it at
least every 250 ms (`kiseki_host::HOST_ALIVE_INTERVAL`). A tool without
a session, such as `ks-device`, samples with `kiseki/clock`, which
leaves the timer alone.

When the timer expires, the device halts motion and turns every heater
off and disarms it. If anything was active (a motor moving or enabled,
a queued segment, a scheduled pin or a heater), it also latches the
fault `HostLost` with severity `Shutdown`, which releases every driver
(`HouseCore::run_host_watch` in `kiseki-fw-core`).

A link-level disconnect, such as a closed USB port, is handled
differently. Motion stops at once, but the drivers stay enabled until
the timer expires, so a quick reconnect finds the motors still holding.

## Invariants

These hold everywhere in the protocol, and a change that breaks one is a
design change:

* Nothing but CAN discovery and the frozen exchanges passes before the
  schema hash has matched.
* The host never sends more segments than it has credit for.
* A stream that has not been ended never runs dry.
* A device never drops a reply, and a new host session never receives an
  old one.
* Position is never sent per segment; both sides compute it.

## Where the code is

| what | where |
|---|---|
| types, tables, hash, codec | `crates/kiseki-proto/src/lib.rs`, `identity.rs`, `boot_check.rs` |
| schema file for calls by name | `crates/kiseki-proto/src/schema_file.rs`, `src/bin/schema_dump.rs` |
| links and framing | `crates/kiseki-link/src/`: `lib.rs`, `cobs.rs`, `can.rs`, `can_discovery.rs`, `serial.rs`, `canlink.rs`, `mem.rs`, `vlink.rs` |
| device request handling | `LinkCore` in `crates/kiseki-fw-core/src/link.rs` |
| the sensor-only device's messages and codec | `crates/kiseki-fw-core/src/sensor_codec.rs` |
| host client | `Client::identify` and `Client::request` in `crates/kiseki-host/src/lib.rs`, and `inflight.rs` |
| firmware transmit queue | `fw/kiseki-fw-stm32/src/outbox.rs`, `usb_link.rs`, `can_link.rs` |
