# Wire protocol (version 12, as implemented)

Source of truth is the code; this doc explains it and records why.

| concern | code |
|---|---|
| types, endpoints, topics, schema hash, codec | `crates/kiseki-proto/src/lib.rs` |
| schema file dump/load | `crates/kiseki-proto/src/schema_file.rs`, bin `ks-schema-dump` |
| `Link` trait | `crates/kiseki-link/src/lib.rs` |
| CAN framing | `crates/kiseki-link/src/can.rs`, `canlink.rs`, `socketcan_io.rs` |
| device side | `crates/kiseki-fw-core/src/lib.rs` |
| host client, streamer, clock | `crates/kiseki-host/src/{lib,motion,clock}.rs` |
| triggered stops: device / host relay and move | `crates/kiseki-fw-core/src/{lib,groups}.rs` / `crates/kiseki-host/src/{relay,trigger}.rs` |
| motor enable, driver register bus: device / TMC2209 codec / host | `crates/kiseki-fw-core/src/lib.rs` / `crates/kiseki-fw-core/src/tmc_uart.rs` / `crates/kiseki-host/src/tmc2209.rs` |
| thermal: device / host | `crates/kiseki-fw-core/src/thermal.rs` / `crates/kiseki-machine/src/peripherals.rs`, `heater.rs` (design: [thermal.md](thermal.md)) |
| dynamic (JSON) calls | `crates/kiseki-host/src/dynamic.rs` |
| end-to-end tests | `crates/kiseki-host/tests/e2e.rs`, `tests/triggered.rs` |

## Encoding and header

- Bodies are `postcard`. The Rust types in `kiseki-proto` (no_std) are the
  schema; there is no separate IDL.
- Endpoints and topics are declared with Kiseki's own macros
  (`kiseki_endpoints!`, `kiseki_topics!` in `kiseki-proto`) that implement
  postcard-rpc's `Endpoint`/`Topic` traits (whose 8-byte path+schema keys
  only feed the schema hash) and assign each endpoint/topic an explicit
  **1-byte message key** (`WireKey`) next to its declaration (protocol 12,
  PROPOSED). An endpoint's request and response share its key (they travel
  in opposite directions). Assignment: endpoints `0x01..`, device -> host
  topics `0x40..`, host -> device topics `0x60..`, `0x00` the error reply.
  A `const` assertion rejects a duplicate key within a direction at
  compile time, so a name never changes for key reasons and adding an
  endpoint is a deliberate key assignment.
- Each datagram is one `Header` (1 discriminant byte + 1-byte key +
  sequence number; the same bytes as a postcard-rpc `VarHeader` with a
  1-byte key) followed by the body; with a 1-byte sequence number the
  header is 3 bytes. A header with a wider key is rejected as malformed.
  Replies echo the request's sequence number (any width).
- `decode` rejects trailing bytes after the body.
- Unknown key or undecodable body: device replies with the postcard-rpc
  standard error body under `ERROR_KEY` (`0x00`; `WireError::UnknownKey` /
  `DeserFailed`).
- Endpoints an image cannot serve are compiled out of it and answer
  `UnknownKey` like any unknown key (ksk-npum; user decision 2026-12-05:
  no special error for them): `kiseki/eddy-probe/cfg`, `/stream` and
  `/stats` in an image without a probe bus (fw-core
  `EddyProbes::EDDY_PROBE`), `kiseki/sensor/cfg` in an image whose HAL
  has no raw sensors (`Sensors::SENSORS`, false on every real board; the
  sensor chore does nothing there), `kiseki/pin/toggle` in an image
  without schedule slots (`P` = 0: an STM32 image without
  `spare-pins`, and the RP2040). The simulator serves them all.
  The schema and `SCHEMA_HASH` are unchanged. A host sees `UnknownKey`
  there only for a request the image was not built for: an eddy probe
  configured on a device whose image has no probe bus (bring-up warns
  `eddy probe ...: device wire error: UnknownKey; Z homing with the eddy
  probe is refused`; `cargo fw` from the config builds the bus, and
  the build-hash check refuses a mismatched image first), or
  `ks-device sync-toggle` on an image without spare pins. No host
  code sends `kiseki/sensor/cfg`.
- The host uses its own synchronous client (`kiseki_host::Client`), not
  postcard-rpc's tokio `HostClient`: a synchronous, link-generic client
  (no async runtime) usable over any datagram link, from tests and the
  simulator. OPEN whether the daemon keeps it.
- Point-to-point per link, no routing layer. `ergot` was considered and held
  in reserve; judged unnecessary for point-to-point links.

## Schema hash and version

- `SCHEMA_HASH`: FNV-1a-64 over `PROTOCOL_VERSION` and, per message in
  declaration order (endpoint request, response, then device -> host and
  host -> device topics), its path, assigned 1-byte key and postcard-rpc
  schema key (path + type schema). Any type, path or key change changes the
  hash.
- `SEMANTIC_REVISION = 1` (`kiseki-proto`): meanings the types cannot
  show, folded into `SCHEMA_HASH` (as `"semantic-revision"` and the value,
  after the protocol version; revision 0 adds nothing) while
  `PROTOCOL_VERSION` stays frozen (user decision: no bump before a test
  version is tagged). 1: `DeviceInfo::uid_hash` is fasthash64 of the chip
  id (ksk-z91r, user decision 2026-12-02). A firmware from before a
  revision has another schema hash, so the host treats it as another
  schema.
- `PROTOCOL_VERSION = 12`: bumped for semantic changes the hash cannot see
  (and with wire changes; 2 removed `Capabilities::tier`, 3 added
  `DeviceInfo::board_hash` and `DeviceInfo::link`, 4 added stop groups and
  triggers, `Capabilities::{inputs, groups}`, `EnqueueError::GroupStopped`,
  `FaultSource::Group`, `FaultCode::KeepaliveLost`; 5 added
  `GroupError::{GroupBusy, MotorBusy, BadParameter}`,
  `EnqueueError::GroupNotArmed`, `StopCause::Disarm`, renamed
  `group/join` to `group/member` (1-byte key collision), and changed
  semantics: a fired trigger repeats `Triggered` instead of alive, disarm
  while moving stops; 6 added `GroupError::{AlreadyJoined, AlreadyArmed}`
  and `kiseki/group/list` -> `GroupList`; 7 added `kiseki/motor/enable`,
  `kiseki/driver/info`, `kiseki/driver/reg`, `PositionReport::enabled`,
  `EnqueueError::MotorDisabled`, and changed semantics: drivers are
  enabled only on request, no longer while a stream exists; 8 added
  `kiseki/driver/configured`, `DriverInfo::configured`,
  `EnqueueError::DriverUnconfigured`, `EnableError::{NotConfigured,
  DriverBusy}`, `GroupError::NotConfigured`, `DriverError::{MotorActive,
  NotWritten}`, and the configuration gate; 9 added `kiseki/host/timeout`,
  `HostTimeout`, `HostTimeoutError`, `FaultCode::HostLost` and the
  host-loss watchdog; 10 added `Capabilities::max_steps_per_tick` and
  `kiseki/input/levels` -> `InputLevels`; 11 renamed the project, so every
  path prefix `bullet/` became `kiseki/`, and renamed `pin/toggle` to
  `pin/schedule` and `group/alive` to `group/keepalive` (1-byte key
  collisions created by the new prefix); 12 replaced hash-derived keys by
  hand-assigned 1-byte keys and restored the natural names
  `kiseki/pin/toggle`, `kiseki/group/join`, `kiseki/group/alive`,
  `kiseki/group/stopped` and `kiseki/driver/info` (code had
  `kiseki/motor/configured`)). Schema hash of version 12:
  `0xfe805e1e10418d60` since the stable identify (2026-11-26: `kiseki/identify`
  -> `Identity`, new `kiseki/describe` -> `DeviceInfo`); before that
  `0x373e167c31032d4f` since `kiseki/input/cfg` (2026-11-27; by user
  decision wire changes do not bump `PROTOCOL_VERSION` until a test version
  is tagged, the hash changes by itself), before that `0x847039bf35d41854` (11: `0x16b2c1b2be62d306`, 10: `0x05ec709907db5e5a`, 9: `0x8c3d3c7ab6a09f90`, 8: `0xc9842e6921280995`, 7: `0xb2f452a5b030a9e3`, 6:
  `0xe238eadeee54b620`). With the thermal messages and the last fix round (2026-11-27, version not bumped): `0x3a942c7937fbc7a1` (safety round `0xc170d1b58e707f10`, before it `0xff952fc271190f79`).
  Up to version 11 keys were postcard-rpc's path+schema hash folded to one
  byte, which forced the renames above (and `EnqueueError::DriverUnconfigured`
  instead of `NotConfigured`); version 12 removed that coupling.
- At `Identify` the host rejects a hash mismatch (`HostError::SchemaMismatch`)
  or version mismatch, naming the device id and firmware version it read
  from the stable identify ("device `x` runs incompatible firmware ...:
  reflash it"). Small chips do not store the schema; the host looks up
  `schema-out/kiseki-schema-<hash>.json` (written by `ks-schema-dump`) for
  dynamic calls (`ks-device call`) to a device on another schema than the
  binary's own, which is built in.
- Capability negotiation is via `Capabilities` in the `Describe` reply.

## Identify: the stable part (DECIDED 2026-11-26, layout PROPOSED)

So a host can always say which device it reached and that its firmware
needs reflashing, whatever the schema hash, this surface is **frozen**:
every Kiseki host and firmware, of any version, produces and accepts it
exactly (`kiseki_proto::identity`; golden bytes pinned in
`crates/kiseki-host/tests/frozen_identify.rs`):

1. **Message header** as encoded: postcard-rpc's `VarHeader`. Byte 0 is the
   discriminant: key width 1 byte, and sequence number width 1, 2 or 4
   bytes (`0x00`, `0x10`, `0x20`); its low nibble (the header version) is
   zero; byte 1 the key; then the sequence number
   little endian. A device accepts any of the three widths and echoes the
   request's width in its reply. Hosts send 1-byte sequence numbers. Wider
   keys are not part of Kiseki and are rejected.
2. **Stream framing** (USB CDC-ACM, UART): `0x00 COBS(message ++
   crc16_le(message)) 0x00`, CRC-16/CCITT-FALSE (below).
3. **CAN fragmentation** (below) on the node's id pair, and the identity
   reply on `0x7E2` with the same fragmentation.
4. **CAN discovery subset** a host needs to find and identify an old
   device without assigning anything: `QUERY` with scope (`0x7E0`, opcode
   `02`, byte 1 `scope << 6 | k`), its replies (`0x7D0 + nibble`, `82`),
   `PROBE` (`05`) and its replies (`0x700 + N` / `0x740`, `85`), `READ_ID`
   (`07`) and its reply on `0x7E2`: `key(6) ++ identify reply datagram
   (sequence 0)`, CAN-fragmented starting at frame counter 0 and message
   sequence 0 for every read (see "CAN discovery"). Pinned in
   `frozen_identify.rs`.
5. **USB serial string** = the device id (so `/dev/serial/by-id` shows it).
6. **Identify request**: key `0x01` (`kiseki/identify`), empty body.
7. **Identify reply**: key `0x01`, body `Identity`, the *core* fields in
   this order and postcard encoding: `protocol_version: u16` (varint),
   `schema_hash: u64` (varint), `build_hash: u64` (varint), `device_id: str`
   (length byte + <= 20 bytes), `firmware: str` (length byte + <= 12 bytes).
   `build_hash` is the device **build hash** (below): what "needs reflash"
   depends on, so it is in the frozen core; bring-up compares it with the
   config's. Its upper 32 bits are a decoded must-match word (CPU, flash
   size or boot2, bootloader offset, board-name hash, link kind), its lower
   32 bits the config hash (K-622). Folding the options in and splitting it
   changed its meaning, not the field (no `SCHEMA_HASH` change, no
   `PROTOCOL_VERSION` bump).

Example (`frozen_identify.rs`): request `00 01 2a`; reply `00 01 2a 0c 88
8e 98 a8 c0 e0 80 81 01 00 0c "q0eysk1s87ex" 05 "0.1.0" 4d 3c 2b 1a` (37
bytes, six CAN frames, the first `80 00 25 00 01 2a 0c 88`); a device from
before the image id sends the same without the last four bytes (33 bytes,
five frames), and decodes with image id none.

**Extensions.** The core never grows or changes. Later versions may append
*optional* fields after it; `decode_identity_ext` returns the bytes after
the fields the host knows and `take_optional` reads each extension, giving
`None` when an older device's reply ends early. An older host ignores
trailing bytes. So new host / old device and old host / new device both
work (tested). Every message must fit `MIN_LINK_MESSAGE` (64). Counted
with the longest varints the core reply is 3 + 57 = 60 bytes, which
leaves 4 bytes (`IDENTITY_EXTENSION_BUDGET`) after the 1-byte sequence
number hosts send. Counted with the real values (protocol version 12 and
a build hash below 2^58, below) the core is 4 bytes shorter, which also
leaves room for those 4 bytes after a 4-byte sequence number
(`identity::IDENTITY_REPLY_MAX`). The image id below takes them all: no
further extension fits, at any sequence width. Anything more belongs in
`kiseki/describe`.

The first extension, which takes the whole budget, is the **image id**
(K-475; user decision 2026-12-15, a wire change before the first tester
release): `image_id`, 4 bytes, little endian, fixed width (not a varint),
`Identity::image_id` (`kiseki_proto::ImageId`). It says which firmware
image the device runs, where the build hash says only which board, link and
options it was built for: 32 bits of `hash64` (FNV-1a 64 with the
SplitMix64 finaliser) over the image's loadable bytes, each `PT_LOAD`
segment of the ELF in address order as `load address (u32 LE) ++ length
(u32 LE) ++ bytes`, with the id's own 4 bytes taken as zero
(`identity::compute_image_id`). `0` (`ImageId::NONE`:
firmware older than the field, a simulated device) and `0xffffffff`
(`ImageId::UNSTAMPED`: an image not built by `ks-fw build`) mean not
known; the hash never gives either. A Kiseki device always sends it, also
after a 2- or 4-byte sequence number: a real reply has protocol version
12 (1 byte) and a build hash below 2^58 (its 6 reserved top bits are 0:
9 bytes), so even with the 6-byte header, the longest id and firmware
strings and the image id it is 64 bytes (`identity::IDENTITY_REPLY_MAX`,
a compile-time assertion; a protocol version above 127 would break it,
and each firmware asserts at compile time that its build hash is below
2^58). The type change
of `Identity` changed `SCHEMA_HASH`; `PROTOCOL_VERSION` stays 12.

Everything else, including `LinkKind` and `Capabilities`, comes from
`kiseki/describe` (`0x15`) after the hash matched. `Client::identify` does
both; `Client::identify_stable` only the first.

### Device id

