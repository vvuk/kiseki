# Wire protocol (version 12)

The reference for the host-device protocol. The code is the truth: the
Rust types in `kiseki-proto` are the schema, and `ks-schema-dump` writes
every message's fields. [dev/03-wire-protocol.md](dev/03-wire-protocol.md)
explains the layers and the flow; this doc holds the rules, formats, limits
and the reasons behind them. Code locations: [dev/02-repository-map.md](dev/02-repository-map.md).

## Encoding and header

- Bodies are `postcard`. There is no separate IDL.
- Endpoints and topics are declared with `kiseki_endpoints!` /
  `kiseki_topics!` (`kiseki-proto`), which implement postcard-rpc's
  `Endpoint`/`Topic` traits (their 8-byte path+schema keys only feed the
  schema hash) and give each message an explicit **1-byte key**
  (`WireKey`). Endpoints use `0x01..`, device -> host topics `0x40..`,
  host -> device topics `0x60..`, `0x00` is the error reply. An endpoint's
  request and response share its key. A `const` assertion rejects a
  duplicate key within a direction; a retired key is never reused within a
  protocol version (`0x16`, `0x2b` are retired).
- A datagram is one `Header` (discriminant byte, key byte, sequence
  number: the bytes of a postcard-rpc `VarHeader` with a 1-byte key)
  followed by the body; with a 1-byte sequence number the header is 3
  bytes. A wider key is malformed. Replies echo the request's sequence
  number and its width.
- `decode` rejects trailing bytes after the body.
- One firmware, the sensor-only one, encodes and decodes the same bytes
  without postcard ("The sensor-only device's codec" below).
- Unknown key or undecodable body: the device replies under `ERROR_KEY`
  with postcard-rpc's `WireError` (`UnknownKey`, `DeserFailed`).
- Endpoints an image cannot serve are compiled out and answer `UnknownKey`
  (user decision 2026-12-05: no special error): the eddy-probe endpoints
  without a probe bus (`EddyProbes::EDDY_PROBE`), `kiseki/sensor/cfg` where
  the HAL has no raw sensors (every real board), `kiseki/pin/toggle`
  without schedule slots (an STM32 image without `spare-pins`, the RP2040),
  the accelerometer and LED endpoints without that hardware, and
  `kiseki/system/timing` outside bench images. The schema and
  `SCHEMA_HASH` do not change. A host meets this only for a request the
  image was not built for (bring-up warns and refuses eddy Z homing; the
  build-hash check usually refuses the image first).
- The host uses its own synchronous, link-generic client
  (`kiseki_host::Client`), not postcard-rpc's tokio `HostClient`.
- Point-to-point per link; no routing layer.

## Schema hash and version

- `SCHEMA_HASH`: FNV-1a-64 over `PROTOCOL_VERSION`, then
  `SEMANTIC_REVISION` (when not 0), then per message in declaration order
  (endpoint request and response, device -> host topics, host -> device
  topics) its path, 1-byte key and postcard-rpc schema key. Any type, path
  or key change changes the hash.
- `SEMANTIC_REVISION = 1`: meanings the types cannot show. 1:
  `DeviceInfo::uid_hash` is fasthash64 of the chip id (user decision
  2026-12-02).
- `PROTOCOL_VERSION = 12`. By user decision it is not bumped until a test
  version is tagged; wire changes show only in the hash.
