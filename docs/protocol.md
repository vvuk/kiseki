# Wire protocol (version 12, as implemented)

Source of truth is the code; this doc explains it and records why.

| concern | code |
|---|---|
| types, endpoints, topics, schema hash, codec | `crates/kiseki-proto/src/lib.rs` |
| schema file dump/load | `crates/kiseki-proto/src/schema_file.rs`, bin `kiseki-schema-dump` |
| `Link` trait | `crates/kiseki-link/src/lib.rs` |
| CAN framing | `crates/kiseki-link/src/can.rs`, `canlink.rs`, `socketcan_io.rs` |
| device side | `crates/kiseki-fw-core/src/lib.rs` |
| host client, streamer, clock | `crates/kiseki-host/src/{lib,motion,clock}.rs` |
| triggered stops: device / host relay and move | `crates/kiseki-fw-core/src/{lib,groups}.rs` / `crates/kiseki-host/src/{relay,trigger}.rs` |
| motor enable, driver register bus: device / TMC2209 codec / host | `crates/kiseki-fw-core/src/lib.rs` / `crates/kiseki-fw-core/src/tmc_uart.rs` / `crates/kiseki-host/src/tmc2209.rs` |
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
  `0x373e167c31032d4f` since `kiseki/input/cfg` (2026-11-27; version not
  bumped by user decision until a test version is tagged; before it
  `0x847039bf35d41854`) (11: `0x16b2c1b2be62d306`, 10: `0x05ec709907db5e5a`, 9: `0x8c3d3c7ab6a09f90`, 8: `0xc9842e6921280995`, 7: `0xb2f452a5b030a9e3`, 6:
  `0xe238eadeee54b620`).
  Up to version 11 keys were postcard-rpc's path+schema hash folded to one
  byte, which forced the renames above (and `EnqueueError::DriverUnconfigured`
  instead of `NotConfigured`); version 12 removed that coupling.
- At `Identify` the host rejects a hash mismatch (`HostError::SchemaMismatch`)
  or version mismatch. Small chips do not store the schema; the host looks up
  `schema-out/kiseki-schema-<hash>.json` (written by `kiseki-schema-dump`) for
  dynamic calls (`kiseki-cli call`).
- Capability negotiation is via `Capabilities` in the `Identify` reply.

## Endpoints (host -> device request, device reply)

| path | request | response |
|---|---|---|
| `kiseki/identify` | `()` | `DeviceInfo { schema_hash, protocol_version, board_hash, link, caps }` |
| `kiseki/clock` | `()` | `ClockSample { tick }` |
| `kiseki/pin/toggle` | `ScheduleToggle { pin, tick }` | `Result<(), PinError>` |
| `kiseki/sensor/cfg` | `SensorConfig { sensor, interval_ticks }` | `Result<(), SensorError>` |
| `kiseki/motion/start` | `StreamStart { motor, seq, start, end, segment }` | `Result<EnqueueAck, EnqueueError>` |
| `kiseki/motion/enq` | `EnqueueSegment { motor, seq, segment }` | same |
| `kiseki/motion/end` | `EnqueueSegment` | same |
| `kiseki/motion/pos` | `GetPosition { motor }` | `Result<PositionReport, MotorError>` |
| `kiseki/halt` | `Halt` | `HaltAck { tick }` |
| `kiseki/fault/clear` | `ClearFault` | `ClearFaultAck { tick, cleared: Option<Fault> }` |
| `kiseki/group/join` | `GroupJoin { group: GroupRef, motors (bit mask), keepalive_ticks }` | `Result<(), GroupError>` |
| `kiseki/trigger/arm` | `TriggerArm { group: GroupRef, condition: TriggerCondition, alive_ticks }` | `Result<ArmAck { tick }, GroupError>` |
| `kiseki/group/list` | `()` | `GroupList { armings: [Option<GroupRef>; 4] }` |
| `kiseki/group/disarm` | `GroupRef { group, seq }` | `DisarmAck { triggered: Option<Tick>, stopped: Option<(Tick, StopCause)> }` |
| `kiseki/motor/enable` | `MotorEnable { motor, enable }` | `Result<EnableAck { since: Tick, enabled }, EnableError>` |
| `kiseki/driver/info` | `u8` (motor) | `Result<DriverInfo { kind: DriverKind, address }, DriverError>` |
| `kiseki/driver/reg` | `DriverReg { motor, reg, write: Option<u32> }` | `Result<u32, DriverError>` (value read, or value written) |
| `kiseki/driver/configured` | `DriverConfigured { motor, configured }` | `Result<(), DriverError>` |
| `kiseki/bootloader/enter` (key 0x1e) | `BootloaderEnter { magic }` (`BOOTLOADER_MAGIC` = 0x4B53424C) | `Result<BootloaderAck { kind: BootloaderKind, reboot_after_ms }, BootloaderError>` |
| `kiseki/system/info` (key 0x1f) | `()` | `SystemInfo { bootloader: BootloaderKind, reset_cause: ResetCause, watchdog }` |

