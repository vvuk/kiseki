# Wire protocol (version 1, as implemented)

Source of truth is the code; this doc explains it and records why.

| concern | code |
|---|---|
| types, endpoints, topics, schema hash, codec | `crates/bullet-proto/src/lib.rs` |
| schema file dump/load | `crates/bullet-proto/src/schema_file.rs`, bin `bullet-schema-dump` |
| `Link` trait | `crates/bullet-link/src/lib.rs` |
| CAN framing | `crates/bullet-link/src/can.rs`, `canlink.rs`, `socketcan_io.rs` |
| device side | `crates/bullet-fw-core/src/lib.rs` |
| host client, streamer, clock | `crates/bullet-host/src/{lib,motion,clock}.rs` |
| dynamic (JSON) calls | `crates/bullet-host/src/dynamic.rs` |
| end-to-end tests | `crates/bullet-host/tests/e2e.rs` |

## Encoding and header

- Bodies are `postcard`. The Rust types in `bullet-proto` (no_std) are the
  schema; there is no separate IDL.
- Endpoints and topics are declared with `postcard-rpc` macros. Only its
  macros, keys and header format are used. Each datagram is one
  `postcard-rpc` `VarHeader` (1 discriminant byte + key + sequence number)
  followed by the body.
- Bullet sends 1-byte keys and 1-byte sequence numbers (`KEY_KIND = Key1`),
  so the header is 3 bytes. A unit test proves 1-byte keys are collision-free
  per direction. Devices accept any key width and reply at the request's key
  width, echoing its sequence number.
- `decode` rejects trailing bytes after the body.
- Unknown key or undecodable body: device replies with the postcard-rpc
  standard error (`ERROR_KEY`, `WireError::UnknownKey` / `DeserFailed`).
- The host uses its own synchronous client (`bullet_host::Client`), not
  postcard-rpc's tokio `HostClient`. Reason recorded in code only by
  reference ("see README"), and that README text no longer exists; the
  evident reason is a synchronous, link-generic client usable from tests and
  the simulator. OPEN whether the daemon keeps it.
- Point-to-point per link, no routing layer. `ergot` was considered and held
  in reserve; judged unnecessary for point-to-point links.

## Schema hash and version

- `SCHEMA_HASH`: FNV-1a-64 over `PROTOCOL_VERSION` and every (path, key) in
  `ALL_KEYS` order. Keys are derived from path and type schema, so any type
  change changes the hash.
- `PROTOCOL_VERSION = 1`: bumped for semantic changes the hash cannot see.
- At `Identify` the host rejects a hash mismatch (`HostError::SchemaMismatch`)
  or version mismatch. Small chips do not store the schema; the host looks up
  `schema-out/bullet-schema-<hash>.json` (written by `bullet-schema-dump`) for
  dynamic calls (`bullet-cli call`).
- Capability negotiation is via `Capabilities` in the `Identify` reply.

## Endpoints (host -> device request, device reply)

| path | request | response |
|---|---|---|
| `bullet/identify` | `()` | `DeviceInfo { schema_hash, protocol_version, caps }` |
| `bullet/clock` | `()` | `ClockSample { tick }` |
| `bullet/pin/toggle` | `ScheduleToggle { pin, tick }` | `Result<(), PinError>` |
| `bullet/sensor/cfg` | `SensorConfig { sensor, interval_ticks }` | `Result<(), SensorError>` |
| `bullet/motion/start` | `StreamStart { motor, seq, start, end, segment }` | `Result<EnqueueAck, EnqueueError>` |
| `bullet/motion/enq` | `EnqueueSegment { motor, seq, segment }` | same |
| `bullet/motion/end` | `EnqueueSegment` | same |
| `bullet/motion/pos` | `GetPosition { motor }` | `Result<PositionReport, MotorError>` |
| `bullet/halt` | `Halt` | `HaltAck { tick }` |
| `bullet/fault/clear` | `ClearFault` | `ClearFaultAck { tick, cleared: Option<Fault> }` |

Topics, device -> host: `bullet/fault` (`Fault`), `bullet/motion/credit`
(`Credit`), `bullet/sensor/batch` (`SensorBatch`, 8 samples, dummy sensors).
No host -> device topics.

`Capabilities`: `tier`, `tick_rate_hz`, `motion_tick_ticks`,
`max_segment_order`, `motors`, `queue_depth`, `pins`, `pin_schedule_depth`,
`sensors`, `max_message`. NOTE: `tier` (`Sensor`/`Motion`/`Full`) is stale;
the tier concept was dropped in favour of a per-board `constrained` flag
(see [decisions.md](decisions.md)). Removing it from the wire is not yet done.