- At identify the host refuses a hash or version mismatch
  (`HostError::SchemaMismatch`), naming the device id and firmware it read
  from the stable identify ("... runs incompatible firmware ...: reflash
  it"). Small chips do not store their schema: for dynamic calls
  (`ks-device call`) to a device on another schema the host loads
  `schema-out/kiseki-schema-<hash>.json` (written by `ks-schema-dump`).
- What a device can do comes from `Capabilities` in `kiseki/describe`;
  there is no capability tier.

### The sensor-only device's codec

The firmware for a chip with 32 KiB of flash (`kiseki-fw-f042`, an eddy
probe and an accelerometer) has no room for the code serde generates. Its
messages are encoded and decoded by hand in
`crates/kiseki-fw-core/src/sensor_codec.rs`, in the bytes postcard gives
them. The host and every other device use postcard. The codec changes
neither a message nor `SCHEMA_HASH`.

This states the wire format of those messages a second time, so a change to
one of them in `kiseki-proto` needs the same change there:

| change | what reports it | what to edit in `sensor_codec.rs` |
|---|---|---|
| a field added, removed, renamed or given another Rust type | a compile error, in the codec or where the device builds the message | the message's `Put` (device to host) or `Take` (host to device) |
| fields reordered | the comparison test | the same, in declaration order |
| a variant added to an enum with data that the device sends | a compile error | the enum's `Put` |
| a variant added to an enum that the device receives, or its variants reordered | the comparison test | the `Take` of the message with the enum |
| a request without data given some | a compile error | its row in `sensor_messages!`, moved from `queries` to `requests`, and a `Take` |
| a message the device did not handle or send before | a compile error until it is listed, has a codec and, if received, is dispatched | `sensor_messages!` |

Enums without data that the device sends are written as their variant's
index and need no edit.

`sensor_messages!` is the one list of the device's messages. The dispatch,
the functions that read and send, and the tests are generated from it. The
tests (`tests_sensor_codec.rs`) compare the codec with postcard on values
made from each message's schema: every variant, both arms of every `Option`
and the edge values of every field, then truncated, lengthened and altered
bodies. They need no edit, and a failure names the type and the file.

What they cannot see is a change of meaning that leaves the types alone.
That needs a new `SEMANTIC_REVISION`, for this device as for every other.

## Identify: the stable part

So a host can always say which device it reached and that it needs
reflashing, whatever the schema hash, this surface is **frozen**: every
Kiseki host and firmware of any version produces and accepts it exactly
(`kiseki_proto::identity`; golden bytes in
`crates/kiseki-host/tests/frozen_identify.rs`):

1. **Header**: byte 0 is the discriminant (key width 1, sequence width 1,
   2 or 4 bytes: `0x00`, `0x10`, `0x20`; low nibble 0), byte 1 the key,
   then the sequence number little endian. Devices accept all three widths;
   hosts send 1 byte.
2. **Stream framing** (USB CDC-ACM, UART) as below.
3. **CAN fragmentation** as below, on the node's id pair, and the identity
   reply on `0x7E2`.
4. **CAN discovery subset** to find and identify an old device without
   assigning anything: `QUERY` with scope, its replies, `PROBE` and its
   replies, `READ_ID` and its reply (`key(6) ++ identify reply datagram
   (sequence 0)`, fragmented from frame counter 0 and message sequence 0
   every time).
5. **USB serial string** = the device id.
6. **Identify request**: key `0x01`, empty body.
7. **Identify reply**: key `0x01`, body `Identity`, core fields in this
   order: `protocol_version: u16`, `schema_hash: u64`, `build_hash: u64`
   (varints), `device_id: str` (<= 20 bytes), `firmware: str` (<= 12
   bytes). `build_hash` (below) is what "needs reflash" depends on.

Example: request `00 01 2a`; reply `00 01 2a 0c 88 8e 98 a8 c0 e0 80 81 01
00 0c "q0eysk1s87ex" 05 "0.1.0" 4d 3c 2b 1a` (37 bytes, six CAN frames,
the first `80 00 25 00 01 2a 0c 88`). A device from before the image id
sends the same without the last four bytes and decodes with image id none.

**Extensions.** The core never changes. Optional fields may follow it:
`decode_identity_ext` returns the bytes after the known fields and
`take_optional` reads each, `None` when an older reply ends early; an older
host ignores trailing bytes. Every message must fit `MIN_LINK_MESSAGE`
(64): with the longest varints the core reply is 60 bytes after a 1-byte
sequence, leaving `IDENTITY_EXTENSION_BUDGET` = 4.

The one extension, which uses the whole budget, is the **image id**
(`Identity::image_id`, K-475): 4 bytes, little endian, fixed width. 32 bits
of `hash64` (FNV-1a 64 + SplitMix64 finaliser) over the image's loadable
bytes, each ELF `PT_LOAD` segment in address order as `address (u32 LE) ++
length (u32 LE) ++ bytes`, with the id's own 4 bytes as zero
(`identity::compute_image_id`). `0` (`ImageId::NONE`: older firmware, a
simulated device) and `0xffffffff` (`ImageId::UNSTAMPED`: not built by
`ks-fw build`) mean unknown; the hash never yields either. It fits after a
4-byte sequence too, because a real reply has protocol version 12 (1 byte)
and a build hash below 2^58 (9 bytes): at most 64 bytes
(`IDENTITY_REPLY_MAX`, compile-time assertions here and in each firmware).
Nothing further fits; anything more belongs in `kiseki/describe`.

### Bootloader request and chip id (frozen beside identify)

So `ks-fw flash` can send a board on any schema to its bootloader, two
more exchanges are frozen (user decision 2026-12-16, K-924; golden bytes
in `crates/kiseki-host/tests/frozen_identify.rs`):

8. **Bootloader request**: key `0x1e` (`kiseki/bootloader/enter`),
   request `BootloaderEnter { magic: u32 }` (varint, `0x4b53424c`
   "KSBL"), reply `Result<BootloaderAck { kind: BootloaderKind,
   reboot_after_ms: u16 }, BootloaderError>`. `BootloaderKind` (`None`,
   `SdCard`, `Katapult`, `Other`, `Simulated`, `RomUsb`) and
   `BootloaderError` (`NotSupported`, `MotorsMoving`, `BadMagic`) only gain
   variants at their end. Unchanged since 2026-12-03 (the schema keys are
   pinned to that image's), so every image since then speaks it. Example:
   request `00 1e 2a cc 84 cd da 04`; reply `00 1e 2a 00 02 64` (Katapult,
   100 ms).
9. **Chip id**: key `0x1d` (`kiseki/chip-id`, a read), empty request,
   reply `ChipId { uid_hash: u64 }` (varint): the same value as
   `DeviceInfo::uid_hash` below, 0 without a unique id. Later fields may
   only be appended (`identity::decode_chip_id`). Firmware older than the
   message answers the error reply `UnknownKey`. Example: reply `00 1d 2a`
   followed by the varint.

The host sends both with `kiseki_host::Client` whatever the device's
schema (`Client::request` checks none; `Client::chip_id_stable`).

Everything else (`LinkKind`, `Capabilities`, ...) comes from
`kiseki/describe` (`0x15`) once the hash matched. `Client::identify` does
both, `Client::identify_stable` the first only.

### Device id

1..=20 characters of `a-z`, `0-9`, `-`, not starting or ending with `-`.
Default: the top 60 bits of `hash64(uid)` as 12 base-32 characters from
`0123456789abcdefghjkmnpqrstvwxyz` (no `i l o u`). Hashed, not truncated,
because STM32 UIDs are structured (lot, wafer, x/y) and differ in few bits;
collision chance about `n^2 / 2^61`. The UID is its bytes in memory order
from the UID base (STM32: 12 bytes, what `embassy_stm32::uid::uid()`
returns; RP2040: the flash chip's 8-byte unique id).

Build-time override: `device-id "<id>"`. With `device-id-suffix "chip"` the
override is a prefix (<= 15 characters) and the id `<prefix>-xxxx`, `xxxx`
bytes 0 and 1 of `uid_hash` as lowercase hex, low byte first (the first
four hex digits of the board's Katapult CAN UUID;
`identity::chip_suffixed_id`); a chip without a usable unique id gets
`<prefix>-none` (`identity::uid_hash_is_informative`). The device reports
the full id. The USB serial number is the id, so the port is
`/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00` (`-if01` with a CAN
bridge, whose gs_usb interface is 0). Simulated devices take the config's
`id=`, else the device name, or `ks-sim --id`.

The derivation and the discovery key are **frozen once firmware ships**:
changing either renames every device. Golden vectors: UID `00 01 .. 0b` ->
`fcv1wa6xwhgt`; all-zero UID -> `q0eysk1s87ex`, discovery key
`76c8d8cb67e5`.

### Build hash, link kind and uid_hash

`Identity::build_hash` = `DeviceInfo::board_hash` (0 for a simulator
without a board). Two halves (user decision 2026-12-10, K-622;
`kiseki_board::build_word`):

- **Upper 32 bits**, the must-match word: 6 reserved bits (0), an 8-bit
  board-name hash seeded with the CPU code, an 8-bit CPU code, a 4-bit
  variant (STM32: linked flash size; RP2040: boot2), a 4-bit
  bootloader-offset code, a 2-bit link kind. Reserved bits set or an
  unknown CPU code mean older firmware. Options never change this half.
- **Lower 32 bits**, the config hash: `Device::build_hash` (board file hash
  and link name), then `BuildOptions::build_hash(base)`: SHA-256 of a tag,
  the base, the canonical text of the options that shape the firmware
  (`OptionKey::in_build_hash`: all but the bench and test ones, `board`,
  `link`, `device-id`, `device-id-suffix`) and the cargo features beyond the
  chip's, first four bytes big-endian; the bench terms (`test-pwm-outputs`,
  `test-neopixel`, `steps-per-tick-limit`, `step-mirror`, `boot-marker`,
  `motors-only`) fold in on top.

The firmware build script computes it from its resolved options; the host
computes the same value from the printer config
(`kiseki_config::firmware_options::expected_build`, the function that also
derives the options `cargo fw build` uses). `DeviceInfo::link` is the
`LinkKind` (`Usb`, `Can`, `Uart`, `Virtual`) the image was built for
(`Virtual`: no physical layer, a process of the host).
Bring-up refuses a mismatch of either (`BoardMismatch`, `LinkMismatch`).

`DeviceInfo::uid_hash` = fasthash64 with seed `0xA16231A7` of the chip's
unique id (0 when the HAL has none). The hash is Katapult's, so its low 6
bytes, low byte first, are the chip's Katapult CAN UUID
([katapult-interface.md](katapult-interface.md) "fasthash64 and the CAN
UUID"). The flash step compares it with the UID read through the debug
probe, and addresses the Katapult node a CAN board resets into by it.

## Messages

Endpoints (host request -> device reply). Every row's liveness class is
in "Host liveness" below.

| key | path | request | response |
|---|---|---|---|
| 01 | `kiseki/identify` (frozen) | `()` | `Identity` |
| 15 | `kiseki/describe` | `()` | `DeviceInfo { schema_hash, protocol_version, board_hash, link, caps, uid_hash }` |
| 02 | `kiseki/clock` | `()` | `ClockSample { tick }` |
| 17 | `kiseki/host/alive` | `()` | `ClockSample` (the session's lifeline) |
| 03 | `kiseki/pin/toggle` | `ScheduleToggle { pin, tick }` | `Result<(), PinError>` |
| 04 | `kiseki/sensor/cfg` | `SensorConfig { sensor, interval_ticks }` (0 off; >= 8 motion ticks) | `Result<(), SensorError>` |
| 05 | `kiseki/motion/start` | `StreamStart { motor, seq, start, end, segment }` | `Result<EnqueueAck, EnqueueError>` |
| 06 | `kiseki/motion/enq` | `EnqueueSegment { motor, seq, segment }` | same |
| 07 | `kiseki/motion/end` | `EnqueueSegment` | same |
| 08 | `kiseki/motion/pos` | `GetPosition { motor }` | `Result<PositionReport, MotorError>` |
| 09 | `kiseki/halt` | `Halt` | `HaltAck { tick }` |
| 0a | `kiseki/fault/clear` | `ClearFault` | `ClearFaultAck { tick, cleared: Option<Fault>, watched }` |
| 0b | `kiseki/group/join` | `GroupJoin { group, motors, keepalive_ticks }` | `Result<(), GroupError>` |
| 0c | `kiseki/trigger/arm` | `TriggerArm { group, condition, alive_ticks }` | `Result<ArmAck { tick }, GroupError>` |
| 0d | `kiseki/group/disarm` | `GroupRef` | `DisarmAck { triggered, stopped, max_lag }` |
| 0e | `kiseki/group/list` | `()` | `GroupList` |
| 0f | `kiseki/input/levels` | `()` | `InputLevels { count, levels, configured, watched }` |
| 10 | `kiseki/motor/enable` | `MotorEnable { motor, enable }` | `Result<EnableAck { since, enabled }, EnableError>` |
| 11 | `kiseki/driver/info` | `u8` | `Result<DriverInfo, DriverError>` |
| 12 | `kiseki/driver/reg` | `DriverReg { motor, reg, write: Option<u32> }` | `Result<u32, DriverError>` |
| 13 | `kiseki/driver/configured` | `DriverConfigured { motor, configured }` | `Result<(), DriverError>` |
| 14 | `kiseki/host/timeout` | `Option<HostTimeout>` | `Result<HostTimeout, HostTimeoutError>` |
| 1d | `kiseki/chip-id` (frozen) | `()` | `ChipId { uid_hash }` |
| 1e | `kiseki/bootloader/enter` (frozen) | `BootloaderEnter { magic }` | `Result<BootloaderAck, BootloaderError>` |
| 1f | `kiseki/system/info` | `()` | `SystemInfo { bootloader, reset_cause, watchdog, bench }` |
| 20 | `kiseki/input/cfg` | `InputConfig { input, pull, stop }` | `Result<Option<InputPull>, InputConfigError>` |
| 21 | `kiseki/system/timing` | `TimingReq { page, reset }` | `Result<TimingPage, TimingError>` |
| 22 | `kiseki/link/stats` | `()` | `LinkStats { line_overrun, line_framing, line_noise, line_parity, rx_overruns, frames_dropped, rx_bad, alive_unmatched, rx_gap_max }` |
| 24 | `kiseki/motor-group/set` | `MotorGroupSet { group, joined, invert }` | `Result<MotorGroupState, MotorGroupError>` |
| 25 | `kiseki/motor-group/get` | `()` | `MotorGroupState { groups, joined, invert, limit, limit_joined }` |
| 28 | `kiseki/thermal/info` | `()` | `ThermalInfo` |
| 29 | `kiseki/heater/cfg` | `HeaterConfig` | `Result<(), ThermalError>` |
| 2a | `kiseki/pwm/cfg` | `PwmConfig` | `Result<(), ThermalError>` |
| 30 | `kiseki/eddy-probe/cfg` | `EddyProbeConfig` | `Result<EddyProbeChipId, EddyProbeError>` |
| 31 | `kiseki/eddy-probe/stream` | `EddyProbeStream { probe, decimate }` | `Result<(), EddyProbeError>` |
| 32 | `kiseki/eddy-probe/stats` | `u8` | `Result<EddyProbeStats, EddyProbeError>` |
| 34 | `kiseki/load-cell/cfg` | `LoadCellConfig { load_cell, gain, sample_offset_ticks, ready_timeout_us, stale_ticks }` | `Result<(), LoadCellError>` |
| 35 | `kiseki/load-cell/stream` | `LoadCellStream { load_cell, decimate }` | `Result<(), LoadCellError>` |
| 38 | `kiseki/led/info` | `()` | `LedInfo { chains, max_bytes, frames, refused }` |
| 3c | `kiseki/accel/cfg` | `AccelConfig { accel, kind, rate, range }` | `Result<AccelChipId, AccelError>` |
| 3d | `kiseki/accel/stream` | `AccelStream { accel, on, seconds, stream }` | `Result<(), AccelError>` |

Topics (no reply; an undecodable topic body only counts in
`bad_messages`):

| key | path | body | direction |
|---|---|---|---|
| 40 | `kiseki/fault` | `Fault` | device -> host |
| 41 | `kiseki/motion/credit` | `Credit` | device -> host |
| 42 | `kiseki/sensor/batch` | `SensorBatch` (8 samples, simulated sensors) | device -> host |
| 43 | `kiseki/trigger/fired` | `Triggered { group, tick }` | device -> host |
| 44 | `kiseki/trigger/alive` | `GroupRef` | device -> host |
| 45 | `kiseki/group/stopped` | `GroupStopped { group, tick, cause, alives, last_alive, deadline }` | device -> host |
| 48 | `kiseki/thermal/report` | `ThermalReport` | device -> host |
| 4c | `kiseki/eddy-probe/batch` | `EddyProbeBatch` (4 samples) | device -> host |
| 4d | `kiseki/load-cell/batch` | `LoadCellBatch` (4 samples) | device -> host |
| 50 | `kiseki/accel/batch` | `AccelBatch` | device -> host |
| 60 | `kiseki/group/stop` | `GroupRef` (relayed stop) | host -> device |
| 61 | `kiseki/group/alive` | `GroupRef` (relayed keepalive) | host -> device |
| 68 | `kiseki/heater/set` | `HeaterSet` | host -> device |
| 69 | `kiseki/pwm/set` | `PwmSet` | host -> device |
| 6c | `kiseki/led/write` | `LedWrite` | host -> device |

The stop-group relay uses topics so it is fire-and-forget; semantics,
`DisarmAck::max_lag` and the trigger conditions are in
[triggered-stops.md](triggered-stops.md).

### Capabilities

`tick_rate_hz`, `motion_tick_ticks`, `max_segment_order`, `motors`,
`queue_depth`, `pins`, `pin_schedule_depth`, `sensors`, `inputs`, `groups`,
`max_message`, `max_steps_per_tick`, `unavailable_motors`,
`sensor_dma_shared`, `step_both_edges`.

- `max_steps_per_tick`: the most microsteps one motor may emit in one
  motion tick; above it the device emits the steps and raises a `Late`
  `StopMotion` fault. STM32 firmware reports its build's limit
  (`board::MAX_STEPS_PER_TICK`, at most the step output's cap, 40 for
  burst: `kiseki_fw_support::step::BURST_STEP_CAP`; derivation in
  [motion.md](motion.md) "Step-rate limit"), the simulator the firmware's
  limit for its board (`kiseki_sim::firmware_step_limit`, 25 for others).
  The planner stays 0.05 below it; bring-up refuses an axis whose
  `max-velocity` needs more (`MachineError::StepRate`). The STM32 firmware
  also raises `Late` when a motion tick overruns its period on 3
  consecutive ticks while a motor is busy (detail = cost in ticks).
- `unavailable_motors`: bit i = motor index i exists but this image does
  not drive it (`unused-motors`, motors 0..7 only). Indices always follow
  the board file's stepper order; every motor request to such a motor is
  refused `Unavailable`, and bring-up refuses a config that uses it.
- `sensor_dma_shared`: the eddy probe and the accelerometer share DMA
  channels (STM32F103 toolhead with both, K-553); the host then holds the
  eddy stream on for every eddy operation.
- `step_both_edges`: every edge of STEP is a step (an image built with
  `step-edges "both"`). The host writes `CHOPCONF.dedge` to match, on a
  TMC2209 and a TMC5160, and has no setting of its own for it.

### System info, bootloader entry, timing

- `SystemInfo::bootloader`: `None`, `SdCard`, `Katapult`, `Other`,
  `Simulated`. `reset_cause` flags `power`, `pin`, `software`,
  `independent_watchdog`, `window_watchdog`, `low_power`, `option_byte`
  (STM32 RCC_CSR, read and cleared at boot; an internal reset also sets
  `pin`). `independent_watchdog` means the firmware hung and was reset
  (`ks-device identify` warns). `watchdog`: the IWDG runs.
- `bench`: a bench measurement image (`bench-stream`: driver enables never
  driven, no driver bus, heater and PWM pins never written). It refuses
  `heater/cfg` and `pwm/cfg` with `ThermalError::Bench` and drops
  `heater/set` and `pwm/set`; it still accepts `motor/enable` and reports
  `enabled: true` although the pin is never driven.
- `kiseki/bootloader/enter`: refused `BadMagic` unless the body carries
  `BOOTLOADER_MAGIC` (`0x4B53424C`), `NotSupported` when the bootloader
  cannot be entered from the application (`BootloaderKind::software_entry`:
  `Katapult`, `Simulated`), `MotorsMoving` while a stream runs or is
  queued. Accepted: the device halts, releases every driver, replies,
  ignores every further message, and resets into the bootloader
  `reboot_after_ms` (100 ms) later, by the same path as the 1200-baud
  touch.
- `kiseki/system/timing`: the motion tick statistics, in pages that each
  fit 64 bytes: `Costs` (period, ticks in the window, whole tick and fast
  path max/typical, per-chore max/typical), `Waits` (entry lateness max and
  its site, lost ticks, frames the framing dropped, lock hold max per site,
  overruns, guard tripped), `Motion` (fast path with and without a segment
  start, segment hand-over, parse failures, unsent messages, partial frames
  dropped at a USB session reset). Device ticks, maxima saturated to u16;
  maxima cover the window since the last `reset`. Read page 0 first: it
  folds the tick's maxima in, so the pages are one snapshot. Only images
  built with fw-core's `bench` feature answer; a simulated device answers
  `NotMeasured`; `NoSuchPage` beyond the last page. Which fields are filled:
  [fw/README.md](../fw/README.md) "Tick code guard and bench variants".
- `kiseki/link/stats` (every image; a read, never counts for host
  liveness): the device's receive counters, since boot and wrapping:
  line errors by kind (`line_overrun`, `line_framing`, `line_noise`,
  `line_parity`), receive overruns (`rx_overruns`), frames the framing
  dropped (`frames_dropped`), frames refused after it (`rx_bad`: no message, a body that does
  not decode, a topic the motion core had no room for), `group/alive`
  messages for an arming the device does not hold (`alive_unmatched`);
  and `rx_gap_max`, the longest the UART receive task went between two
  reads of its receive ring since the previous request (device ticks; the
  request starts a new window). An idle line does not count (the task
  sleeps on an empty ring until the line wakes it, and that sleep counts
  only past its 1 ms backstop timer); time spent
  blocked on one frame (waiting for transmit room or for the link core
  to take a command) does. The daemon reads the counters when a device
  stops on a lost keepalive ([triggered-stops.md](triggered-stops.md)
  "Device (fw-core)"), when a segment was lost, and every 10 s while its
  telemetry tap runs (the first read when the tap starts).

  What each link counts; the rest is 0, as on a simulated device:

  | field | UART | CAN, STM32 | CAN, RP2040 | USB |
  |---|---|---|---|---|
  | `line_overrun` | a byte came before the last was taken | | the CAN interrupt came so late that received bits were dropped | |
  | `line_framing` | no stop bit | | frames of other nodes that ended in an error: a bit read wrong | |
  | `line_noise`, `line_parity` | noise, parity | | | |
  | `rx_overruns` | ring overruns, stream restarts | overruns of the controller's receive FIFO | `line_overrun` plus the frames refused because the receive buffer was full | |
  | `frames_dropped` | COBS or CRC errors | messages dropped because a frame was missing | as the STM32 | COBS or CRC errors (STM32 only) |

  On an RP2040 on CAN a loss with `line_framing` up and `rx_overruns`
  unchanged is a bit error; one with `line_overrun` up is the firmware
  being late. The two can also rise together, because an overrun cuts the
  frame it hits short.

### Inputs

- `kiseki/input/cfg`: `Some(None | Up | Down)` makes input `input` a
  digital input with that MCU pull; `None` releases it. Every input boots
  released; RAM only. Errors `NoSuchInput`, `Unavailable` (the image uses
  the pin otherwise), `Armed` (an armed trigger). Arming a trigger on an
  unconfigured input is `GroupError::InputNotConfigured`. The index is the
  device's input table ([board-definition.md](board-definition.md) "Pulls
  and the input table"), guarded by the build hash.
- `stop: Some(level)` in `kiseki/input/cfg` makes the input an emergency
  stop button, pressed at that level (`true`: high). The device looks at
  its buttons every 8 motion ticks (the `HostWatch` housekeeping item): a
  count goes up on a look that finds one pressed and down on any other. At
  20 ms of looks (`STOP_INPUT_MS`) it raises `StopInput` (`System`,
  `StopMotion`, detail = the pressed inputs), once per press, and again
  after a `ClearFault` while the button is still held. The watch needs no
  message from the host and outlives a halt, a clear and host loss; it
  ends when the input is configured without `stop` or released.
- `kiseki/input/levels`: bit i of `levels` = input i reads high (0 when
  not configured), bit i of `configured` = configured, bit i of
  `watched` = an emergency stop button. For endstop polarity checks.

### Load cell

`LoadCellConfig` takes effect at once: the device core stores it under a
new generation, forgets every reading and drops readings of an older
generation; it is refused (`Armed`) while a load-cell trigger is armed.
No firmware image has a load-cell reader yet: they do not know these
endpoints (`UnknownKey`, which the host reports like `NoSuchLoadCell`);
the simulator has one. Batches carry raw readings
(`LoadCellReading::Raw(i32)` or `Failed(LoadCellFailure)`): 4 samples, at
most one per 15 ms. `TriggerCondition::LoadCell { load_cell, tare,
direction, threshold, limit, count }` arms a force threshold on the
filtered value with a force limit ([load-cell.md](load-cell.md)).

### Eddy probe

`EddyProbeConfig` carries `bus: EddyProbeBus` (a board `i2c-bus` number or
an SCL/SDA pin pair); it is answered after the board's bus job, like
`driver/reg` (`Bus` for a bus the image cannot drive). `far_status` names
the STATUS bits tolerated as "far" (only ERR_AHE); such a conversion
arrives as `EddyProbeReading::Far(bits)` with no value. Batches: 4
samples, worst 52 B, at most one per 15 ms. `kiseki/eddy-probe/stats`
returns the sampling task's poll duration min/typical/max and longest poll
interval since the previous read (each read starts a new window).
`TriggerCondition::EddyProbe { eddy_probe, above, threshold, count }` arms a
threshold, `EddyContact { eddy_probe, drop, from, first, second }` the
contact trigger, whose filter coefficients the host computes.
With `sensor_dma_shared` the configuration and a stream start
are refused `AccelActive` while the accelerometer's job or stream runs, the
probe is sampled only while its job runs, its stream is on or an eddy
trigger is armed, and host link loss or host-loss expiry ends its stream.
Details: [eddy-probe.md](eddy-probe.md).

### Accelerometer

- `kiseki/accel/cfg`: `kind` `Adxl345`, `rate` 800/1600/3200 Hz, `range`
  2..16 g; reply `AccelChipId { devid }`. A bus job of board code. Refused
  `Streaming` while the stream runs, `Busy` while a job runs, `Faulted`
  when locked out, `BusShare` when the rate needs more than
  `ACCEL_CAN_SHARE_PCT` (50 %) of the device's own CAN bus (bit rate from
  `Accelerometers::accel_bus_bit_rate`; 0 on CAN refuses every rate),
  `EddyProbeActive` when the eddy probe holds shared DMA channels.
- `kiseki/accel/stream`: boots off. A start needs a configuration, no
  latched fault, no trigger armed on the device (`TriggerArmed`), the
  shared DMA channels free (`EddyProbeActive`) and `seconds` > 0
  (`NoDuration`; more than `ACCEL_STREAM_MAX_S` = 120 is clamped). A second
  start is `Streaming` and changes nothing; a stop is always `Ok`. The
  device sends nothing of a new stream before its reply. `stream` is an id
  the host picks per start.
- `AccelBatch { accel, stream, first, dropped, left, status, tick: [u8; 4],
  count, data: [[u8; 6]; 8] }`, worst 64 B = `MIN_LINK_MESSAGE`: 8 raw
  X/Y/Z samples; `stream` the start's id (tells a new stream from a
  continuation), `first` the wrapping index of the first sample, `tick`
  (`AccelBatch::read_tick`) and `left` the read of the last sample.
  `status`: `Ok`, `Bus`, `Overflow`, `NotConfigured`, `TimeLimit`,
  `TriggerArmed`.
- Rate: at most one batch per `ACCEL_BATCH_MIN_US` (2 ms) on USB, on CAN
  the interval at which 1250-bit batches take 50 % of the bus (2.5 ms at
  1 Mbit/s), with a burst of `ACCEL_BATCH_BURST` (4). Five batch buffers
  (`ACCEL_BUFS`): a late poll that drains a whole FIFO loses nothing unless
  complete batches are still waiting; any drop is counted in `dropped` and
  the index gap.
- Ends: `halt`, `fault/clear`, a latched fault, host link loss and
  host-loss expiry stop it (what is on the device is dropped); a bus error,
  the time limit (so a stream never outlives a crashed host by more than
  120 s, even with the host-loss timeout off) and an armed trigger end it
  with a last batch carrying the status; a reboot boots it off and
  unconfigured.
- Only images whose HAL sets `Accelerometers::ACCEL` have it; the stream
  state is the board's (`AccelPort`).
- **Bus share.** A batch is queued only into an empty transmit queue
  (`Outbox::grant_stream`, `STREAM_QUEUED_MAX` 0), so the stream holds at
  most one datagram and the device's other messages keep their time however
  slowly the link drains (on CAN at most 3 batches, 30 frames, sit ahead
  of any of them). On CAN batches use the node's own device -> host id
  (`0x101 + 2N`). The device bounds only its own stream; two devices
  driven past the config's summed-share check can together fill the bus.

### Addressable LEDs

`kiseki/led/info` answers `LedInfo` (13 B). `LedWrite { chain, offset,
len, data: [u8; 32], show: Option<u16> }` (worst 44 B): `data[..len]` goes
to staging bytes `offset..`; `show = Some(n)` latches staging bytes `..n`
as one frame (latest wins while one is on the wire, never torn). A write
out of range changes nothing and counts in `refused`. Accepted in every
device state. The host sends a frame as 32-byte chunks with `show` on the
last (`Client::led_frame`). A chunk lost on CAN is not noticed: the frame
latches the old staging bytes for that range until the next frame. Design:
[thermal.md](thermal.md) "Addressable LEDs".

## Motor enable

- Every driver starts **released** (ENABLE inactive from the first GPIO
  init); the device never energises one on its own.
- `kiseki/motor/enable` sets the state; a repeated request is a no-op and
  returns the tick of the last change (`EnableAck::since`).
- `motion/start` on a released motor: `EnqueueError::MotorDisabled`
  (`DriverUnconfigured` first when the configuration gate applies). Streams
  do not change the enable state.
- Release while a stream runs or is queued: `EnableError::Busy` (would lose
  steps). Enable while a fault is latched: `Faulted`; release is always
  allowed.
- Halt and `StopMotion` faults **keep** drivers enabled, so every axis
  holds its position. A `Shutdown`
  fault, panic, bootloader entry and host-loss expiry release every driver.
- `PositionReport::enabled` reports the state.
- The enable-to-first-step delay is host-side: the first segment starts at
  least `kiseki_host::tmc2209::ENABLE_SETTLE` (130 ms) after
  `EnableAck::since`. The datasheet gives no ENN-to-STEP time; the figure
  comes from the StealthChop AT#1 time. The device does not enforce it.

## Motor groups

A **motor group** is a set of motors of one device that take
identical steps (the Z motors of a gantry); its **leader** is its lowest
motor. **Joined**, the group runs one segment stream, sent to the leader,
and the step output plays it on every member (a member inverted relative
to the leader with its DIR swapped); **split**, every member is a motor
of its own. Only an image built with `motor-groups` has any.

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

## Host-loss watchdog

User decision (2026-11-27): motors are released on host loss after a
timeout, which is configurable, can be turned off, and is on by default.

- **Expiry**: the device halts (motion, pin schedule, stop groups) and
  releases every driver; heaters are disarmed. If anything was moving or
  enabled it latches `HostLost` (`System`, `Shutdown`, `detail` = timeout
  in ms) so a returning host sees why; idle and released, nothing happens.
  The device acts once per silence. `ClearFault` clears the fault; drivers
  stay **configured** (RAM flag), so the host can re-enable without a new
  setup. `Machine::connect` reports and clears a `HostLost` left from a
  previous session.
- **Link disconnect** (STM32 USB unplug or bus reset, configuration, DTR
  change, on the RP2040 also a USB suspend, which a pulled cable reads
  as: every point the firmware starts a new session; simulator
  `SimHandle::host_disconnect`): `Device::host_link_lost` stops motion at
  once (`HostLost` `StopMotion`, detail 0, if a stream or pin schedule ran),
  turns heaters off and leaves drivers enabled. The timer is not reset: a
  host that does not come back loses the drivers at the timeout, while a
  quick reconnect finds them still enabled.
- **Ordering with stop groups**: a homing move with a remote sensor stops
  on the group keepalive (50 ms default) long before the host-loss timeout
  (>= 1 s). `KeepaliveLost` is latched first and stays latched; `HostLost`
  is still published.
- **Setting**: `kiseki/host/timeout` (`None` queries, `Some` sets) returns
  the setting in force. `HostTimeout::{Off, Millis(u32)}`, bounds
  `HOST_TIMEOUT_MIN_MS` 1000 (ten times the host's 100 ms idle clock
  sampling) to `HOST_TIMEOUT_MAX_MS` 86 400 000 (24 h); others are
  `OutOfRange` and change nothing. Every boot starts at
  `HOST_TIMEOUT_DEFAULT_MS` 5000, so a board with no host cannot hold
  motors forever. RAM only. The printer config sets it per device
  (`host-loss-timeout`, [config.md](config.md)).
- **Wrap-safe timing**: the host watch (a slot of `Device::tick`) adds the
  ticks since its previous call to a 64-bit silence counter and compares
  it with the timeout in ticks, computed once when set (no 64-bit multiply
  in the interrupt), so any timeout works across wraps of the u32 tick as
  long as it runs once per 2^31 ticks. On the STM32 it runs in the motion
  interrupt (every 8th tick), so the release happens even when the USB
  tasks are stuck.
- **Failed bring-up**: a bring-up that fails after it sent counted traffic
  makes every started device safe before letting the links go
  (`Machine::connect_with`, `start_with`): halt, heaters off, motors
  released, 200 ms per request, a silent device skipped, errors reported
  as `MachineError::BringUpCleanup`. It sets the config's
  `host-loss-timeout` only once the whole bring-up has passed. The device
  timeout stays the backstop (a host killed mid bring-up). Residual: a
  board holding a dead host's `Off` that the cleanup cannot reach keeps
  its drivers until power-off. A second host process is refused by the
  host's device lock; a host on another machine on the same CAN bus is
  not.
- **Identify alone is not an active host**: the device sends no thermal
  reports until the first counted message, and a board whose timer ran
  out idle still counts as having no active host after an identify (on
  CAN it then accepts an unforced node reset).
- **Enable and heater commands restart the timer before they take
  effect** (fw-core `link.rs`), so an enable arriving just under the limit
  cannot be released at once by the timer it restarts.

### Host liveness

Rule: **a message that commands or configures the device restarts the
host-loss timer; a read never does.** So reading a board, however often
(a refusing bring-up retrying, a debug `ks-device` polling), can never keep
a dead host's drivers or heaters energised. Every endpoint and host ->
device topic declares its class in its `kiseki_endpoints!` /
`kiseki_topics!` row (`Liveness`, `host_liveness(key)`), so none can be
added without deciding; `host_liveness_table_is_pinned` pins the table.
fw-core applies it at the end of dispatch.

| class | messages |
|---|---|
| counts | `host/alive`, `pin/toggle`, `sensor/cfg`, `motion/start`, `motion/enq`, `motion/end`, `halt`, `fault/clear`, `group/join`, `trigger/arm`, `group/disarm`, `motor/enable`, `driver/configured`, `bootloader/enter`, `input/cfg`, `heater/cfg`, `pwm/cfg`, `eddy-probe/cfg`, `eddy-probe/stream`, `load-cell/cfg`, `load-cell/stream`, `accel/cfg`, `accel/stream`, `motor-group/set`; topics `group/stop`, `group/alive`, `heater/set`, `pwm/set`, `led/write` |
| never (reads) | `identify`, `describe`, `chip-id`, `clock`, `motion/pos`, `group/list`, `input/levels`, `driver/info`, `system/info`, `system/timing`, `thermal/info`, `eddy-probe/stats`, `led/info`, `motor-group/get` |
| on write | `driver/reg` (a write counts), `host/timeout` (a set counts) |

A request that commanded nothing does not count: an undecodable body, and
a `driver/reg` write the device refuses (no such motor, bus busy, motor
active). A well-formed command the device then refuses for its content
does count: it shows a live host and energised nothing. Unknown keys and
CAN discovery frames never count.

- **The lifeline.** A `Client` made a session (`set_session(true)`) takes
  its clock samples as `kiseki/host/alive`; the machine layer makes every
  device's client a session. So the lifeline is the background clock
  service (every 100 ms per device when idle), the run's samples during
  prints, and `Client::send_alive` every 250 ms (`HOST_ALIVE_INTERVAL`) in
  a triggered move's wait, a long segment and the Faulted service. A debug
  `ks-device` is not a session: its reads do not count, its streams and
  moves do.
- **Lifeline rule**: every lifeline period is at most a quarter of the
  shortest accepted timeout: `LIFELINE_MAX_PERIOD` 250 ms (compile-time
  check on `HOST_ALIVE_INTERVAL`), and the machine caps its clock sample
  interval at it whatever `clock_interval` is.
- Tests that prove the lifeline run on bare configs (no heaters, fans or
  LEDs, whose periodic commands would count) and measure the longest gap
  between counting messages on the device
  (`SimConfig::record_host_heard`, `SimHandle::host_heard_max_gap`).

## Driver register bus

The device exposes a chip-agnostic register bus per motor; the host
decides registers and values ([tmc2209.md](tmc2209.md),
[tmc5160.md](tmc5160.md)).

### Drivers fixed at build time

Every register-bus driver is fixed at build time by the driver table
(board file plus the config's socket modules): chip, address and
transport (UART bus, its own line, SPI). `driver/info` reports the entry
(`DriverInfo { kind, address, configured }`), `NoBus` for plain STEP/DIR
(ungated, current from VREF). Every entry is gated from boot
("Configuration gate"), so no register-bus driver can be enabled before
its setup.

### Register access

- `driver/reg` reads (`write: None`) or writes one register. One
  transaction at a time per device; a second request gets `Busy` at once.
  The reply comes when the bus transaction finishes, with the request's
  sequence number.
- Errors: `NoSuchMotor`, `NoBus`, `BadRegister` (> 0x7F for a TMC2209),
  `Busy`, `NoReply`, `BadCrc`, `BadReply`, `BadEcho`, `Bus`, `MotorActive`,
  `NotWritten`, `Unavailable`, `Faulted`, `StepEdges`. A write's `Ok` only means the
  datagram went out; the host confirms with the chip's write counter.
- **Writes are refused while the motor moves** (`MotorActive`); reads are
  always allowed. On an enabled idle motor only the retune registers may be
  written (TMC2209: GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS,
  TCOOLTHRS, SGTHRS, COOLCONF, CHOPCONF, PWMCONF), and the motor stays
  configured (user decision 2026-12-06). While a write is pending a stream
  start is refused `DriverUnconfigured` and an enable `DriverBusy`.
- **A CHOPCONF write must match the image.** A write to 0x6C whose bit 29
  (`dedge`) differs from `Capabilities::step_both_edges` is refused
  `StepEdges` before it reaches the bus. The rule holds in every image and
  for a retune: a driver in the other mode would move double or half.
- fw-core: `Device::take_driver_job` / `finish_driver_job`; board code runs
  the bus outside the device lock. `cancel_driver_job` (at every session
  change) drops a pending job without a reply, so a late reply cannot
  reach the next session. A write already running stays pending until it
  finishes, then sends no reply and leaves the motor unconfigured, so no
  enable gets in under it; a running read is dropped at once.

### Configuration gate

A motor with a driver-table entry must be configured before use; motors
without one are not gated.

- At boot every such motor is unconfigured (RAM only: a device reset needs
  setup again; host loss keeps the flags).
- Unconfigured: `motor/enable` -> `NotConfigured`, `motion/start` ->
  `DriverUnconfigured`, `group/join` -> `NotConfigured`.
- `driver/configured { true }` is accepted only after a successful
  CHOPCONF write to that driver since boot or since the flag last changed
  (`NotWritten`; other registers do not count), on a released idle motor (`MotorActive`), with no write
  pending (`Busy`).
- A successful write on a released motor clears the flag (a
  reconfiguration has started). A retune write on an enabled idle motor
  keeps it.
- `configured: false` (the host saw GSTAT.reset) releases the driver;
  refused while moving.
- Known gap: a driver-only reset (motor supply dip, MCU up) leaves the
  device believing the driver is configured; only the host's status check
  (GSTAT.reset) notices.

## Thermal

Design and safety argument: [thermal.md](thermal.md).

- `ThermalInfo { adc_channels, adc_bits, oversample, heaters, pwm_outputs,
  report_ticks, configured, watchdog, heat_without_watchdog }`: channel i =
  the i-th board `thermistor`, heater i = the i-th `heater`, PWM output i =
  the i-th `pwm-output` (at most 4 each). `fan` and `led` are printer-config
  roles on a generic PWM output.
- `ThermalReport` every `report_ticks` (250 ms): `tick`, `raw[4]` (sum of
  16 conversions, `RAW_INVALID` 0xFFFF without one), `duty[4]`,
  `outputs_forced` (outputs held on by their fan link), `armed` (bit i =
  heater i armed); 34 B. Raw units only. Published only while a host is
  active and only by devices with ADC channels, so idle nodes put no
  traffic on a shared CAN bus; the safety checks run regardless.
- `HeaterConfig { heater, channel, rising, raw_min, raw_max, raw_hot,
  max_duty, pwm_period_ms (10..=10000), max_jump, stuck_reports, runaway {
  min_duty, window_ms, min_rise } }`, requires `raw_min < raw_hot < raw_max
  <= 16 x (2^bits - 1)`. Device caps: window 1..=120 s, `stuck_reports`
  1..=2400, `max_jump` <= full scale / 4; an ADC wider than 12 bits offers
  no channels. Errors `NoSuchOutput`, `NoSuchChannel`, `BadLimits`,
  `WouldWeaken`, `NoWatchdog`, `Faulted`, `Bench`. Refused without a
  hardware watchdog unless the image has the build-time override, and
  while a fault is latched. A heater that is on accepts only a
  configuration that loosens nothing (`WouldWeaken`); one that is off takes
  any valid configuration, its checks reset first (K-628). A configuration
  **arms** the heater.
- Every latched fault, host-loss expiry, disconnect, bootloader entry and
  `SupervisorLost` turn all heaters off **and disarm** them; a
  `heater/set` to a disarmed heater is ignored (counted) until the next
  configuration.
- `HeaterSet { heater, duty, until }`: duty cut to `max_duty`, `until` to
  now + `HEATER_MAX_HOLD_MS` (3 s); at `until` the output goes to 0 and a
  `HeaterDeadline` `Warning` is published (not latched). The host sends a
  2 s deadline.
- `PwmSet { output, duty }`; `PwmConfig { output, max_duty, link:
  Option<FanLink { channel, rising, raw_on, duty }> }`: `max_duty` caps
  every duty of the output (no cap until configured). With a link (the
  heater-linked fan backstop) the device runs the output at least at
  `duty` while the channel reads at or hot-ward of `raw_on`, with or
  without the host. A link that would hold the output at 0 is `BadLimits`.
- Faults `FaultSource::Heater(i)`: `OverTemp`, `SensorRange`,
  `SensorJump`, `SensorStuck`, `HeatingStalled`, `SensorStale`
  (`StopMotion`, latched, all heaters off), `HeaterDeadline` (`Warning`).
  PWM outputs are left as they are on a fault.

## Faults, halt, clear

- `Fault { source, code, severity, tick, detail }`; `source` is `System`,
  `Protocol`, `Motor(n)`, `Pin(n)`, `Sensor(n)`, `Group(g)`, `Heater(i)` or
  `Probe(i)`. Severity `Warning < Pause < StopMotion < Shutdown`. The codes
  are `FaultCode` in `kiseki-proto`.
- Severity >= `StopMotion`: all motors stop, scheduled toggles are
  discarded, every heater turns off, the first such fault is latched;
  motion and pin requests then return `Faulted`.
- `QueueUnderrun`, `Late`,
  `KeepaliveLost` (detail = seq), `HostLost`: see the sections above and
  [triggered-stops.md](triggered-stops.md).
- `SequenceGap` (`detail = expected << 16 | got`): not raised. Firmware that
  does not know "Lost segments" raises it on a gap; the host then ends the
  run and says to flash the device.
- `PositionMismatch` (`Motor(i)`, `StopMotion`, detail = seq): at a segment
  start the motor's position is not the one the segment was validated
  against ([motion.md](motion.md) "Validation at enqueue"). Defensive; no
  known path leads here.
- `StopInput` (`System`, `StopMotion`, detail = pressed inputs): an
  emergency stop button ("Inputs"). It replaces a latched `HostLost`,
  which a returning host takes for harmless.
- `SupervisorLost` / `MotionStalled` (`System`, `StopMotion`): board code
  saw the executor or the motion tick stall; heaters disarmed.
- **Lock-outs** (`System`, `Shutdown`): latched until reset, `ClearFault`
  answers `None` and sends the fault again just before its ack, so a host
  that missed it learns the cause; bring-up refuses such a device
  (`MachineError::LockedOut`). After one, motion, enables and heating are
  refused, and PWM, driver, probe and sensor configuration answer
  `Faulted`.
  - `TickOverrun` (detail = last tick cost): the motion-interrupt overrun
    guard tripped. It replaces an earlier latched fault, and the device
    stops polling, so the fault goes out with the next reply, not
    spontaneously.
  - `InterruptPriority` (detail `0x8000_0000` if SysTick was not at its
    level, plus the first peripheral line at the wrong level + 1 in the low
    16 bits; `0xFFFF_FFFF` if the check could not run): the interrupt
    priority read-back at boot and 2 s later failed.
  - `BootCheck` (cause in bits 31..24, value in 23..0,
    `kiseki_proto::boot_check`: 1 clock reset step, 2 crystal did not
    start, 3 crystal timer did not count, 4 crystal before the PLL, 5 TIM2
    clock, 6 HSI timer did not count, 7 crystal after init, 8 USB supply).
  - `InternalError` (cause in 31..16, value in 15..0): a self-check found
    a bug. Cause 1 (`INTERNAL_TICK_REFUSED`): a motion tick was refused its
    state, so its work was skipped; value = refusals so far. Cause 2
    (`INTERNAL_STEPS_LOST`): a timed step output could not place steps it
    was handed; value = steps lost (saturated). Cause 3
    (`INTERNAL_WATCHDOG_SCOPE`, RP2040, at boot): the armed watchdog's
    reset would not reset the pins (PSM WDSEL without RESETS); value =
    WDSEL bits 0..15.
  - DMA step playback (`step-output "precise-dma"`, STM32H7):
    `StepGateClosed` (detail = steps dropped: the dead-man gate closed with
    motion in flight; an idle trip re-arms silently), `StepStreamStopped`
    (port in bits 31..24, steps dropped in 23..0: a stream out of step with
    the pacing timer), `StepRingOverflow` (steps not placed: beyond the
    rings' horizon, or no exact 1 us slot). See
    [dev/06a-dma-step-output.md](dev/06a-dma-step-output.md).
  After all but `TickOverrun` the device keeps polling and the link stays
  up (except `BootCheck` 8, where no USB link is possible).
- `kiseki/halt`: stop all motion, discard queues and toggles, disarm every
  stop group and trigger; a latched fault stays latched. `Halt` is its own
  request, not "stop group 0".
- `group/disarm` of an arming whose motors still move stops them. A
  trigger stop is not a fault: the group's motors stop, their queues are
  discarded, and they take no new stream until disarmed.
- `kiseki/fault/clear` re-arms and returns the cleared fault and the
  inputs watched as emergency stop buttons.
- After a halt the host re-anchors: it reads the position and starts a new
  stream from it.
- Halts go through the host; there is no CAN stop broadcast (`0x000` is
  reserved for one).

## Time

- Device ticks are wrapping `u32`; ordering uses `tick_diff(a, b) = (a -
  b) as i32`. The host extends ticks to u64 (`clock::TickExtender`, valid
  while observations are < 2^31 ticks apart).
- Clock model (`clock::ClockModel`): each clock sample gives (send, tick,
  receive), the midpoint is the reading's host time; a least-squares fit
  `tick = offset + rate * t` over a sliding window, preferring low-RTT
  samples. A sample more than a quarter of 2^31 ticks after the newest
  drops the older samples and restarts the model, its tick extended to the
  wrap nearest the old estimate so extended ticks stay continuous;
  `recover` then spaces 8 samples 50 ms apart.
- On CAN (`ClockModel::on_can`, by the config's bit rate) the answers just
  after the tick wraps are shorter: the tick is a variable-length number,
  and below 2^21 ticks (2.1 s at 1 MHz, 0.26 s at 8 MHz) the answer fits
  one frame instead of two. The model counts such an answer as one that
  came later, by the middle of what it can lack: 79 to 270 bit times for
  the frame, up to 10 for a byte. The other half of that range is added to
  its error bound. Answers of one frame and those of two are fitted
  separately, and the fit with the least bound counts. A machine that
  connects within a few seconds of a wrap on a slow bus can have a figure
  above the limit for about 3 s. For about 3 s after a wrap a sudden change
  of the host clock's rate by 30 ppm or more can take the error further
  past the bound than at other times, because a change is looked for only
  once 17 answers of the new length are in; the few ppm of an NTP update
  are covered. On every other link nothing is corrected. A serial link
  has a weaker form of the effect, as each byte that the answer lacks
  makes it faster: in simulation the bound rises to about 0.19 ms at 250000
  baud and 0.34 ms at 115200, just below the default limit of 0.35 ms.
- Streaming requires a clock model (`Streamer::new` takes one).

## Links

`trait Link { mtu(); send(&[u8]); try_recv(&mut [u8]) -> Option<usize> }`,
non-blocking, usable in firmware; `BlockingLink` (std) adds
`recv_timeout` and `recv_timeout_at`. Datagrams up to `mtu` are delivered
whole and in order or not at all; a lossy link detects and counts loss,
and upper-layer sequence numbers decide what it means. `SplitLink` (std)
splits a link into send and receive halves for the host relay's threads:
`SerialLink` uses two descriptors in `O_NONBLOCK` (a send waits at most
`write_timeout`, 1 s); `CanLink` shares one SocketCAN socket (`ENOBUFS` is
a full queue, retried until `send_timeout`, 100 ms).
`MemLink::delay_handle` injects per-direction delays for tests.

### Stream framing (frozen)

USB is a standard CDC-ACM serial interface (a plain serial port on every
OS, and the 1200-baud reboot convention), and a UART link is a plain
serial line, so datagrams are framed on the byte stream
(`kiseki_link::cobs`, no_std):

```
0x00  COBS(message ++ crc16_le(message))  0x00
```

- COBS removes zeros from the body; `0x00` only delimits. Overhead 1 byte
  per 254 plus 1, plus 2 CRC and 2 delimiter bytes.
- Leading and trailing delimiters let a receiver that starts mid-stream or
  loses a tail resynchronise at the next zero; a truncation costs one
  frame. Empty frames are ignored.
- CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF), little endian: a
  truncated frame glued to the next bytes can still be valid COBS.
- Dropped frames (overflow, malformed, CRC) are counted
  (`SerialLinkStats`); no retransmission, and no request retry: a lost
  frame costs the 500 ms request timeout with its effect unknown.
- Max message: the decoder's (`Decoder::new(max)` delivers at most `max`).
  Host `SERIAL_MTU` 4096; the STM32 and RP2040 USB firmware and the STM32
  UART firmware accept 512. Device -> host messages are fixed-size
  (<= 64 B).
- The firmware writes each frame as 64-byte USB packets plus a short or
  zero-length last packet, so the host's CDC driver passes it on at once.
  On a UART each frame is one DMA write.
- Rate: the host opens a USB port at 115200 baud (ignored by CDC-ACM),
  never 1200. A UART runs 8N1 without flow control at the printer
  config's `baud=` (default 250 000, at least 57 600), which the image is
  built with (`uart-baud`); the host checks the rate the port reports
  and refuses one more than 2 % off.
- A receiver that lost bytes (a UART receive ring that overran) drops the
  frame in progress and the bytes up to the next delimiter
  (`Decoder::skip_to_delimiter`).
- Sessions: the firmware clears its outgoing queue and decoder on USB
  disconnect and whenever DTR changes. A UART has no such signal and the
  device never ends a session on its own there: a host that stops talking
  is ended by the device's host-loss timer, and a new host first stays
  silent on the port for longer than that timer (the longest host-loss
  timeout the device may run, at least the 5 s default, plus 2 s), so it
  never meets the old session. The host starts sequence numbers at a
  random value per `Client` and, before `identify`, discards input until
  the link is quiet for 20 ms (at most 500 ms). Unsolicited messages become
  events, at most `MAX_EVENTS` (1024) queued.
- No flow control on either link: a device reads a request only once it
  has room for the reply. On USB the host's writes wait; on a UART the
  bytes wait in the device's receive ring, which holds everything the
  host can have in flight: `MAX_REQUESTS_IN_FLIGHT` (128) tracked
  requests from the queue runner, or a triggered move's queue depth per
  motor for every motor of the board, each at most 45 bytes framed, plus
  the untracked traffic.

### CAN framing (frozen)

Classic 8-byte frames, Kiseki's own split and reassembly (not ISO-TP).
Byte 0:

```
bit 7 START   bit 6 END   bits 5-4 reserved (0)   bits 3-0 frame counter (+1 mod 16 per frame on this id)
```

- Single frame `START|END`: `[hdr, mseq, data 0..=6]`.
- `START`: `[hdr, mseq, total_len (7..=255), data 0..5]`, always 8 bytes.
- Continuation / `END`: `[hdr, data 1..=7]`.
- `mseq`: message sequence, +1 mod 256 per message on this id.
- Loss detection: a frame counter gap drops the partial message (resync at
  the next START); an `mseq` gap on START means whole messages lost; a
  length mismatch at END. Duplicates are dropped. Undetectable: loss of a
  multiple of 256 messages and 16 frames together (the protocol's
  sequence numbers cover it), and loss before the first frame a fresh
  receiver sees (it takes its references from that frame). A device reset
  mid-session is noticed by the host's supervision, not the framing.
- Max message 255 bytes (`MAX_MESSAGE`), the CAN link MTU.
- A device boots without a node id; discovery assigns one at every host
  start. `ks-device --can IF` without `--id` and `ks-sim --can` use node 0
  (`0x100`/`0x101`) for debugging.
- USB-CAN adapters and bridge boards forward frames; the host frames and
  talks to every device directly.

### CAN identifier map

11-bit ids; a lower id wins arbitration (`kiseki_link::can_discovery`).
Each command type has its own reply ids, so a late answer to one command
never shares an id with another command's answer.

| ids | use |
|---|---|
| `0x000` | stop broadcast (reserved, not built) |
| `0x001..=0x0FF` | reserved: time-critical broadcasts |
| `0x100 + 2N` | host -> node `N`, `N` in `0..=63` |
| `0x101 + 2N` | node `N` -> host |
| `0x180..=0x6FF` | unassigned; Katapult's ids lie here |
| `0x700 + N` | probe reply: the device holds node `N` |
| `0x740` | probe reply: no node id |
| `0x7B0` | reboot-to-bootloader request (reserved) |
| `0x7C0..=0x7CF` | twin-check replies, `0x7C0 + nonce nibble` |
| `0x7D0..=0x7DF` | search replies, `0x7D0 + key nibble` |
| `0x7E0` | discovery command (host) |
| `0x7E1` | assignment acknowledgement |
| `0x7E2` | identity by key (CAN fragmentation) |
| `0x7E3` | reset refused: busy |
| `0x7E4..=0x7EF` | reserved for discovery |
| `0x7F0..=0x7FF` | invalid in CAN 2.0A, never used |

Katapult on the same bus ([katapult-interface.md](katapult-interface.md)
"CAN identifiers and node id assignment"): admin `0x3F0`/`0x3F1`, node `n`
(128..=255) on `0x100 + 2n` / `0x101 + 2n`, i.e. `0x200..=0x2FF`, clear of
Kiseki's node and discovery ids (compile-time check and a test in
`kiseki-flash`). The flash step gives the node it flashes id 128.

**Bit rate**: 1 Mbit/s by default (short printer buses, supported by every
common adapter, and the motion traffic needs the headroom); 500 k and
250 k for long or noisy runs. The OS sets the interface's rate, `can-bitrate`
the firmware's at build time, and `link "can" ... bitrate=` the host's
discovery timeouts (`DiscoveryOptions::for_bitrate`); all three must agree.
A mainboard bridge takes its rate from the OS.

### CAN discovery

User decisions: CAN devices are named by device id, node ids are assigned
at every host start (2026-11-26); listing devices is passive and resetting
node ids is a separate, explicit broadcast (2026-11-27).

Each device has a 48-bit **discovery key** `hash64(uid ‖ 0xff ‖ device id)
>> 16` (`identity::discovery_key`) and a 32-bit random **nonce** drawn at
boot. Commands on `0x7E0` (byte 0 the opcode; keys big-endian, 6 bytes):

| command | bytes | effect / answer |
|---|---|---|
| `RESET` | `[01, flags]`, bit 0 force | every device drops its node id, except (unforced) one whose host is alive, which answers `[81, 00]` on `0x7E3` |
| `QUERY` | `[02, scope << 6 \| k, prefix(6)]` | devices in scope (0 unassigned, 1 all, 2 assigned) whose key starts with the first `k` nibbles answer `[82, byte 1, prefix(6)]` on `0x7D0 + nibble k` |
| `ASSIGN` | `[03, N, key(6)]` | the key's device takes node `N`, answers `[83, N, key(6)]` on `0x7E1` |
| `FORGET` | `[04, N]` | the device on node `N` drops it |
| `PROBE` | `[05, 00, key(6)]` | answer `[85, 00, key(6)]` on `0x700 + N`, or `0x740` without a node |
| `TWIN` | `[06, r, key(6)]` | every holder of the key answers `[86, r, key(6)]` on `0x7C0 + nibble r of its nonce` |
| `READ_ID` | `[07, 00, key(6)]` | `key(6) ++ identify reply datagram (sequence 0)` on `0x7E2`, fragmented from counter 0 / sequence 0 every time |

**Host alive** (`Device::host_active`): a host was heard on the node and
the host-loss timeout has not expired since; with the timeout `Off` for
ever (only a forced reset frees it). Discovery frames never go through
`Device::handle`, so they never touch session state; the identity reply is
built from the state-free `Device::identity()`.

**Why it is collision-safe.** Different data from two transmitters under
one id corrupts both. Every answer several devices may send at once
carries only an echo of the command with a fixed DLC; what differs (next
nibble, node id, nonce nibble) is in the **identifier**, resolved by
arbitration. Identical frames merge; the host keeps sets. The identity
reply depends only on key and identity, so two clones with identical UID
and id send identical frames. Before an assignment, bring-up runs the twin
check (8 rounds over the nonce). Two clones with equal key **and** equal
nonce are indistinguishable and both take node N (chance 2^-k for k bits
of nonce entropy, at most 32); the nonce is redrawn at every boot, and
their first differing replies collide as bit errors, so such a pair most
likely shows as a broken link. A key held by more than one device is never
assigned; bring-up fails naming it.

**Passive scan** (`passive_scan`, `ks-device devices --can IF`): tree
walks with scope *all*, then per key `PROBE` and `READ_ID`. It never sends
on node ids, resets or assigns, and is not host traffic. Warns when two
keys report the same node.

**Bring-up** (`bring_up`, first step of every machine start; `devices
--reset` does steps 1-2):

1. Courtesy listen (50 ms): frames a host sends on node ids, or another
   host's discovery commands, refuse unless forced. Frames devices send do
   not count: a device keeps reporting while it counts its host alive, also
   after that host's own reload or restart; the busy answer in step 2
   decides.
2. `RESET` (forced only with `--force-can-reset` /
   `OpenOptions::force_can_reset`). Busy answers mean the old host is alive
   or its devices' timeout has not run out: resend every 500 ms up to the
   longest host-loss timeout of the config's devices on the bus + 2 s
   (7 s by default), then refuse. Then `QUERY scope=assigned k=0`: any
   answer means a device missed the reset; resend (3 tries), then fail
   naming the keys. So no held node id is ever assigned again.
3. Search with scope *unassigned*; per new key the twin check, then
   `ASSIGN` the next free node (two acks: collision, forgotten again).
4. The stable identify on each node's id pair; those links are kept for
   the session. Two replies to one request, or a reply with another
   identity, mean two devices on the node: it is refused and gets no link.
   Any other message, such as the fault a device locked out at boot sends
   right after its reply, makes the host identify again (3 tries) until a
   new request is answered; a reply to an earlier request is only late.
   After such a message the host also searches with scope *assigned* and
   sends `PROBE` to every key found: another key on the node, or an answer
   lost in that search, refuses it. A bus without such messages is not
   searched again. A fault heard here becomes a warning that names the
   device, or only the node if it was refused.

A daemon's config reload or reconnect brings the bus up again and waits
out the devices' timeout from the *previous* session: the wait is bounded
by the larger of the previous session's longest timeout on that bus and
the new config's, plus 2 s. After a process restart the previous value is
unknown, and a device set to a longer timeout is refused as "their host is
alive" until it times out or the reset is forced.

**Loss.** CAN retransmits every frame; what remains is receive overflow.
Every search query except the root asks for a prefix known to exist, so no
answer means loss and the query is retried (`tries` 3). A lost answer of
one of several siblings leaves no such sign, so every search makes a
**second tree walk** and warns when it finds devices the first missed;
further walks run after a loss sign or while walks still find devices
(`rounds`, at most 3). `confirm` (default 0) re-sends answered queries.
Probe, twin, assign and `READ_ID` are retried the same way; a `READ_ID`
reply counts only with the asked key in its first bytes.

**Timing** (`DiscoveryOptions::for_bitrate(bitrate, device latency)`;
frame = 135 bits, device latency 1 ms): first answer within 2 latency + 20
frames, quiet 1 latency + 2 frames, identity 2 latency + 30 frames, settle
2 latency + 4 frames. One device takes about 0.1 s to bring up at
1 Mbit/s, 64 devices about 2 s (`can_discovery.rs` `timing_report`).

**Worked example** (bring-up of A, key `3a0000000001`, and B,
`3a7000000000`):

```
host  RESET                              0x7E0 [01 00]
host  QUERY assigned k=0                 0x7E0 [02 80 000000000000]   no answer
host  QUERY unassigned k=0               0x7E0 [02 00 000000000000]
A,B   reply nibble 3 (identical)         0x7D3 [82 00 000000000000]
host  QUERY k=1 prefix 3                 0x7E0 [02 01 300000000000]
A,B   reply nibble a (identical)         0x7DA [82 01 300000000000]
host  QUERY k=2 prefix 3a                0x7E0 [02 02 3a0000000000]
A     reply nibble 0                     0x7D0 [82 02 3a0000000000]
B     reply nibble 7 (after arbitration) 0x7D7 [82 02 3a0000000000]
host  ... down each branch to the full keys
host  TWIN r=0..7 key A                  0x7E0 [06 0r 3a0000000001]
A     one nibble per round               0x7Cx [86 0r 3a0000000001]
host  ASSIGN N=0 key A                   0x7E0 [03 00 3a0000000001]
A     ack                                0x7E1 [83 00 3a0000000001]
host  TWIN, ASSIGN N=1 for B; B acks
host  identify on 0x100 (A) and 0x102 (B)
```

**Situations.** A device that resets mid-session boots unassigned and
never talks on its old node id; the host sees the link go silent, and the
next bring-up assigns it. Another host on the bus: its devices refuse the
reset; one host per bus is supported. Duplicate device ids: both found and
reported; a configured duplicate is a bring-up error. Hot-plug after
start: silent until the next host start. On the bus but not in the config:
assigned, identified, a note. In the config but absent: a bring-up error.
More than 64 devices: the rest stay unassigned, with a warning.

### CAN firmware duties

`kiseki_fw_core::can_port::CanPort` (shared by the STM32 firmware's
`can_link.rs`, FDCAN and bxCAN, the RP2040's controller by PIO, and the
simulator's CAN device). Where the RP2040 differs is in
[rp2040.md](rp2040.md) "CAN link":

- Every received frame goes to `CanNode::on_frame` with
  `Device::host_active()`; discovery frames never reach `Device::handle`.
- Discovery answers within 1 ms (`DEVICE_LATENCY`) where the bus allows:
  the reply is queued at once and waits behind at most the one node frame
  in flight. Lower-id traffic can delay it without bound; the host's
  retries cover that.
- Transmit is priority ordered and **one frame in flight**: in the FDCAN's
  queue mode pending buffers with the same id leave in buffer-index order,
  not write order (RM0444, FDCAN "Tx queue"), which would reorder a
  message's fragments, so `CanPort::next_frame` hands over one frame at a
  time, lowest id first.
- At most one identity reply in flight (further `READ_ID`s ignored and
  counted). While unassigned the outbox yields nothing. A node id that is
  forgotten or replaced drops the old one's queued frames and cancels the
  one in flight.
- An `ASSIGN` of a different id while assigned is "forgotten, then
  assigned": `Device::host_link_lost`, old frames dropped, framing
  restarted. An `ASSIGN` of the same id only restarts the framing.
- Nonce from several entropy sources (`kiseki_fw_support::entropy`):
  temperature sensor and VREFINT conversions at the shortest sampling, LSI
  captures against the crystal clock, the tick after each, and the UID,
  through a SplitMix64 mixer. The UID alone would not do (clones share it);
  the G0B1 has no RNG. The RP2040 takes the random bit of its ring
  oscillator instead.
- Accept filters: `0x7E0` and the node's host id only.
- Bit timing derived at build time from the crystal, exact rates only,
  sample point 75 % above 800 kbit/s, 80 % above 500 kbit/s, else 87.5 %;
  the host adapter must use the same sample point. The RP2040 samples at
  75 % at every rate.
- A frame not sent within 50 ms (`can_port::TX_TIMEOUT_US`) is cancelled
  with the rest of its message, so a lone node never spins or blocks.
- Receive: the CAN interrupt drains the hardware FIFOs into a 64-frame RAM
  buffer (`RX_BUF_FRAMES`: 21.3 frames/ms at 1 Mbit/s x 2 ms task latency
  = 43). Hardware overruns (`rx lost`) and node fragment gaps (`rx gaps`)
  are counted and logged; frames dropped when the RAM buffer is full are
  not. **A node message with a lost frame is lost**: there is no link-level
  retransmission. The host sends a lost segment again ("Lost segments").
- Bus-off recovers automatically. Link loss of any kind has no event on
  CAN: the host-loss timer and the heater deadlines act in `Device::poll`
  with no frame needed.
- The simulator's in-memory bus delivers every frame at once: it does not
  model the transmit cancel, FIFOs, overruns, error states or bus-off.
  Frame loss can be injected (`MemCanBus::set_fault`).

## Message size

- `MIN_LINK_MESSAGE` = 64: every link and device accepts it and every
  fixed-size message fits (`max_messages_fit`).
- The device reports its receive limit in `Capabilities::max_message`; the
  host sends nothing larger than `min(link mtu, device limit)`.
- `EnqueueAck` always fits one CAN frame (6 bytes). A typical
  `EnqueueSegment` is 14..19 bytes (3 CAN frames), the worst case 40
  (6 frames); `kiseki-host` e2e `wire_size_realistic` prints the figures.
  Stop-group, driver and enable messages are at most two CAN frames
  (`group_messages_are_small`, `driver_messages_are_small`).

## Streams (per motor)

- First segment `kiseki/motion/start` with an absolute device `start`
  tick; middle `enq`; last `end`, or `start` with `end: true` for one
  segment. The position in the stream is carried by the key.
- Sequence: per-motor wrapping `u8`, previous + 1. Any other number is
  refused with `SequenceGap { expected, got }` and changes nothing: no
  fault, and the queue runs on ("Lost segments"). A start on an idle motor
  may use any `seq` and resets the sequence.
- A start on a busy motor is a plain `BadStart`, no fault. `enq`/`end` on
  an idle motor, or after an end segment that has not finished, is
  `BadStart`.
- `GroupStopped`: the motor is in a stop group that stopped and was not
  disarmed. `GroupNotArmed`: a start on a member of a group that cannot
  stop it yet (no first keepalive, or no local trigger for a
  keepalive-less group).
- `Grouped`: any segment for a member of a joined motor group other than
  its leader (section "Motor groups"). A stream start for a joined group's
  leader also needs every member enabled (`MotorDisabled`) and configured
  (`DriverUnconfigured`).
- `StartInPast`; `BadSegment` (order above `max_segment_order` or outside
  the evaluator's ranges, validated once at enqueue against the queue
  tail: [motion.md](motion.md) "Validation at enqueue"); `QueueFull` (the
  host exceeded credit, or a stop raced the enqueue). The host never
  retries a `QueueFull`.
- A segment refused for another reason than its number is not queued and
  ends the stream for that motor on the host: it reports the first refusal
  and sends nothing more for that motor
  (`kiseki-host/tests/enqueue_error.rs`).
- End at rest: the end segment must leave |next per-tick delta| <=
  `END_D1_TOLERANCE` (2^-12 µstep/tick), else `EndNotAtRest`; the device
  drops that residual. Host helper `motion::decel_to_rest`.
- Empty queue after an end segment = clean stop. Empty queue without it =
  `QueueUnderrun` `StopMotion`, even at rest: moves are synchronised across
  devices, so one device silently stopping is unsafe.

## Lost segments

A link can lose a request or its answer. The print-time queue
(`crates/kiseki-machine/src/resend.rs`) sends lost segments again, bit for
bit as they were; motion stops only when that does not arrive before the
device's queue runs dry (`QueueUnderrun`).

- **The device** takes a stream's segments strictly in order and refuses
  every other with the number it expects. `expected` behind the request's
  number: a segment is missing. Ahead of it: the device has the segment
  already, and only an answer was lost. This holds after the end segment
  too, also once the stream has run.
- **The host finds a loss** by the refusal of the next segment, by a later
  answer from the device that passes an older request over, or by time when
  nothing follows the request: 30 ms without an answer to any segment, at
  least three round trips of the link.
- **It goes back to the first segment the device does not have** and sends
  from there. The refusals of what was under way behind the lost segment
  belong to an earlier round and start nothing.
- **One at a time.** Until the device has all that had been sent, the
  motor's stream has one unanswered request at most; a missing answer then
  counts as lost after 10 ms, at least two round trips. A link that loses
  frames in bursts so still takes one segment per round trip. The segments
  that were made meanwhile follow with at most three unanswered, until none
  waits. Other motors stream on as usual.
- **A lost stream start** goes out again while its start tick is ahead.
  `BadStart` as the answer to a start sent again means that the device has
  it. Past the tick the device answers `StartInPast` and the run ends.
- **The end.** The run ends with an error that names the segment when one
  has been sent again for 1 s without being taken, or when by the host's
  account the device ran dry more than 50 ms ago. A run is over only when
  every segment was answered for, so nothing of it is sent into the next.
- **The log.** One warning per device and 10 s at most, with the motor, the
  segment, the number of segments sent again and the device's link
  counters (`kiseki/link/stats`).
- A clock sample and a position read (`kiseki/motion/pos`), which change
  nothing on the device, are asked for again as well: up to five tries (30,
  30, 30, 60 and 350 ms) within the 500 ms that any request waits. Only the
  answer to the last try sent counts, by its sequence number. The first
  tries are short, because the motion thread waits for them while its
  devices run on what they have queued. The warning above counts them, also
  without a lost segment.
- Any other request is sent once, and no answer within 500 ms is an error.
- Moves that wait for each answer (homing, probing, the alignment move) and
  the bench tool send nothing again: a lost segment ends them.

## Credit

- Queue depth per motor (`queue_depth`); the host requires `2..=127`
  (`MAX_QUEUE_DEPTH`, keeps the 8-bit seq and completion count
  unambiguous) and refuses others at identify (`HostError::QueueDepth`).
- Every enqueue reply carries `free` and `completed` (wrapping u8).
- `kiseki/motion/credit` is a wake-up, not per segment: sent when free
  slots grew by a quarter of the queue (at least 2) since the last ack or
  Credit, or when the motor stops. Credits go out from the credits slot of
  the housekeeping rotation, every 4th motion tick; a failed send is
  retried at the next slot, never dropped.

## Transmit queue and reply matching

- **A reply is never dropped by the device.** Topics are granted through
  `Outbox::grant_topic`, which refuses while no more than `REPLY_RESERVE`
  (2) slots are free; every firmware task that answers a request waits for
  a free slot before handling it (`outbox::wait_room`), so the host's
  further requests back up on the link.
- **No topic the protocol relies on is lost.** A refused Credit is owed
  again; a refused fault record stays queued and goes out in order;
  Triggered, GroupStopped and probe batches are retried. Thermal reports
  and sensor batches are periodic and may be dropped (counted in
  `tx_dropped`); the host keeps its last reading (thermal safety is the
  device's). A fault record lost to its own 4-entry queue is counted; the
  fault stays latched.
- **A bulk stream cannot crowd the others out** (`grant_stream`, above).
- **Topic sequence numbers count sent topics only**, so a gap means a
  topic was really dropped.
- **The host matches replies in order** (`kiseki_host::inflight`): a reply
  answers the oldest outstanding request with its seq; older ones are
  counted lost. At most `MAX_IN_FLIGHT` (128) tracked requests, so the
  1-byte seq never aliases; a new request whose seq an outstanding entry
  holds drops that entry and every older one. The print-time queue sends a
  segment without a reply again ("Lost segments").
- **The wait for room ends with the session**
  (`kiseki_fw_support::tx_room`): it races the session's end (a DTR edge,
  a USB disconnect or bus reset, a CAN node id dropped), which clears the
  queue, drops the waiting request and the datagram being written, and
  stops the old session's motion. A new session never receives an old
  reply; the transmit task checks the session before each write. Residual:
  one USB IN packet already in the controller can reach the next session
  (the host's framing drops the partial frame).
- **USB bus reset mid-transmission** (STM32H7 OTG core): an IN transfer
  the reset interrupts keeps its endpoint enabled (DIEPCTLx.EPENA; RM0468
  Rev 3, p. 2730, 2807-2808), and embassy-usb-synopsys-otg waits for EPENA
  to clear before each write, so the device would take requests and never
  answer. The firmware's bus-reset callback (`usb_link::BusReset` ->
  `chip::usb_bus_reset`, `kiseki_fw_support::otg_in_abort`) disables every
  still-enabled IN endpoint, EP 0 included, and flushes its FIFO. Residual:
  the callback runs from the stack's bus-event poll, which does not run
  during a control transfer, so a reset inside the enumeration's own
  descriptor reads can still hang EP 0. The G0B1's FS core clears its
  endpoints on reset in hardware (RM0444 Rev 6, p. 1280) and the RP2040
  driver rewrites buffer control on SetConfiguration. Not handled: an OUT
  packet held unread at the reset is delivered as the next session's first
  input.
- **Simulator drain model**: `SimTx::FIRMWARE` drains one datagram per
  motion tick, a model of the USB CDC-ACM IN path; `SimTx::can_bit_rate`
  models CAN pessimistically (one frame in flight, two frame times per
  frame). Neither is a measurement.

## Streamer liveness (host)

`motion::Streamer`:

- `window` = shortest run time of depth/2 consecutive segments. The host
  predicts the device's stream tick from the clock model and probes
  `motion/pos` once it is `slack = window/4` (5 ms..1 s) past when the next
  report was due; completions are inferred from the probe, so a lost
  Credit costs one probe, not an underrun.
- Stall: 5 x window (>= 200 ms) without the stream tick advancing, counted
  from the start instant; `stall_timeout` overrides.
- Results: early stop without fault -> `StreamStopped`; no progress ->
  `Stalled`; unresponsive device -> `Timeout`.
- Every `check_every` segments and at the end the host compares
  `PositionReport.position` with its mirror bit-exactly
  (`HostError::PositionMismatch`).

## Limits and constants

| constant | value | where |
|---|---|---|
| `PROTOCOL_VERSION` | 12 | kiseki-proto |
| host-loss timeout | default 5 s, 1 s to 24 h or off | kiseki-proto `HOST_TIMEOUT_*` |
| `HOST_ALIVE_INTERVAL`, `LIFELINE_MAX_PERIOD` | 250 ms | kiseki-host |
| `MIN_LINK_MESSAGE` | 64 B | kiseki-proto |
| `MAX_QUEUE_DEPTH` | 127 | kiseki-proto |
| `SENSOR_BATCH_LEN` | 8 | kiseki-proto |
| CAN `MAX_MESSAGE` | 255 B | kiseki-link `can` |
| `SERIAL_MTU` (host) | 4096 B | kiseki-link `serial` |
| USB receive limit (firmware) | 512 B | fw `usb_link::MAX_MESSAGE` |
| STM32 device tick | 8 MHz, 32-bit (wraps every 536.9 s) | fw/kiseki-fw-stm32 |
| `MAX_SENSORS` | 2 | kiseki-fw-core |
| `MAX_GROUPS` (stop-group slots) | 2 | kiseki-fw-core `groups` |
| thermal report / oversampling | 4 Hz / 16 conversions | kiseki-fw-core `thermal` |
| `HEATER_MAX_HOLD_MS` | 3000 | kiseki-proto |
| host heater deadline | 2 s after the report | kiseki-machine |
| `ENABLE_SETTLE` | 130 ms | kiseki-host `tmc2209` |
| keepalive defaults | 10 ms interval, 50 ms timeout | kiseki-host `trigger` |
| `MAX_IN_FLIGHT` | 128 | kiseki-host `inflight` |
| sim defaults | 10 MHz tick, 500 ticks per motion tick, 75 ppm drift, start tick `0xC000_0000`, 3 motors (simulated TMC2209 at address = motor), 2 inputs, 4 pins, queue 64, 8 pin slots; `SimResources::from_board` takes them from a board file | kiseki-sim |

Evaluator limits are in [motion.md](motion.md).