Topics, device -> host: `kiseki/fault` (`Fault`), `kiseki/motion/credit`
(`Credit`), `kiseki/sensor/batch` (`SensorBatch`, 8 samples, dummy sensors),
`kiseki/trigger/fired` (`Triggered { group, tick }`), `kiseki/trigger/alive`
(`GroupRef`), `kiseki/group/stopped` (`GroupStopped { group, tick, cause }`).

Topics, host -> device (no reply): `kiseki/group/stop` (`GroupRef`, the
relayed stop) and `kiseki/group/alive` (`GroupRef`, the relayed keepalive).
Topics are used so the relay is fire-and-forget; an undecodable topic body
only counts in `bad_messages`. Semantics: [triggered-stops.md](triggered-stops.md).

`DeviceInfo::board_hash` is the hash of the resolved board definition the
image was built from (`kiseki_board::Board::hash`, 0 for the simulator);
`DeviceInfo::link` is the `LinkKind` (`Usb`, `Can`, `Uart`, `Virtual`) the
image was built for. `kiseki-machine` compares both with the printer
config at bring-up and refuses a mismatch (`BoardMismatch`, `LinkMismatch`:
"rebuild ... and flash"); `kiseki-cli identify` prints them.

`Capabilities::max_steps_per_tick` (protocol 10) is the most microsteps
one motor may emit in one motion tick; above it the device emits the steps
and raises a `Late` `StopMotion` fault. STM32 firmware reports 8
(`kiseki_fw_support::step::MAX_STEPS_PER_TICK`, 160 k steps/s at 20 kHz),
the simulator 8 (`SIM_MAX_STEPS_PER_TICK`, enforced the same way). The
host planner stays 0.05 below it and refuses a move that would need more;
bring-up refuses an axis whose `max-velocity` needs more
(`MachineError::StepRate`).