## Time

- Device ticks are wrapping `u32`; ordering uses `tick_diff(a, b) = (a - b) as
  i32`. The host extends ticks to u64 (`clock::TickExtender`, valid while
  observations are < 2^31 ticks apart). PROVISIONAL.
- Clock model (`clock::ClockModel`): each `GetClock` gives (send, tick,
  receive); the midpoint is the host time of the reading; least-squares fit
  `tick = offset + rate * t` over a sliding window, preferring low-RTT
  samples. No outlier rejection beyond RTT filtering (PROVISIONAL).
- A clock model is required for streaming (`Streamer::new` takes one); there
  is no no-clock fallback.

## Link

`trait Link { mtu(); send(&[u8]); try_recv(&mut [u8]) -> Option<usize> }`,
non-blocking, usable in firmware. `BlockingLink` (std) adds `recv_timeout`.
Semantics: datagrams up to `mtu` delivered whole and in order, or not at all;
a lossy link detects and counts loss, and upper-layer sequence numbers decide
what it means. Implementations: `mem::link_pair`, `mem::can_pair` (in-memory
CAN with fault injector), `canlink::CanLink` over any frame I/O, SocketCAN.

### CAN framing (PROVISIONAL)

Classic 8-byte frames, our own split/reassembly (not ISO-TP). CAN is a plain
transport; a native CAN fast path is deferred. Frame byte 0:

```
bit 7 START   bit 6 END   bits 5-4 reserved (0)   bits 3-0 frame counter (+1 mod 16 per frame on this id)
```

- Single frame `START|END`: `[hdr, mseq, data 0..=6]` (<= 6 data bytes, `SINGLE_MAX`).
- `START`: `[hdr, mseq, total_len (7..=255), data 0..5]`, always 8 bytes.
- Continuation / `END`: `[hdr, data 1..=7]`.
- `mseq`: message sequence, +1 mod 256 per message on this id.
- Loss detection: frame counter gap (drop partial, resync at next START);
  `mseq` gap on START (whole messages lost); length mismatch at END.
  Duplicates (same counter, same START mseq or identical continuation) are
  dropped. Undetectable: simultaneous loss of a multiple of 256 messages and
  of 16 frames; protocol sequence numbers cover that.
- Max message 255 bytes (`MAX_MESSAGE`); this is the CAN link MTU.
- Default ids in CLI/sim: host sends on 0x100, device on 0x101.
- USB-CAN bridge boards forward at the CAN frame level; the host does framing
  and talks to every device directly (decided 2026-11-25).

## Message size

- `MIN_LINK_MESSAGE = 64`: every link and device must accept it; every
  fixed-size message fits (unit-tested `max_messages_fit`).
- Device reports its receive limit in `Capabilities::max_message` (clamped to
  >= 64). Host sends nothing larger than `min(link mtu, device limit)`.
- `EnqueueAck` reply always fits one CAN frame (6 bytes, tested).

## Streams (per motor)

- First segment: `bullet/motion/start` with absolute device `start` tick.
  Middle: `bullet/motion/enq`. Last: `bullet/motion/end`, or `start` with
  `end: true` for a one-segment stream. The stream position is carried by the
  key, not a body byte.
- Sequence: per-motor wrapping `u8`, must be previous + 1. A gap raises a
  `SequenceGap` `StopMotion` fault (`detail = expected << 16 | got`) and
  returns `EnqueueError::SequenceGap`. A start on an idle motor may use any
  `seq` and resets the sequence (after clean stop, halt, or clear-fault).
- A start on a busy motor is a plain `BadStart` rejection, no fault, whatever
  its seq. `enq`/`end` on an idle motor, or any segment after an end segment
  that has not finished, is `BadStart`.
- `StartInPast`: start tick already passed. `BadSegment`: order above
  `max_segment_order` or outside evaluator ranges (validated against the
  queue tail position). `QueueFull`: host exceeded credit.
- End at rest: the end segment must leave |next per-tick delta| <=
  `END_D1_TOLERANCE` (2^-12 µstep/tick), else `EndNotAtRest`. The device
  drops that residual at the stop; position is untouched. Host helper:
  `motion::decel_to_rest`.
- Empty queue after an end segment = clean stop. Empty queue without the end
  flag = `QueueUnderrun` `StopMotion` fault, even at rest. Reason: moves are
  synchronised across devices, so one device silently stopping is unsafe.