1..=20 characters of `a-z`, `0-9`, `-`, not starting or ending with `-`.
Default: derived from the MCU unique id (STM32 96-bit UID): the top 60 bits
of `hash64(uid)` (FNV-1a-64 then the SplitMix64 finaliser) as 12 base-32
characters from `0123456789abcdefghjkmnpqrstvwxyz` (no `i l o u`), e.g.
`q0eysk1s87ex` for an all-zero UID. Collision chance for `n` devices
about `n^2 / 2^61` (1e-15 for 50). Hashing rather than truncating because
STM32 UIDs are structured (lot, wafer, x/y) and differ in few bits.
Override at firmware build time: `device-id "<id>"` (validated by the
build script). With `device-id-suffix "chip"` the override is a prefix
(at most 15 characters) and the id is `<prefix>-xxxx`, `xxxx` the chip
suffix: bytes 0 and 1 of `uid_hash` (below) as four lowercase hex digits,
low byte first, i.e. the first four hex digits of the board's Katapult CAN
UUID as Katapult prints it (`1c5d71fffcd7` -> `1c5d`;
`identity::chip_suffixed_id`); a chip without a usable unique id (`uid_hash` 0,
or an id of all 0x00 or all 0xFF bytes, `identity::uid_hash_is_informative`;
`uid_hash` itself is unchanged) gets `<prefix>-none` (bean ksk-mxnz, user decision 2026-12-05). Nothing on
the wire changes: the device reports the full id. The firmware uses the same string as the USB serial number,
so the port shows as `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00`
(`-if01` on an image with a CAN bridge, whose gs_usb interface is interface
0).
Simulated devices take the config's `id=`, else the device name, or
`ks-sim --id`.

The UID is taken as its 12 bytes in memory order from the UID base
address (STM32: `UID[31:0]` at the lowest address, little endian; what
`embassy_stm32::uid::uid()` returns). The derivation and the discovery key
are **frozen once firmware ships**: changing either renames every device
and invalidates users' configs. Golden vectors: UID `00 01 .. 0b` ->
`fcv1wa6xwhgt`; all-zero UID -> `q0eysk1s87ex`, discovery key
`76c8d8cb67e5`.

## Endpoints (host -> device request, device reply)

| path | request | response |
|---|---|---|
| `kiseki/identify` (`0x01`, stable) | `()` | `Identity { protocol_version, schema_hash, build_hash, device_id, firmware }` |
| `kiseki/describe` (`0x15`) | `()` | `DeviceInfo { schema_hash, protocol_version, board_hash, link, caps, uid_hash }` |
| `kiseki/clock` | `()` | `ClockSample { tick }` |
| `kiseki/pin/toggle` | `ScheduleToggle { pin, tick }` | `Result<(), PinError>` |
| `kiseki/sensor/cfg` | `SensorConfig { sensor, interval_ticks }` (0 = off; at least 8 motion ticks, else `IntervalTooShort { min_ticks }`) | `Result<(), SensorError>` |
| `kiseki/motion/start` | `StreamStart { motor, seq, start, end, segment }` | `Result<EnqueueAck, EnqueueError>` |
| `kiseki/motion/enq` | `EnqueueSegment { motor, seq, segment }` | same |
| `kiseki/motion/end` | `EnqueueSegment` | same |
| `kiseki/motion/pos` | `GetPosition { motor }` | `Result<PositionReport, MotorError>` |
| `kiseki/halt` | `Halt` | `HaltAck { tick }` |
| `kiseki/fault/clear` | `ClearFault` | `ClearFaultAck { tick, cleared: Option<Fault> }` |
| `kiseki/group/join` | `GroupJoin { group: GroupRef, motors (bit mask), keepalive_ticks }` | `Result<(), GroupError>` |
| `kiseki/trigger/arm` | `TriggerArm { group: GroupRef, condition: TriggerCondition, alive_ticks }` | `Result<ArmAck { tick }, GroupError>` |
| `kiseki/group/list` | `()` | `GroupList { armings: [Option<GroupRef>; 4] }` |
| `kiseki/group/disarm` | `GroupRef { group, seq }` | `DisarmAck { triggered: Option<Tick>, stopped: Option<(Tick, StopCause)>, max_lag: u32 }` (`max_lag`: largest step lag of the arming's motors on this device while armed, taken at each motion tick's scheduled time, device ticks; K-793, see `docs/triggered-stops.md` "Late motion ticks") |
| `kiseki/motor/enable` | `MotorEnable { motor, enable }` | `Result<EnableAck { since: Tick, enabled }, EnableError>` |
| `kiseki/driver/info` | `u8` (motor) | `Result<DriverInfo { kind: DriverKind, address }, DriverError>` |
| `kiseki/driver/reg` | `DriverReg { motor, reg, write: Option<u32> }` | `Result<u32, DriverError>` (value read, or value written) |
| `kiseki/driver/configured` | `DriverConfigured { motor, configured }` | `Result<(), DriverError>` |
| `kiseki/bootloader/enter` (key 0x1e) | `BootloaderEnter { magic }` (`BOOTLOADER_MAGIC` = 0x4B53424C) | `Result<BootloaderAck { kind: BootloaderKind, reboot_after_ms }, BootloaderError>` |
| `kiseki/system/info` (key 0x1f) | `()` | `SystemInfo { bootloader: BootloaderKind, reset_cause: ResetCause, watchdog, bench }` |
| `kiseki/motor-group/set` (key 0x24) | `MotorGroupSet { group, joined, invert }` | `Result<MotorGroupState, MotorGroupError>` (section "Motor groups") |
| `kiseki/motor-group/get` (key 0x25) | `()` | `MotorGroupState { groups: [u8; 4], joined, invert, limit, limit_joined }` |
| `kiseki/system/timing` (key 0x21) | `TimingReq { page, reset }` | `Result<TimingPage, TimingError>` (`Costs { period, ticks, tick, fast, chore_max, chore_typical }`, `Waits { late_max, lost, rx_dropped, late_site, holds, overruns, tripped }` or `Motion { start_fast, plain_fast, start_ticks, seg, rx_bad, tx_dropped, rx_reset }`; see "Timing pages") |

Thermal endpoints (keys 0x28..; section "Thermal" below):
`kiseki/thermal/info` (0x28) `()` -> `ThermalInfo`; `kiseki/heater/cfg`
(0x29) `HeaterConfig` -> `Result<(), ThermalError>`; `kiseki/pwm/cfg`
(0x2a) `PwmConfig` -> `Result<(), ThermalError>`.