`kiseki/system/info`: `BootloaderKind` = `None`, `SdCard`, `Katapult`,
`Other`, `Simulated` (the image's device-instance bootloader);
`ResetCause` = flags `power`, `pin`, `software`, `independent_watchdog`,
`window_watchdog`, `low_power`, `option_byte` (STM32: RCC_CSR, read and
cleared at boot; an internal reset also sets `pin`; all false on the
simulator); `watchdog` = the IWDG runs. `independent_watchdog: true` means
the firmware hung or faulted and was reset (`kiseki-cli identify` warns).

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
`kiseki-cli bootloader` sends it and prints the flashtool command.

Keys 0x1e/0x1f were chosen away from the next free key 0x15 on purpose
(parallel work adds endpoints); keys need not be contiguous.

`kiseki/input/levels` (protocol 10) -> `InputLevels { count, levels,
configured }`: bit `i` of `levels` = input `i` reads high now (0 for an
input that is not configured), bit `i` of `configured` = input `i` is
configured. For checking endstop polarity (`kiseki-cli ... machine
"endstops"`).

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

`Capabilities`: `tick_rate_hz`, `motion_tick_ticks`, `max_segment_order`,
`motors`, `queue_depth`, `pins`, `pin_schedule_depth`, `sensors`,
`inputs` (digital trigger inputs), `groups` (stop-group slots),
`max_message`. There is no capability tier (dropped, see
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

## Host-loss watchdog (protocol 9)

User decision (DECIDED 2026-11-27, blt-pqc3): motors are released on host
loss after a timeout; the timeout is configurable and can be turned off
(never released); default on. The details below are PROPOSED (built, not
yet confirmed by the user).

- **Detection on the device** (fw-core, so the simulator and the STM32
  firmware behave the same): every message from the host whose header
  parses and whose key is known (any request or host -> device topic)
  restarts the timer. Unknown keys and unparseable datagrams do not count.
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
  session; cleared").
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
- **Wrap-safe timing**: `Device::poll` adds the ticks elapsed since its
  previous call to a 64-bit silence counter and compares it with the
  timeout in ticks, computed once when the timeout is set (no 64-bit
  multiply or divide in the 20 kHz interrupt), so any timeout up to 24 h works
  across wraps of the u32 tick (8 MHz STM32: every 537 s) as long as `poll`
  runs at least once per 2^31 ticks (268 s at 8 MHz). On the STM32 `poll`
  runs in the SysTick motion interrupt (20 kHz), so the release happens
  even when the USB tasks are stuck.
- **Host side**: the printer config sets it per device
  (`host-loss-timeout`, [config.md](config.md)); `Machine::connect` sets it
  on each device and checks the reply. Liveness while the host is healthy:
  see [host-architecture.md](host-architecture.md).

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
- Register **writes are refused while the motor is enabled or moving**
  (`MotorActive`); reads are always allowed. Enable is refused while a
  write to that motor is in progress (`DriverBusy`). Reconfiguring needs a
  release first (decided 2026-11-27; current changes at standstill: bean).
- fw-core: `Device::take_driver_job` / `finish_driver_job`; board code runs
  the bus outside the device lock. `Device::cancel_driver_job` drops a
  pending or running job without a reply; the STM32 firmware calls it at
  every USB session change so a late reply cannot reach the next session.
  If the bus UART cannot be configured every request gets `Bus`.

## Configuration gate (protocol 8, DECIDED 2026-11-27)

The device requires a configuration step before a motor with a driver
register bus can be used. Motors without a driver bus (plain STEP/DIR
drivers, `driver/info` = `NoBus`) are **not gated**.

- At boot every motor with a driver bus is unconfigured (RAM only: any
  device reset needs setup again).
- While unconfigured: `motor/enable` -> `EnableError::NotConfigured`,
  `motion/start` -> `EnqueueError::DriverUnconfigured`, `group/join` ->
  `GroupError::NotConfigured`. (Enq/end need a started stream; pin and
  sensor requests are not motor commands.)
- `kiseki/driver/configured { configured: true }` ("configuration done") is
  accepted only if a register write to that driver succeeded since boot or
  since the flag last changed (`NotWritten` otherwise), and only on a
  released, idle motor (`MotorActive`), with no write in progress (`Busy`).
- Any successful write clears the flag: a write starts a
  (re)configuration, "done" must follow.
- `configured: false` ("unconfigure", e.g. the host saw GSTAT.reset)
  releases the driver if enabled; refused while moving. A Z axis may then
  drop: the driver's registers are in an unknown state anyway.
- `DriverInfo::configured` reports the flag.
- Known gap: a driver-only reset (motor supply dips, MCU stays up) leaves
  the device believing the driver is configured; only the host's status
  check (GSTAT.reset) notices ([tmc2209.md](tmc2209.md)).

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

### Stream framing (USB CDC-ACM, UART, pty) (PROVISIONAL)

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
- `kiseki/motion/credit` is only a wake-up, not per segment: sent when free
  slots grew by >= depth/2 since the last ack/Credit, or when the motor stops
  (end, halt, fault). A failed send is retried on the next poll.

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

## Faults, halt, clear-fault

- `Fault { source: System|Protocol|Motor(n)|Pin(n)|Sensor(n)|Group(g), code,
  severity, tick, detail }`. Codes: `QueueUnderrun`, `SequenceGap`, `Late`,
  `BadMessage`, `TxOverflow`, `KeepaliveLost` (`StopMotion`, detail = seq). Severity ordered `Warning < Pause < StopMotion
  < Shutdown`.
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
| TMC2209 bus baud (STM32 firmware) | 115200 (PROPOSED) | fw/kiseki-fw-stm32 `driver_bus::BAUD` |
| `ENABLE_SETTLE` (host) | 130 ms (PROPOSED, to be measured) | kiseki-host::tmc2209 |
| keepalive defaults (host) | 10 ms interval, 50 ms timeout (PROPOSED) | kiseki-host::trigger |
| sim defaults | 10 MHz tick, 500 ticks/motion tick, 75 ppm drift, start tick 0xC000_0000, 3 motors (each a simulated TMC2209 at address = motor), 2 inputs, 4 pins, queue 16, 8 pin slots; `SimResources::from_board` takes motors (TMC2209 bus and address), inputs, LEDs and the board hash from a board file instead (up to 8 motors) | kiseki-sim |

Evaluator limits are in [motion.md](motion.md).

## Not yet

EtherCAT is a different abstraction (actuator level, CiA 402 drives); intent
OPEN. USB link: implemented for the first board (bean blt-afx2), not yet
verified on hardware.