- The host releases only motion planned to rest (design rule).

## Credit

- Queue depth is per motor, reported as `queue_depth`; host requires
  `2..=127` (`MAX_QUEUE_DEPTH`, keeps 8-bit wrapping seq and completion count
  unambiguous) and rejects others at identify (`HostError::QueueDepth`).
- Every enqueue reply carries `free` and `completed` (wrapping u8, segments
  completed since boot).
- `bullet/motion/credit` is only a wake-up, not per segment: sent when free
  slots grew by >= depth/2 since the last ack/Credit, or when the motor stops
  (end, halt, fault). A failed send is retried on the next poll.

## Streamer liveness (host)

`motion::Streamer` (`run`, `timing`):
- `window` = shortest run time of depth/2 consecutive segments. The host
  predicts the device stream tick from the clock model and probes
  `bullet/motion/pos` once it is `slack = window/4` (clamped 5 ms..1 s) past
  when the next report was due. Completions are inferred from the probe, so a
  lost Credit costs one probe, not an underrun.
- Stall: 5 x window (>= 200 ms) without the stream tick advancing, counted
  from the start instant (long start leads are not stalls); override with
  `stall_timeout`.
- Results: early stop without fault -> `StreamStopped`; stream tick not
  advancing -> `Stalled`; unresponsive device -> `Timeout`.
- Every `check_every` segments and at the end, the host compares
  `PositionReport.position` with its mirror bit-exactly
  (`HostError::PositionMismatch`). This is the periodic position-at-tick
  integrity check.

## Faults, halt, clear-fault

- `Fault { source: System|Protocol|Motor(n)|Pin(n)|Sensor(n), code, severity,
  tick, detail }`. Codes: `QueueUnderrun`, `SequenceGap`, `Late`,
  `BadMessage`, `TxOverflow`. Severity ordered `Warning < Pause < StopMotion
  < Shutdown`.
- Severity >= `StopMotion`: all motors stop, scheduled toggles discarded,
  first such fault latched; motion and pin requests then return `Faulted`.
- `bullet/halt`: stop all motion, discard queues and toggles; a latched fault
  stays latched so a halt cannot mask it.
- `bullet/fault/clear`: re-arm, returns the cleared fault.
- After a halt the host re-anchors: reads position and starts a new stream
  from it (design rule; the start-resets-sequence behaviour supports it, no
  host-side recovery logic exists yet).
- Halts go through the host. PROPOSED/accepted accelerator, not implemented:
  idempotent CAN halt broadcast (group number + sequence).
- The host does not reattach to running firmware; firmware resets when the
  host resets. Not implemented yet.
- Detailed fault behaviour (which faults pause vs stop, recovery): OPEN.

## Measured sizes

Measured averages, not guarantees. `cargo test -p bullet-host --test e2e
wire_size_realistic -- --nocapture` prints them (re-verified 2026-11-25):

| profile | avg bytes | max bytes | avg frames | max frames |
|---|---|---|---|---|
| e2e planner (±0.8 µstep/tick, 20..60-tick segments) | 13.96 | 15 | 2.98 | 3 |
| printer-like (10 kHz motion tick, ±38.4 µstep/tick, 10..200 ticks) | 17.32 | 19 | 3.00 | 3 |
| worst-case `EnqueueSegment` | 40 | 40 | 6 | 6 |

`PositionReport` is 25..29 bytes (4..5 frames). Device state measured on the
host: 1,672 B device state, 48 B queue slot; thumbv6m numbers pending
(bean blt-32c6).

## Limits and constants

| constant | value | where |
|---|---|---|
| `PROTOCOL_VERSION` | 1 | bullet-proto |
| `MIN_LINK_MESSAGE` | 64 B | bullet-proto |
| `MAX_QUEUE_DEPTH` | 127 | bullet-proto |
| `SENSOR_BATCH_LEN` | 8 (PROVISIONAL) | bullet-proto |
| CAN `MAX_MESSAGE` | 255 B | bullet-link::can |
| `MAX_SENSORS` | 2 (PROVISIONAL) | bullet-fw-core |
| sim defaults | 10 MHz tick, 500 ticks/motion tick, 75 ppm drift, start tick 0xC000_0000, 2 motors, queue 16, 8 pin slots | bullet-sim |

Evaluator limits are in [motion.md](motion.md).

## Not yet

EtherCAT is a different abstraction (actuator level, CiA 402 drives); intent
OPEN. USB link: in progress for the first board (bean blt-afx2).