Eddy-current probe endpoints (keys 0x30..; [eddy-probe.md](eddy-probe.md)):
`kiseki/eddy-probe/cfg` (0x30) `EddyProbeConfig` (with `bus: EddyProbeBus`, the
config's I2C bus: a board `i2c-bus` number or an SCL/SDA pin pair) ->
`Result<EddyProbeChipId, EddyProbeError>` (answered after the board's bus job,
like `kiseki/driver/reg`; `Bus` for a bus the image cannot drive); `kiseki/eddy-probe/stats` (0x32, request the probe index, `Result<EddyProbeStats, EddyProbeError>`: the sampling task's poll duration min/typical/max and longest poll interval since the previous read; each read starts a new window, so one reader at a time; only in images with the eddy probe, an unknown key elsewhere; `docs/eddy-probe.md`); `kiseki/eddy-probe/stream` (0x31) `EddyProbeStream { probe,
decimate }` -> `Result<(), EddyProbeError>`. Device -> host topic
`kiseki/eddy-probe/batch` (0x4c, `EddyProbeBatch`, 4 samples, worst 52 B, at most
one per 15 ms). On a device whose eddy probe shares its DMA channels with
the accelerometer (the STM32F103 toolhead with both, K-553), the
configuration and a stream start (`decimate` > 0) are refused
`AccelActive` while the accelerometer's job or stream runs, and the eddy
probe is sampled only while its job runs, its stream is on or an eddy
trigger is armed; host link loss and the host-loss timer's expiry end
the eddy stream there (`Capabilities::sensor_dma_shared`;
`docs/eddy-probe.md` "DMA shared with the accelerometer"). `EddyProbeConfig.far_status` names the STATUS bits tolerated
as "far" (only ERR_AHE, `EDDY_PROBE_FAR_ALLOWED`); such a conversion arrives as
`EddyProbeReading::Far(bits)` with no value (eddy-probe.md, "Chip error
flags"). `TriggerCondition::Probe { probe, above, threshold, count
}` arms a probe threshold (worst `TriggerArm` 20 B).

Accelerometer (keys 0x3c.., topic 0x50; ksk-qrcv):
`kiseki/accel/cfg` (0x3c) `AccelConfig { accel, kind: Adxl345, rate:
Hz800|Hz1600|Hz3200, range: G2..G16 }` -> `Result<AccelChipId { devid },
AccelError>` (a bus job of board code, as the eddy probe's; refused
`Streaming` while the stream runs, `Busy` while a job runs, `Faulted` when
locked out, `BusShare` when the rate needs more than `ACCEL_CAN_SHARE_PCT`
(50 %) of the device's own CAN bus, `EddyProbeActive` on a device whose
eddy probe shares the DMA channels and holds them, K-553); `kiseki/accel/stream` (0x3d)
`AccelStream { accel, on, seconds: u16, stream: u8 }` -> `Result<(), AccelError>`
(boots off; a second start is `Streaming` and changes nothing; a stop is
always `Ok`; a start needs a configuration, no latched fault, no trigger
armed on the device (`TriggerArmed`), the eddy probe not holding shared
DMA channels (`EddyProbeActive`) and a duration: `seconds` 0 is refused
(`NoDuration`), more is clamped to `ACCEL_STREAM_MAX_S` (120 s); the device
sends nothing of the new stream before its reply; `stream` is the id the
host chose for the stream, a new one at every start); topic
`kiseki/accel/batch` (0x50, `AccelBatch { accel, stream: u8, first: u16,
dropped: u8, left: u8, status: Ok|Bus|Overflow|NotConfigured|TimeLimit|TriggerArmed,
tick: [u8; 4], count: u8, data: [[u8; 6]; 8] }`, worst **64 B** = `MIN_LINK_MESSAGE`,
63 B typical): 8 raw X/Y/Z samples, `stream` the start's id (the host tells
a new stream from a continuation by it, whatever the index), `first` the
wrapping index of the first since the stream started, `tick` (a
little-endian `u32` in four raw bytes, `AccelBatch::read_tick`) and `left`
the read of the last sample (review F18), retried like probe batches, at most one per `accel_batch_min_us` (rounded up) on
average (`ACCEL_BATCH_MIN_US`, 2 ms, on USB; on CAN the interval at which
1250-bit batches take 50 % of the bus: 2.5 ms at 1 Mbit/s, 5 ms at
500 kbit/s) with a burst of `ACCEL_BATCH_BURST` (4). The device takes its
bus's bit rate from the board (`Accelerometers::accel_bus_bit_rate`; on a
CAN link 0 refuses every rate). Both endpoints count as host traffic. Only
in images whose HAL sets `Accelerometers::ACCEL` (an unknown key
elsewhere); the stream state is the board's (`AccelPort`, lent through
`Accelerometers::accel_port`), so an image without the sensor holds none.
Five batch buffers: a late poll that drains a whole FIFO on top of a partly
filled batch loses nothing, provided no complete batch is still waiting to
be sent (with batches held back by the bucket or a full outbox, a late poll
can still drop; the drop is counted in `dropped` and the index gap). The
device stops a stream on `kiseki/halt`, `kiseki/fault/clear`, a latched
fault, a host link loss, the host-loss timeout (stop: what is still on the
device is dropped), and ends it with a last batch carrying the status on a
bus error, at its time limit (`TimeLimit`, whether or not the host is still
there, so a stream never outlives a crashed host by more than 120 s even
with the host-loss timeout off) and when a trigger is armed (`TriggerArmed`:
the batches not yet sent are dropped, only the empty last batch goes out);
a reboot boots it off with no configuration. A topic has no reply and
nothing acknowledges a batch (checked in `fw-core` `LinkCore::publish`:
`send_topic_with`, no ack path). On CAN, batches use the node's own
device -> host id (`0x101 + 2N`): they lose arbitration to host -> node
traffic of node ids up to `N` (`0x100 + 2M`, `M <= N`) and to device ->
host traffic of lower node ids, and win against host -> node traffic of
higher node ids and device -> host traffic of higher node ids (no
lower-priority identifier: not needed, section 13.1). A batch is queued
only into an empty transmit queue (`Outbox::grant_stream`,
`STREAM_QUEUED_MAX` 0; ksk-dq4h): a stream holds at most one datagram of
the outbox, so the device's other messages (thermal reports, Credits,
fault records, replies) keep their time however slowly the link drains,
and at most 3 batches (30 frames: the queued one and the two the
firmware's CAN path holds) sit ahead of any of them. The device bounds
only its own stream: two devices driven past the config's summed-share
check can together fill the bus (outside the supported path).

Addressable LED chains (keys 0x38.., topic 0x6c; [thermal.md](thermal.md)
"Addressable LEDs"): `kiseki/led/info` (0x38) `()` -> `LedInfo { chains,
max_bytes, frames, refused }` (13 B; an image built without the LED code
answers "unknown key"). Host -> device topic `kiseki/led/write` (0x6c,
`LedWrite { chain, offset, len, data: [u8; 32], show: Option<u16> }`,
worst 44 B, inside every link's message limit): `data[..len]` goes to
staging bytes `offset..`; `show = Some(n)` latches staging bytes `..n` as
one frame (latest wins while one is on the wire; never torn). A write
out of range changes nothing and counts in `refused`. Accepted in every
device state (also faulted and in a bench image). The host sends a frame
as chunks of 32 bytes with `show` on the last (`Client::led_frame`). A
topic has no reply and nothing counts it: a chunk lost on the link (CAN)
is not noticed, and the `show` chunk then latches the old staging bytes
for that range (a mixed frame, which the next frame replaces); LEDs
accept that, `refused` only counts what the device received and
refused.

Topics, device -> host: `kiseki/fault` (`Fault`), `kiseki/motion/credit`
(`Credit`), `kiseki/sensor/batch` (`SensorBatch`, 8 samples, dummy sensors),
`kiseki/trigger/fired` (`Triggered { group, tick }`), `kiseki/trigger/alive`
(`GroupRef`), `kiseki/group/stopped` (`GroupStopped { group, tick, cause }`).

Topics, host -> device (no reply): `kiseki/group/stop` (`GroupRef`, the
relayed stop) and `kiseki/group/alive` (`GroupRef`, the relayed keepalive),
`kiseki/heater/set` (0x68, `HeaterSet`), `kiseki/pwm/set` (0x69, `PwmSet`);
device -> host also `kiseki/thermal/report` (0x48, `ThermalReport`).
Topics are used so the relay is fire-and-forget; an undecodable topic body
only counts in `bad_messages`. Semantics: [triggered-stops.md](triggered-stops.md).

`DeviceInfo::board_hash` (the same value as `Identity::build_hash`) is the
device build hash the image was built from (below; 0 for a simulator
without a board);
`DeviceInfo::link` is the `LinkKind` (`Usb`, `Can`, `Uart`, `Virtual`) the
image was built for. `kiseki-machine` compares both with the printer
config at bring-up and refuses a mismatch (`BoardMismatch`, `LinkMismatch`:
"rebuild ... and flash"); `ks-device identify` prints them.
`DeviceInfo::uid_hash` is `identity::uid_hash`: fasthash64 with seed
`0xA16231A7` of the chip's unique id (the STM32's 12 UID bytes in memory
order; the RP2040's 8-byte flash-chip unique id; 0 only when the HAL has
none, the simulator by default). User decision 2026-12-02 (before it was
`hash64`, FNV-1a-64 with the SplitMix64 finaliser); the hash is Katapult's,
so its low 6 bytes, low byte first, are the chip's Katapult CAN UUID
(`docs/katapult-interface.md` "fasthash64 and the CAN UUID"). The flash
step compares it with the UID it reads through the debug probe, so it
writes only the board whose state it checked, and addresses the Katapult
node a CAN board resets into by it. A read like the rest of
Describe: it never restarts the host-loss timer. The meaning change is
folded into `SCHEMA_HASH` by `SEMANTIC_REVISION` (below).

The hash is two halves (user decision 2026-12-10, K-622;
`kiseki_board::build_word`). The **upper 32 bits** are the must-match word:
6 reserved bits (0), an 8-bit board-name hash seeded with the CPU code, an
8-bit CPU code, a 4-bit variant (STM32: the flash size the image was linked
for; RP2040: its boot2), a 4-bit bootloader-offset code and a 2-bit link
kind (USB, CAN, UART, simulator); a value with reserved bits set or an
unknown CPU code is from an older firmware. The **lower 32 bits** are the
config hash: `Device::build_hash` hashes the board file hash and the link
name, `BuildOptions::build_hash(base)` then SHA-256 of a tag, the base and
the canonical text of the options that shape the firmware (every build
option except the bench and test ones, `board`, `link`, `device-id` and
`device-id-suffix`: `OptionKey::in_build_hash`) and the cargo features
beyond the chip's, first four bytes big-endian; the bench terms
(`test-pwm-outputs`, `test-neopixel`, `steps-per-tick-limit`, `step-mirror`,
`boot-marker`) fold into the lower half on top (`step-mirror` is also
derived from a config's `stepper-mirror`; the host's expected hash then
carries its term). Options never change the
upper half. The firmware build script computes it from its
resolved options (an options file or the `KISEKI_*` variables, same text
either way); the host computes the same value from the printer config with
`kiseki_config::firmware_options::expected_build`, the function that also
derives the options `cargo fw build --config <config> --device D` builds with
.

`Capabilities::max_steps_per_tick` (protocol 10) is the most microsteps
one motor may emit in one motion tick; above it the device emits the steps
and raises a `Late` `StopMotion` fault. STM32 firmware reports its
build's limit (`board::MAX_STEPS_PER_TICK`: on the G0B1 from the burst
cost model for the driven motors, SKR 12, EBB36 25, PROPOSED pending
hardware tests #188 and #189; 20/19/17/16 for 1..4 STEP ports on the H723; cap 25
(`kiseki_fw_support::step::MAX_STEPS_PER_TICK`, 250 k steps/s at the G0
burst build's 10 kHz, 500 k at the H723's 20 kHz,
parallel step slots: `docs/motion.md`)), the simulator the firmware's
limit for the device's board (`kiseki_sim::firmware_step_limit`; 25 =
`SIM_MAX_STEPS_PER_TICK` for other chips and the simulator-only boards;
enforced the same way). The STM32 firmware
also raises `Late` `StopMotion` from `System` when a motion tick's body
overruns its period on 3 consecutive ticks while a motor is busy (detail = cost in device
ticks). The
host planner stays 0.05 below it and refuses a move that would need more;
bring-up refuses an axis whose `max-velocity` needs more
(`MachineError::StepRate`).

`kiseki/system/info`: `BootloaderKind` = `None`, `SdCard`, `Katapult`,
`Other`, `Simulated` (the image's device-instance bootloader);
`ResetCause` = flags `power`, `pin`, `software`, `independent_watchdog`,
`window_watchdog`, `low_power`, `option_byte` (STM32: RCC_CSR, read and
cleared at boot; an internal reset also sets `pin`; all false on the
simulator); `watchdog` = the IWDG runs. `independent_watchdog: true` means
the firmware hung or faulted and was reset (`ks-device identify` warns).
`bench` = a bench measurement image (firmware feature `bench-stream`:
driver enables never driven, no driver bus, heater and PWM output pins never
written; `false` on every normal image). Such a device refuses
`kiseki/heater/cfg` and `kiseki/pwm/cfg` with `ThermalError::Bench`
and drops `kiseki/heater/set` and `kiseki/pwm/set`. It still accepts
`kiseki/motor/enable` (the stream gate) and then reports `enabled: true`
in `EnableAck` and `PositionReport` although the pin is never driven: a
UI showing a bench device would show "energised" motors that are not.

`kiseki/system/timing` (PROPOSED, ksk-7h4j): the motion tick statistics
board code measures (the firmware's 10 s log values), in two pages so each
reply fits `MIN_LINK_MESSAGE` (page 0 `Costs`: period, motion ticks in the
window, whole tick and fast path max/typical, per-chore max/typical; page
1 `Waits`: entry lateness max and its site, lock hold max per site,
overrunning ticks since boot, guard tripped). Device ticks saturated to
`u16`. Maxima cover the window since the last `reset` (applied after a
page-1 reply); typicals are running means. Read page 0 first: the
firmware folds the tick's maxima into the window on page 0 only, so both
pages are one snapshot and maxima arriving between the two reads count in
the next window. The window is the host's own: the firmware's log keeps a
separate one. Only fw-core built with its `bench` feature answers it
(the bench image; normal firmware images answer `UnknownKey`, nothing of
it is built); a simulated device answers `NotMeasured`, a simulated bench
image zeros; `NoSuchPage` for page > 1.

`kiseki/bootloader/enter` (PROPOSED, ksk-79bs): refused with `BadMagic`
unless the body carries `BOOTLOADER_MAGIC` (a missing body is a
`DeserFailed` wire error; either way nothing changes), with
`NotSupported` when the bootloader kind cannot be entered from the
application (`BootloaderKind::software_entry`: `Katapult`, `Simulated`),
and with `MotorsMoving` while any motor stream runs or is queued (halt
first). Accepted: the device halts (pin schedule, groups), releases every
driver, replies, and from then on ignores every message; board code resets
into the bootloader `reboot_after_ms` (100 ms,
`kiseki_fw_core::BOOTLOADER_REBOOT_DELAY_MS`) later. The STM32 firmware
uses the same reset path as the 1200-baud touch (all outputs off, Katapult
RAM request, system reset); the simulator ends its loop and drops the link.
`ks-device bootloader` sends it and prints the flashtool command.

Keys 0x1e/0x1f were chosen away from the next free key 0x15 on purpose
(parallel work adds endpoints); keys need not be contiguous.

`kiseki/input/levels` (protocol 10) -> `InputLevels { count, levels,
configured }`: bit `i` of `levels` = input `i` reads high now (0 for an
input that is not configured), bit `i` of `configured` = input `i` is
configured. For checking endstop polarity (`ks endstops` against the
daemon, `machine.endstops`).

`kiseki/input/cfg` (key `0x20`, 2026-11-27, bean blt-hrs4) `InputConfig {
input, pull: Option<InputPull> }` -> `Result<Option<InputPull>,
InputConfigError>`: `Some(None | Up | Down)` makes input `input` usable as
a digital input with that MCU pull; `None` releases it (input, no pull).
Every input boots released; RAM only (a reset needs a new bring-up).
Errors: `NoSuchInput`, `Unavailable` (the image uses that pin otherwise:
a build-time spare output pin), `Armed` (the input is an armed trigger).
Arming a trigger on an unconfigured input is `GroupError::InputNotConfigured`.
The input index is the device's input table (board `input`s, then free
header pins; [board-definition.md](board-definition.md), "Pulls and the
input table"), guarded by the device build hash reported in identify
(board hash + chosen link name).

`Capabilities::unavailable_motors` (no version bump; schema hash
changed): bit i set means motor i exists as an index but this image does
not drive it (firmware built with `unused-motors`). Motor indices
always follow the board file's stepper order, so an unused motor keeps
its index; the device refuses every motor request to it with
`Unavailable` (`EnableError`, `EnqueueError`, `DriverError`,
`MotorError`, `GroupError`), and host bring-up refuses a config that
assigns a stepper to it. Only motors 0..7 can be unused.

`Capabilities`: `tick_rate_hz`, `motion_tick_ticks`, `max_segment_order`,
`motors`, `queue_depth`, `pins`, `pin_schedule_depth`, `sensors`,
`inputs` (digital trigger inputs), `groups` (stop-group slots),
`max_message`, `max_steps_per_tick`, `unavailable_motors`,
`sensor_dma_shared` (the eddy probe and the accelerometer share their DMA
channels, K-553: the host then holds the eddy stream on for every eddy
operation). There is no capability tier (dropped, see
[decisions.md](decisions.md)); what a device can do is these counts.

## Motor enable (protocol 7, PROPOSED)

- Every driver starts **released** (ENABLE inactive from the first GPIO
  init); the device never energises one on its own.
- `kiseki/motor/enable` sets the state; repeating a request is a no-op and
  returns the tick of the last change (`EnableAck::since`).
- `StartStream` on a released motor: `EnqueueError::MotorDisabled`
  (`DriverUnconfigured` first if the configuration gate applies). The
  enable state does not change with streams.
- Release while a stream runs or is queued: `EnableError::Busy` (would lose
  steps). Enable while a fault is latched: `EnableError::Faulted`; release
  is always allowed.
- Halt and `StopMotion` faults **keep** drivers enabled (an axis that drops
  when released, such as Z on a lead screw, keeps holding). A `Shutdown`
  fault releases every driver (raised today only by the host-loss
  watchdog, below). Panic and the
  bootloader reboot release all (firmware, unchanged).
- `PositionReport::enabled` reports the state.
- Enable-to-first-step delay is **host-side**: the host starts the first
  segment at least the driver's settle time after `EnableAck::since`
  (`kiseki_host::tmc2209::ENABLE_SETTLE`, 130 ms, from the StealthChop AT#1
  figure; the datasheet states no ENN-to-STEP time; TO BE MEASURED,
  hardware test 26). The device does not enforce it.
- Host loss releases them after a timeout (protocol 9, below).

## Motor groups (2026-12-15, version not bumped)

`docs/proposals/motor-groups-proposal.md` (design and decisions; K-809, slice 2
K-822). A **motor group** is a set of motors of one device that take
identical steps (the Z motors of a gantry); its **leader** is its lowest
motor. **Joined**, the group runs one segment stream, sent to the leader,
and the step output plays it on every member (a member inverted relative
to the leader with its DIR swapped); **split**, every member is a motor
of its own. Only images with motor groups have any (today: none built;
the simulator's precise-ring devices with `SimConfig::motor_groups`).

- `kiseki/motor-group/get` (0x25, a read): `MotorGroupState { groups,
  joined, invert, limit, limit_joined }`: the member mask of each of up to
  `MAX_MOTOR_GROUPS` (4) groups (all zero on an image without groups), the
  joined groups (bit per group), the inverted members of the joined
  groups (motor mask, relative to their leader), the step limit of the
  grouping in force and the limit with every group joined. 8 bytes of
  body. An image without groups reports both limits as
  `Capabilities::max_steps_per_tick` (the link core answers both
  endpoints there itself, as fixed bytes).
- `kiseki/motor-group/set` (0x24, counts): `MotorGroupSet { group, joined,
  invert }` joins or splits one group; the reply is the new state, its
  `limit` the one the planner uses from then on. `invert` (read only on a
  join): each member's `invert-direction` XOR the leader's.
- Refusals, checked in this order, each changing nothing:
  `NoSuchGroup` (an empty or missing group; every set on an image
  without groups, whose body is then not decoded: a malformed one is
  answered `NoSuchGroup` too, not `DeserFailed`); `BadInvert` (`invert` names the leader or a motor
  outside the group); `Faulted` (a latched fault, either way); `Busy` (any
  motor of the device has a stream running, staged or queued, or a member
  is in a stop group, armed or not, except the leader on a join). Then a
  repeat is answered as it stands (a join with the same `invert` keeps
  every member's offset; with another `invert` `Mismatch`; a split of a
  split group). Last the step output's rewrite, which refuses `BadInvert`
  for two members on one DIR pin with one inverted relative to the other.
- Boot: every group split; the device never switches on its own. A
  fault, a halt, a stop or host loss leaves the grouping as it is.
- **Positions.** A join keeps every member's whole microsteps (no step):
  a plain member takes `K = floor(m) - floor(l)` and reports `l + K`
  (the leader's fraction); an inverted member takes `K = floor(m) +
  floor(l)` and reports `K - floor(l) + 1/2`. While joined
  `kiseki/motion/pos` of a member answers that derived position with the
  leader's `tick`, `stream_ticks`, `last_completed_seq` and `moving` (its
  own `enabled`). A split makes the derived position the member's own.
  Every join and split ends each member's stream bookkeeping at its
  position (as a stop does: a new epoch), so the next stream starts from
  there.
- While joined: a member other than the leader (a **follower**) takes no
  segment (`EnqueueError::Grouped`) and cannot join a stop group
  (`GroupError::Grouped`; a stop group names a joined group by its
  leader, stopping the group). Everything else addressed to a follower is
  answered as for a motor of its own in its leader's state: while the
  leader is busy (a stream running, staged or queued) its release
  (`kiseki/motor/enable` off) is `Busy`, and a register write
  (`kiseki/driver/reg`) and `kiseki/driver/configured` (either way) are
  `MotorActive`; idle, they are accepted as for any idle motor (a retune
  register on an enabled follower, its release, marking it unconfigured,
  which releases it). The motion core also ignores a driver release of a
  follower while its leader is busy, should one reach it. Reads
  (`kiseki/driver/reg` without a write, `kiseki/driver/info`,
  `kiseki/motion/pos`) are always answered. A joined leader's stream
  start needs every follower enabled (`MotorDisabled`) and configured,
  with no register write pending (`DriverUnconfigured`, checked first).
  The board's `Late` check uses the limit in force.

## Host-loss watchdog (protocol 9)

User decision (DECIDED 2026-11-27, blt-pqc3): motors are released on host
loss after a timeout; the timeout is configurable and can be turned off
(never released); default on. The details below are PROPOSED (built, not
yet confirmed by the user).

- **Detection on the device** (fw-core, so the simulator and the STM32
  firmware behave the same): a host message whose header parses and whose
  key is known restarts the timer only if the **host liveness table**
  below says it counts (PROPOSED, ksk-ah7s, 2026-12-01; this replaces the
  ksk-qung special case for identify and describe, which are rows of the
  table now). Unknown keys and unparseable datagrams never count. CAN
  discovery frames never counted (below).

  Earlier (ksk-qung), identify and describe were the first reads made
  exempt. A host sends identify (and describe when the schema hash
  matches) before it decides to adopt a
  board, and a bring-up that refuses one in its first pass (id, previous
  id, schema hash, build hash, link kind) sends it nothing else; so a host
  that refuses a board that way, retries every 2 s or polls identify
  cannot keep a dead host's drivers enabled: they release at the timeout
  counted from the last session message. Identify still lets the device's
  held faults go out (a lock-out reaches whoever identifies).
  - A bring-up that fails AFTER its first pass (a later device locked out,
    a missing resource, a driver mismatch, a TMC2209 that does not answer,
    a thermal error, ...) has already sent counted traffic (the session's
    `host/alive` clock exchange, fault clear) to the devices it started. The host then makes every
    started device safe before it lets the links go (`Machine::connect_with`,
    `Machine::start_with`; PROPOSED, ksk-qung fix round): a halt, every
    heater off, every motor released, 200 ms per request at most, a device
    that does not answer skipped, errors reported beside the bring-up's own
    (`MachineError::BringUpCleanup`). It also sets the config's
    `host-loss-timeout` on the devices only once the whole bring-up has
    passed on every device, so a failed bring-up never leaves a device with
    another timeout than it had (it never sets `Off`; a timeout of `Off`
    that a dead host left on the board stays). The device's timeout,
    unchanged, is the backstop for a device the cleanup cannot reach and
    for a host process that dies mid bring-up (a panic on the bring-up's
    own thread unwinds through the cleanup). Residuals: a board holding a
    dead host's `Off` that the cleanup cannot reach (it did not answer
    the halt) has no backstop and keeps its drivers until power-off;
    another daemon thread panicking (exit 70) or a process kill in the
    middle of a bring-up leaves only the device timeout; a second host process is refused by the host's
    device ownership lock before it sends anything (ksk-67fo), except a
    host on another machine on the same CAN bus. Measured on the
    simulator with a dead host's mainboard energised and heating and the
    toolhead locked out, retried every 2 s for 60 s: released and heater
    off by the end of the first failed attempt (0.18 to 0.31 s after the
    host died, never re-enabled; `kiseki-machine/tests/integration/failed_bringup.rs`,
    `kiseki-printer/tests/integration/failed_bringup.rs`); before the fix the drivers
    stayed enabled for all 60 s.
  - A host that has only identified is not an active host (PROPOSED,
    ksk-qung fix round): the device sends no thermal reports until the
    first counted message (a bring-up's clock exchange comes right after
    identify, before it reads any temperature), and a board whose timer ran
    out idle still reads as having no active host after an identify, so on
    CAN it accepts an unforced node reset (there is no session to protect).
    Both are fw-core tests (`identify_alone_is_not_an_active_host`).
  - A driver enable or heater command restarts the timer before it takes
    effect (fw-core, `link.rs`): an enable that is the first counted
    message after a silence just under the limit cannot be released at
    once by the timer it restarts, even with the interrupt preempting
    between the enable and the end of its handling
    (`tests_ctx_schedule::enable_right_at_the_limit_restarts_the_timer_first`).
  - *Hazard* a host died with drivers enabled (heaters commanded) and
    another host keeps identifying the board without adopting it. *Mechanism*
    identify and describe do not restart the device's timer (device side,
    whatever the host does); heater commands lapse at their own deadline
    (at most 3 s, `docs/thermal.md`). *Bound* drivers released at the
    timeout in force from the dead host's last session message (5 s
    default; whatever `host-loss-timeout` the dead host set, `Off` never),
    heaters off at the command deadline (2 s as the host sends it). Measured
    on the simulator: released 5.00 to 5.01 s, heater off 2.0 s, with a
    refusing bring-up every 2 s for 60 s, a schema-mismatched one, and an
    identify poll every 100 ms (`crates/kiseki-host/tests/refused_board.rs`);
    before the change the drivers stayed enabled for all 60 s.
  - Reads no longer count at all (ksk-ah7s, "Host liveness" above): a
    debug `ks-device` polling clock, position or status cannot keep the
    drivers on either. A tool sending COMMANDS (enable, halt, a fault
    clear, an LED write, ...) to a board still counts as its host. The host
    sends nothing more to a board it refuses in the first pass (its
    schema may be unknown, its identity is wrong): the device rule above
    is the mechanism there (bean ksk-6c1g, scrapped).
- **Expiry**: the device halts (motion, pin schedule, stop groups) and
  releases every driver. If anything was moving or enabled it latches a
  `HostLost` fault (`FaultSource::System`, severity `Shutdown`, `detail` =
  timeout in ms) so a returning host sees why; idle and released, nothing
  happens. The device acts once per silence; the next host message re-arms
  the timer. `ClearFault` clears the fault; the drivers stay **configured**
  (the RAM flag survives; only a device reset clears it), so the host can
  re-enable without a new setup. A fault still latched when a host next
  connects (the previous host went away) is reported and cleared by
  `Machine::connect` ("device `main` held fault HostLost ... from a previous
  session; cleared"). This is also what the first accepted bring-up after
  a refused one sees when the dead host had left drivers enabled.
- **Link disconnect** (STM32: USB unplug/bus reset, configuration, DTR
  change, i.e. every point the firmware starts a new session; simulator:
  `SimHandle::host_disconnect`): `Device::host_link_lost` stops motion at
  once (a `HostLost` `StopMotion` fault, `detail` 0, if a stream or pin
  schedule ran) and leaves drivers enabled. The timer is not reset: it
  keeps counting from the last host message, so a host that does not come
  back loses the drivers at the timeout, while a quick replug or reconnect
  does not drop an unbraked Z. PROPOSED.
- **Ordering with stop groups**: a homing move with a remote sensor stops
  on the group keepalive (50 ms default) long before the host-loss timeout
  (>= 1 s); the release follows at the timeout. The `KeepaliveLost` fault
  is latched first and stays the latched fault; the `HostLost` fault is
  still published.
- **Setting**: `kiseki/host/timeout` request `Option<HostTimeout>` (`None`
  queries, `Some` sets) -> `Result<HostTimeout, HostTimeoutError>`, the
  setting now in force. `HostTimeout::{Off, Millis(u32)}`. Bounds
  (PROPOSED): `HOST_TIMEOUT_MIN_MS` = 1000 (ten times the host's 100 ms
  idle clock sampling, so ordinary gaps never trip it),
  `HOST_TIMEOUT_MAX_MS` = 86 400 000 (24 h; longer is `Off`); others get
  `OutOfRange` and the setting is unchanged. Every boot starts at
  `HOST_TIMEOUT_DEFAULT_MS` = 5000 (PROPOSED), so a board with no host
  cannot hold motors energised forever. RAM only. Sizes (unit test
  `host_timeout_messages_are_small`): set 9 B, query 4 B, reply 9 B
  (`Millis`) or 5 B (`Off`).
- **Wrap-safe timing**: the host watch (`Device::tick`'s host-watch slot) adds the ticks elapsed since its
  previous call to a 64-bit silence counter and compares it with the
  timeout in ticks, computed once when the timeout is set (no 64-bit
  multiply or divide in the motion interrupt), so any timeout up to 24 h works
  across wraps of the u32 tick (8 MHz STM32: every 537 s) as long as `poll`
  runs at least once per 2^31 ticks (268 s at 8 MHz). On the STM32 `poll`
  runs in the SysTick motion interrupt (G0 burst 10 kHz, H723 20 kHz; the
host watch every 8th tick: 800 us and 400 us), so the release happens
  even when the USB tasks are stuck.
- **Host side**: the printer config sets it per device
  (`host-loss-timeout`, [config.md](config.md)); `Machine::connect` sets it
  on each device and checks the reply. Liveness while the host is healthy:
  see [host-architecture.md](host-architecture.md).

### Host liveness

Rule: **a message that commands or configures the device restarts the
host-loss timer; a read never does.** So reading a board (identify,
describe, the clock, position, inputs, status, statistics), however
often, can never keep a dead host's drivers or heaters energised. A
session feeds the timer with its own lifeline, `kiseki/host/alive`
(key 0x17, `() -> ClockSample`: the same clock sample as `kiseki/clock`,
which is a read). One source: every endpoint and host -> device topic
declares its class in its row of `kiseki_endpoints!` / `kiseki_topics!`
in `kiseki-proto` (`Liveness`, `EndpointDecl::liveness`,
`host_liveness(key)`), so none can be added without deciding; the test
`host_liveness_table_is_pinned` pins the table. fw-core applies it at the
end of each message's dispatch (`link.rs`); the timer's writer is
unchanged (L, `heard_now`), and a driver enable or heater command still
restarts it before it takes effect (once its body decoded). **A request
that commanded nothing does not count**: a body that does not decode
(`WireError::DeserFailed`, or a dropped undecodable topic) and a
`driver/reg` write the device refuses (no such motor, bus busy, motor
active) never restart the timer; a well-formed command does, even when
the device then refuses its content (a `motor/enable` refused as
unconfigured, a `heater/cfg` the thermal core rejects): it shows a live
host and cannot energise anything the refusal let through. PWM output, LED and
pin-toggle commands are not restarted *before* they take effect (only
enable and heater are: they can energise a driver or heater, which
`HostLost` releases); they count at the end of dispatch like everything
else, so none is lost, and `HostLost` does not gate PWM outputs or pins the way
it gates enable and heater commands. Tests:
`tests_host::undecodable_and_refused_requests_do_not_count`.

| class | messages |
|---|---|
| counts | `host/alive`, `pin/toggle`, `sensor/cfg`, `motion/start`, `motion/enq`, `motion/end`, `halt`, `fault/clear`, `group/join`, `trigger/arm`, `group/disarm`, `motor/enable`, `driver/configured`, `bootloader/enter`, `input/cfg`, `heater/cfg`, `pwm/cfg`, `eddy-probe/cfg`, `eddy-probe/stream`, `accel/cfg`, `accel/stream`, `motor-group/set`; topics `group/stop`, `group/alive`, `heater/set`, `pwm/set`, `led/write` |
| never (reads) | `identify`, `describe`, `clock`, `motion/pos`, `group/list`, `input/levels`, `driver/info`, `system/info`, `system/timing`, `thermal/info`, `eddy-probe/stats`, `led/info`, `motor-group/get` |
| on write | `driver/reg` (a write counts, a read does not), `host/timeout` (a set counts, a query does not) |

- **Who sends the lifeline.** A `kiseki_host::Client` made a session
  (`Client::set_session(true)`) takes its clock samples as
  `kiseki/host/alive`; the machine layer makes every device's client a
  session, so each of its clock exchanges is the lifeline exactly where
  the plain clock exchange was before: the background clock service
  every 100 ms per device when idle (`MachineOptions::clock_interval`),
  the run's own samples during prints, and the fire-and-forget request
  every 250 ms (`HOST_ALIVE_INTERVAL`) in a triggered move's wait, a
  stream's long segment and the Faulted liveness service
  (`Client::send_alive`, a lifeline whatever the client). Same size, same
  instants: only the key differs, so every recorded virtual-time result
  is unchanged. A debug `ks-device` is not a session:
  its `clock` command and other reads do not count; its streams and moves
  count (they enqueue, and send `host/alive` in long waits).
- **Lifeline rule**: every lifeline period is at most a quarter of the
  shortest host-loss timeout a config or device accepts
  (`HOST_TIMEOUT_MIN_MS`, 1 s): `kiseki_host::LIFELINE_MAX_PERIOD`
  (250 ms), a compile-time check on `HOST_ALIVE_INTERVAL`, and the
  machine uses at most that period for its clock samples whatever
  `clock_interval` is set to. This bounds the send interval only; the
  gap a device sees measured up to 260 ms (Faulted) and 296 ms (a device
  outside a homing move, at the trigger wait's setup and read-back), where
  two lost lifelines would trip a 1 s timeout. No config can break it (`host-loss-timeout`
  below 1 s is refused).
- **Cost**: none on the wire (the clock samples change key, nothing is
  added); on CAN a session's idle traffic stays one single-frame request
  and reply per device every 100 ms.
- **Bounds measured on the simulator**: a dead host's drivers released at
  5.00 s and its heater off at 2.0 s while a tool polled every read above
  (and the read forms of `driver/reg` and `host/timeout`) ten times a
  second for 60 s (`kiseki-host/tests/refused_board.rs`
  `a_debug_tool_polling_every_read_does_not_keep_outputs_on`; before,
  the drivers stayed on); a healthy idle session with drivers enabled at
  a 1 s timeout held 10 minutes on a USB board, a USB mainboard with a
  CAN toolhead (point to point and on a shared bus) and a mainboard with
  a probe-only RP2040, with jitter and up-links up to 40 ms
  (`kiseki-machine/tests/integration/liveness.rs`); a 12 s `G4` and a 12 s pause in
  a print at 1 s (`kiseki-gcode/tests/integration/job.rs`); homing and dwell as
  before (`kiseki-machine/tests/integration/host_loss.rs`).
- **Tests that depend on the lifeline** (review of ksk-ah7s): heaters,
  fans and LEDs send `heater/set`/`pwm/set`/`led/write` periodically,
  and those count, so a test on a config with them holds even with no
  lifeline at all. The tests that prove the lifeline run on **bare
  configs** (`common::bare`: no heaters, temperature sensors, fans, LEDs
  or neopixels) and measure it on the device: the simulator logs the
  device tick of every restart of the host-loss timer
  (`SimConfig::record_host_heard`, `SimHandle::host_heard_max_gap`), and
  each test asserts the longest gap between counting messages (also the
  one from the last to the end of the run) at most 250 ms plus one 20 ms
  service pass plus the link delays. Measured, ten virtual minutes idle:
  106 to 163 ms (the 100 ms clock service); a Faulted machine 260 ms
  (the 250 ms liveness on a 20 ms pass); a 3.3 s homing 251 ms on the device that moves and 296 ms on one outside the
  move (the homing's setup and read-back are blocking boundaries that send it
  nothing; under a third of the 1 s minimum timeout, not fixed: it would shift
  every recorded stream); a
  3 s streamer cruise 250 ms; a 12 s `G4` and pause in a print 251 ms.
  Each test fails when the clients are not sessions, when the Faulted
  service, the trigger wait, the streamer or the print run's sampler
  sends `kiseki/clock` instead, and when the interval is stretched to
  1 s (mutations listed in the fix round of the ksk-ah7s handoff). A
  daemon waiting for its next client command sends nothing of its own:
  the `Machine`'s service thread keeps the session alive meanwhile
  (`kiseki-printer/tests/integration/idle_liveness.rs`: enabled, then 30 s of
  virtual time idle on a bare config at 1 s; it replaced the standalone
  prompt's test, removed with the standalone prompt).

## Driver register bus (protocol 7, PROPOSED)

The device exposes a chip-agnostic register bus per motor; the host decides
which registers and values ([tmc2209.md](tmc2209.md)).

- `kiseki/driver/info` (motor) -> `DriverInfo { kind, address }`;
  `NoBus` for a plain STEP/DIR driver. Kinds: `Tmc2209`. From the board
  file (`driver "tmc2209" { uart-bus "TMC" address=N }`).
- `kiseki/driver/reg` reads (`write: None`) or writes one register. The
  device runs one transaction at a time; a second request while one is in
  progress gets `Busy` at once. The reply to an accepted request comes when
  the bus transaction finishes (milliseconds; inside the host's request
  timeout), carrying the request's sequence number.
- Errors: `NoSuchMotor`, `NoBus`, `BadRegister` (> 0x7F for a TMC2209),
  `Busy`, `NoReply`, `BadCrc`, `BadReply`, `BadEcho`, `Bus`. A write's `Ok`
  only means the datagram went out; the host confirms with the chip's write
  counter (IFCNT).
- Register **writes are refused while the motor moves** (a segment
  queued or a stream running; `MotorActive`); reads are always allowed. On
  an enabled motor at standstill only the retune registers may be written
  (TMC2209: GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS, TCOOLTHRS,
  SGTHRS, COOLCONF, CHOPCONF, PWMCONF; others `MotorActive`), and such a
  write keeps the motor configured if it is still enabled when it
  finishes (user decision 2026-12-06, ksk-k5sd: current and chopper
  without a release; until then every write needed a release, decided
  2026-11-27). While a write to a motor is pending, a stream start on it
  is refused (`DriverUnconfigured`) and enabling it (`DriverBusy`).
  Details: [tmc2209.md](tmc2209.md) "Changing the drive of an enabled
  motor". No wire change.
- fw-core: `Device::take_driver_job` / `finish_driver_job`; board code runs
  the bus outside the device lock. `Device::cancel_driver_job` drops a
  pending job without a reply; the STM32 firmware calls it at every USB
  session change (and CAN session end) so a late reply cannot reach the
  next session. A write the bus task is already running stays pending
  (orphaned) until its `finish_driver_job`, which then sends no reply and
  leaves the motor unconfigured, so no enable or stream start gets in
  under the write. A read the bus task is running is dropped at once, as a
  job not yet taken (the next session's request is accepted, ksk-1kvk);
  its late finish is a no-op.
  If the bus UART cannot be configured every request gets `Bus`.

### Drivers fixed at build time; `kiseki/driver/attach` removed (2026-12-09)

Every register-bus driver of an image is fixed when it is built: the
build-time driver table (board file plus the printer config's socket
modules) gives each
motor its chip, address and transport (a soldered TMC2209 on the UART
driver bus or on its own line, a soldered TMC5160 on SPI, a module in a
socket: a TMC2209 on the socket's line or a TMC5160 on SPI with the line as
chip select). `driver/info` reports the entry, `NoBus` for a motor without
one (plain STEP/DIR: ungated, current from VREF). Every entry is gated from
boot (below); there is no window in which a register-bus driver can be
enabled before its setup. A job runs on the entry's transport; every job
follows the same rules: reads at any time, writes refused while that motor
moves and limited to the retune registers while it is enabled
(`MotorActive`), one driver job at a time (`Busy`).

Removed with driver-table slice 3 (2026-12-09; `SCHEMA_HASH` changed,
`PROTOCOL_VERSION` unchanged): `kiseki/driver/attach` (key 0x16, not
reassigned) and its `DriverAttach`, the attach-only `DriverError::BoardDriver`
and `DriverError::BadAddress`, and the `SocketBusy` variants of
`EnqueueError`, `GroupError` and `PinError` (no longer produced since
socket lines are timed by DMA, ksk-exc3). Before, a socket's module was
attached by the host at bring-up and the motor was ungated until then.

## Configuration gate (protocol 8, DECIDED 2026-11-27)

The device requires a configuration step before a motor with a driver
register bus can be used. Motors without a driver bus (plain STEP/DIR
drivers, `driver/info` = `NoBus`) are **not gated**.

- At boot every motor with a driver bus (an entry in the image's driver
  table: soldered drivers and socket modules alike) is unconfigured (RAM
  only: any device reset needs setup again; host loss keeps the flags).
- While unconfigured: `motor/enable` -> `EnableError::NotConfigured`,
  `motion/start` -> `EnqueueError::DriverUnconfigured`, `group/join` ->
  `GroupError::NotConfigured`. (Enq/end need a started stream; pin and
  sensor requests are not motor commands.)
- `kiseki/driver/configured { configured: true }` ("configuration done") is
  accepted only if a register write to that driver succeeded since boot or
  since the flag last changed (`NotWritten` otherwise), and only on a
  released, idle motor (`MotorActive`), with no write in progress (`Busy`).
- Any successful write on a released motor clears the flag: a write
  starts a (re)configuration, "done" must follow. A write to a retune
  register on an enabled idle motor keeps it (released before the write
  finished: cleared).
- `configured: false` ("unconfigure", e.g. the host saw GSTAT.reset)
  releases the driver if enabled; refused while moving. A Z axis may then
  drop: the driver's registers are in an unknown state anyway.
- `DriverInfo::configured` reports the flag.
- Known gap: a driver-only reset (motor supply dips, MCU stays up) leaves
  the device believing the driver is configured; only the host's status
  check (GSTAT.reset) notices ([tmc2209.md](tmc2209.md)).

## Thermal (2026-11-27, PROPOSED)

Design and safety argument: [thermal.md](thermal.md). Keys chosen from
0x28 (endpoints), 0x48 (device -> host) and 0x68 (host -> device) because
0x15, 0x1e, 0x1f and 0x20 are taken by work in flight.

- `ThermalInfo { adc_channels, adc_bits, oversample, heaters, pwm_outputs,
  report_ticks, configured }`: channel i = i-th board `thermistor`, heater
  i = i-th `heater`, PWM output i = i-th `pwm-output` (at most 4 each).
  A board's switched PWM-capable outputs are generic on the wire; `fan`
  and `led` are printer-config roles placed on one.
- `ThermalReport` every `report_ticks` (250 ms): `tick`, `raw[4]` (sum of
  `oversample` = 16 conversions, `RAW_INVALID` = 0xFFFF without a
  conversion), `duty[4]` (applied, 0..65535), `outputs_forced` bit mask
  (PWM outputs forced on by their fan link).
  Raw units only. Published only while a host is active (a known message
  since boot, host-loss timer not expired) and only by devices with ADC
  channels, so idle nodes put no traffic on a shared CAN bus (discovery);
  the safety checks run regardless.
- `HeaterConfig { heater, channel, rising, raw_min, raw_max, raw_hot,
  max_duty, pwm_period_ms (10..=10000), max_jump, stuck_reports, runaway
  { min_duty, window_ms (1000..=600000), min_rise } }`; requires
  `raw_min < raw_hot < raw_max <= 16 x (2^bits - 1)`. `ThermalError::
  {NoSuchOutput, NoSuchChannel, BadLimits, WouldWeaken, NoWatchdog,
  Faulted, Bench}`. Refused without a hardware watchdog (`NoWatchdog`) unless
  the image has the build-time override; refused while a fault is latched; a
  heater that is on (duty > 0) accepts only configurations that loosen
  nothing (`WouldWeaken`), keeping its duty; a heater that is off takes any
  valid configuration in place of the old one, its state (runaway window,
  jump, stuck and stale checks) reset first (K-628). Device caps: window 1..=120 s,
  `stuck_reports` 1..=2400, `max_jump` ≤ full scale / 4; an ADC wider
  than 12 bits offers no channels. A configuration **arms** the heater.
- 0x2b, formerly `kiseki/heater/release`, is unused (removed by K-628:
  a configuration of an off heater replaces the old one).
- Arming: every latched fault, host-loss expiry, disconnect, bootloader
  entry and `SupervisorLost` turn all heaters off **and disarm** them; a
  `heater/set` to a disarmed heater is ignored (counted) until the next
  configuration (after `ClearFault`).
- `ThermalInfo` also reports `watchdog` and `heat_without_watchdog`.
- `FaultCode::SupervisorLost` / `MotionStalled` (`System`, `StopMotion`,
  raised once per latch): board code saw the executor / the motion tick
  stall (layer 2); heaters disarmed.
- `FaultCode::InterruptPriority` (`System`, `Shutdown`, `detail` =
  `0x8000_0000` if SysTick was not at its level, plus the first
  peripheral line at the wrong level + 1 in the low 16 bits; `0xFFFF_FFFF`
  if the check could not run; ksk-dhie): the firmware's interrupt
  priority read-back (boot, and 2 s after start) failed. Same lock-out as
  `TickOverrun` (`Device::lock_out`), but the device keeps polling and the
  link stays up.
- `FaultCode::BootCheck` (`System`, `Shutdown`, `detail` = cause in bits
  31..24, a cause value in 23..0, `kiseki_proto::boot_check`: 1 clock
  reset step, 2 crystal did not start, 3 crystal timer did not count, 4
  crystal before the PLL (measured count), 5 TIM2 clock (kHz), 6 HSI
  timer did not count, 7 crystal after init (measured), 8 USB supply;
  ksk-naox): a firmware boot check failed. Same lock-out as
  `InterruptPriority`, link up (except 8, where no USB link is possible).
- `FaultCode::InternalError` (`System`, `Shutdown`, `detail` = cause in
  bits 31..16, a value in 15..0; ksk-q35o): a firmware self-check found a
  bug. Cause 1 (`kiseki_proto::INTERNAL_TICK_REFUSED`): a motion tick was
  refused the motion interrupt's state (another access in progress), so
  its work was skipped; value = refusals counted so far. Latched on the
  next tick, before its body runs. Same lock-out as `InterruptPriority`,
  link up. PROPOSED.
- The DMA step playback's lock-outs (`step-output "precise-dma"`, the
  STM32H7), each `System`, `Shutdown`, same lock-out as
  `InterruptPriority`, link up:
  - `FaultCode::StepGateClosed`, `detail` = steps dropped: the dead-man
    gate closed (no motion tick retriggered it for four motion ticks)
    with motion in flight (a motor streaming, or steps placed and not
    played). Playback stopped; the placed steps not played were dropped
    and counted exactly (usually 0). An idle gate trip re-arms silently.
  - `FaultCode::StepStreamStopped`, `detail` = the stream's GPIO port in
    bits 31..24 (A = 0) and the steps dropped in 23..0, saturated
    (`kiseki_proto::step_stream_detail`): a playback stream was found out
    of step with the pacing timer (its stream disabled by a transfer
    error, or its position more than two slots off).
  - `FaultCode::StepRingOverflow`, `detail` = steps not placed
    (saturating): steps handed to the step output could not be placed in
    the playback rings (beyond their horizon, a sample above what one
    entry carries, or no playback: a timer clock without an exact 1 us
    slot), so the pins would no longer carry the evaluator's count.
- A locked-out device (`TickOverrun`, `InterruptPriority`, `BootCheck`,
  `InternalError`, `StepGateClosed`, `StepStreamStopped`,
  `StepRingOverflow`)
  answers `ClearFault` with `None` and sends its fault again just before
  that ack, so a host that missed the boot-time report learns the cause;
  host bring-up refuses such a device (`MachineError::LockedOut`, naming
  the cause).
- `FaultCode::TickOverrun` (`System`, `Shutdown`, `detail` = last tick
  cost in device ticks; ksk-2823): the firmware's motion-interrupt overrun
  guard tripped. Latched until reset (`ClearFault` answers `None`); it
  replaces a fault latched before (that one was sent when raised). After
  it, motion, enables and heating are refused as for any fault, and PWM output
  configuration, driver register/configured, probe configuration
  and streams and sensor configuration answer `Faulted`
  (`ThermalError`, `DriverError`, `EddyProbeError`, `SensorError`;
  `pwm/set` is ignored). The device stops polling, so the fault goes out
  with the next reply to any request (`ks-device identify` prints it),
  not spontaneously.
- `ThermalReport::armed`: bit `i` = heater `i` armed (report now 34 B).
- `HeaterSet { heater, duty, until }` (topic): duty cut to `max_duty`,
  `until` to now + `HEATER_MAX_HOLD_MS` (3 s); at `until` the output goes
  to 0 and a `HeaterDeadline` `Warning` fault is published (not latched).
  Ignored and counted for an unconfigured heater or while faulted.
- `PwmSet { output, duty }` (topic); `PwmConfig { output, max_duty, link:
  Option<FanLink { channel, rising, raw_on, duty }> }`: `max_duty` caps
  every duty of the output, each `PwmSet` and the link's (the fan's or
  LED's `max-power`; an output never configured has no cap; a new
  `PwmConfig` replaces it). With a link (the heater-linked fan backstop)
  the device runs the output at least at the link's `duty` (the host has
  applied the fan's `max-power` and `on-duty`; a higher `PwmSet` duty
  still wins) while the channel reads at or hot-ward of `raw_on`, with or
  without the host. A link that would hold the output at 0 (`duty` 0 or
  `max_duty` 0) is refused with `BadLimits`. `max_duty` and the link's
  `duty` added with K-640 (2026-12-11; the schema hash changed with them).
- Faults: `FaultSource::Heater(i)`; codes `OverTemp`, `SensorRange`,
  `SensorJump`, `SensorStuck`, `HeatingStalled`, `SensorStale`
  (`StopMotion`, latched, all heaters off; repeats while latched are not
  republished) and `HeaterDeadline` (`Warning`). Any latched fault of
  `StopMotion` or worse, host-loss expiry and `host_link_lost` turn every
  heater off; PWM outputs are left as they are.
- Sizes (unit test `thermal_messages_are_small`, incl. header):
  report 34 B (5 CAN frames), heater set 12 B, PWM set 7 B, heater config
  38 B, info reply 14 B, error reply 5 B, PWM config 10 B.

## Time

- Device ticks are wrapping `u32`; ordering uses `tick_diff(a, b) = (a - b) as
  i32`. The host extends ticks to u64 (`clock::TickExtender`, valid while
  observations are < 2^31 ticks apart). PROVISIONAL.
- Clock model (`clock::ClockModel`): each `GetClock` gives (send, tick,
  receive); the midpoint is the host time of the reading; least-squares fit
  `tick = offset + rate * t` over a sliding window, preferring low-RTT
  samples. No outlier rejection beyond RTT filtering (PROVISIONAL). A
  sample more than a quarter of 2^31 ticks after the newest (67 s at 8 MHz;
  a machine that sampled nothing while Faulted) drops the older samples:
  the model starts over from it, its tick extended to the wrap nearest the
  old model's estimate so extended ticks stay continuous (ksk-c539). Below
  that threshold old and new samples still mix, and the RTT filter may
  prefer the older ones: at 8 MHz after a 60 s gap the extrapolation error
  100 ms ahead measured 39 to 123 us. A restarted model is a fit over its
  few new samples (uncertainty large until the service loop adds more);
  `recover` therefore spaces its 8 samples 50 ms apart.
- A clock model is required for streaming (`Streamer::new` takes one); there
  is no no-clock fallback.

## Link

`trait Link { mtu(); send(&[u8]); try_recv(&mut [u8]) -> Option<usize> }`,
non-blocking, usable in firmware. `BlockingLink` (std) adds `recv_timeout`
and `recv_timeout_at` (also returns when the datagram was read; clock
samples use it).
Semantics: datagrams up to `mtu` delivered whole and in order, or not at all;
a lossy link detects and counts loss, and upper-layer sequence numbers decide
what it means. Implementations: `mem::link_pair`, `mem::can_pair` (in-memory
CAN with fault injector), `canlink::CanLink` over any frame I/O, SocketCAN,
`serial::SerialLink` (feature `serial`) over a serial port or pty.
`SplitLink` (std) splits a link into send (`LinkTx`) and receive (`LinkRx`)
halves for the host relay's reader and writer threads; every host link
implements it: `MemLink`; `SerialLink` (two descriptors of one port, put in
`O_NONBLOCK`; a send waits at most `SerialTx::write_timeout`, default 1 s,
and returns `WriteTimeout` with the bytes written; the receiver drops the
partial frame at the next delimiter); `CanLink` over a `SplitCanIo`
(SocketCAN shares one socket between the halves; `ENOBUFS` counts as a full
transmit queue and is retried until `send_timeout`, default 100 ms; the
in-memory bus splits into its channel ends).
`MemLink::delay_handle` injects a per-direction delivery delay for tests.

### Stream framing (USB CDC-ACM, UART, pty) (FROZEN: part of the identify surface)

`kiseki_link::cobs`, no_std. Decided 2026-11-26: the USB link is a standard
CDC-ACM serial interface (plain serial port on every host OS, and the
1200-baud-open reboot convention, blt-0fv4), so datagrams need framing on the
byte stream. Each datagram is one frame:

```
0x00  COBS(message ++ crc16_le(message))  0x00
```

- COBS removes zeros from the body; `0x00` only delimits. Overhead 1 byte per
  254 plus 1, plus 2 CRC and 2 delimiter bytes (`max_frame_len`).
- Leading and trailing delimiter: a receiver that starts mid-stream or loses
  the tail of a frame resynchronises at the next zero, and the next frame's
  leading zero ends a truncated one, so a truncation costs only that frame.
  Empty frames are ignored.
- CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF) over the message,
  little-endian: a truncated frame glued to the next bytes can still be valid
  COBS and must not be delivered.
- Dropped frames (overflow, malformed, CRC) are counted
  (`SerialLinkStats`); the link does not retransmit. Request timeouts and
  sequence numbers handle a lost frame as on CAN.
- Max message per side: the decoder buffer (`decoder_capacity(max)`). Host
  `SERIAL_MTU = 4096`; the STM32 USB firmware accepts 512 (reported as
  `max_message`). Device -> host messages are fixed-size (<= 64 B).
- Firmware writes each frame as 64-byte USB packets plus a short or
  zero-length last packet, so the host's CDC driver passes the bytes on
  without waiting for more.
  (A proposal to pack several queued frames per transfer and pad instead
  of a zero-length packet, same byte stream: `docs/proposals/usb-traffic-proposal.md`
  C3, PROPOSED, ksk-g0ot.)
- The host opens the port at 115200 baud (ignored by CDC-ACM), never 1200.
- Sessions: replies queued for an earlier host session must not answer the
  next one. The firmware clears its outgoing queue and decoder on USB
  disconnect and whenever DTR changes (port opened or closed). The host
  starts request sequence numbers at a random value per `Client` and, before
  `identify`, discards input until the link is quiet for 20 ms (at most
  500 ms). Unsolicited responses become events, at most `MAX_EVENTS` (1024)
  queued; older ones are dropped and counted.
- The decoder delivers at most the configured max message size exactly
  (`Decoder::new(max)`), never the buffer's COBS slack.
- No request retry: a lost frame costs the 500 ms request timeout with the
  request's effect unknown (policy: bean, low priority).

### CAN framing (FROZEN: part of the identify surface)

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
  of 16 frames; protocol sequence numbers cover that. Also undetectable by
  design: loss before the first frame a receiver sees (a fresh receiver
  takes its counter and `mseq` reference from that frame) and loss after
  the last one. So when a device resets mid-session, its fresh receiver
  takes the host's next message as reference and delivers it; the host's
  receiver sees the device's counters restart, may count one loss event
  (statistics only) and delivers the next message. Session start
  (`Client::identify`) drains stale input and checks identity; a device
  reset is otherwise noticed by the host's supervision, not by the framing.
- Max message 255 bytes (`MAX_MESSAGE`); this is the CAN link MTU.
- A device boots without a node id; discovery assigns one at every host
  start (below). `ks-device --can IF` without `--id` and `ks-sim --can
  IF --tx-id .. --rx-id ..` use a fixed pair (node 0: 0x100 / 0x101) for
  debugging.
- USB-CAN bridge boards forward at the CAN frame level; the host does framing
  and talks to every device directly (decided 2026-11-25).

### CAN identifier map (PROPOSED)

11-bit ids; a lower id wins arbitration. No id has its 7 most significant
bits all recessive (`0x7F0..=0x7FF` are invalid in classic CAN 2.0A and
unused). `kiseki_link::can_discovery`. Each command type has its own reply
ids, so a late answer to one command can never share an id with a
different command's answer.

| ids | use | priority |
|---|---|---|
| `0x000` | stop broadcast (reserved, bean blt-q5qq) | highest |
| `0x001..=0x0FF` | reserved: future time-critical broadcasts | high |
| `0x100 + 2N` | host -> node `N`, `N` in `0..=63` | normal |
| `0x101 + 2N` | node `N` -> host | normal |
| `0x180..=0x6FF` | unassigned (reserved); Katapult's ids lie here (below) | |
| `0x700 + N` | probe reply: the device holds node `N` | low |
| `0x740` | probe reply: the device holds no node id | low |
| `0x741..=0x7AF` | unassigned (reserved) | |
| `0x7B0` | reboot-to-bootloader request (reserved, bean blt-0fv4) | low |
| `0x7B1..=0x7BF` | unassigned (reserved) | |
| `0x7C0..=0x7CF` | twin-check replies, id = `0x7C0 + nonce nibble` | low |
| `0x7D0..=0x7DF` | search replies, id = `0x7D0 + key nibble` | low |
| `0x7E0` | discovery command (host) | low |
| `0x7E1` | assignment acknowledgement (device) | low |
| `0x7E2` | identity by key (device; CAN fragmentation) | low |
| `0x7E3` | reset refused: busy (device) | low |
| `0x7E4..=0x7EF` | reserved for discovery | low |
| `0x7F0..=0x7FF` | invalid in CAN 2.0A, never used | |

Katapult's identifiers on the same bus (user-stated, not Kiseki's;
`docs/katapult-interface.md` "CAN identifiers and node id assignment"):
admin `0x3F0` (host) and `0x3F1` (nodes), and node `n` (128..=255) on
`0x100 + 2n` / `0x101 + 2n`, i.e. `0x200..=0x2FF`. All lie in Kiseki's
unassigned `0x180..=0x6FF`, clear of Kiseki's node pairs (node ids
`0..=63`, `0x100..=0x17F`) and its discovery ids; checked at compile time
and by a test (`kiseki-flash` `katapult/can.rs`). The flash step (slice 4)
gives the node it flashes id 128 (`0x200`/`0x201`).

**Bit rate** (PROPOSED): 1 Mbit/s by default. A printer's CAN bus is short
(a few metres: 1 Mbit/s allows about 25 m), every common USB-CAN adapter
and CAN bridge firmware supports it, and the motion traffic needs the
headroom; 500 k / 250 k remain available for long or noisy runs. The
interface's bit rate is set by the OS (`ip link set can0 type can bitrate
1000000`), the firmware's by `can-bitrate` at build time, and the
host's discovery timeouts by `link "can" ... bitrate=` in the printer
config (`DiscoveryOptions::for_bitrate`); all three must agree. (A
mainboard bridge takes its rate from the OS and has no built rate; the
toolhead's built rate and the config must still agree with the OS
(decided 2026-12-08; built, not run on hardware).)

### CAN discovery (DECIDED 2026-11-26/27, protocol PROPOSED)

User decisions: CAN devices are named by device id and node ids are
assigned at every host start (2026-11-26); listing devices is **passive**
and resetting node ids is a separate, explicit broadcast (2026-11-27).

Each device has a 48-bit **discovery key**: `hash64(uid ‖ 0xff ‖ device id)
>> 16` (`kiseki_proto::identity::discovery_key`) and a 32-bit random
**nonce** drawn at boot.

Commands on `0x7E0` (byte 0 the opcode; keys big-endian, 6 bytes):

| command | bytes | effect / answer |
|---|---|---|
| `RESET` | `[01, flags]`, bit 0 force | every device drops its node id, except (unforced) one whose host is **alive**, which keeps it and answers `[81, 00]` on `0x7E3` (identical for all) |
| `QUERY` | `[02, scope << 6 \| k, prefix(6)]` | devices in scope (0 unassigned, 1 all, 2 assigned) whose key starts with the first `k` nibbles answer `[82, byte 1, prefix(6)]` on `0x7D0 + nibble k` |
| `ASSIGN` | `[03, N, key(6)]` | the key's device takes node `N` (restarting the node framing), answers `[83, N, key(6)]` on `0x7E1` |
| `FORGET` | `[04, N]` | the device on node `N` drops it |
| `PROBE` | `[05, 00, key(6)]` | the key's device answers `[85, 00, key(6)]` on `0x700 + N`, or `0x740` without a node id |
| `TWIN` | `[06, r, key(6)]` | every device with the key answers `[86, r, key(6)]` on `0x7C0 + nibble r of its nonce` |
| `READ_ID` | `[07, 00, key(6)]` | the key's device sends `key(6) ++ identify reply datagram (sequence 0)` on `0x7E2`, fragmented from frame counter 0 / message sequence 0 every time |

**Host alive** (device side, `Device::host_active`): a host was heard on
the node (a known message through `Device::handle`) and the host-loss
timeout has not expired since. With the timeout `off` a device counts its
host alive for ever: only a forced reset frees it. Discovery frames never
go through `Device::handle`, so they never count as host traffic and
never touch session state (host-loss timer, faults, group reports): the
identity-by-key reply is built from the state-free `Device::identity()`.

**Why it is collision-safe.** Different data from two transmitters under
one id corrupts both (bit errors, error frames, eventually bus-off).
Every answer that several devices may send at once carries only an echo
of the command with a fixed DLC; what differs between them (next nibble,
node id, nonce nibble) is in the **identifier**, resolved by arbitration.
Identical frames merge or arrive as copies; the host keeps sets. The busy
answer is the same for every device. The identity reply depends only on
the device's key and identity (no counters carried over between reads),
so two clones with identical UID and id send identical frames and merge
harmlessly; devices whose identities differ have different keys and are
never asked together. The acknowledgement is per-device data on one id;
before it, bring-up runs the twin check (8 rounds over the nonce: two
holders of one key answer on different ids in some round unless their
nonces are equal). **Two clones with equal key and equal nonce are
indistinguishable on the bus**: their twin replies and acknowledgements
are bit-identical and merge without error, so both take node N. The
chance is 2^-k for k effective bits of nonce entropy (at most 32; k is
unmeasured, hardware test #79). Limits within this design: the nonce is
drawn anew at every boot, so a miss does not survive a power cycle; and
the first per-device replies that differ (clock-sync timestamps, thermal
reports) collide on the node id as bit errors, so such a pair most likely
shows as a broken link (error frames, framing loss, supervision faults),
which is a likely symptom, not a detection. A key held by more than one device is **never
assigned**; machine bring-up fails naming it. A probe puts the node id in
the identifier, so two holders of one key with different nodes are seen
(and reported) instead of colliding.

**Passive scan** (`passive_scan`, `ks-device devices --can IF [--bitrate
N]`): two tree walks with scope *all*, then per key `PROBE` and `READ_ID` (no twin check:
clones merge harmlessly here). It never sends on node ids, never resets
or assigns, and is not host traffic: a running host is undisturbed and a
dead host's devices still time out (tested with scans every 400 ms).
Warns when two keys report the same node id.

**Bring-up** (`bring_up`, first step of every machine start, `ks-device
--can`; `devices --reset` does steps 1-2):

1. Courtesy listen (50 ms): frames a host sends on node ids (the first
   id of a pair) or another host's discovery commands → refuse unless
   forced. Frames devices send on node ids do not count (K-638): a
   device keeps sending its reports (thermal, 4 Hz) for as long as it
   counts its host alive, also after that host ended its session (this
   host's own reload, reconnect or restart); whether that host is alive
   is the devices' busy answer in step 2.
2. `RESET` (forced only with `--force-can-reset` / `OpenOptions::force_can_reset` /
   `devices --reset --force`). Busy answers → the old host is alive, or
   just died and its devices' host-loss timeout has not run out: resend
   every 500 ms, with progress output, up to the longest host-loss timeout
   of the config's devices on the bus + 2 s (default 7 s), then refuse.
   Then `QUERY scope=assigned k=0`: any answer means a device missed the
   reset; resend it (3 tries), then fail naming the keys still holding a
   node. So no node id that a device holds is ever assigned again.
3. Search with scope *unassigned*; per new key the twin check, then
   `ASSIGN N` with the next free node (retried; two acks: collision, the
   node is forgotten again).
4. The stable identify on each node's id pair (a second answer there is a
   collision too); those links are kept for the session. Bring-up never
   reuses existing assignments (bean ksk-xav1).

**Loss.** CAN acknowledges and retransmits every frame; what remains is
receive overflow. Every search query except the root asks for a prefix
known to exist, so no answer is a loss indicator: the query is retried
(`tries`, 3). A lost answer of one of several siblings leaves no such
indicator, so every search (passive scan and bring-up) always makes a
**second tree walk** (about 20 ms for a few devices) and warns when it
finds devices the first missed; a third or later walk runs only after a
loss indicator or while walks still find devices (`rounds`, at most 3).
At bring-up this second walk is the automatic re-search before a
configured device is reported absent. `confirm` (default 0) re-sends
answered queries, for buses with real loss. Probe, twin, assign and
`READ_ID` are retried the same way; a `READ_ID` reply is accepted only
with the asked key in its first bytes (a late reply of another device is
ignored). Tested with 30 devices and 30 % loss of every discovery answer
(with `confirm 2`, `tries 6`, 8 rounds), with a single lost search answer
under default options (found by the second walk, with a warning), and
with lost `RESET` commands.

**Timing** (`DiscoveryOptions::for_bitrate(bitrate, device latency)`;
frame = 135 bits; device latency 1 ms, a firmware duty): first answer
within 2 latency + 20 frames, quiet 1 latency + 2 frames, identity 2
latency + 30 frames, settle 2 latency + 4 frames. All waits use the bus's
`kiseki_time::Clock`. Measured in virtual time (bus delivery = one frame
time, `can_discovery.rs` `timing_report`):

| devices | 1 Mbit/s passive | 1 Mbit/s bring-up | 250 kbit/s passive | 250 kbit/s bring-up |
|---|---|---|---|---|
| 1 | 39 ms | 101 ms | 80 ms | 162 ms |
| 4 | 146 ms | 198 ms | 301 ms | 361 ms |
| 30 | 1.0 s | 1.0 s | 2.1 s | 2.0 s |
| 64 | 2.1 s | 2.1 s | 4.4 s | 4.2 s |

Bring-up includes the 50 ms courtesy listen; most of the rest is the
8-round twin check per key; the passive scan's second walk doubles its
search time (every device answers both walks).

**Worked example** (bring-up). Devices A (key `3a0000000001`) and B
(`3a7000000000`), no other host:

```
host  (listen 50 ms: silence)
host  RESET                              0x7E0 [01 00]
host  QUERY assigned k=0                 0x7E0 [02 80 000000000000]   no answer: all reset
host  QUERY unassigned k=0               0x7E0 [02 00 000000000000]
A,B   reply nibble 3 (identical frames)  0x7D3 [82 00 000000000000]
host  QUERY k=1 prefix 3                 0x7E0 [02 01 300000000000]
A,B   reply nibble a (identical)         0x7DA [82 01 300000000000]
host  QUERY k=2 prefix 3a                0x7E0 [02 02 3a0000000000]
A     reply nibble 0                     0x7D0 [82 02 3a0000000000]
B     reply nibble 7 (after A: arbitration) 0x7D7 [82 02 3a0000000000]
host  ... k=3..11 down the 0 branch: A's key, then the 7 branch: B's key
host  TWIN r=0..7 key A                  0x7E0 [06 0r 3a0000000001]
A     one nibble per round               0x7Cx [86 0r 3a0000000001]
host  ASSIGN N=0 key A                   0x7E0 [03 00 3a0000000001]
A     ack                                0x7E1 [83 00 3a0000000001]
host  TWIN, ASSIGN N=1 for B; B acks
host  identify on 0x100 (A) and 0x102 (B) with the normal framing
```

A passive scan: `QUERY all` (byte 1 `0x40 | k`) down to both keys, then
per key `PROBE` (A on `0x700`, B on `0x701`) and `READ_ID`.

**Situations.**

- Device resets mid-session: it boots unassigned and never talks on its
  old node id. The host sees the link go silent (supervision fault); a
  passive scan shows it unassigned; a new bring-up assigns it (re-assignment
  inside a running session: bean ksk-bzol).
- Host restart: the old host's devices count it alive until their
  host-loss timeout; the new host's reset waits for that (bounded) or is
  forced. Assignments do not expire by themselves. The same holds for a
  daemon's config reload and reconnect, which end the CAN session and
  bring the bus up again at once: they wait out the devices' host-loss
  timeout (5 s default), the devices' reports meanwhile notwithstanding.
  The devices run the timeout the *previous* session set, so the daemon
  bounds the wait by the larger of the previous session's longest timeout
  on that bus and the new config's, plus 2 s (a reload from 30 s to 5 s
  waits for the 30 s). After a restart the previous value is unknown:
  the new config's longest (at least the 5 s default) bounds the wait,
  and a device that was set to a longer timeout than that is refused as
  "their host is alive"; start again after it has timed out, or force. The
  protocol's maximum (24 h) is far too long to wait by default. The
  wait is logged ("devices report a live host; waiting ...", and when it
  ends).
- Another host on the bus: its devices refuse the reset (busy); the
  courtesy listen also notices what that host sends on node ids; a
  discovery command seen during a scan is a warning. One host per bus is
  supported.
- Duplicate device ids: both found (different keys) and reported; a
  configured duplicate id is a bring-up error; duplicate `id=` in the
  config is a config error.
- Hot-plug after start: silent until queried; a passive scan lists it
  unassigned; the next host start assigns it (bean ksk-xmio).
- On the bus but not in the config: assigned, identified, a note.
- In the config but absent: bring-up error naming the device and id.
- More than 64 devices: the rest stay unassigned, with a warning.

### CAN firmware duties (PROPOSED; bean ksk-11xe)

Implemented for the STM32 FDCAN (`fw/kiseki-fw-stm32/src/can_link.rs`)
over `kiseki_fw_core::can_port::CanPort`, which the simulator's CAN device
also runs (one implementation). **Not run on hardware**
(hwtest 75-87). Status per duty:

- Feed every received frame to `CanNode::on_frame` with
  `Device::host_active()`; send its reply frame; on `read_identity` send
  `CanNode::identity_frames()` (set once at boot from
  `can_node::identity_reply(&device.identity())`); never pass discovery
  frames to `Device::handle`. **Done** (`CanPort::on_frame`).
- Answer every discovery command within 1 ms (`DEVICE_LATENCY`). **Done
  where the bus allows, unmeasured**: the reply is queued at once and
  waits behind at most the one node frame in flight. Bound without lost
  arbitration at 1 Mbit/s: receive-task latency + the frame in flight
  (<= 135 us) + one completion poll (every frame time, 135 us, while the
  controller is error active) + the reply (<= 135 us), about 0.4 ms plus
  the task latency. Frames with lower ids (host node traffic, other
  nodes' node traffic) win arbitration and delay the reply without any
  bound a node could give: on a bus saturated by higher-priority traffic
  the 1 ms is not guaranteed, and the host's discovery retries cover it.
- Transmit queue **priority ordered** (STM32 FDCAN: `TFQM = 1`, queue
  mode, not FIFO), so discovery frames (low priority) never sit ahead of
  a stop, trigger or motion frame. **Done, with one frame in flight**: in
  queue mode, pending buffers with the *same* id leave in buffer-index
  order, not write order (RM0444, FDCAN "Tx queue"), which would reorder
  a message's fragments. So `CanPort::next_frame` hands the controller one
  frame at a time, lowest id first (node traffic before discovery). Cost:
  an idle gap per frame (completion is polled, first after one frame
  time); pipelining is an optimisation bean.
- Rate-limit `READ_ID` handling (at most one identity reply in flight;
  ignore further reads until it was sent). **Done** (counted).
- While unassigned, drop the outbox (`CanNode::frames` yields nothing).
  **Done** (counted). A node id that is forgotten or replaced drops the
  queued frames of the old one and cancels the one in flight.
- Nonce from real entropy, several sources mixed (ADC noise of a floating
  or temperature channel, timer jitter against an independent clock,
  uninitialised RAM); the UID must not be the only input (clones share it).
  The STM32G0B1 has no RNG peripheral. **Done, uncharacterised**: 64
  conversions each of the temperature sensor and VREFINT at 1.5-cycle
  sampling, 64 TIM16 captures of the LSI RC oscillator counted from the
  crystal-derived clock, the device tick after each conversion, and the
  UID, through a SplitMix64-based mixer (`kiseki_fw_support::entropy`).
  Uninitialised RAM is not used: reading it needs `unsafe` (forbidden)
  and cortex-m-rt zeroes `.bss`. How many bits differ between boots is a
  hardware test.
- Accept filters: `0x7E0` and the node's host id. **Done** in hardware
  (all else, including extended and remote frames, rejected); the stop
  broadcast `0x000` is not accepted yet (blt-q5qq).
- Bit rate from `can-bitrate` (default 1 Mbit/s). **Done**: timing
  derived at build time from the crystal (FDCAN kernel clock = HSE),
  exact rates only, sample point by rate as CiA 301 and Linux: 75 %
  above 800 kbit/s, 80 % above 500 kbit/s, else 87.5 % (8 MHz, 1 Mbit/s:
  1 + 5 + 2 quanta, SJW 2, oscillator tolerance 9803 ppm; 500 k and
  250 k: 1 + 13 + 2, SJW 2, 4854 ppm). The host adapter must use the same
  sample point (`sample-point 0.75` at 1 Mbit/s).
- Not sent within 50 ms (`can_port::TX_TIMEOUT_US`, nobody acknowledges):
  cancel the frame and drop the rest of its message (the receiver's frame
  counter sees the gap). **Done**: a lone node never spins and never
  blocks the motion tick or the supervisor.
- Receive without overruns: the FDCAN interrupt (HAL level 2,
  `can_link::set_can_priorities`; `fw/README.md` "Interrupt priorities"; below the motion tick, but see the next paragraph) drains the 3-deep hardware FIFOs into a 64-frame RAM
  buffer (embassy's buffered FDCAN mode); sizing: at most 21.3 frames/ms
  at 1 Mbit/s (47-bit empty frames) x 2 ms longest plausible task latency
  = 43 frames. The hardware FIFO can still overflow only if the interrupt
  is held off for 3 frame times (>= 141 us). The longest sections that mask
  it are the FDCAN interrupt drain itself, the motion tick body (~30 us)
  and `Device::handle` (unmeasured; the firmware logs the longest hold).
  **The FDCAN interrupt delays the motion tick:** embassy-stm32 0.6.0 runs
  its whole body in a critical section, so a tick can start late by up to
  one drain (estimated 20..90 us, unmeasured): step jitter up to that, the
  tick catches up, a sustained storm that starves the executor trips the
  supervisor check (heaters off). The firmware logs the largest tick entry
  lateness (test #83); bean ksk-03gf removes the critical section.
  Counted losses: hardware overruns (`rx lost`: FDCAN IR.RF0L/RF1L
  exactly; bxCAN RFxR.FOVR, latched in the receive interrupts before
  embassy's drain clears it, at least one per overrun);
  lost node fragments (`rx gaps`) when the next fragment arrives (a lost
  last fragment: at the next message or never); NOT counted: frames
  dropped when the 64-frame RAM channel is full (embassy discards them
  silently) and lost discovery frames (the host retries). The receive task
  yields every 8 frames, so a storm cannot starve the other tasks. A lost fragment drops its message (the next START resyncs;
  codec test `fifo_overrun_loss_detected_then_resync`). **A lost node
  frame during a print stops the print**: a lost `enq` gives
  `SequenceGap` (StopMotion), there is no link-level retransmission.
  **Done** (logged, not yet reported on the wire: ksk-xuez); hardware
  test #83 measures it at the step-rate limit with thermal reports.
- An `ASSIGN` of a different node id while assigned is treated as
  "forgotten, then assigned": `Device::host_link_lost` (motion stops,
  heaters off), queued datagrams and frames of the old session dropped,
  the node framing restarted on the new id. An `ASSIGN` of the same id
  only restarts the framing. **Done** (fw-core test
  `assign_of_another_id_while_live_is_forgotten_then_assigned`, simulator
  test `assign_of_another_id_to_a_live_node_ends_its_session`).
- Simulator fidelity: the simulated CAN device runs the same `CanPort`,
  but its in-memory bus "sends" every frame at once. It does **not**
  model the 50 ms transmit cancel, completion-poll latency, receive FIFO
  or buffer overruns, error states or bus-off; those are firmware-only
  and covered by hardware tests 80-83. Frame loss itself can be injected
  on the in-memory bus (`MemCanBus::set_fault`).
- Bus-off: automatic recovery (128 x 11 recessive bits), logged. Link
  loss of any kind (cable, host stopped, bus-off) has no event on CAN; it
  is detected by the device's host-loss timer, and heaters end at their
  deadline, both in `Device::poll` with no frame needed (fw-core test
  `dead_can_link_heater_deadline_and_host_loss_still_act`). **Done.**

## Message size

- `MIN_LINK_MESSAGE = 64`: every link and device must accept it; every
  fixed-size message fits (unit-tested `max_messages_fit`).
- Device reports its receive limit in `Capabilities::max_message` (clamped to
  >= 64). Host sends nothing larger than `min(link mtu, device limit)`.
- `EnqueueAck` reply always fits one CAN frame (6 bytes, tested).

## Streams (per motor)

- First segment: `kiseki/motion/start` with absolute device `start` tick.
  Middle: `kiseki/motion/enq`. Last: `kiseki/motion/end`, or `start` with
  `end: true` for a one-segment stream. The stream position is carried by the
  key, not a body byte.
- Sequence: per-motor wrapping `u8`, must be previous + 1. A gap raises a
  `SequenceGap` `StopMotion` fault (`detail = expected << 16 | got`) and
  returns `EnqueueError::SequenceGap`. A start on an idle motor may use any
  `seq` and resets the sequence (after clean stop, halt, or clear-fault).
- A start on a busy motor is a plain `BadStart` rejection, no fault, whatever
  its seq. `enq`/`end` on an idle motor, or any segment after an end segment
  that has not finished, is `BadStart`.
- `GroupStopped`: the motor is in a stop group that stopped and has not
  been disarmed (a stream start that arrives after the trigger must not run).
- `GroupNotArmed`: stream start on a member of a group that cannot stop it
  yet (no first keepalive, or no local trigger for a keepalive-less group).
- `Grouped`: any segment for a member of a joined motor group other than
  its leader (section "Motor groups"). A stream start for a joined group's
  leader also needs every member enabled (`MotorDisabled`) and configured
  (`DriverUnconfigured`).
- `StartInPast`: start tick already passed. `BadSegment`: order above
  `max_segment_order` or outside evaluator ranges (validated once, at
  enqueue, against the queue tail position: [motion.md](motion.md)
  "Validation at enqueue"). `QueueFull`: host exceeded credit (or a stop
  raced the enqueue). The host never retries a `QueueFull`: its credit
  accounting makes one a host bug or a stop, and either ends the stream.
- A refused segment (any `EnqueueError`) is not queued; neither is a
  request the device answers with a wire error (`ERROR_KEY`, e.g.
  `DeserFailed` for a body that does not decode). Either ends the stream
  for that motor on the host: the next segment would only be refused as a
  `SequenceGap`. The host (`motion::Streamer::run`, `ks-device bench`)
  reports the first refusal or wire error with the device's own error and
  sends nothing more for that motor. Requests already in flight when that
  reply arrives (within the credit window) reach the device and are
  refused as gaps; the host does not report those (test
  `kiseki-host/tests/enqueue_error.rs`).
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
- `kiseki/motion/credit` is only a wake-up, not per segment: sent when free
  slots grew by >= depth/4 (was depth/2; PROPOSED 2026-11-27) since the last ack/Credit, or when the motor stops
  (end, halt, fault). Credits are sent from the credits slot of the
  device's housekeeping rotation, every 4th motion tick: at most 4 motion
  ticks (400 us in a G0 burst image at 10 kHz, 200 us on the H723 at
  20 kHz) after the completion that made one due (was the
  same tick; ksk-2v2n, fw-core test
  `stream_end_credit_leaves_within_the_credits_spacing`). A failed send is
  retried at the next credits slot, so a Credit is delayed by whole slots
  while the outbox is full, never dropped.

## Transmit queue and reply matching (ksk-t9n3, 2026-11-29)

Found on hardware: profile b of `tick-bench` (four motors, SKR over
USB) failed within seconds with motor 0 `SequenceGap` 77/78. The device's
transmit channel holds 8 datagrams (`TX_SLOTS`) and USB drains it far
slower than the receive loop handles requests, so most replies of the
stream-start burst (4 x 63 enqueues) were dropped (`tx_dropped`, also
22 in profile a's 31-request burst). The bench matched replies by the
1-byte request seq alone: a stale entry whose reply was lost took a reply
256 requests later and credited another motor's completion count, so the
host overfilled motor 0's queue (`QueueFull` at 77, then the gap at 78).
The print-time queue (`kiseki-machine`) matched the same way. Reproduced
bit-for-bit in the simulator (`kiseki_sim::SimTx`, test
`profile_b_survives_lost_replies_on_the_old_transmit_path`).

Guarantees now:

- **A reply is never dropped by the device.** Topics (Credit, Fault,
  Triggered, GroupStopped, thermal reports, sensor and probe batches) are
  granted through `Outbox::grant_topic`, which a bounded outbox refuses
  while no more than `REPLY_RESERVE` (2) slots are free. Every firmware
  task that answers a request (USB and CAN receive loops, driver bus,
  socket lines, probe) waits for a free slot before it handles it
  (`outbox::wait_room`); the host's further requests back up on the link
  (USB NAKs; CAN frames wait in the receive buffer, counted if it
  overflows). Enqueue errors are replies, so they are never lost either.
- **No topic the protocol relies on is lost to a full queue.** A refused
  Credit is owed again (next credits slot); a refused fault record stays
  queued and goes out on a later flush, in order (fw-core test
  `topics_leave_the_reply_reserve_and_are_kept_until_sent`); Triggered,
  GroupStopped and probe batches are retried. Thermal reports and sensor
  batches are periodic and may be dropped (counted in `tx_dropped`).
  A fault record lost to its own 4-entry queue is counted; the fault
  stays latched and is readable (`kiseki/fault`).
- **A bulk stream cannot crowd the others out.** An accelerometer batch is
  granted through `Outbox::grant_stream`, which a bounded outbox refuses
  while anything is queued (`STREAM_QUEUED_MAX` 0): the stream holds at
  most one slot, so a link slower than the stream costs the stream its own
  samples (counted), never the other topics their slots (ksk-dq4h; the
  eddy probe's batches still use `grant_topic`).
- **The host matches replies in order** (`kiseki_host::inflight`): a
  reply answers the oldest outstanding tracked request with its seq,
  older ones are counted as lost; at most `MAX_IN_FLIGHT` (128) tracked
  requests are outstanding, so the 1-byte seq never aliases. A new
  request whose seq an outstanding entry still holds (a lost reply, then
  256 or more requests, untracked ones included) drops that entry and
  every older one as lost. Used by the print-time queue (a lost reply
  ends the run with `device ... dropped N stream request replies
  (firmware bug ...)`, kiseki-machine test `tx_backpressure`) and
  `tick-bench` (which reports lost replies).
- **The wait for room ends with the session** (review round 4,
  `kiseki_fw_support::tx_room`). The wait is woken by the transmit task
  (no polling timer) and races the host session's end: on USB a DTR edge
  seen by the receive loop while it waits, or a disconnect or bus reset
  the transmit task sees (its write fails); on CAN the node id dropped
  or replaced. The session's end clears the queue, drops the request
  waiting for room and the datagram the transmit task is writing (also a
  USB write the closed port never reads), and stops the old session's
  motion at once, as before the wait existed. A new session therefore
  never receives an old reply. On CAN only a frame that completes a node
  message waits; discovery, ASSIGN and forget frames are handled at
  once. Residual: one USB IN packet already in the controller's buffer
  when the port closes can still reach the next session (the host's
  framing drops a partial frame; unchanged from before the wait).
  The transmit task checks the session before each write, so a datagram
  it holds for an ended session puts nothing on the bus.
- **A USB bus reset in the middle of a transmission** (ksk-1kvk, STM32H723
  OTG core). An IN transfer the reset interrupts keeps its endpoint
  enabled (DIEPCTLx.EPENA); only a disable clears it (RM0468 Rev 3,
  p. 2730, p. 2807-2808). The USB driver (embassy-usb-synopsys-otg 0.3.3)
  does not disable it on the reset and waits for EPENA to clear before each
  write, so after the re-enumeration the transmit task would wait forever:
  the device took requests and never answered (Manta M8P V2.0, hub resets
  during driver traffic, 2026-12-06). The firmware registers a bus-reset
  callback with the USB stack (`usb_link::BusReset` ->
  `chip::usb_bus_reset`) that runs the RM's IN endpoint disable on every
  IN endpoint still enabled, EP 0 included (a control status packet the
  reset interrupted would block every later control transfer the same
  way), and flushes its FIFO (`kiseki_fw_support::otg_in_abort`; a log
  warning names the endpoints). Confirmed on hardware before the fix
  (2026-12-06, SWD read of the deaf Manta: DIEPCTL2 EPENA = 1 with
  NAKSTS = 1, DIEPTSIZ2 a pending zero-length packet). The register writes
  and the FIFO flush run with interrupts masked, since the driver's
  interrupt handler also writes GRSTCTL (under 17 us per stopped endpoint,
  once per bus reset); the waits for the NAK and the disable run with
  interrupts enabled (bounded, a few ms at worst, thread mode).
  Residual: the callback runs from the USB stack's bus-event poll, which
  does not run while the stack handles a control request. A reset that
  arrives while a control request is mid-transfer on EP 0 (a multi-packet
  IN data stage, or the wait for its status stage) is seen only once that
  transfer ends; if its next EP 0 write waits on the interrupted packet,
  it never ends. The requests a host sends after enumeration
  (SET_CONTROL_LINE_STATE, SET_LINE_CODING) have no IN data stage, so this
  needs a reset inside the enumeration's own descriptor reads. The driver
  upgrade (bean ksk-uhx1) checks whether upstream covers it, and removes
  this stopgap if so. The G0B1's FS device core clears its endpoint registers
  on a reset in hardware (RM0444 Rev 6, p. 1280), and the RP2040 driver
  rewrites the buffer control on SetConfiguration: neither needs it.
  Not handled (bean ksk-vcxh): an OUT packet the driver held unread when the
  reset came is delivered as the next session's first input, and the
  first packet of that session is dropped.
- **Topic sequence numbers count sent topics only.** A refused attempt
  does not take a number, so a gap in the topic seq means a topic was
  really dropped.
- **What may starve under a request flood** (bean ksk-ppyp, OPEN): with
  replies filling the slots topics are refused from, periodic thermal
  reports and sensor batches can be dropped for long stretches (counted
  in `tx_dropped`). The host keeps the last reading it has; it does not
  fault on a missing report (thermal safety is the device's, see
  `docs/thermal.md`). Credits and faults are retried, so stream progress
  and stops are unaffected.
- **Assumption: the simulator's drain rate.** `SimTx::FIRMWARE` drains
  one datagram per motion tick. This is a model of the USB CDC-ACM IN
  path, not a measurement; the hardware run reproduced the failure it
  predicted (profile b), and the fix held there (hwtest 164). A CAN drain model exists since ksk-qrcv (`SimTx::can_bit_rate`: one frame in flight, 135 bits and two frame times per frame, an idle bus; used by the accelerometer tests); it is a model, not a measurement, deliberately pessimistic (two frame times per frame), so the accelerometer stream's sample-loss figures from it are not measurements and the real ones need slice 5's hardware test; no other test uses it yet; the CAN
  back-pressure path is hwtest 166.

## Streamer liveness (host)

`motion::Streamer` (`run`, `timing`):
- `window` = shortest run time of depth/2 consecutive segments. The host
  predicts the device stream tick from the clock model and probes
  `kiseki/motion/pos` once it is `slack = window/4` (clamped 5 ms..1 s) past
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

## Timing pages (bench diagnostics, ksk-t9n3)

`kiseki/system/timing` reads one page of the device's tick statistics
(`TimingReq { page, reset }`; `reset` starts a new window). Units are
device ticks (the timer the motion tick runs on) unless said otherwise.
Maxima and typicals are saturated to u16; the counters (`late_max`,
`lost`, `rx_dropped`, `start_ticks`, `rx_bad`, `rx_reset` wrapping;
`overruns`, `tx_dropped` saturating) are not. Which fields an image
fills depends on its bench feature (`fw/README.md`, "Bench variants";
`bench-lean` keeps only the whole-tick cost).

- `Costs`: period, ticks in the window, whole interrupt body and fast
  path (max, typical), per chore max and typical.
- `Waits`: longest single entry delay and the thread-mode site marked at
  it; motion ticks lost (merged into a later entry); received frames the
  link's framing dropped (USB COBS/CRC/size; CAN: partial messages the
  node reassembly dropped at a frame-sequence gap); longest device-lock hold per site; overruns; guard
  tripped.
- `Motion`: fast path of ticks with a segment start vs other moving ticks
  (max, typical); ticks with a segment start; segment requests handed over
  with their work done before the lock (longest lock hold, longest work
  outside the lock); frames that passed the framing but did not parse
  (fw-core's bad-message count; silent, no reply); messages not queued for
  sending, every core (since the transmit fix only topics: see "Transmit
  queue and reply matching"); partial frames discarded on a USB session
  reset.

Measured values: pending hardware run (hwtest 163). Worst-case encodings are below the 64-byte reply limit (Waits
57 B, Motion 28 B by the review's count; kiseki-proto test
`timing_pages_fit` checks every page with every field at its maximum).

## Faults, halt, clear-fault

- `Fault { source: System|Protocol|Motor(n)|Pin(n)|Sensor(n)|Group(g)|Heater(i)|Probe(i), code,
  severity, tick, detail }`. Codes (26, `FaultCode` in `kiseki-proto`): `QueueUnderrun`, `SequenceGap`, `Late`,
  `BadMessage`, `TxOverflow`, `KeepaliveLost` (`StopMotion`, detail = seq),
  `HostLost`, the thermal codes (`OverTemp`, `SensorRange`, `SensorJump`,
  `SensorStuck`, `HeatingStalled`, `SensorStale`, `HeaterDeadline`; see below
  and [thermal.md](thermal.md)), `SupervisorLost`, `MotionStalled`, the probe
  codes (`EddyProbeError`, `EddyProbeStale`), the lock-outs and checks (`TickOverrun`,
  `InterruptPriority`, `BootCheck`), `PositionMismatch`, `InternalError`,
  and the DMA step playback's lock-outs (`StepGateClosed`,
  `StepStreamStopped`, `StepRingOverflow`).
  Severity ordered `Warning < Pause < StopMotion < Shutdown`.
- `PositionMismatch` (`Motor(i)`, `StopMotion`, detail = the segment's
  seq; ksk-t9n3): at a segment start the motor's position is not the one
  the segment was validated at when it was queued (a 32-bit check word of
  the position, [motion.md](motion.md) "Validation at enqueue"). The
  segment is not loaded. Defensive: no known path leads here (every stop
  bumps the epoch and drops older entries).
- Severity >= `StopMotion`: all motors stop, scheduled toggles discarded,
  first such fault latched; motion and pin requests then return `Faulted`.
- `kiseki/halt`: stop all motion, discard queues and toggles, disarm every
  stop group and trigger; a latched fault stays latched so a halt cannot
  mask it. `Halt` stays its own request; it is not "stop group 0" (see
  [triggered-stops.md](triggered-stops.md)).
- `kiseki/group/disarm` of an arming whose motors still move stops them.
- A trigger stop is not a fault: the group's motors stop, their queues are
  discarded, and they take no new stream until the group is disarmed.
- `kiseki/fault/clear`: re-arm, returns the cleared fault.
- After a halt the host re-anchors: reads position and starts a new stream
  from it (design rule; the start-resets-sequence behaviour supports it, no
  host-side recovery logic exists yet).
- Halts go through the host. Accepted accelerator, not implemented: an
  idempotent CAN stop broadcast (group + sequence), bean blt-q5qq.
- The host does not reattach to running firmware; firmware resets when the
  host resets. Not implemented yet.
- Detailed fault behaviour (which faults pause vs stop, recovery): OPEN.

## Measured sizes

Measured averages, not guarantees. `cargo test -p kiseki-host --test e2e
wire_size_realistic -- --nocapture` prints them (re-verified 2026-11-25):

| profile | avg bytes | max bytes | avg frames | max frames |
|---|---|---|---|---|
| e2e planner (±0.8 µstep/tick, 20..60-tick segments) | 13.96 | 15 | 2.98 | 3 |
| printer-like (10 kHz motion tick, ±38.4 µstep/tick, 10..200 ticks) | 17.32 | 19 | 3.00 | 3 |
| worst-case `EnqueueSegment` | 40 | 40 | 6 | 6 |

`PositionReport` is 25..29 bytes (4..5 frames). Stop-group messages, worst
case incl. the 3-byte header (unit test `group_messages_are_small`):
`group/stop`, `group/alive`, `trigger/alive` 5 B (one CAN frame);
`trigger/fired` 10 B; `group/stopped` 11 B; `group/join` 11 B;
`trigger/arm` 18 B; `DisarmAck` 16 B. Driver and enable messages (unit
test `driver_messages_are_small`): `driver/reg` write 11 B, read 6 B, reply
9 B (`Ok(u32::MAX)`) or 5 B (error); `motor/enable` 5 B, reply 10 B;
`driver/info` reply 7 B; `driver/configured` 5 B, reply 4 B (`Ok`) or 5 B;
`host/timeout` set 9 B, query 4 B, reply 9 B or 5 B;
all at most two classic CAN frames. Device state measured on the
host: 1,672 B device state, 48 B queue slot; thumbv6m numbers pending
(bean blt-32c6).

## Limits and constants

| constant | value | where |
|---|---|---|
| `PROTOCOL_VERSION` | 12 | kiseki-proto |
| host-loss timeout | default 5 s, 1 s to 24 h or off (PROPOSED) | kiseki-proto `HOST_TIMEOUT_*` |
| `HOST_ALIVE_INTERVAL` (host) | 250 ms (PROPOSED) | kiseki-host |
| `MIN_LINK_MESSAGE` | 64 B | kiseki-proto |
| `MAX_QUEUE_DEPTH` | 127 | kiseki-proto |
| `SENSOR_BATCH_LEN` | 8 (PROVISIONAL) | kiseki-proto |
| CAN `MAX_MESSAGE` | 255 B | kiseki-link::can |
| `SERIAL_MTU` (host side of stream links) | 4096 B | kiseki-link::serial |
| USB `MAX_MESSAGE` (STM32 firmware receive limit) | 512 B | fw/kiseki-fw-stm32 |
| STM32 device tick | 8 MHz on TIM2 (32-bit, wraps every 536.9 s) | fw/kiseki-fw-stm32 |
| `MAX_SENSORS` | 2 (PROVISIONAL) | kiseki-fw-core |
| `MAX_GROUPS` (stop-group slots per device) | 2 (PROVISIONAL) | kiseki-fw-core |
| thermal report rate / oversampling | 4 Hz / 16 conversions (PROPOSED) | kiseki-fw-core `thermal` |
| `HEATER_MAX_HOLD_MS` (device cap on a heater command) | 3000 (PROPOSED) | kiseki-proto |
| host heater deadline (`HOLD`) | 2 s after the report (PROPOSED) | kiseki-machine `thermal` |
| TMC2209 bus baud (STM32 firmware) | 115200 (PROPOSED) | fw/kiseki-fw-stm32 `driver_bus::BAUD` |
| `ENABLE_SETTLE` (host) | 130 ms (PROPOSED, to be measured) | kiseki-host::tmc2209 |
| keepalive defaults (host) | 10 ms interval, 50 ms timeout (PROPOSED) | kiseki-host::trigger |
| sim defaults | 10 MHz tick, 500 ticks/motion tick, 75 ppm drift, start tick 0xC000_0000, 3 motors (each a simulated TMC2209 at address = motor), 2 inputs, 4 pins, queue 64 (PROPOSED, as the STM32 firmware), 8 pin slots; `SimResources::from_board` takes motors (TMC2209 bus and address), inputs, LEDs and the board hash from a board file instead (up to 8 motors) | kiseki-sim |

Evaluator limits are in [motion.md](motion.md).

## Not yet

EtherCAT is a different abstraction (actuator level, CiA 402 drives); intent
OPEN. USB link: implemented for the first board (bean blt-afx2), not yet
verified on hardware.
