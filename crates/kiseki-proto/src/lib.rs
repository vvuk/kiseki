// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki wire protocol: the single schema shared by host and devices.
//!
//! All messages are `postcard`-encoded Rust types. Request/response pairs and
//! one-way streams are declared as `postcard-rpc` endpoints and topics, each
//! with a hand-assigned 1-byte message key ([`WireKey`]) next to its
//! declaration. Keys are checked unique per direction at compile time. A changed
//! message may need the same change in one device's hand-written codec
//! (`docs/protocol.md` "The sensor-only device's codec").
//!
//! # Message framing on a link
//!
//! Each datagram on a link is one [`Header`] (1 discriminant byte + 1-byte
//! key + sequence number; the bytes of a postcard-rpc `VarHeader` with a
//! 1-byte key) followed by the postcard body. With 1-byte sequence numbers
//! the header is 3 bytes. Wider keys are rejected.
//!
//! # Schema hash
//!
//! [`SCHEMA_HASH`] is an FNV-1a-64 over the protocol version and every
//! endpoint/topic path, assigned key and postcard-rpc schema key (path + type
//! schema) in declaration order. The device reports it in [`DeviceInfo`]; the host looks up
//! the matching schema file (see the `std` feature and the
//! `ks-schema-dump` binary). Small chips do not store the schema.
//!
//! # Time
//!
//! Device ticks are `u32` on the wire and wrap; the host extends them to u64.
//! "Is tick A before tick B" uses wrapping signed difference
//! ([`tick_diff`]). PROVISIONAL.
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use postcard_rpc::TopicDirection;
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

pub use postcard_rpc::header::{VarHeader, VarKey, VarKeyKind, VarSeq};
pub use postcard_rpc::{Endpoint, Key, Topic};

pub mod boot_check;
#[cfg(feature = "std")]
pub mod schema_file;

/// Protocol version carried in [`DeviceInfo`]; bumped on incompatible
/// changes that the schema hash would not catch (semantics). PROVISIONAL.
pub const PROTOCOL_VERSION: u16 = 12;

/// Revision of meanings the type schema cannot show, folded into
/// [`SCHEMA_HASH`] while [`PROTOCOL_VERSION`] stays frozen (user decision:
/// no protocol bump before a test version is tagged). 1: `DeviceInfo::uid_hash`
/// is fasthash64 of the chip id (was FNV-1a + SplitMix64), user decision
/// 2026-12-02. A firmware with another revision has another schema hash.
pub const SEMANTIC_REVISION: u16 = 1;

/// Smallest message size (header + body) every Kiseki link and device must
/// accept. Every fixed-size protocol message fits in it (unit-tested); the
/// actual limit is a property of the link (`Link::mtu`, 255 bytes for the CAN
/// framing) and of the device, which reports its receive limit in
/// [`Capabilities::max_message`]. Variable-size traffic (batches, dynamic
/// calls) is sized by the host against `min(link, device)`.
pub const MIN_LINK_MESSAGE: usize = 64;

/// Most tracked requests (segment enqueues) a host keeps outstanding to one
/// device at a time (`kiseki_host::inflight`). Not on the wire: a device
/// without flow control on its link (the UART link) sizes its receive
/// buffer from it, since every unread byte is a request the host has no
/// answer to yet.
pub const MAX_REQUESTS_IN_FLIGHT: usize = 128;

/// Largest per-motor queue depth a device may advertise. Segment sequence
/// numbers and completion counts are 8-bit and wrap; the host never has more
/// than `queue_depth` segments outstanding, so a window of 127 keeps both
/// unambiguous under wrapping signed comparison.
pub const MAX_QUEUE_DEPTH: u16 = 127;

/// Number of samples carried in one [`SensorBatch`]. PROVISIONAL.
pub const SENSOR_BATCH_LEN: usize = 8;

/// Device tick, wrapping `u32` on the wire.
pub type Tick = u32;

/// Signed distance `a - b` between two wrapping ticks.
pub const fn tick_diff(a: Tick, b: Tick) -> i32 {
    a.wrapping_sub(b) as i32
}

/// Wrapping tick `t` extended to the 64-bit count nearest `near` (both
/// within 2^31 ticks of each other).
pub const fn extend_tick(t: Tick, near: u64) -> u64 {
    near.wrapping_add_signed(t.wrapping_sub(near as u32) as i32 as i64)
}

// ---------------------------------------------------------------- identify

/// Physical layer of the link an Identify reply came over (the link the
/// firmware image was built for).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    /// USB (CDC-ACM serial with the stream framing).
    Usb,
    /// CAN (classic frames with the CAN framing).
    Can,
    /// UART (stream framing).
    Uart,
    /// Simulated device or in-memory link (no hardware).
    Virtual,
}

/// What the device can do. Sent in response to [`Identify`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Nominal device tick rate in Hz (free-running counter).
    pub tick_rate_hz: u32,
    /// Device ticks per motion tick (motion sampling period). PROVISIONAL.
    pub motion_tick_ticks: u32,
    /// Highest supported segment order (0..=3).
    pub max_segment_order: u8,
    /// Number of motor channels.
    pub motors: u8,
    /// Per-motor segment queue depth (initial credit).
    pub queue_depth: u16,
    /// Number of output pins addressable by [`ScheduleToggle`].
    pub pins: u8,
    /// Capacity of the scheduled-toggle table.
    pub pin_schedule_depth: u8,
    /// Number of sensors.
    pub sensors: u8,
    /// Number of digital inputs usable as trigger sources ([`TriggerArm`]).
    pub inputs: u8,
    /// Number of stop groups the device can hold at once ([`GroupJoin`],
    /// [`TriggerArm`]; a local group with both counts once).
    pub groups: u8,
    /// Largest message the device accepts (header + body) on the link this
    /// reply came over. At least [`MIN_LINK_MESSAGE`].
    pub max_message: u16,
    /// Most microsteps one motor may emit in one motion tick (one
    /// evaluator sample). A segment that needs more raises a `Late`
    /// `StopMotion` fault on the device; the host plans below it.
    /// (protocol 10)
    pub max_steps_per_tick: u8,
    /// Motors that exist as an index but are not driven by this image
    /// (bit i = motor i; firmware built with `unused-motors`). An
    /// unavailable motor keeps its board-file index; its driver is held
    /// disabled and every motor request to it is refused with
    /// `Unavailable`. 0 on most images.
    pub unavailable_motors: u8,
    /// The eddy probe and the accelerometer share their DMA channels (the
    /// STM32F103 image with both, K-553): the eddy probe samples only
    /// while it holds them (its stream on, its configuration job, an armed
    /// eddy trigger), so the host holds its stream on for every eddy
    /// operation. `false` on every other image.
    pub sensor_dma_shared: bool,
    /// Every edge of STEP is a step (firmware built with `step-edges
    /// "both"`): each driver needs `CHOPCONF.dedge` = 1, with `false` (a
    /// step is a pulse) 0. The device refuses a CHOPCONF write with the
    /// other value ([`DriverError::StepEdges`]).
    pub step_both_edges: bool,
}

/// Response to [`Describe`]: everything the host checks and uses after
/// [`Identify`] matched. Unlike [`Identity`] this may change with the
/// schema.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    /// [`SCHEMA_HASH`] the firmware was built with.
    pub schema_hash: u64,
    /// [`PROTOCOL_VERSION`] the firmware was built with.
    pub protocol_version: u16,
    /// Device build hash the firmware was built with (the must-match word
    /// over the config hash, `kiseki_board::build_word`); the same value
    /// as [`Identity::build_hash`]. The field keeps its name here (this
    /// message is not frozen).
    pub board_hash: u64,
    /// Link the firmware was built for.
    pub link: LinkKind,
    /// Capabilities.
    pub caps: Capabilities,
    /// [`identity::uid_hash`] (fasthash64, seed `0xA16231A7`; since
    /// [`SEMANTIC_REVISION`] 1, user decision 2026-12-02; its low 6 bytes
    /// are the chip's Katapult CAN UUID) of the MCU's unique id as the firmware knows it
    /// (STM32: the 96-bit UID in memory byte order; RP2040: the 8-byte
    /// unique id of its flash chip, which the debug port's memory map does
    /// not show, so the flash step cannot check it); 0 only when the HAL
    /// has none (the simulator by default). Read-only: the flash
    /// step compares it with the UID it reads through the debug probe, so
    /// the probe is known to be wired to the board whose state it checked
    /// (ksk-nku4 review finding 1). A hash, not the id itself: fixed size
    /// whatever the chip.
    pub uid_hash: u64,
}

pub mod identity;
pub use identity::{
    ChipId, DEVICE_ID_MAX, DeviceId, FIRMWARE_MAX, FirmwareVersion, IDENTITY_MAX_MESSAGE, Identity,
    ImageId, ShortStr,
};

// ---------------------------------------------------------------- clock

/// Response to [`GetClock`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockSample {
    /// Device tick at the moment the request was handled.
    pub tick: Tick,
}

// ---------------------------------------------------------------- pins

/// Schedule a pin toggle at an absolute device tick.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduleToggle {
    /// Pin index (< `Capabilities::pins`).
    pub pin: u8,
    /// Device tick at which to toggle.
    pub tick: Tick,
}

/// Errors for pin scheduling.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinError {
    /// No such pin.
    NoSuchPin,
    /// Schedule table full.
    ScheduleFull,
    /// The tick is already in the past.
    InPast,
    /// Device is faulted.
    Faulted,
}

// ---------------------------------------------------------------- sensors

/// Configure the (dummy) sensor stream.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorConfig {
    /// Sensor index.
    pub sensor: u8,
    /// Sampling interval in device ticks; 0 disables.
    pub interval_ticks: u32,
}

/// Errors for sensor configuration.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorError {
    /// No such sensor.
    NoSuchSensor,
    /// The device tripped its motion-interrupt overrun guard
    /// ([`FaultCode::TickOverrun`]): nothing is configured until reset.
    Faulted,
    /// `interval_ticks` is shorter than the device's sensor sampling rate
    /// (one read per sensors slot of the housekeeping rotation): the
    /// device would have to invent samples. `min_ticks` is the shortest
    /// accepted interval (0 = sampling off).
    IntervalTooShort {
        /// Shortest accepted interval, device ticks.
        min_ticks: u32,
    },
}

/// A batch of evenly spaced sensor samples (device -> host topic).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorBatch {
    /// Sensor index.
    pub sensor: u8,
    /// Device tick of `samples[0]`.
    pub first_tick: Tick,
    /// Ticks between samples.
    pub interval_ticks: u32,
    /// Raw sample values.
    pub samples: [u16; SENSOR_BATCH_LEN],
}

// ---------------------------------------------------------------- motion

/// One trajectory segment on the wire (forward-difference form, see
/// `kiseki-motion-eval` for the scales and the error analysis). Postcard
/// zig-zag varints keep small terms short; every term carries only the
/// fractional bits its duration needs.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireSegment {
    /// Duration in motion ticks (>= 1).
    pub duration: u32,
    /// First forward difference, microsteps/tick with
    /// `d1_frac_bits(duration)` fractional bits.
    pub d1: i64,
    /// Second forward difference, `d2_frac_bits(duration)` fractional bits.
    pub d2: i64,
    /// Third forward difference, `d3_frac_bits(duration)` fractional bits.
    pub d3: i64,
}

/// Append a segment to a motor's running stream. Sent on [`Enqueue`] for a
/// segment in the middle of the stream and on [`EnqueueEnd`] for the last
/// one; the stream position is carried by the (already present) message key
/// rather than a body byte. The first segment goes on [`StartStream`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnqueueSegment {
    /// Motor index.
    pub motor: u8,
    /// Per-motor segment sequence number (wrapping u8). Must be exactly
    /// previous + 1; a gap is a fault. A [`StartStream`] on an idle motor
    /// may use any value and (re)sets the sequence. 8 bits suffice: a gap goes unseen
    /// only if 256 consecutive segments of one motor are lost, but the host
    /// stops sending after `queue_depth` (<= [`MAX_QUEUE_DEPTH`]) segments
    /// that never complete.
    pub seq: u8,
    /// The segment.
    pub segment: WireSegment,
}

/// First segment of a new stream on an idle motor ([`StartStream`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamStart {
    /// Motor index.
    pub motor: u8,
    /// Per-motor segment sequence number, as in [`EnqueueSegment`].
    pub seq: u8,
    /// Absolute device tick of the first sample.
    pub start: Tick,
    /// This segment is also the last one (a one-segment stream).
    pub end: bool,
    /// The segment.
    pub segment: WireSegment,
}

/// Successful enqueue: current credit state.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnqueueAck {
    /// Free queue slots after this enqueue.
    pub free: u16,
    /// Total segments this motor has completed since boot (wrapping u8;
    /// the host extends it, see [`MAX_QUEUE_DEPTH`]).
    pub completed: u8,
}

/// Why an enqueue was rejected.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueError {
    /// No such motor.
    NoSuchMotor,
    /// The motor index exists but this image does not drive it (an inert
    /// slot: `Capabilities::unavailable_motors`, firmware built with
    /// `unused-motors`).
    Unavailable,
    /// Queue full: host exceeded its credit.
    QueueFull,
    /// Sequence number gap (also raised as a fault).
    SequenceGap {
        /// Expected seq.
        expected: u8,
        /// Received seq.
        got: u8,
    },
    /// Segment exceeds documented evaluator ranges or order.
    BadSegment,
    /// [`Enqueue`]/[`EnqueueEnd`] on an idle motor, [`StartStream`] on a
    /// busy one, or any segment after the stream was closed by an end
    /// segment that has not finished yet.
    BadStart,
    /// Start tick is already in the past.
    StartInPast,
    /// An end segment does not finish at rest (|next delta| above
    /// `kiseki_motion_eval::END_D1_TOLERANCE`).
    EndNotAtRest,
    /// Device is faulted; send [`ClearFault`] to re-arm.
    Faulted,
    /// The motor belongs to a stop group that has stopped; it takes no new
    /// stream until that arming is disarmed ([`GroupDisarmEp`]). Guards
    /// against a stream start that arrives after the trigger.
    GroupStopped,
    /// The motor is in a stop group that cannot stop it yet: a group with a
    /// keepalive that has not received its first [`GroupAliveTopic`], or a
    /// group without keepalive whose trigger is not armed on this device.
    /// Stream starts are refused until then.
    GroupNotArmed,
    /// [`StartStream`] on a motor whose driver is not enabled
    /// ([`MotorEnableEp`]). The device never energises a driver on its own.
    MotorDisabled,
    /// The motor has a driver register bus and its driver has not been
    /// configured since boot ([`DriverConfiguredEp`]).
    DriverUnconfigured,
    /// The motor is a member of a joined motor group other than its
    /// leader ([`MotorGroupSetEp`]): the group's stream goes to the
    /// leader; split the group first.
    Grouped,
}

/// Credit wake-up (device -> host topic). Not sent per segment: the
/// [`EnqueueAck`] already carries the credit state. A Credit is published
/// only when, since the last ack or Credit for that motor, the free slot
/// count has grown by at least half the queue depth, or the motor stopped
/// (stream end, halt, fault). A host blocked on a full queue is thus woken
/// at most every `depth / 2` completions and never waits forever.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credit {
    /// Motor index.
    pub motor: u8,
    /// Free queue slots.
    pub free: u16,
    /// Total completed segments (wrapping u8).
    pub completed: u8,
}

/// Request: position of a motor.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GetPosition {
    /// Motor index.
    pub motor: u8,
}

/// Position of a motor at a precise device tick.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionReport {
    /// Motor index.
    pub motor: u8,
    /// Device tick of the last evaluated motion sample (or the request tick
    /// if the motor is idle).
    pub tick: Tick,
    /// Motion ticks evaluated since the current/last stream started.
    pub stream_ticks: u32,
    /// Sequence number of the last segment fully completed (wrapping), if any.
    pub last_completed_seq: Option<u8>,
    /// Position, microsteps with 55 fractional bits (`kiseki-motion-eval`).
    pub position: i128,
    /// True if a stream is active.
    pub moving: bool,
    /// True if the motor's driver is enabled ([`MotorEnableEp`]).
    pub enabled: bool,
}

/// Motor error for non-enqueue requests.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotorError {
    /// No such motor.
    NoSuchMotor,
    /// The motor index exists but this image does not drive it (an inert
    /// slot: `Capabilities::unavailable_motors`, firmware built with
    /// `unused-motors`).
    Unavailable,
}

/// Request: immediate halt. Discards all queues and scheduled toggles and
/// stops motion where it is. Does **not** clear a latched fault (see
/// [`ClearFault`]), so a halt can never mask one.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Halt;

/// Halt acknowledgement.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HaltAck {
    /// Device tick when halted.
    pub tick: Tick,
}

/// Request: clear the latched fault and re-arm the device. Motion is
/// already stopped while faulted; this only makes the device accept motion
/// and pin requests again.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearFault;

/// ClearFault acknowledgement.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearFaultAck {
    /// Device tick when cleared.
    pub tick: Tick,
    /// The fault that was latched, if any.
    pub cleared: Option<Fault>,
    /// Bit `i` = input `i` is watched as an emergency stop button
    /// ([`InputConfig::stop`]): one still held raises its fault again.
    pub watched: u32,
}

// ---------------------------------------------------------------- motor enable

/// Request: energise (`enable: true`) or release a motor's driver
/// ([`MotorEnableEp`]). Drivers start released at boot; the device never
/// enables one on its own. Halt and `StopMotion` faults leave the enable
/// state alone; a `Shutdown` fault releases every driver.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotorEnable {
    /// Motor index.
    pub motor: u8,
    /// Desired state.
    pub enable: bool,
}

/// Successful [`MotorEnableEp`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnableAck {
    /// Device tick at which the driver's enable state last changed (for an
    /// enable: when it became active; the host leaves its settle time from
    /// here before the first step).
    pub since: Tick,
    /// State after the request.
    pub enabled: bool,
}

/// Why a [`MotorEnableEp`] was rejected.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnableError {
    /// No such motor.
    NoSuchMotor,
    /// The motor index exists but this image does not drive it (an inert
    /// slot: `Capabilities::unavailable_motors`, firmware built with
    /// `unused-motors`).
    Unavailable,
    /// Disable of a motor with a stream running or queued (would lose
    /// steps); halt it or wait for the end first.
    Busy,
    /// Enable while a fault is latched; disable is always allowed.
    Faulted,
    /// Enable of a motor with a driver register bus whose driver has not
    /// been configured since boot ([`DriverConfiguredEp`]).
    NotConfigured,
    /// Enable while a driver register write to this motor is in progress.
    DriverBusy,
}

// ---------------------------------------------------------------- motor groups

/// Most motor groups one device has (`docs/protocol.md`
/// "Motor groups": the joined-group mask is 4 bits).
pub const MAX_MOTOR_GROUPS: usize = 4;

/// Request of [`MotorGroupSetEp`]: join or split motor group `group`
/// (`docs/protocol.md` "Motor groups"). Accepted only with every
/// motor of the device idle; a device boots with every group split and
/// never switches on its own.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotorGroupSet {
    /// Group index (< [`MAX_MOTOR_GROUPS`]; [`MotorGroupState::groups`]).
    pub group: u8,
    /// Join (`true`) or split.
    pub joined: bool,
    /// Join only: the members whose direction is inverted relative to the
    /// leader (motor mask: each member's `invert-direction` XOR the
    /// leader's). Never the leader's bit, never a motor outside the group.
    pub invert: u8,
}

/// Reply of [`MotorGroupSetEp`] and [`MotorGroupGetEp`]: the device's
/// motor groups and the grouping in force.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotorGroupState {
    /// Member mask of each group (leader: the lowest bit); all zero on an
    /// image without motor groups.
    pub groups: [u8; MAX_MOTOR_GROUPS],
    /// Joined groups (bit per group).
    pub joined: u8,
    /// Inverted members of the joined groups (motor mask, relative to
    /// their leader).
    pub invert: u8,
    /// Step limit of the grouping in force (the rule of
    /// [`Capabilities::max_steps_per_tick`], which holds the boot
    /// grouping's).
    pub limit: u8,
    /// Step limit with every group joined.
    pub limit_joined: u8,
}

/// Why a [`MotorGroupSetEp`] was refused (nothing changed).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotorGroupError {
    /// A motor of the device has a stream running, staged or queued, or a
    /// member is in a stop group (only a joined group's leader may be).
    Busy,
    /// A fault is latched.
    Faulted,
    /// No such group (or the image has none).
    NoSuchGroup,
    /// A join of a joined group with another `invert` (split first).
    Mismatch,
    /// `invert` names the leader or a motor outside the group, or inverts
    /// one of two members that share a DIR pin relative to the other.
    BadInvert,
}

/// Response of [`MotorGroupSetEp`].
pub type MotorGroupResult = Result<MotorGroupState, MotorGroupError>;

// ---------------------------------------------------------------- host-loss watchdog

/// Host-loss timeout a device boots with: 5 s. PROPOSED.
pub const HOST_TIMEOUT_DEFAULT_MS: u32 = 5_000;
/// Smallest accepted host-loss timeout: 1 s, ten times the host's 100 ms
/// idle clock-sampling interval, so ordinary gaps in traffic (a busy host,
/// a USB re-enumeration hiccup, a slow driver register transaction) never
/// trip it. PROPOSED.
pub const HOST_TIMEOUT_MIN_MS: u32 = 1_000;
/// Largest accepted host-loss timeout: 24 h. Longer is [`HostTimeout::Off`].
pub const HOST_TIMEOUT_MAX_MS: u32 = 86_400_000;

/// Host-loss watchdog setting ([`HostTimeoutEp`]). When no valid message
/// from the host arrived for the timeout, the device stops all motion and
/// releases every driver, latching [`FaultCode::HostLost`] (severity
/// `Shutdown`) if anything was moving or enabled. Every device boots with
/// [`HOST_TIMEOUT_DEFAULT_MS`]; RAM only.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTimeout {
    /// Never release on host loss (motion still stops on a link disconnect).
    Off,
    /// Timeout in milliseconds, [`HOST_TIMEOUT_MIN_MS`]..=[`HOST_TIMEOUT_MAX_MS`].
    Millis(u32),
}

/// Why a [`HostTimeoutEp`] set was rejected.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTimeoutError {
    /// Outside [`HOST_TIMEOUT_MIN_MS`]..=[`HOST_TIMEOUT_MAX_MS`].
    OutOfRange,
}

/// Request of [`HostTimeoutEp`]: `Some` sets, `None` only queries.
pub type HostTimeoutReq = Option<HostTimeout>;

/// Response of [`HostTimeoutEp`]: the setting now in force.
pub type HostTimeoutResult = Result<HostTimeout, HostTimeoutError>;

// ---------------------------------------------------------------- system: bootloader, reset cause

/// Bootloader the firmware image was built for (the device instance's
/// `bootloader` kind, `docs/board-definition.md`). Part of the frozen
/// bootloader reply (K-924): new variants only at the end.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootloaderKind {
    /// No bootloader: the image starts at the start of flash.
    None,
    /// Vendor SD-card bootloader: flashes a file from the SD card at power
    /// on; cannot be entered from the application.
    SdCard,
    /// Katapult: entered from the application by a RAM request + reset.
    Katapult,
    /// Another kind the firmware knows nothing about (not enterable).
    Other,
    /// Simulated device: entering the bootloader makes the device go away.
    Simulated,
    /// The MCU's mask-ROM USB bootloader (RP2040: BOOTSEL mode, a USB
    /// mass-storage drive taking a UF2 file), entered from the application
    /// by the ROM's `reset_to_usb_boot` (RP2040 datasheet 2.8.3.1.5).
    RomUsb,
}

impl BootloaderKind {
    /// Whether [`BootloaderEnterEp`] can reach this bootloader.
    pub const fn software_entry(self) -> bool {
        matches!(self, Self::Katapult | Self::Simulated | Self::RomUsb)
    }
}

/// Why the device last reset, from the MCU's reset flags (STM32: RCC_CSR),
/// read and cleared at boot. Several can be set at once (an internal reset
/// also pulses the reset pin on STM32, so `pin` usually accompanies the
/// others). All `false` on a simulated device.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ResetCause {
    /// Power-on / brown-out reset.
    pub power: bool,
    /// Reset pin (button, debug probe, or any internal reset).
    pub pin: bool,
    /// Software reset (firmware request, e.g. reboot to the bootloader).
    pub software: bool,
    /// Independent watchdog: the firmware hung or faulted.
    pub independent_watchdog: bool,
    /// Window watchdog (not used by Kiseki).
    pub window_watchdog: bool,
    /// Low-power reset (entering Stop/Standby with that option set).
    pub low_power: bool,
    /// Option-byte load reset.
    pub option_byte: bool,
}

/// Response of [`SystemInfoEp`]: what the device knows about its boot.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemInfo {
    /// Bootloader kind of this image.
    pub bootloader: BootloaderKind,
    /// Reset cause of the current boot.
    pub reset_cause: ResetCause,
    /// Independent watchdog running (resets the MCU on a hang).
    pub watchdog: bool,
    /// Bench measurement image (firmware feature `bench-stream`): driver
    /// enable pins are held inactive whatever the host asks, no driver
    /// register bus is used, heaters and PWM outputs do not exist. Streams run
    /// with real STEP/DIR writes; nothing can move. `false` on every
    /// normal image.
    pub bench: bool,
}

/// Number of housekeeping chores in [`TickTiming`] (fw-core's `Chore`
/// order: thermal, credits, host-watch, sensors, eddy-probe-flush, board).
pub const TIMING_CHORES: usize = 6;

/// Number of thread-mode lock sites in [`TickTiming::holds`] (firmware
/// order: unmarked, usb-handle, can-handle, driver-bus, socket-bus, eddy probe,
/// supervisor, log, link-work, other).
pub const TIMING_SITES: usize = 10;

/// Pages of [`TimingEp`] ([`TimingPage`] variants, in order); the reset
/// applies after the last.
pub const TIMING_PAGES: u8 = 6;

/// Bins of the step lateness histogram ([`TimingPage::StepEvents`]): steps
/// whose pin write came at most 0.25, 0.5, 1, 2, 4, 8 us after their own
/// planned time, and later.
pub const STEP_LATE_BINS: usize = 7;

/// Request of [`TimingEp`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimingReq {
    /// Which part of the statistics: 0 = [`TimingPage::Costs`], 1 =
    /// [`TimingPage::Waits`], 2 = [`TimingPage::Motion`], 3 =
    /// [`TimingPage::StepEvents`], 4 = [`TimingPage::StepFill`], 5 =
    /// [`TimingPage::StepDma`] (each fits [`MIN_LINK_MESSAGE`]).
    pub page: u8,
    /// Start a new measurement window after this reply (maxima to 0,
    /// tick count from now). Read the pages in order, the last
    /// ([`TIMING_PAGES`] - 1) with the reset.
    pub reset: bool,
}

/// One page of the motion tick statistics of the window since the last
/// reset (or boot), in device ticks, saturated to `u16` (8.2 ms at
/// 8 MHz) except the entry lateness and the counters. Maxima cover the window; typical values are running means
/// (exponential, weight 1/16) and are never reset.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingPage {
    /// Costs.
    Costs {
        /// Motion tick period.
        period: u16,
        /// Motion ticks run in the window (wrapping).
        ticks: u32,
        /// Whole interrupt body: (maximum, typical).
        tick: [u16; 2],
        /// Fast path (entry to the end of the urgent reports).
        fast: [u16; 2],
        /// Per chore ([`TIMING_CHORES`]): maximum.
        chore_max: [u16; TIMING_CHORES],
        /// Per chore: typical.
        chore_typical: [u16; TIMING_CHORES],
    },
    /// Waits, overruns.
    Waits {
        /// Longest single delay of a tick's entry versus the trigger it
        /// answers (the oldest one pending when it ran; not saturated).
        late_max: u32,
        /// Motion ticks lost since boot: triggers merged into a later
        /// entry because the interrupt was held off a whole period or more
        /// (wrapping).
        lost: u32,
        /// Received frames the link's framing dropped since boot
        /// (wrapping; USB images).
        rx_dropped: u32,
        /// Thread-mode site marked at that entry ([`TIMING_SITES`] order).
        late_site: u8,
        /// Longest part of an entry's delay spent while the previous tick
        /// body still ran (the tick's own overrun; not in `late_max`,
        /// which then counts from the end of that body; not saturated).
        late_own: u32,
        /// Longest device-lock hold per thread-mode site.
        holds: [u16; TIMING_SITES],
        /// Overrunning ticks while moving since boot (saturating).
        overruns: u32,
        /// The overrun guard tripped (`TickOverrun`, until reset).
        tripped: bool,
        /// The motion interrupt did not answer the snapshot request (it
        /// tripped or is not running): the tick statistics of this read
        /// are the last ones it served, not live.
        stale: bool,
    },
    /// The fast path of moving ticks, split by whether a segment started
    /// in the tick.
    Motion {
        /// Ticks in which at least one segment started: (maximum,
        /// typical).
        start_fast: [u16; 2],
        /// Other ticks with a motor moving: (maximum, typical).
        plain_fast: [u16; 2],
        /// Ticks in which a segment started, in the window.
        start_ticks: u32,
        /// Segment requests handed over with their work done before the
        /// lock: longest device-lock hold, longest work (outside the lock).
        seg: [u16; 2],
        /// Received frames that passed the framing but did not parse as a
        /// message (fw-core's bad-message count, since boot, wrapping).
        rx_bad: u32,
        /// Replies and reports the device could not queue for sending,
        /// every core, since boot (saturating).
        tx_dropped: u32,
        /// Partial received frames discarded when the link started a new
        /// session (USB line-state change), since boot (wrapping).
        rx_reset: u32,
        /// Motor ticks that ended still behind after the catch-up cap (a
        /// late motion tick evaluates at most 2 samples per motor, so the
        /// rest of the lag carries to later ticks: steps late by the lag,
        /// positions exact), since boot (wrapping).
        catch_up: u32,
    },
    /// Precise-ring step output (`step-output "precise-ring"`): the step
    /// event interrupt in the window (all zero and `precise_interrupt`
    /// false otherwise; the flag keeps the name of the removed output that
    /// first set it). The
    /// counters come from one consistent snapshot (one handler run's
    /// publish), so `busy / entries` is the mean cost per entry and never
    /// exceeds `run_max` plus the untimed entry overhead.
    StepEvents {
        /// The image has the step event interrupt (precise-ring).
        precise_interrupt: bool,
        /// Event interrupt entries.
        entries: u32,
        /// Motor steps emitted.
        steps: u32,
        /// Device ticks spent in the event interrupt (each run's own time
        /// plus its untimed exception entry and exit).
        busy: u32,
        /// Longest event interrupt run, entry to return (device ticks).
        run_max: u16,
        /// Largest step lateness (pin write minus the step's planned
        /// time; device ticks).
        late_max: u16,
        /// Steps by lateness ([`STEP_LATE_BINS`]).
        late_hist: [u32; STEP_LATE_BINS],
    },
    /// Timed step output: the fill (motion interrupt) and the rest of the
    /// handler's counters in the window.
    StepFill {
        /// STEP set writes (coincident steps of several motors are one;
        /// here for room: page 3 is full).
        pulses: u32,
        /// DIR writes (reversals and first entries).
        dirs: u32,
        /// Handler runs that returned at their write cap.
        capped: u32,
        /// Entries held back by a full queue (the handler far behind).
        held: u32,
        /// Entries merged into a held one.
        merged: u32,
        /// Steps that could not be queued (latches `InternalError`).
        lost: u32,
        /// Fill cost per tick with steps (every push of the tick, event
        /// interrupt time and evaluation taken out): minimum, median,
        /// maximum (device ticks; the median to 1 us).
        fill: [u16; 3],
        /// Ticks in that statistic.
        fill_ticks: u32,
        /// Most entries queued per motor (motors 0-3; since boot).
        queue_max: [u8; 4],
    },
    /// DMA step playback (`step-output "precise-dma"`): the renderer and
    /// the playback's counters since boot (all zero and `precise_dma`
    /// false otherwise), the fill cost in the window.
    StepDma {
        /// The image has DMA step playback.
        precise_dma: bool,
        /// Steps placed.
        steps: u32,
        /// Steps a slot rule moved off their ideal slot (count kept).
        moved: u32,
        /// Steps placed after their sample's window (count kept).
        late: u32,
        /// DIR changes written.
        dir_changes: u32,
        /// Steps that could not be placed (latches `StepRingOverflow`).
        lost: u32,
        /// Placed steps dropped unplayed by a stop (lock-outs).
        dropped: u32,
        /// Furthest write ahead of the DMA (slots; high-water).
        ahead_max: u16,
        /// Gate trips with motion in flight (`StepGateClosed`).
        gate_trips: u32,
        /// Idle gate trips, re-armed silently.
        rearms: u32,
        /// Rings found out of step (`StepStreamStopped`).
        desyncs: u32,
        /// Fill cost per motion tick with samples (device ticks): maximum
        /// since the device's previous statistics snapshot, typical.
        fill: [u16; 2],
    },
}

/// The whole statistics as board code measures them (not on the wire:
/// [`TimingPage`] carries them in two halves).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TickTiming {
    /// Motion tick period (device ticks).
    pub period: u32,
    /// Motion ticks run in the window (wrapping).
    pub ticks: u32,
    /// Whole interrupt body: maximum.
    pub tick_max: u32,
    /// Whole interrupt body: typical.
    pub tick_typical: u32,
    /// Fast path: maximum.
    pub fast_max: u32,
    /// Fast path: typical.
    pub fast_typical: u32,
    /// Per chore ([`TIMING_CHORES`]): maximum.
    pub chore_max: [u32; TIMING_CHORES],
    /// Per chore: typical.
    pub chore_typical: [u32; TIMING_CHORES],
    /// Longest single entry delay.
    pub late_max: u32,
    /// Motion ticks lost since boot.
    pub lost: u32,
    /// Received frames dropped since boot.
    pub rx_dropped: u32,
    /// Site marked at that entry.
    pub late_site: u8,
    /// Longest entry delay from the tick's own overrun.
    pub late_own: u32,
    /// Longest lock hold per site.
    pub holds: [u32; TIMING_SITES],
    /// Overrunning ticks while moving since boot.
    pub overruns: u32,
    /// The overrun guard tripped.
    pub tripped: bool,
    /// The tick statistics are the last snapshot again, not live.
    pub stale: bool,
    /// Fast path of ticks in which a segment started: maximum.
    pub start_fast_max: u32,
    /// Fast path of ticks in which a segment started: typical.
    pub start_fast_typical: u32,
    /// Fast path of other moving ticks: maximum.
    pub plain_fast_max: u32,
    /// Fast path of other moving ticks: typical.
    pub plain_fast_typical: u32,
    /// Ticks in which a segment started.
    pub start_ticks: u32,
    /// Segment requests: longest lock hold.
    pub seg_hold: u32,
    /// Segment requests: longest work before the lock.
    pub seg_work: u32,
    /// Frames that failed to parse since boot.
    pub rx_bad: u32,
    /// Replies and reports not queued since boot.
    pub tx_dropped: u32,
    /// Partial frames lost on a session reset since boot.
    pub rx_reset: u32,
    /// Motor ticks still behind after the catch-up cap, since boot.
    pub catch_up: u32,
    /// The image has the step event interrupt (precise-ring): see
    /// [`TimingPage::StepEvents`].
    pub precise_interrupt: bool,
    /// Event interrupt entries.
    pub step_entries: u32,
    /// STEP set writes.
    pub step_pulses: u32,
    /// Motor steps emitted.
    pub step_steps: u32,
    /// Device ticks in the event interrupt.
    pub step_busy: u32,
    /// Longest event interrupt run.
    pub step_run_max: u32,
    /// Largest event-interrupt entry lateness.
    pub step_late_max: u32,
    /// Entries by lateness.
    pub step_late_hist: [u32; STEP_LATE_BINS],
    /// Steps emitted late.
    pub step_late_steps: u32,
    /// DIR writes.
    pub step_dirs: u32,
    /// Runs capped.
    pub step_capped: u32,
    /// Entries held by a full queue.
    pub step_held: u32,
    /// Entries merged into a held one.
    pub step_merged: u32,
    /// Steps lost.
    pub step_lost: u32,
    /// Fill cost: minimum, median, maximum.
    pub step_fill: [u32; 3],
    /// Ticks in the fill cost.
    pub step_fill_ticks: u32,
    /// Queue high-water per motor (0-3).
    pub step_queue_max: [u8; 4],
    /// DMA step playback: see [`TimingPage::StepDma`].
    pub dma: DmaTiming,
}

/// The DMA step playback's statistics ([`TimingPage::StepDma`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DmaTiming {
    /// The image has DMA step playback.
    pub on: bool,
    /// Steps placed.
    pub steps: u32,
    /// Steps moved by a slot rule.
    pub moved: u32,
    /// Steps placed late.
    pub late: u32,
    /// DIR changes.
    pub dir_changes: u32,
    /// Steps not placed.
    pub lost: u32,
    /// Steps dropped by a stop.
    pub dropped: u32,
    /// Furthest write ahead (slots).
    pub ahead_max: u32,
    /// Gate trips with motion in flight.
    pub gate_trips: u32,
    /// Idle gate trips re-armed.
    pub rearms: u32,
    /// Rings out of step.
    pub desyncs: u32,
    /// Fill cost: maximum, typical (device ticks).
    pub fill: [u32; 2],
}

fn sat16(v: u32) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

impl TickTiming {
    /// Page `page` (0 or 1) of these statistics; `None` for another page.
    pub fn page(&self, page: u8) -> Option<TimingPage> {
        match page {
            0 => Some(TimingPage::Costs {
                period: sat16(self.period),
                ticks: self.ticks,
                tick: [sat16(self.tick_max), sat16(self.tick_typical)],
                fast: [sat16(self.fast_max), sat16(self.fast_typical)],
                chore_max: self.chore_max.map(sat16),
                chore_typical: self.chore_typical.map(sat16),
            }),
            1 => Some(TimingPage::Waits {
                late_max: self.late_max,
                lost: self.lost,
                rx_dropped: self.rx_dropped,
                late_site: self.late_site,
                late_own: self.late_own,
                holds: self.holds.map(sat16),
                overruns: self.overruns,
                tripped: self.tripped,
                stale: self.stale,
            }),
            2 => Some(TimingPage::Motion {
                start_fast: [sat16(self.start_fast_max), sat16(self.start_fast_typical)],
                plain_fast: [sat16(self.plain_fast_max), sat16(self.plain_fast_typical)],
                start_ticks: self.start_ticks,
                seg: [sat16(self.seg_hold), sat16(self.seg_work)],
                rx_bad: self.rx_bad,
                tx_dropped: self.tx_dropped,
                rx_reset: self.rx_reset,
                catch_up: self.catch_up,
            }),
            3 => Some(TimingPage::StepEvents {
                precise_interrupt: self.precise_interrupt,
                entries: self.step_entries,
                steps: self.step_steps,
                busy: self.step_busy,
                run_max: sat16(self.step_run_max),
                late_max: sat16(self.step_late_max),
                late_hist: self.step_late_hist,
            }),
            4 => Some(TimingPage::StepFill {
                pulses: self.step_pulses,
                dirs: self.step_dirs,
                capped: self.step_capped,
                held: self.step_held,
                merged: self.step_merged,
                lost: self.step_lost,
                fill: self.step_fill.map(sat16),
                fill_ticks: self.step_fill_ticks,
                queue_max: self.step_queue_max,
            }),
            5 => Some(TimingPage::StepDma {
                precise_dma: self.dma.on,
                steps: self.dma.steps,
                moved: self.dma.moved,
                late: self.dma.late,
                dir_changes: self.dma.dir_changes,
                lost: self.dma.lost,
                dropped: self.dma.dropped,
                ahead_max: sat16(self.dma.ahead_max),
                gate_trips: self.dma.gate_trips,
                rearms: self.dma.rearms,
                desyncs: self.dma.desyncs,
                fill: self.dma.fill.map(sat16),
            }),
            _ => None,
        }
    }

    /// Fill in from a page (host side).
    pub fn apply(&mut self, p: &TimingPage) {
        match *p {
            TimingPage::Costs {
                period,
                ticks,
                tick,
                fast,
                chore_max,
                chore_typical,
            } => {
                self.period = u32::from(period);
                self.ticks = ticks;
                self.tick_max = u32::from(tick[0]);
                self.tick_typical = u32::from(tick[1]);
                self.fast_max = u32::from(fast[0]);
                self.fast_typical = u32::from(fast[1]);
                self.chore_max = chore_max.map(u32::from);
                self.chore_typical = chore_typical.map(u32::from);
            }
            TimingPage::Waits {
                late_max,
                lost,
                rx_dropped,
                late_site,
                late_own,
                holds,
                overruns,
                tripped,
                stale,
            } => {
                self.late_own = late_own;
                self.stale = stale;
                self.late_max = late_max;
                self.lost = lost;
                self.rx_dropped = rx_dropped;
                self.late_site = late_site;
                self.holds = holds.map(u32::from);
                self.overruns = overruns;
                self.tripped = tripped;
            }
            TimingPage::Motion {
                start_fast,
                plain_fast,
                start_ticks,
                seg,
                rx_bad,
                tx_dropped,
                rx_reset,
                catch_up,
            } => {
                self.catch_up = catch_up;
                self.rx_bad = rx_bad;
                self.tx_dropped = tx_dropped;
                self.rx_reset = rx_reset;
                self.seg_hold = u32::from(seg[0]);
                self.seg_work = u32::from(seg[1]);
                self.start_fast_max = u32::from(start_fast[0]);
                self.start_fast_typical = u32::from(start_fast[1]);
                self.plain_fast_max = u32::from(plain_fast[0]);
                self.plain_fast_typical = u32::from(plain_fast[1]);
                self.start_ticks = start_ticks;
            }
            TimingPage::StepEvents {
                precise_interrupt,
                entries,
                steps,
                busy,
                run_max,
                late_max,
                late_hist,
            } => {
                self.precise_interrupt = precise_interrupt;
                self.step_entries = entries;
                // Late: more than 1 us after the planned time (bins from
                // the fourth on).
                self.step_late_steps = late_hist
                    .iter()
                    .skip(3)
                    .fold(0u32, |a, x| a.wrapping_add(*x));
                self.step_steps = steps;
                self.step_busy = busy;
                self.step_run_max = u32::from(run_max);
                self.step_late_max = u32::from(late_max);
                self.step_late_hist = late_hist;
            }
            TimingPage::StepFill {
                pulses,
                dirs,
                capped,
                held,
                merged,
                lost,
                fill,
                fill_ticks,
                queue_max,
            } => {
                self.step_pulses = pulses;
                self.step_dirs = dirs;
                self.step_capped = capped;
                self.step_held = held;
                self.step_merged = merged;
                self.step_lost = lost;
                self.step_fill = fill.map(u32::from);
                self.step_fill_ticks = fill_ticks;
                self.step_queue_max = queue_max;
            }
            TimingPage::StepDma {
                precise_dma,
                steps,
                moved,
                late,
                dir_changes,
                lost,
                dropped,
                ahead_max,
                gate_trips,
                rearms,
                desyncs,
                fill,
            } => {
                self.dma = DmaTiming {
                    on: precise_dma,
                    steps,
                    moved,
                    late,
                    dir_changes,
                    lost,
                    dropped,
                    ahead_max: u32::from(ahead_max),
                    gate_trips,
                    rearms,
                    desyncs,
                    fill: fill.map(u32::from),
                };
            }
        }
    }
}

/// Why [`TimingEp`] has no statistics.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingError {
    /// This device does not measure its motion tick.
    NotMeasured,
    /// No such page.
    NoSuchPage,
}

/// Response of [`TimingEp`].
pub type TimingResult = Result<TimingPage, TimingError>;

/// Magic value [`BootloaderEnter::magic`] must carry ("KSBL" in ASCII,
/// big-endian reading). A request acts on its key alone otherwise, so a
/// host with a wrong key table could reset an idle device by accident.
pub const BOOTLOADER_MAGIC: u32 = 0x4B53_424C;

/// Request of [`BootloaderEnterEp`]. Frozen with its response (user
/// decision 2026-12-16, K-924): a host on any schema sends it
/// (`identity` module docs).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootloaderEnter {
    /// Must be [`BOOTLOADER_MAGIC`]; anything else is refused (`BadMagic`).
    pub magic: u32,
}

/// Accepted [`BootloaderEnterEp`]: the device resets into the bootloader
/// `reboot_after_ms` after this reply and is gone from the link.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootloaderAck {
    /// Bootloader that will run.
    pub kind: BootloaderKind,
    /// Delay before the reset (lets this reply leave).
    pub reboot_after_ms: u16,
}

/// Why [`BootloaderEnterEp`] was refused. Frozen: new variants only at
/// the end.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootloaderError {
    /// This bootloader kind cannot be entered from the application.
    NotSupported,
    /// A motor stream is running or queued: halt first.
    MotorsMoving,
    /// [`BootloaderEnter::magic`] was not [`BOOTLOADER_MAGIC`].
    BadMagic,
}

/// Response of [`BootloaderEnterEp`].
pub type BootloaderResult = Result<BootloaderAck, BootloaderError>;

// ---------------------------------------------------------------- input configuration

/// MCU pull resistor of a digital input.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputPull {
    /// No MCU pull (floating unless the board pulls it).
    None,
    /// MCU pull-up.
    Up,
    /// MCU pull-down.
    Down,
}

/// Request of [`InputConfigEp`]: make input `input` usable with `pull`
/// (`Some`), or release it (`None`: back to the device's rest state, reads
/// and arming refused: no MCU pull, or on the RP2040 the pad pull-down on a
/// line the board does not pull). Every input boots released. RAM only.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputConfig {
    /// Input index (< `Capabilities::inputs`).
    pub input: u8,
    /// Pull to apply, or `None` to release.
    pub pull: Option<InputPull>,
    /// `Some(level)`: the input is an emergency stop button, pressed at that
    /// level (`true`: high). The device then watches it by itself, whatever
    /// the host and the link do; pressed for [`STOP_INPUT_MS`] it raises
    /// [`FaultCode::StopInput`]. The watch outlives a halt, a cleared fault
    /// and a lost host, and ends when the input is configured again without
    /// it or released.
    pub stop: Option<bool>,
}

/// How long an emergency stop button must read pressed, in ms: longer than
/// a contact bounces and than an interference pulse lasts, far below what a
/// person notices.
pub const STOP_INPUT_MS: u32 = 20;

/// Why an [`InputConfigEp`] request was rejected.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputConfigError {
    /// No such input index.
    NoSuchInput,
    /// The index exists but this image cannot use the pin as an input
    /// (it is a build-time spare output pin).
    Unavailable,
    /// The input is the trigger of an armed group; disarm first.
    Armed,
    /// The device tripped its motion-interrupt overrun guard
    /// ([`FaultCode::TickOverrun`]): no pin is reconfigured until reset.
    Faulted,
}

/// Response of [`InputConfigEp`]: the setting now in force.
pub type InputConfigResult = Result<Option<InputPull>, InputConfigError>;

// ---------------------------------------------------------------- driver register bus

/// Driver chip behind a motor's register bus.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverKind {
    /// Trinamic TMC2209 on a single-wire UART.
    Tmc2209,
    /// Trinamic TMC5160 on SPI (40-bit datagrams, mode 3), with its own
    /// chip select: a board driver on a `spi-bus` or a module in a socket
    /// whose line is its chip select.
    Tmc5160,
}

impl DriverKind {
    /// The chip talks SPI (its own chip select on a shared SPI bus) rather
    /// than an addressed single-wire UART.
    pub const fn spi(self) -> bool {
        matches!(self, DriverKind::Tmc5160)
    }

    /// Highest bus address the chip can have (SPI chips: 0 only, the chip
    /// select picks the chip).
    pub const fn max_address(self) -> u8 {
        match self {
            DriverKind::Tmc2209 => 3,
            DriverKind::Tmc5160 => 0,
        }
    }
}

/// Reply to [`DriverInfoEp`]: what sits behind a motor's register bus.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverInfo {
    /// Chip.
    pub kind: DriverKind,
    /// Address on its bus (TMC2209: 0..=3; SPI chips: 0).
    pub address: u8,
    /// Marked configured ([`DriverConfiguredEp`]) since boot.
    pub configured: bool,
}

/// Mark a motor's driver configured (`configured: true`: "configuration
/// done") or not ([`DriverConfiguredEp`]). Until a motor with a driver bus
/// is configured, the device refuses to enable it, start streams on it or
/// put it in a stop group (`NotConfigured`). "Done" is accepted only if a
/// register write to that driver succeeded since boot or since the last
/// change of this flag, and never while the motor is enabled or moving.
/// "Not configured" (e.g. the host saw the driver reset) also releases the
/// driver; refused while the motor moves. RAM only: every device reset
/// starts unconfigured.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverConfigured {
    /// Motor index.
    pub motor: u8,
    /// New state.
    pub configured: bool,
}

/// Read (`write: None`) or write one driver register ([`DriverRegEp`]).
/// The device frames the bus transaction (TMC2209: datagram, CRC, reply
/// check); the host decides which registers and values.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverReg {
    /// Motor index.
    pub motor: u8,
    /// Register address (TMC2209: 0..=0x7F, without the write bit).
    pub reg: u8,
    /// Value to write, or `None` to read.
    pub write: Option<u32>,
}

/// Why a driver request failed.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DriverError {
    /// No such motor.
    NoSuchMotor,
    /// The motor index exists but this image does not drive it (an inert
    /// slot: `Capabilities::unavailable_motors`, firmware built with
    /// `unused-motors`).
    Unavailable,
    /// The motor has no driver register bus (plain STEP/DIR driver).
    NoBus,
    /// Register address out of range for the chip.
    BadRegister,
    /// Another driver transaction is in progress; retry.
    Busy,
    /// No (complete) reply within the timeout. On a TMC2209 this is also
    /// what an unpowered driver looks like: its logic runs from the motor
    /// supply. On SPI: every bit read back high (MISO not driven), or a
    /// write's check datagram read all-zero.
    NoReply,
    /// Reply CRC wrong.
    BadCrc,
    /// Reply framing wrong (sync, master address or register mismatch).
    BadReply,
    /// The bytes read back while transmitting differ from those sent
    /// (single-wire bus: own transmission is echoed): wiring or collision.
    /// On SPI: the datagram after a write did not mirror the written data
    /// (TMC5160 datasheet Rev. 1.17 section 4.1.1, p. 23).
    BadEcho,
    /// UART error (framing, overrun, noise) reported by the peripheral, or
    /// the bus could not be brought up.
    Bus,
    /// Register write on a moving motor (a stream queued or running), a
    /// write on an enabled motor to a register outside the retune set
    /// (TMC2209: GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS,
    /// TCOOLTHRS, SGTHRS, COOLCONF, CHOPCONF, PWMCONF; TMC5160: GCONF,
    /// GSTAT, GLOBALSCALER, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS, TCOOLTHRS,
    /// THIGH, CHOPCONF, COOLCONF, PWMCONF), or "configuration
    /// done" on an enabled or moving motor; reads are always allowed.
    MotorActive,
    /// "Configuration done" without a successful CHOPCONF write to the
    /// driver since boot (or since the flag last changed): its dedge bit
    /// would be unknown.
    NotWritten,
    /// The device tripped its motion-interrupt overrun guard
    /// ([`FaultCode::TickOverrun`]): nothing is configured until reset.
    Faulted,
    /// CHOPCONF write whose dedge bit (29) is not the image's step mode
    /// ([`Capabilities::step_both_edges`]): the motor would move double or
    /// half.
    StepEdges,
}

// ---------------------------------------------------------------- stop groups

/// Identifies one arming of a stop group: the host picks `group` and bumps
/// `seq` for every new arming, so every stop, keepalive and disarm is
/// idempotent and a message for an older arming is ignored.
/// Also the body of [`GroupStopTopic`] and [`GroupAliveTopic`] (host ->
/// device) and [`TriggerAliveTopic`] (device -> host).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupRef {
    /// Group id (host-chosen).
    pub group: u8,
    /// Arming sequence (host-chosen, wrapping).
    pub seq: u8,
}

/// Put motors of this device into an armed stop group ([`GroupJoinEp`]).
/// Joining an already armed (group, seq) adds the motors; joining a group id
/// that is armed with another seq replaces that arming.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupJoin {
    /// Which arming.
    pub group: GroupRef,
    /// Bit mask of member motors (bit i = motor i; at most 8 motors per
    /// device can be in a group).
    pub motors: u8,
    /// Keepalive timeout in device ticks; 0 = none (only for a group whose
    /// trigger is on this device). Counted from the join and from every
    /// [`GroupAliveTopic`]; on expiry the group's motors stop and the device
    /// raises [`FaultCode::KeepaliveLost`].
    pub keepalive_ticks: u32,
}

/// A trigger condition on a digital input. New condition kinds (a threshold
/// on a sampled sensor) are added as further variants.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerCondition {
    /// Digital input at `level`, continuously for at least `min_ticks`
    /// device ticks (0 = the first sample at that level). The trigger tick
    /// reported is the first tick the level was seen in that run.
    Digital {
        /// Input index (< `Capabilities::inputs`).
        input: u8,
        /// Level that fires (true = high/active).
        level: bool,
        /// Minimum duration filter in device ticks.
        #[serde(deserialize_with = "de_small")]
        min_ticks: u32,
    },
    /// Eddy-current probe threshold (`docs/eddy-probe.md`): `count`
    /// consecutive fresh samples of eddy probe `eddy probe` with their 28-bit data
    /// value at or above (`above`) / at or below `threshold`. The trigger
    /// tick is the tick of the first sample of that run (each sample's tick
    /// is its conversion's estimated mid-point, [`EddyProbeConfig`]). While
    /// armed, a sample with an error, a bus error or no fresh sample within
    /// the eddy probe's `stale_ticks` stops the group and latches a
    /// `StopMotion` fault ([`FaultCode::EddyProbeError`], [`FaultCode::EddyProbeStale`]).
    EddyProbe {
        /// EddyProbe index.
        eddy_probe: u8,
        /// Fire at or above `threshold` (true) or at or below it.
        above: bool,
        /// Raw 28-bit data threshold (`DATA` of SNOSCY9A Eq. 6).
        #[serde(deserialize_with = "de_small")]
        threshold: u32,
        /// Consecutive samples needed (1..=16).
        count: u8,
    },
    /// Load-cell force threshold (`docs/load-cell.md`): `count` consecutive
    /// fresh samples of load cell `load_cell` whose filtered value (the
    /// median of the last three readings) differs from `tare` by at least
    /// `threshold` counts in `direction`. The trigger tick is the tick of
    /// the first sample of that run. While armed, a filtered value at least
    /// `limit` counts from `tare` in either direction, a failed reading or
    /// no fresh sample within the load cell's `stale_ticks` stops the group
    /// and latches a `StopMotion` fault ([`FaultCode::LoadCellForceLimit`],
    /// [`FaultCode::LoadCellError`], [`FaultCode::LoadCellStale`]).
    LoadCell {
        /// Load cell index.
        load_cell: u8,
        /// Raw reading with no force (the host's mean of samples at rest).
        tare: i32,
        /// Sign of the force that counts.
        direction: LoadCellDirection,
        /// Counts from `tare` (1..2^24).
        #[serde(deserialize_with = "de_small")]
        threshold: u32,
        /// Force limit, counts from `tare` either way (above `threshold`,
        /// below 2^25).
        #[serde(deserialize_with = "de_small")]
        limit: u32,
        /// Consecutive samples needed (1..=16).
        count: u8,
    },
    /// The nozzle meets the bed, seen by an eddy probe (`docs/eddy-probe.md`
    /// "Contact trigger"): the reading stops rising while Z goes on down. The
    /// trigger tick is the tick of the sample that showed it. A move that
    /// slows down looks the same: a trigger from then on is no contact, which
    /// only the host can tell. While armed, any sample without a value
    /// ([`EddyProbeReading::Far`] too) and no fresh sample within half the
    /// probe's `stale_ticks` stop the group and latch a `StopMotion` fault,
    /// as for `EddyProbe`. One can be armed per probe at a time.
    ///
    /// The raw 28-bit readings go through a band-pass filter, two sections in
    /// series, each `y[n] = x[n] - x[n-2] - a1 y[n-1] - a2 y[n-2]`, at rest
    /// at the latest reading when armed. The coefficients depend on the
    /// probe's conversion rate, which the host knows; the device does not
    /// check that they make a stable filter. The filter has no gain of its
    /// own: its output is larger than its input, and `drop` is in that scale.
    /// The fields are packed because this is the largest message that waits
    /// in the motion core's command ring.
    EddyContact {
        /// EddyProbe index.
        eddy_probe: u8,
        /// The fall of the output from its last peak that triggers, in units
        /// of 2^[`EDDY_CONTACT_DROP_SHIFT`] (at least 1).
        #[serde(deserialize_with = "de_small")]
        drop: u16,
        /// Only a raw reading of at least this (below 2^28) can trigger:
        /// before it the filter runs, and settles after the move's start.
        #[serde(deserialize_with = "de_small")]
        from: u32,
        /// `a1` and `a2` of the first section ([`eddy_contact_pack`]).
        #[serde(deserialize_with = "de_small")]
        first: u32,
        /// `a1` and `a2` of the second section.
        #[serde(deserialize_with = "de_small")]
        second: u32,
    },
}

/// Fractional bits of the coefficients of [`TriggerCondition::EddyContact`].
pub const EDDY_CONTACT_COEF_BITS: u32 = 14;
/// The unit of `drop` in [`TriggerCondition::EddyContact`] is 2 to this.
pub const EDDY_CONTACT_DROP_SHIFT: u32 = 6;

/// A section's `a1` (low half) and `a2` as [`TriggerCondition::EddyContact`]
/// has them, with [`EDDY_CONTACT_COEF_BITS`] fractional bits each.
pub const fn eddy_contact_pack(a1: i16, a2: i16) -> u32 {
    a1 as u16 as u32 | (a2 as u16 as u32) << 16
}

/// `a1` and `a2` out of [`eddy_contact_pack`].
pub const fn eddy_contact_unpack(v: u32) -> (i16, i16) {
    (v as i16, (v >> 16) as i16)
}

/// A number read out of line. serde reads every field in place, which for
/// the numbers of [`TriggerCondition`] and the configuration messages costs
/// several hundred bytes of flash. Not for messages of a running stream.
#[inline(never)]
fn de_small<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    T::deserialize(d)
}

/// Watch a trigger source for a stop group ([`TriggerArmEp`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerArm {
    /// Which arming. Motors of this device that joined the same arming stop
    /// in the same motion tick the trigger is seen (the local path).
    pub group: GroupRef,
    /// Condition.
    pub condition: TriggerCondition,
    /// Interval of [`TriggerAliveTopic`] messages in device ticks while
    /// armed; 0 = none (group entirely on this device).
    pub alive_ticks: u32,
}

/// Successful arm.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArmAck {
    /// Device tick at arming.
    pub tick: Tick,
}

/// Group/trigger request errors.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupError {
    /// A motor bit names a motor that does not exist (or mask is empty).
    NoSuchMotor,
    /// A motor bit names an unavailable motor
    /// (`Capabilities::unavailable_motors`).
    Unavailable,
    /// No such input.
    NoSuchInput,
    /// A motor is already a member of another armed group.
    MotorInOtherGroup,
    /// All group slots in use.
    NoSlot,
    /// The condition already holds at arm time; nothing was armed.
    AlreadyTriggered,
    /// The group id is held by another arming (other seq); disarm it first.
    GroupBusy,
    /// This arming already has member motors on this device (one join per
    /// device per arming; a stopped or fired leftover is reset instead).
    AlreadyJoined,
    /// This arming already has a trigger armed on this device.
    AlreadyArmed,
    /// A motor has a stream running or queued; join idle motors only.
    MotorBusy,
    /// A member motor has a driver register bus and is not configured.
    NotConfigured,
    /// A tick parameter is out of range: at or above 2^31 (unrepresentable
    /// under wrapping tick arithmetic), or an alive interval below 1 ms of
    /// device ticks (would flood the link).
    BadParameter,
    /// Device is faulted.
    Faulted,
    /// The input is not configured ([`InputConfigEp`]).
    InputNotConfigured,
    /// The eddy probe of a [`TriggerCondition::EddyProbe`] is not configured, its
    /// latest sample is older than its `stale_ticks` or carries an error:
    /// nothing was armed.
    EddyProbeNotReady,
    /// A motor is a member of a joined motor group other than its leader
    /// ([`MotorGroupSetEp`]): a stop group names a joined group by its
    /// leader.
    Grouped,
    /// The load cell of a [`TriggerCondition::LoadCell`] is not configured,
    /// its latest sample is older than its `stale_ticks` or failed, or its
    /// filtered value is already at the force limit: nothing was armed.
    LoadCellNotReady,
}

/// Why a group's motors stopped.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCause {
    /// The trigger on this device fired (local path).
    LocalTrigger,
    /// A [`GroupStopTopic`] arrived (host relay).
    StopMessage,
    /// The keepalive timed out (a fault is raised too).
    KeepaliveLost,
    /// Disarmed while member motors still had motion ([`GroupDisarmEp`]
    /// stops them; reported only in [`DisarmAck`]).
    Disarm,
    /// The eddy probe of the armed [`TriggerCondition::EddyProbe`] failed or went
    /// stale (a fault is raised too).
    EddyProbeFault,
    /// The load cell of the armed [`TriggerCondition::LoadCell`] failed,
    /// went stale or reached its force limit (a fault is raised too).
    LoadCellFault,
}

/// Trigger fired (device -> host, [`TriggeredTopic`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Triggered {
    /// Which arming.
    pub group: GroupRef,
    /// Device tick of the trigger (see [`TriggerCondition`]): the tick of
    /// the position the member motors on this device had stepped out when
    /// the condition was first seen. Normally the tick it was seen; after
    /// motion ticks that hit their catch-up cap, the earlier tick of the
    /// last sample those motors put out (`docs/triggered-stops.md` "Late
    /// motion ticks").
    pub tick: Tick,
}

/// A group's motors on this device stopped (device -> host,
/// [`GroupStoppedTopic`]). Streams of the member motors end in a stopped
/// state that is not a fault; their queues are discarded. Sent also when
/// the member motors were already idle.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupStopped {
    /// Which arming.
    pub group: GroupRef,
    /// Device tick at which the motors stopped (no sample after it).
    pub tick: Tick,
    /// Cause.
    pub cause: StopCause,
    /// [`GroupAliveTopic`]s this arming took (saturating; 0 for a group
    /// without a keepalive).
    pub alives: u16,
    /// Arrival tick of the newest of them (the link read it); 0 when none.
    pub last_alive: Tick,
    /// The keepalive deadline when the motors stopped: `last_alive` plus
    /// the arming's keepalive; 0 when none.
    pub deadline: Tick,
}

/// Response of [`LinkStatsEp`]: the device's receive counters, for
/// diagnosing a link that loses messages. Counters are since boot
/// (wrapping) unless said otherwise; one that a link does not count is 0
/// (docs/protocol.md lists what each link counts).
///
/// A device sends it as its [`LinkStats::wire`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LinkStats {
    /// UART line errors: overrun (a byte arrived before the last was
    /// taken). RP2040 on CAN: times the CAN interrupt came so late that
    /// received bits were dropped.
    pub line_overrun: u32,
    /// UART line errors: framing (no stop bit where one was due). RP2040 on
    /// CAN: frames of other nodes that ended in an error (stuff, checksum
    /// or form).
    pub line_framing: u32,
    /// UART line errors: noise on a sample of a bit.
    pub line_noise: u32,
    /// UART line errors: parity.
    pub line_parity: u32,
    /// UART receive ring overruns and receive stream restarts: bytes lost
    /// before the frame decoder. CAN: receive overruns, each with frames
    /// lost; on the RP2040 `line_overrun` and the frames refused for want of
    /// room.
    pub rx_overruns: u32,
    /// Received frames the link's framing dropped (COBS or CRC error). CAN:
    /// messages dropped because a frame of them was missing.
    pub frames_dropped: u32,
    /// Frames that passed the framing but were refused: no message, a body
    /// that does not decode, or a topic the motion core had no room for.
    pub rx_bad: u32,
    /// [`GroupAliveTopic`]s for an arming this device does not hold.
    pub alive_unmatched: u32,
    /// UART: the longest the receive task went without reading its ring,
    /// device ticks, since the previous [`LinkStatsEp`] request; a sleep on
    /// an empty ring counts only past the receiver's 1 ms backstop.
    pub rx_gap_max: u32,
}

impl LinkStats {
    /// The same bytes on the wire, from less code ([`WireWords`]).
    pub const fn wire(&self) -> WireWords {
        // No `..`: a field added or removed does not compile here.
        let Self {
            line_overrun,
            line_framing,
            line_noise,
            line_parity,
            rx_overruns,
            frames_dropped,
            rx_bad,
            alive_unmatched,
            rx_gap_max,
        } = *self;
        WireWords {
            first: None,
            len: 9,
            words: [
                line_overrun,
                line_framing,
                line_noise,
                line_parity,
                rx_overruns,
                frames_dropped,
                rx_bad,
                alive_unmatched,
                rx_gap_max,
            ],
        }
    }
}

/// A message body of at most one byte and then `u32` fields, serialized as
/// the message's own derive would, through one loop. The derive puts a
/// varint encoder into a device image for every field of every message.
/// The messages sent as this type share one, which saves about 0.3 KB on
/// the small boards, where the flash budgets are tight.
///
/// Made by [`LinkStats::wire`] and [`InputLevels::wire`]. The fields are
/// written in the order given there, so a reordered struct needs the same
/// change in its `wire` (`wire_words_encode_as_the_derive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireWords {
    first: Option<u8>,
    /// How many of `words` the message has.
    len: usize,
    words: [u32; 9],
}

impl Serialize for WireWords {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        // Postcard writes no length for a tuple, as for a struct.
        let mut t = s.serialize_tuple(self.len + usize::from(self.first.is_some()))?;
        if let Some(b) = &self.first {
            t.serialize_element(b)?;
        }
        for w in self.words.iter().take(self.len) {
            t.serialize_element(w)?;
        }
        t.end()
    }
}

/// Most armings a [`GroupList`] can carry (devices hold at most this many).
pub const MAX_WIRE_GROUPS: usize = 4;

/// Reply to [`GroupListEp`]: the armings the device holds (in slot order;
/// `None` = free slot), so a host can find and disarm leftovers.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupList {
    /// Held armings.
    pub armings: [Option<GroupRef>; MAX_WIRE_GROUPS],
}

/// Reply to [`InputReadEp`]: the level of every digital input now
/// (protocol 10), so a user can check an endstop's polarity before homing.
/// A device sends it as its [`InputLevels::wire`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputLevels {
    /// Inputs on the device (`Capabilities::inputs`).
    pub count: u8,
    /// Bit `i` = input `i` reads high (inputs 0..32); 0 for an input that
    /// is not configured.
    pub levels: u32,
    /// Bit `i` = input `i` is configured ([`InputConfigEp`]).
    pub configured: u32,
    /// Bit `i` = input `i` is watched as an emergency stop button
    /// ([`InputConfig::stop`]).
    pub watched: u32,
}

impl InputLevels {
    /// The same bytes on the wire, from less code ([`WireWords`]).
    pub const fn wire(&self) -> WireWords {
        // No `..`: a field added or removed does not compile here.
        let Self {
            count,
            levels,
            configured,
            watched,
        } = *self;
        WireWords {
            first: Some(count),
            len: 3,
            words: [levels, configured, watched, 0, 0, 0, 0, 0, 0],
        }
    }
}

/// Reply to [`GroupDisarmEp`]: what happened to that arming on this device.
/// Disarming an arming the device does not hold returns all `None`.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisarmAck {
    /// Trigger tick, if a trigger of this arming fired here.
    pub triggered: Option<Tick>,
    /// Stop tick and cause, if member motors on this device were stopped.
    pub stopped: Option<(Tick, StopCause)>,
    /// Largest step lag of the arming's member motors on this device while
    /// it was armed, ticks: how far the position stepped out trailed the
    /// device clock after a motion tick hit its catch-up cap (0 when every
    /// motion tick kept up; 0 for a device without member motors). A
    /// [`Triggered::tick`] already accounts for the lag of the motors on
    /// the trigger's own device; a host mapping that tick onto another
    /// device's motors cannot, and refuses the reference when this is
    /// large (`docs/triggered-stops.md` "Late motion ticks").
    pub max_lag: u32,
}

// ---------------------------------------------------------------- eddy-current probe

/// Samples per [`EddyProbeBatch`] (the batch fits [`MIN_LINK_MESSAGE`]).
pub const EDDY_PROBE_BATCH_LEN: usize = 4;
/// Shortest interval between two [`EddyProbeBatch`]es of one eddy probe, ms
/// (device-enforced): at most 66 batches = 266 samples per second per
/// eddy probe, above the default 250 conversions/s; samples that would need
/// more are dropped and counted (the host decimates faster rates instead,
/// so a stationary reading keeps every sample it asks for). PROPOSED.
pub const EDDY_PROBE_BATCH_MIN_MS: u32 = 15;
/// Largest `count` of a [`TriggerCondition::EddyProbe`].
pub const EDDY_PROBE_MAX_COUNT: u8 = 16;

/// Reference clock of an LDC1612 (`CONFIG.REF_CLK_SRC`, SNOSCY9A Table 27).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EddyProbeClock {
    /// Internal oscillator (43.4 MHz typical, 35 to 55 MHz, SNOSCY9A §6.5).
    Internal,
    /// A clock on the CLKIN pin (an oscillator on the coil board).
    External,
}

/// The I2C bus an eddy probe's chip is on: the printer config's choice, carried
/// to the device, which refuses a bus its image cannot drive
/// ([`EddyProbeError::Bus`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EddyProbeBus {
    /// The board file's `i2c-bus` number `n` (0 = the first `i2c-bus` in
    /// the file).
    Board(u8),
    /// Two MCU pins (a bus on header pins): each `(port << 4) | number`,
    /// port A = 0 (`PB8` = 0x18).
    Pins {
        /// SCL pin.
        scl: u8,
        /// SDA pin.
        sda: u8,
    },
}

/// Clock and pull-ups of an eddy probe's I2C bus: the printer config's choice
/// (the bus's `speed-khz` and `internal-pull-ups`, board file or printer
/// config `i2c-bus`), applied by the device at run time when it builds its
/// I2C driver for the configuration (user decision 2026-12-02; before any
/// configuration the device drives [`EddyProbeBusMode::DEFAULT`]). Carried as
/// one byte ([`EddyProbeBusMode::code`], [`EddyProbeConfig::bus_mode`]); a byte
/// with an unknown bit is refused ([`EddyProbeBusMode::from_code`],
/// [`EddyProbeError::Bus`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeBusMode {
    /// SCL clock, kHz: [`EDDY_PROBE_I2C_KHZ_FAST`] (the default) or
    /// [`EDDY_PROBE_I2C_KHZ_STANDARD`].
    pub khz: u16,
    /// The MCU's internal pull-ups on SCL and SDA (a coil board without
    /// its own, `docs/eddy-probe.md` "Firmware"); default off.
    pub internal_pull_ups: bool,
}

/// [`EddyProbeConfig::bus_mode`] bit: standard mode (100 kHz); clear = fast
/// mode (400 kHz).
pub const EDDY_PROBE_BUS_STANDARD_MODE: u8 = 1 << 0;
/// [`EddyProbeConfig::bus_mode`] bit: the MCU's internal pull-ups on.
pub const EDDY_PROBE_BUS_INTERNAL_PULL_UPS: u8 = 1 << 1;

/// I2C fast mode, kHz (the default; the LDC1612's maximum, SNOSCY9A
/// §7.5.1).
pub const EDDY_PROBE_I2C_KHZ_FAST: u16 = 400;
/// I2C standard mode, kHz.
pub const EDDY_PROBE_I2C_KHZ_STANDARD: u16 = 100;

impl EddyProbeBusMode {
    /// 400 kHz, no internal pull-ups.
    pub const DEFAULT: EddyProbeBusMode = EddyProbeBusMode {
        khz: EDDY_PROBE_I2C_KHZ_FAST,
        internal_pull_ups: false,
    };

    /// The wire byte (0 = the default).
    pub const fn code(self) -> u8 {
        let mut c = 0;
        if self.khz == EDDY_PROBE_I2C_KHZ_STANDARD {
            c |= EDDY_PROBE_BUS_STANDARD_MODE;
        }
        if self.internal_pull_ups {
            c |= EDDY_PROBE_BUS_INTERNAL_PULL_UPS;
        }
        c
    }

    /// The mode a wire byte names; `None` for a byte with a bit this
    /// protocol does not define.
    pub const fn from_code(code: u8) -> Option<EddyProbeBusMode> {
        if code & !(EDDY_PROBE_BUS_STANDARD_MODE | EDDY_PROBE_BUS_INTERNAL_PULL_UPS) != 0 {
            return None;
        }
        Some(EddyProbeBusMode {
            khz: if code & EDDY_PROBE_BUS_STANDARD_MODE != 0 {
                EDDY_PROBE_I2C_KHZ_STANDARD
            } else {
                EDDY_PROBE_I2C_KHZ_FAST
            },
            internal_pull_ups: code & EDDY_PROBE_BUS_INTERNAL_PULL_UPS != 0,
        })
    }
}

/// EddyProbe bus timing derived from the bus clock, shared by the firmware
/// (poll period, per-transfer timeout) and the host (latency budget, the
/// sample's mid-point estimate): `docs/eddy-probe.md`, "Latency budget".
pub mod eddy_probe_timing {
    /// Bit times of one 16-bit register read (SNOSCY9A Fig. 12): START,
    /// address+W (9), register (9), repeated START, address+R (9), two
    /// bytes (18), STOP: 47 including the START/STOP conditions.
    pub const READ_BITS: u32 = 47;

    /// Wire time of one register read at `khz`, µs (rounded up): 118 µs at
    /// 400 kHz, 470 µs at 100 kHz.
    pub const fn read_us(khz: u16) -> u32 {
        let khz = if khz == 0 { 1 } else { khz as u32 };
        (READ_BITS * 1_000).div_ceil(khz)
    }

    const fn up_to_500(us: u32) -> u32 {
        us.div_ceil(500) * 500
    }

    /// Poll period of the eddy probe task, µs: a poll (STATUS, DATA MSB, LSB =
    /// three reads) takes at most three quarters of it, at least 1 ms;
    /// 1 000 µs at 400 kHz, 2 000 µs at 100 kHz.
    pub const fn poll_us(khz: u16) -> u32 {
        let p = up_to_500((3 * read_us(khz) * 4).div_ceil(3));
        if p < 1_000 { 1_000 } else { p }
    }

    /// Timeout of one bus transaction, µs: about eight reads on the wire
    /// (the motion interrupt can delay the driver between DMA phases),
    /// rounded up to 0.5 ms: 1 000 µs at 400 kHz, 4 000 µs at 100 kHz.
    pub const fn transaction_timeout_us(khz: u16) -> u32 {
        up_to_500(8 * read_us(khz))
    }
}

/// Request of [`EddyProbeConfigEp`]: (re)configure eddy probe `eddy probe`, an LDC1612
/// on the I2C bus `bus`, single channel, continuous conversion.
/// The register values are the chip's (SNOSCY9A §7.6); the host computes
/// them from the printer config. The device writes them in sleep mode
/// (§7.4.1), checks the chip ids, starts conversions and sampling. Refused
/// while a trigger on this eddy probe is armed. RAM only.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeConfig {
    /// EddyProbe index.
    pub eddy_probe: u8,
    /// The I2C bus.
    pub bus: EddyProbeBus,
    /// The bus's clock and pull-ups ([`EddyProbeBusMode::code`]: bit 0
    /// [`EDDY_PROBE_BUS_STANDARD_MODE`], bit 1 [`EDDY_PROBE_BUS_INTERNAL_PULL_UPS`];
    /// 0 = 400 kHz, external pull-ups).
    pub bus_mode: u8,
    /// 7-bit I2C address (0x2A ADDR low, 0x2B ADDR high, §7.5.1).
    pub address: u8,
    /// Channel 0 or 1 (`CONFIG.ACTIVE_CHAN`).
    pub channel: u8,
    /// `RCOUNTx` (>= 0x0005, Table 9; > 8, Table 43).
    #[serde(deserialize_with = "de_small")]
    pub rcount: u16,
    /// `SETTLECOUNTx` (> 3, Table 43).
    #[serde(deserialize_with = "de_small")]
    pub settlecount: u16,
    /// `CLOCK_DIVIDERSx` (FIN_DIVIDER in 15:12, FREF_DIVIDER in 9:0, both
    /// nonzero, bits 11:10 zero; Table 21).
    #[serde(deserialize_with = "de_small")]
    pub clock_dividers: u16,
    /// `IDRIVEx` code 0..=31 (`DRIVE_CURRENTx` 15:11, Table 30).
    pub idrive: u8,
    /// Reference clock source.
    pub clock: EddyProbeClock,
    /// `MUX_CONFIG.DEGLITCH` code: 1, 4, 5 or 7 (Table 28).
    pub deglitch: u8,
    /// Subtracted from the tick at which a conversion was read to give the
    /// sample's tick (the host's estimate of the conversion's mid-point
    /// age: half a conversion plus half a poll period).
    #[serde(deserialize_with = "de_small")]
    pub sample_offset_ticks: u32,
    /// Largest age of the latest sample while a trigger on this eddy probe is
    /// armed, device ticks (>= 1 ms of ticks, < 2^31).
    #[serde(deserialize_with = "de_small")]
    pub stale_ticks: u32,
    /// `STATUS` error bits (Table 25) that, alone, mark a conversion as
    /// "far from metal" ([`EddyProbeReading::Far`]) instead of an error. Only
    /// [`EDDY_PROBE_FAR_ALLOWED`] may be set (the device refuses anything else,
    /// [`EddyProbeError::BadParameter`]); 0 = every error bit is fatal.
    #[serde(deserialize_with = "de_small")]
    pub far_status: u16,
}

/// `STATUS.ERR_AHE` (bit 10, Table 25): sensor amplitude above the
/// chip's upper threshold, which a fixed drive current gives with the coil
/// far from metal (little eddy-current loss).
pub const EDDY_PROBE_STATUS_AHE: u16 = 1 << 10;
/// The only `STATUS` error bits a [`EddyProbeConfig::far_status`] may name
/// (`docs/eddy-probe.md`, "Chip error flags"): under-range, over-range and
/// watchdog invalidate the conversion, amplitude-low means strong damping
/// (near metal or a fault), zero-count no measurement; none of those may
/// pass as "far".
pub const EDDY_PROBE_FAR_ALLOWED: u16 = EDDY_PROBE_STATUS_AHE;

/// Chip ids read at configuration (`MANUFACTURER_ID`, `DEVICE_ID`).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeChipId {
    /// 0x5449 for TI (Fig. 14).
    pub manufacturer: u16,
    /// 0x3055 for the LDC1612/LDC1614 (Fig. 14).
    pub device: u16,
}

/// Why an eddy probe request failed.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EddyProbeError {
    /// No such eddy probe (this image has no eddy probe bus, or the index is out of
    /// range).
    NoSuchEddyProbe,
    /// A register value or parameter is out of the allowed range.
    BadParameter,
    /// A configuration is already in progress.
    Busy,
    /// A trigger on this eddy probe is armed; disarm first.
    Armed,
    /// No acknowledge at the address (chip missing, unpowered or wired
    /// wrong).
    NoChip,
    /// The ids read back are not an LDC1612/LDC1614 ([`EddyProbeChipId`] as
    /// `manufacturer << 16 | device`).
    WrongChip(u32),
    /// I2C bus error (arbitration, bus error, timeout) or the bus could
    /// not be brought up.
    Bus,
    /// The eddy probe is not configured.
    NotConfigured,
    /// The device tripped its motion-interrupt overrun guard
    /// ([`FaultCode::TickOverrun`]): nothing is configured until reset.
    Faulted,
    /// The eddy probe shares its bus's DMA channels with the device's
    /// accelerometer (the Sovol Zero toolhead's STM32F103: I2C2 and SPI2
    /// both on DMA1 channels 4 and 5), and the accelerometer holds them (a
    /// configuration or a stream runs): a configuration or a stream start
    /// is refused until it stops (one sensor at a time, user decision
    /// 2026-12-09, K-553).
    AccelActive,
}

/// Response of [`EddyProbeConfigEp`].
pub type EddyProbeConfigResult = Result<EddyProbeChipId, EddyProbeError>;

/// Request of [`EddyProbeStreamEp`]: publish every `decimate`-th sample of
/// eddy probe `eddy probe` in [`EddyProbeBatch`]es (0 = off; boots off). Bounded by
/// [`EDDY_PROBE_BATCH_MIN_MS`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeStream {
    /// EddyProbe index.
    pub eddy_probe: u8,
    /// Every n-th sample; 0 stops.
    pub decimate: u16,
}

/// Response of [`EddyProbeStreamEp`].
pub type EddyProbeStreamResult = Result<(), EddyProbeError>;

/// Response of [`EddyProbeStatsEp`] (request: the eddy probe index): the eddy probe
/// task's poll timing in the window since the previous read (each read
/// starts a new window; ksk-yr89). A poll that read DATA is one STATUS
/// read plus DATA MSB and LSB; its duration on a slow bus shows the real
/// bit rate (three 47-bit reads, `eddy_probe_timing::READ_BITS`) and, with the
/// interval, the firmware share of the stop latency
/// (`docs/eddy-probe.md` "Latency budget and overshoot").
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EddyProbeStats {
    /// Polls that read DATA in the window (saturating).
    pub polls: u32,
    /// Their duration, µs (saturated to `u16`): minimum and maximum in the
    /// window (0 when `polls` is 0) and typical (running mean, weight
    /// 1/16, kept across windows).
    pub poll_min_us: u16,
    /// See `poll_min_us`.
    pub poll_typical_us: u16,
    /// See `poll_min_us`.
    pub poll_max_us: u16,
    /// Longest interval between two poll starts in the window, µs
    /// (saturated to `u16`): the longest a new conversion can wait for its
    /// STATUS read.
    pub interval_max_us: u16,
}

/// Response of [`EddyProbeStatsEp`].
pub type EddyProbeStatsResult = Result<EddyProbeStats, EddyProbeError>;

/// One reading of an eddy probe.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EddyProbeReading {
    /// `DATAx_MSB << 16 | DATAx_LSB` as read (Tables 1 and 2): bits 27:0
    /// the conversion, bits 31:28 the chip's flags ERR_UR, ERR_OR, ERR_WD,
    /// ERR_AE. A value with any flag set is an error.
    Data(u32),
    /// `STATUS` reported an error (bits 15:8 nonzero, Table 25): the
    /// register value.
    Status(u16),
    /// The I2C transaction failed (no acknowledge, bus error, timeout).
    Bus,
    /// A conversion arrived with only tolerated `STATUS` error bits
    /// ([`EddyProbeConfig::far_status`], the bits as read): "far from metal".
    /// Its value is not given: it never counts toward a trigger, never sets
    /// a height, and is fresh (an armed trigger sees it as below the
    /// threshold, not as an error and not as staleness).
    Far(u16),
}

impl EddyProbeReading {
    /// Flag bits of [`EddyProbeReading::Data`] (ERR_UR, ERR_OR, ERR_WD, ERR_AE).
    pub const DATA_FLAGS: u32 = 0xF000_0000;

    /// The 28-bit conversion of an error-free reading.
    pub const fn value(self) -> Option<u32> {
        match self {
            EddyProbeReading::Data(v) if v & Self::DATA_FLAGS == 0 => Some(v),
            _ => None,
        }
    }

    /// A fault detail for this reading: the data word (an error has a flag
    /// in bits 31:28), the `STATUS` value (below 0x1_0000) or `0xFFFF_FFFF`
    /// for a bus error.
    pub const fn code(self) -> u32 {
        match self {
            EddyProbeReading::Data(v) => v,
            EddyProbeReading::Status(s) | EddyProbeReading::Far(s) => s as u32,
            EddyProbeReading::Bus => u32::MAX,
        }
    }
}

/// One eddy probe sample.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeSample {
    /// Device tick (the conversion's estimated mid-point).
    pub tick: Tick,
    /// What was read.
    pub reading: EddyProbeReading,
}

/// EddyProbe samples (device -> host, [`EddyProbeTopic`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EddyProbeBatch {
    /// EddyProbe index.
    pub eddy_probe: u8,
    /// Samples dropped since the previous batch (rate bound, full outbox).
    pub dropped: u16,
    /// Valid entries of `samples`.
    pub count: u8,
    /// Samples, oldest first.
    pub samples: [EddyProbeSample; EDDY_PROBE_BATCH_LEN],
}

// ---------------------------------------------------------------- load cell

/// Samples per [`LoadCellBatch`] (the batch fits [`MIN_LINK_MESSAGE`]).
pub const LOAD_CELL_BATCH_LEN: usize = 4;
/// Shortest interval between two [`LoadCellBatch`]es of one load cell, ms
/// (device-enforced, as [`EDDY_PROBE_BATCH_MIN_MS`]): at most 266 samples
/// per second, above an HX711's 80 conversions/s.
pub const LOAD_CELL_BATCH_MIN_MS: u32 = 15;
/// Largest `count` of a [`TriggerCondition::LoadCell`].
pub const LOAD_CELL_MAX_COUNT: u8 = 16;
/// Largest raw reading of an HX711 (24-bit two's complement, `0x7FFFFF`;
/// HX711 datasheet 2009-06, p. 3 "Output data coding"). The chip reads this
/// while the input is above full scale (p. 4).
pub const LOAD_CELL_RAW_MAX: i32 = 0x7F_FFFF;
/// Smallest raw reading of an HX711 (`0x800000` sign-extended); the chip
/// reads this while the input is below full scale (p. 4).
pub const LOAD_CELL_RAW_MIN: i32 = -0x80_0000;
/// Readings in a row with the same raw value that the device takes as a
/// stuck sensor ([`LoadCellFailure::Stuck`]). The chip's own input noise
/// at gain 128 (50 nV rms at 10 SPS, 90 nV at 80 SPS; HX711 datasheet
/// 2009-06, p. 3) is 21 to 38 counts rms (2.4 nV per count at 5 V), so
/// two readings agree by chance about once in 75 to 135; six in a row, if
/// the noise is independent from reading to reading, about once in 10^9
/// readings or rarer (`docs/load-cell.md`). Six periods are 75 ms at
/// 80 SPS.
pub const LOAD_CELL_STUCK_SAMPLES: u8 = 6;

/// Input channel and gain of an HX711, chosen by the number of clock pulses
/// after each reading for the next conversion (HX711 datasheet 2009-06,
/// p. 4, Table 3). After a power-down reset the chip is at
/// [`LoadCellGain::A128`] (p. 5).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCellGain {
    /// Channel A, gain 128 (25 pulses).
    A128,
    /// Channel B, gain 32 (26 pulses).
    B32,
    /// Channel A, gain 64 (27 pulses).
    A64,
}

impl LoadCellGain {
    /// Clock pulses per reading that select this gain for the next
    /// conversion.
    pub const fn pulses(self) -> u8 {
        match self {
            LoadCellGain::A128 => 25,
            LoadCellGain::B32 => 26,
            LoadCellGain::A64 => 27,
        }
    }
}

/// Request of [`LoadCellConfigEp`]: (re)configure load cell `load_cell`, an
/// HX711 on two GPIOs fixed by the image (`docs/load-cell.md`). The device
/// resets the chip (clock high for a power-down, then low) and starts
/// reading; until then, and after a reset, the trigger refuses to arm. All
/// timing is host-computed from the chip's conversion rate.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadCellConfig {
    /// Load cell index.
    pub load_cell: u8,
    /// Channel and gain.
    pub gain: LoadCellGain,
    /// Subtracted from the tick a conversion was read at, so a sample's
    /// tick is when the force it stands for acted: the host's sample
    /// delay (the chip's filter delay plus the reader's; measured, not a
    /// datasheet fact).
    pub sample_offset_ticks: u32,
    /// The reader reports [`LoadCellFailure::NoDataReady`] when the chip
    /// signals no conversion for this long (µs; at least 1 ms).
    pub ready_timeout_us: u32,
    /// An armed trigger stops and faults when no fresh sample arrived for
    /// this long (device ticks; 1 ms to 2^31).
    pub stale_ticks: u32,
}

/// Errors of the load-cell requests.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCellError {
    /// The image has no such load cell.
    NoSuchLoadCell,
    /// A parameter is out of range.
    BadParameter,
    /// A load-cell trigger is armed; disarm first.
    Armed,
    /// The device is faulted.
    Faulted,
}

/// Response of [`LoadCellConfigEp`].
pub type LoadCellConfigResult = Result<(), LoadCellError>;

/// Request of [`LoadCellStreamEp`]: publish every `decimate`-th sample of
/// load cell `load_cell` in [`LoadCellBatch`]es (0 = off; boots off).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadCellStream {
    /// Load cell index.
    pub load_cell: u8,
    /// Every n-th sample; 0 = off.
    pub decimate: u16,
}

/// Response of [`LoadCellStreamEp`].
pub type LoadCellStreamResult = Result<(), LoadCellError>;

/// Why the reader has no value ([`LoadCellReading::Failed`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCellFailure {
    /// The chip signalled no conversion within
    /// [`LoadCellConfig::ready_timeout_us`] (missing, unpowered or powered
    /// down).
    NoDataReady,
    /// DOUT still read low after the last clock pulse of a reading, which
    /// the chip always pulls high (p. 4): no chip drives the line (a
    /// pull-down on an open input reads "ready" and all zeros).
    DoutStuckLow,
    /// The reading is at the top of the range (input above full scale or a
    /// line stuck high).
    SaturatedHigh,
    /// The reading is at the bottom of the range.
    SaturatedLow,
    /// [`LOAD_CELL_STUCK_SAMPLES`] readings in a row had the same value.
    Stuck,
}

impl LoadCellFailure {
    /// The code in a fault's `detail` ([`FaultCode::LoadCellError`]).
    pub const fn code(self) -> u32 {
        match self {
            LoadCellFailure::NoDataReady => 1,
            LoadCellFailure::DoutStuckLow => 2,
            LoadCellFailure::SaturatedHigh => 3,
            LoadCellFailure::SaturatedLow => 4,
            LoadCellFailure::Stuck => 5,
        }
    }
    /// Inverse of [`LoadCellFailure::code`].
    pub const fn from_code(c: u32) -> Option<Self> {
        Some(match c {
            1 => LoadCellFailure::NoDataReady,
            2 => LoadCellFailure::DoutStuckLow,
            3 => LoadCellFailure::SaturatedHigh,
            4 => LoadCellFailure::SaturatedLow,
            5 => LoadCellFailure::Stuck,
            _ => return None,
        })
    }
}

/// One load-cell reading.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCellReading {
    /// A conversion, sign-extended from 24 bits (raw counts, unfiltered).
    Raw(i32),
    /// No usable value.
    Failed(LoadCellFailure),
}

/// One load-cell sample.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadCellSample {
    /// Device tick (read tick minus [`LoadCellConfig::sample_offset_ticks`]).
    pub tick: Tick,
    /// What was read.
    pub reading: LoadCellReading,
}

/// Load-cell samples (device -> host, [`LoadCellTopic`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadCellBatch {
    /// Load cell index.
    pub load_cell: u8,
    /// Samples dropped since the previous batch (rate bound, full outbox).
    pub dropped: u16,
    /// Valid entries of `samples`.
    pub count: u8,
    /// Samples, oldest first.
    pub samples: [LoadCellSample; LOAD_CELL_BATCH_LEN],
}

/// Which force counts towards a [`TriggerCondition::LoadCell`] threshold:
/// the sign of `filtered - tare` that pressing the nozzle gives on this
/// machine.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCellDirection {
    /// `filtered - tare >= threshold`.
    Positive,
    /// `tare - filtered >= threshold`.
    Negative,
    /// `|filtered - tare| >= threshold`.
    Either,
}

// ---------------------------------------------------------------- accelerometer

/// Samples per [`AccelBatch`] (8 x 6 bytes of data; the batch is exactly
/// [`MIN_LINK_MESSAGE`] at its worst encoding).
pub const ACCEL_BATCH_LEN: usize = 8;
/// Bytes of one raw sample in [`AccelBatch::data`]: X, Y, Z as little-endian `i16`.
pub const ACCEL_SAMPLE_BYTES: usize = 6;
/// Shortest mean interval between two [`AccelBatch`]es of one accelerometer,
/// µs, on a link without a bus share ([`ACCEL_CAN_BATCH_BITS`]: USB, UART,
/// virtual): the device's token bucket refills one batch per this interval and
/// holds at most [`ACCEL_BATCH_BURST`]; above that, samples are dropped and
/// counted (3200 Hz needs one batch per 2500 µs). On CAN the interval is
/// longer where the bus share demands it ([`accel_batch_min_us`]).
pub const ACCEL_BATCH_MIN_US: u32 = 2_000;
/// CAN bits of one [`AccelBatch`] in the bus-share model: 10 classic frames
/// (a START frame with 5 data bytes and 9 continuation frames of 7) at 125
/// bits each, the average 8-byte frame with typical bit stuffing (the
/// per-segment CAN cost model of `docs/protocol.md`). With worst-case bit
/// stuffing a batch is 9 x 135 + 95 = 1310 bits, 4.8 % more.
pub const ACCEL_CAN_BATCH_BITS: u32 = 1250;
/// Largest share of a CAN bus one accelerometer stream may take, percent:
/// the device refuses a rate above it ([`AccelError::BusShare`]) and its token
/// bucket never sends faster than it (the rest of the bus is the motion,
/// keepalives and replies of every device on it).
pub const ACCEL_CAN_SHARE_PCT: u32 = 50;
/// Longest stream the device runs, seconds: a start asks for a duration
/// ([`AccelStream::seconds`]), the device clamps it to this and ends the
/// stream by itself when it expires ([`AccelStatus::TimeLimit`]), whether or
/// not the host is still there. Twice the resonance sweep (62.5 s) leaves
/// room for its settling and margins; a host that dies mid-stream leaves the
/// bus loaded for at most this long whatever its host-loss timeout.
pub const ACCEL_STREAM_MAX_S: u16 = 120;

/// The token bucket's interval, µs, for a stream on a link of `bit_rate`
/// bit/s (0: a link without a bus share): [`ACCEL_BATCH_MIN_US`], or on CAN
/// the interval at which batches of [`ACCEL_CAN_BATCH_BITS`] take
/// [`ACCEL_CAN_SHARE_PCT`] of the bus if that is longer (2500 µs at 1 Mbit/s,
/// 5000 µs at 500 kbit/s), rounded up to the next µs.
pub const fn accel_batch_min_us(bit_rate: u32) -> u32 {
    if bit_rate == 0 {
        return ACCEL_BATCH_MIN_US;
    }
    // Rounded up: a cap errs towards sending less (delta review D3).
    let us = (ACCEL_CAN_BATCH_BITS as u64 * 100 * 1_000_000)
        .div_ceil(ACCEL_CAN_SHARE_PCT as u64 * bit_rate as u64);
    let us = if us > u32::MAX as u64 {
        u32::MAX
    } else {
        us as u32
    };
    if us > ACCEL_BATCH_MIN_US {
        us
    } else {
        ACCEL_BATCH_MIN_US
    }
}

/// Whether a stream at `rate` fits a link of `bit_rate` bit/s (0: no bus
/// share): its nominal batch interval is at least [`accel_batch_min_us`].
/// 3200 Hz fits 1 Mbit/s CAN (exactly 50 %), not 500 kbit/s; 1600 Hz fits
/// 500 kbit/s.
pub const fn accel_rate_fits(rate: AccelRate, bit_rate: u32) -> bool {
    // Nominal batch interval, µs: 8 samples at `rate`.
    let batch_us = ACCEL_BATCH_LEN as u64 * 1_000_000 / rate.hz() as u64;
    bit_rate == 0 || batch_us >= accel_batch_min_us(bit_rate) as u64
}
/// Batches the device may send back to back after a pause (token bucket depth).
pub const ACCEL_BATCH_BURST: u32 = 4;
/// Largest FIFO fill a device reports in [`AccelBatch::left`] (the FIFO
/// depth of every chip built, [`AccelKind::fifo_depth`]).
pub const ACCEL_MAX_LEFT: u8 = 32;

/// ADXL345 facts the wire, the simulator and the host client rely on.
///
/// Verified against the Analog Devices ADXL345 datasheet **Rev. 0** (2009,
/// 24 pages; `~/proj/kiseki-docs/adxl345_datasheet_rev0.pdf`), page given on
/// each item. Rev. 0 is the first revision; the current one could not be
/// fetched. Slice 5 (the chip firmware) must check every value against the
/// current revision before any of them reaches a chip. Nothing else in the
/// code base may restate them.
///
/// Facts Rev. 0 does not state: the tolerance of the
/// output data rate (Table 1, page 3, gives only the selectable range 6.25 to
/// 3200 Hz; the host fits the real rate, so nothing depends on it), and the
/// noise at 800 to 3200 Hz (Table 1, page 3, gives < 1.0 LSB rms on X and Y
/// and < 1.5 LSB rms on Z at 100 Hz only; the simulator's 4 mg is a test
/// choice, not a datasheet value).
pub mod adxl345 {
    /// Value of register DEVID (0x00): 0xE5 (Rev. 0, Table 16 page 14,
    /// "Register 0x00" page 15).
    pub const DEVID: u8 = 0xE5;
    /// FIFO entries: stream mode "holds the latest 32 samples", discarding
    /// older data (Rev. 0, "FIFO" page 12, Table 19 page 18). One more entry
    /// sits in the output filter, so up to 33 can be read at once (page 18,
    /// "Entries Bits"); the wire reports at most 32 left.
    pub const FIFO_DEPTH: u8 = 32;
    /// Scale in full-resolution mode, g per LSB: 3.9 mg/LSB typical (3.5 min,
    /// 4.3 max) at ±2 g (Rev. 0, Table 1 page 3), kept in every range by
    /// FULL_RES (page 17, "FULL_RES Bit", which rounds it to "4 mg/LSB"; page
    /// 21 uses 3.9 mg/LSB at ±16 g full resolution).
    pub const G_PER_LSB: f64 = 0.0039;
    /// Output resolution in full-resolution mode for ±2, ±4, ±8 and ±16 g:
    /// 10, 11, 12, 13 bits (Rev. 0, Table 1 page 3). A reading saturates at
    /// `±2^(bits-1)` LSB (the simulator's clamp; Rev. 0 page 17 says data of
    /// every range but ±16 g "must be clipped to avoid rollover" and does not
    /// say what the chip outputs beyond full scale).
    pub const FULL_RES_BITS: [u8; 4] = [10, 11, 12, 13];
    /// BW_RATE rate codes for 800, 1600 and 3200 Hz output data rate:
    /// 0b1101, 0b1110, 0b1111, bandwidth half the rate (400, 800, 1600 Hz)
    /// (Rev. 0, Table 6 page 6; Table 1 note 3 page 3). LOW_POWER (bit 4) off.
    pub const RATE_CODES: [(u16, u8); 3] = [(800, 0x0D), (1600, 0x0E), (3200, 0x0F)];
    /// Register BW_RATE (Rev. 0, Table 16 page 14).
    pub const REG_BW_RATE: u8 = 0x2C;
    /// Register POWER_CTL; bit 3 `Measure` (Rev. 0, Table 16 page 14, page 16).
    pub const REG_POWER_CTL: u8 = 0x2D;
    /// Register INT_SOURCE; bit 0 `Overrun`: in FIFO, stream and trigger mode
    /// set "when FIFO is filled", cleared when FIFO contents are read (Rev. 0,
    /// "Overrun" page 12; "Register 0x30" page 17). So a full FIFO is the
    /// overflow a driver can see.
    pub const REG_INT_SOURCE: u8 = 0x30;
    /// Register DATA_FORMAT: bit 3 `FULL_RES`, bit 2 `Justify` (0 = right
    /// justified, sign extended), bits 1:0 range 0..3 = ±2, ±4, ±8, ±16 g
    /// (Rev. 0, Table 16 page 14; page 17, Table 18).
    pub const REG_DATA_FORMAT: u8 = 0x31;
    /// First data register DATAX0; DATAX0..DATAZ1 are 0x32..0x37, X, Y, Z,
    /// each two's complement with the least significant byte first; read all
    /// six in one multiple-byte read, which pops one FIFO entry (Rev. 0, Table
    /// 16 page 14; page 18; "Retrieving Data from FIFO" page 13).
    pub const REG_DATAX0: u8 = 0x32;
    /// Register FIFO_CTL: bits 7:6 mode, 0b10 = stream (Rev. 0, Table 16 page
    /// 14; Table 19 page 18).
    pub const REG_FIFO_CTL: u8 = 0x38;
    /// Register FIFO_STATUS: bits 5:0 entries in the FIFO (Rev. 0, Table 16
    /// page 14; page 18).
    pub const REG_FIFO_STATUS: u8 = 0x39;
}

/// ST LIS2DW12 facts the wire, the simulator and the host client rely on.
///
/// From the ST LIS2DW12 datasheet **DS11811 Rev 9** (September 2024, 65
/// pages; `~/proj/kiseki-docs/lis2dw12_datasheet_rev9.pdf`), page given on
/// each item. The driver's register values are in
/// `kiseki_fw_support::lis2dw12`. The device is run in high-performance
/// mode (14-bit), the only mode with 800 and 1600 Hz (Table 10 p. 14).
pub mod lis2dw12 {
    /// Value of register WHO_AM_I (0x0F): 0x44 (section 8.3 p. 35, Table 21
    /// p. 33).
    pub const WHO_AM_I: u8 = 0x44;
    /// FIFO slots of X, Y, Z data (section 5.3 p. 23): FIFO_SAMPLES counts
    /// 0 to 32 unread (section 8.19 p. 45). Nothing beyond the FIFO is
    /// readable at once.
    pub const FIFO_DEPTH: u8 = 32;
    /// Sensitivity in high-performance mode at ±2, ±4, ±8 and ±16 g, g per
    /// digit of the 14-bit result: 0.244, 0.488, 0.976, 1.952 mg/digit
    /// (Table 3 p. 6). The output registers hold the 14-bit result left
    /// justified in a 16-bit two's complement word (OUT_X_L bits 1:0 read 0,
    /// sections 8.12 to 8.17 pp. 43-44), so one LSB of the 16-bit word as
    /// the wire carries it is a quarter of these ([`g_per_lsb`]).
    pub const SENSITIVITY_G: [f64; 4] = [0.000244, 0.000488, 0.000976, 0.001952];
    /// Bits of the result in high-performance mode (Table 10 p. 14).
    pub const BITS: u8 = 14;
    /// The output data rates this driver uses, Hz: 800 and 1600 (ODR codes
    /// 0b1000 and 0b1001 in CTRL1 in high-performance mode, Table 29 p. 36).
    /// The chip's highest rate is 1600 Hz; it has no 3200 Hz.
    pub const RATES: [u16; 2] = [800, 1600];

    /// g per LSB of the raw 16-bit word at range index `range` (0..=3 for
    /// ±2, ±4, ±8, ±16 g): [`SENSITIVITY_G`] / 4.
    pub const fn g_per_lsb(range: usize) -> f64 {
        let s = match range {
            0 => SENSITIVITY_G[0],
            1 => SENSITIVITY_G[1],
            2 => SENSITIVITY_G[2],
            _ => SENSITIVITY_G[3],
        };
        s / 4.0
    }
}

/// Accelerometer chip ([`AccelConfig::kind`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccelKind {
    /// Analog Devices ADXL345 on SPI.
    Adxl345,
    /// ST LIS2DW12 on SPI (800 and 1600 Hz only).
    Lis2dw12,
}

impl AccelKind {
    /// Every kind built.
    pub const ALL: [AccelKind; 2] = [AccelKind::Adxl345, AccelKind::Lis2dw12];

    /// The kind a board file names in `accelerometer ... kind="..."`:
    /// `adxl345`, `lis2dw12`.
    pub const fn board_kind(self) -> &'static str {
        match self {
            AccelKind::Adxl345 => "adxl345",
            AccelKind::Lis2dw12 => "lis2dw12",
        }
    }

    /// The kind of a board file's `kind="..."`, `None` for a chip not built.
    pub fn from_board_kind(s: &str) -> Option<AccelKind> {
        Self::ALL.into_iter().find(|k| k.board_kind() == s)
    }

    /// The chip's id register value ([`AccelChipId::devid`]).
    pub const fn chip_id(self) -> u8 {
        match self {
            AccelKind::Adxl345 => adxl345::DEVID,
            AccelKind::Lis2dw12 => lis2dw12::WHO_AM_I,
        }
    }

    /// The chip's name for messages.
    pub const fn name(self) -> &'static str {
        match self {
            AccelKind::Adxl345 => "ADXL345",
            AccelKind::Lis2dw12 => "LIS2DW12",
        }
    }

    /// The chip has output data rate `rate`.
    pub const fn has_rate(self, rate: AccelRate) -> bool {
        match self {
            AccelKind::Adxl345 => true,
            AccelKind::Lis2dw12 => !matches!(rate, AccelRate::Hz3200),
        }
    }

    /// FIFO entries the chip holds.
    pub const fn fifo_depth(self) -> u8 {
        match self {
            AccelKind::Adxl345 => adxl345::FIFO_DEPTH,
            AccelKind::Lis2dw12 => lis2dw12::FIFO_DEPTH,
        }
    }

    /// g per LSB of a raw sample ([`AccelBatch::sample`]) at `range`, in
    /// the mode the driver sets: the ADXL345 in full resolution (one scale
    /// for every range, [`adxl345::G_PER_LSB`]); the LIS2DW12 in
    /// high-performance mode ([`lis2dw12::g_per_lsb`]).
    pub const fn g_per_lsb(self, range: AccelRange) -> f64 {
        match self {
            AccelKind::Adxl345 => adxl345::G_PER_LSB,
            AccelKind::Lis2dw12 => lis2dw12::g_per_lsb(range.index()),
        }
    }
}

/// Timing of the device's accelerometer task (`kiseki_fw_support::accel_task`),
/// shared with the host, which waits it out (K-553: the eddy probe hold on a
/// device whose DMA channels the two sensors share).
pub mod accel_timing {
    use super::AccelRate;

    /// Nominal samples between two polls: a quarter of the FIFO, so a poll
    /// may be 24 sample periods late before the FIFO is full
    ///.
    pub const POLL_SAMPLES: u32 = 8;

    /// The poll period at `rate`, µs: [`POLL_SAMPLES`] nominal sample
    /// periods (5 ms at 1600 Hz), as the simulator's task polls.
    pub const fn poll_us(rate: AccelRate) -> u32 {
        match rate {
            AccelRate::Hz800 => POLL_SAMPLES * 1_250,
            AccelRate::Hz1600 => POLL_SAMPLES * 625,
            // 312.5 µs a sample: 2 500 µs exactly.
            AccelRate::Hz3200 => POLL_SAMPLES * 625 / 2,
        }
    }

    /// Bound on the time from a stream stop (fw-core ends the stream) to
    /// the task giving the bus back, µs, on a working bus: the stop is seen
    /// at the task's next poll time (at most one poll period at the
    /// slowest rate after the poll in progress), then the standby write.
    /// The poll in progress and the standby write take well under the
    /// 2 ms added (each SPI transaction is under 1 ms, a poll reads a few
    /// entries of 7 bytes at 4 MHz). Checked by the task's tests
    /// (`shared_dma_the_bus_is_released_within_the_bound_after_a_stop`).
    pub const RELEASE_LAG_US: u32 = poll_us(AccelRate::Hz800) + 2_000;
}

/// Output data rate ([`AccelConfig::rate`]): the chip's own oscillator sets
/// the real rate; the host fits it from the batches' ticks.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccelRate {
    /// 800 Hz nominal.
    Hz800,
    /// 1600 Hz nominal (the default, user decision 4).
    Hz1600,
    /// 3200 Hz nominal.
    Hz3200,
}

impl AccelRate {
    /// Nominal samples per second.
    pub const fn hz(self) -> u16 {
        match self {
            AccelRate::Hz800 => 800,
            AccelRate::Hz1600 => 1600,
            AccelRate::Hz3200 => 3200,
        }
    }
}

/// Measurement range ([`AccelConfig::range`]). The scale per LSB is the
/// chip's ([`AccelKind::g_per_lsb`]): the ADXL345 in full-resolution mode
/// has one scale for every range (the range only sets where readings
/// saturate), the LIS2DW12's scale grows with the range.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccelRange {
    /// ±2 g.
    G2,
    /// ±4 g.
    G4,
    /// ±8 g.
    G8,
    /// ±16 g.
    G16,
}

impl AccelRange {
    /// 0, 1, 2, 3 for ±2, ±4, ±8, ±16 g.
    pub const fn index(self) -> usize {
        match self {
            AccelRange::G2 => 0,
            AccelRange::G4 => 1,
            AccelRange::G8 => 2,
            AccelRange::G16 => 3,
        }
    }

    /// Full scale, g.
    pub const fn g(self) -> u8 {
        match self {
            AccelRange::G2 => 2,
            AccelRange::G4 => 4,
            AccelRange::G8 => 8,
            AccelRange::G16 => 16,
        }
    }
}

/// Request of [`AccelConfigEp`]: (re)configure accelerometer `accel`. Board
/// code runs it on the bus outside the device lock (check the chip id, set
/// rate and range, FIFO stream mode, measure) and the reply follows. Refused
/// while the accelerometer streams. RAM only.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelConfig {
    /// Accelerometer index on the device.
    pub accel: u8,
    /// Chip.
    pub kind: AccelKind,
    /// Output data rate.
    pub rate: AccelRate,
    /// Range.
    pub range: AccelRange,
}

/// Chip id read at configuration.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelChipId {
    /// The id register as read ([`AccelKind::chip_id`]: DEVID of an
    /// ADXL345, WHO_AM_I of a LIS2DW12).
    pub devid: u8,
}

/// Why an accelerometer request failed.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccelError {
    /// No such accelerometer (this image has none, or the index is out of
    /// range), or none with the asked rate (a LIS2DW12 asked for 3200 Hz,
    /// [`AccelKind::has_rate`]).
    NoSuchAccel,
    /// A configuration is already in progress.
    Busy,
    /// The chip did not answer (all-ones or all-zeros id: missing, unpowered, wiring).
    NoChip,
    /// The id read back is not the configured kind's (the value read), or
    /// the image reads another chip than the configured kind.
    WrongChip(u8),
    /// Bus error or timeout.
    Bus,
    /// Not configured (no successful [`AccelConfigEp`] since boot).
    NotConfigured,
    /// The accelerometer streams: stop it first (also the answer to a second
    /// stream start).
    Streaming,
    /// The device is locked out ([`FaultCode::TickOverrun`] or a boot check):
    /// nothing is configured or started until reset.
    Faulted,
    /// The rate needs more than [`ACCEL_CAN_SHARE_PCT`] of the device's CAN
    /// bus ([`accel_rate_fits`]): refused at configuration, whoever asks.
    BusShare,
    /// A stream start without a duration ([`AccelStream::seconds`] 0): a
    /// stream always has a time limit.
    NoDuration,
    /// A trigger is armed on the device (homing or probing): a stream
    /// would delay its `Triggered` and `TriggerAlive` messages on the link,
    /// so it is not started (and arming stops a running one,
    /// [`AccelStatus::TriggerArmed`]).
    TriggerArmed,
    /// The accelerometer shares its bus's DMA channels with the device's
    /// eddy probe (the Sovol Zero toolhead's STM32F103), and the eddy probe
    /// holds them (a configuration, a stream or an armed eddy trigger):
    /// refused until it stops ([`EddyProbeError::AccelActive`] the other
    /// way; K-553).
    EddyProbeActive,
}

/// Response of [`AccelConfigEp`].
pub type AccelConfigResult = Result<AccelChipId, AccelError>;

/// Request of [`AccelStreamEp`]: start (`on`) or stop streaming accelerometer
/// `accel` in [`AccelBatch`]es. Boots off; the device stops it by itself on
/// halt, fault clear, a latched fault, host link loss, host-loss timeout, a
/// bus error, a trigger armed on the device and the stream's time limit.
/// The device sends nothing of
/// a new stream before its reply.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelStream {
    /// Accelerometer index.
    pub accel: u8,
    /// Start (`true`) or stop.
    pub on: bool,
    /// Start: the stream's duration, seconds, clamped by the device to
    /// [`ACCEL_STREAM_MAX_S`]; when it expires the device ends the stream
    /// ([`AccelStatus::TimeLimit`]). 0 is refused ([`AccelError::NoDuration`]).
    /// Ignored by a stop.
    pub seconds: u16,
    /// Start: the stream's id, chosen by the host (a new one at every
    /// start); the device puts it in every [`AccelBatch`] of the stream, so
    /// the host tells a new stream from a continuation whatever the index
    /// (delta review D4). Ignored by a stop.
    pub stream: u8,
}

/// Response of [`AccelStreamEp`]. Stopping a stream that does not run is `Ok`.
pub type AccelStreamResult = Result<(), AccelError>;

/// State of an accelerometer stream reported in every [`AccelBatch`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccelStatus {
    /// Running.
    Ok,
    /// A bus error: this is the stream's last batch (the device stopped it).
    Bus,
    /// The chip's FIFO overflowed since the previous batch: samples were lost
    /// in the chip, before any index was given (their count is unknown).
    Overflow,
    /// The chip no longer answers as configured: the stream's last batch.
    NotConfigured,
    /// The stream's time limit expired ([`AccelStream::seconds`]): the
    /// device ended it, the stream's last batch (not a fault).
    TimeLimit,
    /// A trigger was armed on the device: it ended the stream (the batches
    /// not yet sent are dropped, so nothing of the stream queues ahead of
    /// the trigger's messages), the stream's last batch.
    TriggerArmed,
}

impl AccelStatus {
    /// The stream ended with this batch.
    pub const fn terminal(self) -> bool {
        matches!(
            self,
            AccelStatus::Bus
                | AccelStatus::NotConfigured
                | AccelStatus::TimeLimit
                | AccelStatus::TriggerArmed
        )
    }
}

/// Accelerometer samples (device -> host, [`AccelTopic`]).
///
/// Timing (review F18): `tick` is the device tick at which the read of the
/// batch's last sample started and `left` the FIFO entries still in the chip
/// after that read; a read that emptied the FIFO (`left == 0`) read the newest
/// sample, under one sample period plus the read time after it was taken.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccelBatch {
    /// Accelerometer index.
    pub accel: u8,
    /// The stream's id ([`AccelStream::stream`] of its start).
    pub stream: u8,
    /// Index of the first sample since the stream started (wrapping): a gap
    /// between batches is samples dropped on the device (`dropped`) or batches
    /// lost on the link.
    pub first: u16,
    /// Samples the device dropped (no batch buffer free) since the previous
    /// batch, saturating; they are counted in the indices.
    pub dropped: u8,
    /// FIFO entries left after the read of the last sample (0..=32).
    pub left: u8,
    /// Stream state.
    pub status: AccelStatus,
    /// Device tick at the start of the read of the last sample: a
    /// little-endian `u32` in four raw bytes ([`AccelBatch::read_tick`];
    /// postcard would write a tick as a varint of up to 5 bytes, and the
    /// fixed width keeps the batch within [`MIN_LINK_MESSAGE`] with
    /// `stream`).
    pub tick: [u8; 4],
    /// Valid samples in `data` (0..=8; 0 only in a terminal batch).
    pub count: u8,
    /// Samples, oldest first: X, Y, Z little-endian `i16` each, raw as the chip
    /// gives them (raw bytes, 48 on the wire: postcard would write `i16`s as up
    /// to 3-byte varints).
    pub data: [[u8; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN],
}

impl AccelBatch {
    /// [`AccelBatch::tick`] as a device tick.
    pub const fn read_tick(&self) -> Tick {
        u32::from_le_bytes(self.tick)
    }

    /// Sample `i` (< `count`) as X, Y, Z raw counts.
    pub fn sample(&self, i: usize) -> Option<[i16; 3]> {
        if i >= usize::from(self.count).min(ACCEL_BATCH_LEN) {
            return None;
        }
        let b = self.data.get(i)?;
        Some([
            i16::from_le_bytes([b[0], b[1]]),
            i16::from_le_bytes([b[2], b[3]]),
            i16::from_le_bytes([b[4], b[5]]),
        ])
    }
}

// ---------------------------------------------------------------- thermal

/// Most ADC channels a [`ThermalReport`] carries.
pub const MAX_WIRE_ADC: usize = 4;
/// Most heaters a device can have ([`ThermalReport::duty`]).
pub const MAX_WIRE_HEATERS: usize = 4;
/// Raw value of an ADC channel without a valid conversion in a report
/// period ([`ThermalReport::raw`]); never a valid sum.
pub const RAW_INVALID: u16 = u16::MAX;
/// Longest device runaway window (`RunawayRule::window_ms`), ms (device
/// cap, also checked at config load). PROPOSED.
pub const MAX_RUNAWAY_WINDOW_MS: u32 = 120_000;
/// Longest stuck-reading rule (`HeaterConfig::stuck_reports`): 10 min of
/// 250 ms reports; it may not be off (device cap, checked at config load).
pub const MAX_STUCK_REPORTS: u16 = 2_400;
/// Largest jump limit as a fraction of full scale: `max_jump <= full / 4`.
pub const MAX_JUMP_DIVISOR: u32 = 4;

/// Longest a heater command may hold: a `until` further out is cut to
/// now + this (device-enforced). PROPOSED.
pub const HEATER_MAX_HOLD_MS: u32 = 3_000;

/// Reply to [`ThermalInfoEp`]: the device's thermal resources.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThermalInfo {
    /// Channels of the thermal report (docs/thermal.md): the board's
    /// `thermistor`s in order; with RTD converters the ones the config uses,
    /// then the converters.
    pub adc_channels: u8,
    /// ADC resolution in bits (one conversion: 0..2^bits - 1).
    pub adc_bits: u8,
    /// Conversions summed per channel per report: a raw value is the sum
    /// of this many conversions (`<= 65535 / (2^bits - 1)`).
    pub oversample: u8,
    /// Heaters (board `heater`s in order).
    pub heaters: u8,
    /// PWM outputs (board `pwm-output`s in order).
    pub pwm_outputs: u8,
    /// Device ticks between two [`ThermalReport`]s.
    pub report_ticks: u32,
    /// Bit `i`: heater `i` is configured ([`HeaterConfigEp`]).
    pub configured: u8,
    /// A hardware watchdog runs (heaters are refused without one ...).
    pub watchdog: bool,
    /// ... unless the image was built with the user override
    /// `heat-without-watchdog` (then this is `true`).
    pub heat_without_watchdog: bool,
}

/// Device-side heating runaway rule ([`HeaterConfig::runaway`]): while the
/// applied duty is at least `min_duty`, the reading must move at least
/// `min_rise` raw units in the heating direction within every `window_ms`,
/// else [`FaultCode::HeatingStalled`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunawayRule {
    /// Duty (0..=65535) at or above which the window runs.
    #[serde(deserialize_with = "de_small")]
    pub min_duty: u16,
    /// Window, ms (1 000..=600 000).
    #[serde(deserialize_with = "de_small")]
    pub window_ms: u32,
    /// Required movement, raw units (>= 1).
    #[serde(deserialize_with = "de_small")]
    pub min_rise: u16,
}

/// Bind a heater to its sensor channel with limits in raw ADC units
/// ([`HeaterConfigEp`]). The host computes every number from its sensor
/// model, so the device needs no temperature maths. Until a heater is
/// configured every command for it is refused. While the heater is
/// active (duty > 0) a new configuration is accepted only if no limit is
/// weaker (same channel and direction; hot limit not hotter; range not
/// wider; `max_duty` not higher; jump, stuck and runaway rules not
/// looser).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaterConfig {
    /// Heater index.
    pub heater: u8,
    /// ADC channel of its sensor.
    pub channel: u8,
    /// Raw values grow with temperature (PT1000 on a pull-up); `false`
    /// for an NTC.
    pub rising: bool,
    /// Below: [`FaultCode::SensorRange`].
    #[serde(deserialize_with = "de_small")]
    pub raw_min: u16,
    /// Above: [`FaultCode::SensorRange`].
    #[serde(deserialize_with = "de_small")]
    pub raw_max: u16,
    /// At or hot-ward of it: [`FaultCode::OverTemp`]. Strictly inside
    /// `raw_min..raw_max`.
    #[serde(deserialize_with = "de_small")]
    pub raw_hot: u16,
    /// Largest duty accepted (0..=65535); higher commands are cut.
    #[serde(deserialize_with = "de_small")]
    pub max_duty: u16,
    /// Time-proportioning period, ms (10..=10 000).
    #[serde(deserialize_with = "de_small")]
    pub pwm_period_ms: u16,
    /// Largest change between two reports, raw units (>= 1).
    #[serde(deserialize_with = "de_small")]
    pub max_jump: u16,
    /// Reports with a bit-identical reading while on before
    /// [`FaultCode::SensorStuck`]; 0 = rule off.
    #[serde(deserialize_with = "de_small")]
    pub stuck_reports: u16,
    /// Heating runaway rule.
    pub runaway: RunawayRule,
}

/// Why a heater or PWM output request was refused.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalError {
    /// No such heater or PWM output.
    NoSuchOutput,
    /// No such ADC channel.
    NoSuchChannel,
    /// Inconsistent or out-of-range limits.
    BadLimits,
    /// The heater is on and the new configuration would loosen a limit:
    /// turn it off first (an off heater takes any valid configuration).
    WouldWeaken,
    /// The device runs no hardware watchdog: it refuses to heat (a dead
    /// motion interrupt could leave a heater pin on). PWM outputs work.
    NoWatchdog,
    /// A fault is latched: clear it, then configure (this re-arms).
    Faulted,
    /// Bench measurement image (`SystemInfo::bench`): no heater or PWM output
    /// is configured or commanded.
    Bench,
}

/// Response of [`HeaterConfigEp`] and [`PwmConfigEp`].
pub type ThermalResult = Result<(), ThermalError>;

/// Heater command (host -> device topic [`HeaterSetTopic`], no reply):
/// apply `duty` until device tick `until`, then 0. `until` is cut to now +
/// [`HEATER_MAX_HOLD_MS`]. Ignored (counted) for an unconfigured heater or
/// while a fault is latched; the effect is visible in [`ThermalReport`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaterSet {
    /// Heater index.
    pub heater: u8,
    /// Duty 0..=65535 (cut to `max_duty`).
    pub duty: u16,
    /// Deadline (device tick).
    pub until: Tick,
}

/// PWM output command (host -> device topic [`PwmSetTopic`]). PWM
/// outputs are not safety-gated and have no deadline.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PwmSet {
    /// PWM output index (board `pwm-output` order).
    pub output: u8,
    /// Duty 0..=65535.
    pub duty: u16,
}

/// Device-side heater-linked fan ([`PwmConfig::link`]): the fan runs at
/// least at `duty`, whatever the host commands, while ADC channel `channel`
/// reads at or hot-ward of `raw_on` (a higher commanded duty still wins), and
/// while the channel has no reading or one outside the raw limits of a heater
/// configured on it (a failed sensor).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanLink {
    /// ADC channel.
    pub channel: u8,
    /// Raw values grow with temperature.
    pub rising: bool,
    /// Threshold, raw units.
    pub raw_on: u16,
    /// Duty held while hot, 0..=65535 (the host has applied the fan's
    /// `max-power` and `on-duty`).
    pub duty: u16,
}

/// Configure a PWM output: its duty cap and its device-side heater link,
/// the fan backstop (`None`: no link).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PwmConfig {
    /// PWM output index (board `pwm-output` order).
    pub output: u8,
    /// Largest duty the output is ever driven at, 0..=65535 (the fan's or
    /// LED's `max-power`): every [`PwmSet`] and the link's duty are
    /// clamped to it. An output never configured has no cap.
    #[serde(deserialize_with = "de_small")]
    pub max_duty: u16,
    /// Link. Refused ([`ThermalError::BadLimits`]) when it would hold the
    /// output at duty 0 (`duty` 0, or `max_duty` 0).
    pub link: Option<FanLink>,
}

// ------------------------------------------------- addressable LEDs

/// Colour bytes carried by one [`LedWrite`].
pub const LED_CHUNK_BYTES: usize = 32;

/// Reply to [`LedInfoEp`]: the device's addressable LED chains
/// (WS2812/SK6812 type, board `neopixel` with a timer function).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedInfo {
    /// Chains this image drives (0: none; requests are refused).
    pub chains: u8,
    /// Longest frame per chain in bytes (3 per RGB LED, 4 per RGBW LED):
    /// the device's frame buffer, a build-time size.
    pub max_bytes: u16,
    /// Frames latched since boot ([`LedWrite::show`]), wrapping.
    pub frames: u16,
    /// [`LedWrite`]s refused since boot (no such chain, out of range),
    /// wrapping.
    pub refused: u16,
}

/// Write colour bytes into a chain's staging buffer and optionally latch
/// a frame (host -> device topic [`LedWriteTopic`], no reply; a refused
/// write is counted in [`LedInfo::refused`]).
///
/// The bytes are in the order the LEDs take them on their data line (the
/// host applies colour order and brightness): `data[..len]` goes to
/// staging bytes `offset..offset + len`. With `show = Some(n)` the first
/// `n` staging bytes are then latched as one frame and clocked out to the
/// chain; a frame latched while another is on the wire replaces any frame
/// still waiting (latest wins) and never changes the one being sent. The
/// staging buffer keeps its content, so a later update may send only the
/// bytes that changed. A write that is out of range changes nothing and
/// latches nothing.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedWrite {
    /// Chain index.
    pub chain: u8,
    /// First staging byte written.
    pub offset: u16,
    /// Bytes of `data` used (0..=[`LED_CHUNK_BYTES`]).
    pub len: u8,
    /// Colour bytes.
    pub data: [u8; LED_CHUNK_BYTES],
    /// Latch the first `n` staging bytes as a frame (1..=`max_bytes`).
    pub show: Option<u16>,
}

/// Thermal report (device -> host topic [`ThermalTopic`]), every
/// `ThermalInfo::report_ticks`: raw readings, never temperatures.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThermalReport {
    /// Device tick of the last conversion in the sums.
    pub tick: Tick,
    /// Per ADC channel: sum of `oversample` conversions, or
    /// [`RAW_INVALID`]; channels beyond `adc_channels` are 0.
    pub raw: [u16; MAX_WIRE_ADC],
    /// Per heater: the duty applied now (after limits; 0 when off,
    /// expired, faulted or unconfigured).
    pub duty: [u16; MAX_WIRE_HEATERS],
    /// Bit `i`: PWM output `i` is forced on by its fan link.
    pub outputs_forced: u8,
    /// Bit `i`: heater `i` is armed (configured, no disarming event since).
    pub armed: u8,
}

// ---------------------------------------------------------------- faults

/// Where a fault originated.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultSource {
    /// Firmware / system level.
    System,
    /// Protocol handling.
    Protocol,
    /// A motor channel.
    Motor(u8),
    /// An output pin.
    Pin(u8),
    /// A sensor.
    Sensor(u8),
    /// A stop group (group id).
    Group(u8),
    /// A heater (heater index, `kiseki/heater/cfg`); thermal faults.
    Heater(u8),
    /// An eddy-current probe (eddy probe index, `kiseki/eddy probe/cfg`).
    EddyProbe(u8),
    /// A load cell (load cell index, `kiseki/load-cell/cfg`).
    LoadCell(u8),
}

/// What happened.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultCode {
    /// Queue ran empty while the motor was moving.
    QueueUnderrun,
    /// Segment sequence gap.
    SequenceGap,
    /// A scheduled action was executed late.
    Late,
    /// An undecodable or unknown message was received.
    BadMessage,
    /// Outgoing message could not be sent (queue full); some data lost.
    TxOverflow,
    /// An armed stop group that spans devices missed its keepalive for the
    /// configured timeout; the group's motors were stopped. `detail` =
    /// `seq` of the group.
    KeepaliveLost,
    /// The host went away. Severity `StopMotion`, `detail` 0: the link
    /// reported a disconnect (USB port closed, DTR dropped) while motion
    /// ran; motion stopped, drivers stay enabled. Severity `Shutdown`,
    /// `detail` = timeout in ms: no message from the host for the
    /// [`HostTimeout`]; motion stopped and every driver was released.
    HostLost,
    /// The heater's bound sensor read at or beyond its hot limit
    /// (`HeaterConfig::raw_hot`, the max temperature). `detail` = raw value.
    /// Severity `StopMotion`; heaters off, power cut-off hook called.
    OverTemp,
    /// The bound sensor read outside its plausible range (open or shorted
    /// sensor, broken wire). `detail` = raw value, bit 31 set if above
    /// `raw_max` (else below `raw_min`).
    SensorRange,
    /// The bound sensor's reading changed by more than `max_jump` between
    /// two reports (loose contact). `detail` = `previous << 16 | new`.
    SensorJump,
    /// The bound sensor's reading stayed bit-identical for `stuck_reports`
    /// reports while the heater was on. `detail` = raw value.
    SensorStuck,
    /// Heating runaway: the heater ran at or above the rule's duty for the
    /// rule's window without the reading moving `min_rise` in the heating
    /// direction (sensor off the block, heater disconnected). `detail` =
    /// raw value.
    HeatingStalled,
    /// No ADC conversion for the bound channel in two consecutive reports.
    SensorStale,
    /// A heater's command deadline passed without a fresh command: the
    /// output went to 0. Severity `Warning` (not latched). `detail` = 0.
    HeaterDeadline,
    /// Board code saw the thread-mode supervisor stall (no executor):
    /// every heater off, `StopMotion`.
    SupervisorLost,
    /// The supervisor saw the motion interrupt stall (it forced every
    /// heater, PWM output and driver pin safe): every heater off and disarmed,
    /// `StopMotion`.
    MotionStalled,
    /// The eddy probe of an armed [`TriggerCondition::EddyProbe`] reported an error:
    /// the group stopped, `StopMotion`. `detail` = the reading
    /// ([`EddyProbeReading::code`]).
    EddyProbeError,
    /// The eddy probe of an armed [`TriggerCondition::EddyProbe`] delivered no fresh
    /// sample within its `stale_ticks`: the group stopped, `StopMotion`.
    /// `detail` = age of the latest sample in device ticks.
    EddyProbeStale,
    /// The firmware's motion interrupt overran its budget (8 ticks in a
    /// row at 7/8 of the period or more, or 7/8 of a 64-tick window), which
    /// would starve the link and the supervisor:
    /// `System`, `Shutdown`, `detail` = the last tick's cost in device
    /// ticks. Everything was made safe and the interrupt stopped running
    /// the device; the fault replaces any latched one (that one was
    /// reported when it was raised) and cannot be cleared (`ClearFault`
    /// answers `None`) until the device is reset. Configuration requests
    /// answer `Faulted`. Identify, describe, clock and
    /// `kiseki/bootloader/enter` still work. The device sends this fault
    /// with its next reply (nothing else runs to send it).
    TickOverrun,
    /// The interrupt priorities read back from the registers differ from
    /// the firmware's scheme (motion tick at the top, every peripheral
    /// interrupt below it; checked at boot and once after the link is up):
    /// `System`, `Shutdown`, `detail` = `0x8000_0000` if the motion tick
    /// is not at its level, plus the number of the first peripheral line
    /// at the wrong level + 1 in the low 16 bits (0: none). Latched like
    /// [`FaultCode::TickOverrun`] (until reset; motion, enables, heating
    /// and configuration refused), and the link stays up so the device
    /// can be identified and sent to its bootloader.
    InterruptPriority,
    /// A firmware check at boot failed (clocks, the device tick's timer
    /// clock, a supply; [`boot_check`] has the `detail` layout and the
    /// causes): `System`, `Shutdown`, latched like
    /// [`FaultCode::InterruptPriority`], link up.
    BootCheck,
    /// A motor's position at a segment start is not the position the
    /// segment was validated at when it was queued (a defensive check; no
    /// known path leads here): `Motor(i)`, `StopMotion`, `detail` the
    /// segment's sequence number. The segment is not loaded.
    PositionMismatch,
    /// A firmware self-check found an internal error (a bug or a HAL
    /// change, never an input): `System`, `Shutdown`, `detail` = cause in
    /// bits 31..16 ([`INTERNAL_TICK_REFUSED`], [`INTERNAL_STEPS_LOST`],
    /// [`INTERNAL_WATCHDOG_SCOPE`]), a cause value in 15..0. Latched like
    /// [`FaultCode::InterruptPriority`] (until reset; motion, enables,
    /// heating and configuration refused), link up.
    InternalError,
    /// DMA step playback (`step-output "precise-dma"`): the dead-man gate
    /// closed (no motion tick retriggered it for its gate time) while
    /// motion was in flight (a motor streaming, or steps placed and not
    /// played). Playback stopped; the placed steps not played were
    /// dropped. `System`, `Shutdown`, `detail` = steps dropped (exact,
    /// usually 0: the placed steps have normally played by the time the
    /// gate closes). Latched like [`FaultCode::InternalError`].
    StepGateClosed,
    /// DMA step playback: a playback stream was found out of step with
    /// the pacing timer (stopped by a transfer error, or desynchronised).
    /// Playback stopped; the steps not played were dropped. `System`,
    /// `Shutdown`, `detail` = the stream's GPIO port in bits 31..24
    /// (A = 0), steps dropped in 23..0 (saturated). Latched like
    /// [`FaultCode::InternalError`].
    StepStreamStopped,
    /// DMA step playback: steps handed to the step output could not be
    /// placed in the playback rings (beyond the rings' horizon, or a
    /// sample above what one entry carries), so the pins would no longer
    /// carry the evaluator's count. `System`, `Shutdown`, `detail` = steps
    /// not placed (saturating). Latched like [`FaultCode::InternalError`].
    StepRingOverflow,
    /// The load cell of an armed [`TriggerCondition::LoadCell`] gave no
    /// usable reading: the group stopped, `StopMotion`. `detail` =
    /// [`LoadCellFailure::code`].
    LoadCellError,
    /// The load cell of an armed [`TriggerCondition::LoadCell`] delivered no
    /// fresh sample within its `stale_ticks`: the group stopped,
    /// `StopMotion`. `detail` = age of the latest sample in device ticks.
    LoadCellStale,
    /// The filtered force of an armed [`TriggerCondition::LoadCell`]
    /// reached its `limit` (either direction): the group stopped,
    /// `StopMotion`. `detail` = `|filtered - tare|` in counts.
    LoadCellForceLimit,
    /// An emergency stop button is pressed ([`InputConfig::stop`]): `System`,
    /// `StopMotion`, `detail` = the pressed inputs (bit `i` = input `i`).
    /// Raised again after a `ClearFault` while the button is still held.
    StopInput,
}

/// [`FaultCode::InternalError`] cause (bits 31..16 of `detail`): a motion
/// tick was refused access to the motion state because another access was
/// in progress (`IrqCell`, a second user); that tick's work was skipped,
/// so steps may be lost. Low 16 bits: refusals counted so far.
pub const INTERNAL_TICK_REFUSED: u32 = 1 << 16;

/// [`FaultCode::InternalError`] cause: the timed step output could not
/// place steps it was handed (its event ring was full because the event
/// interrupt fell `R - 1` frames behind, or a frame's burst tail
/// overflowed), so the pins would no longer carry the evaluator's count.
/// Low 16 bits: steps lost (saturated). Not a format change (a `detail`
/// value).
pub const INTERNAL_STEPS_LOST: u32 = 2 << 16;

/// [`FaultCode::InternalError`] cause, a boot lock-out (RP2040): the
/// watchdog was armed but a watchdog reset would not reset the pins (PSM
/// WDSEL without RESETS), so a hang could leave them driven. Low 16 bits:
/// WDSEL bits 0..15 as read back (bit 16, PROC1, does not bear on the
/// pins and is dropped). Not a format change (a `detail` value).
pub const INTERNAL_WATCHDOG_SCOPE: u32 = 3 << 16;

/// [`FaultCode::InternalError`] detail: a bench image's lock-out raised on
/// the host's request during motion (`ks-device halt-test
/// --during-motion` on a precise-pio bench image), to test the exact halt
/// by a fault. Never raised by a printer's image. Low 16 bits zero. Not a
/// format change (a `detail` value).
pub const INTERNAL_BENCH_LOCKOUT: u32 = 4 << 16;

/// [`FaultCode::StepStreamStopped`] `detail`: the stream's GPIO port
/// (A = 0) and the steps dropped (saturated to 24 bits).
pub const fn step_stream_detail(port: u8, dropped: u32) -> u32 {
    (port as u32) << 24
        | if dropped > 0xFF_FFFF {
            0xFF_FFFF
        } else {
            dropped
        }
}

/// Fault severity, ordered from mildest.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Informational; nothing stopped.
    Warning,
    /// Host should pause the job.
    Pause,
    /// Device stopped all motion and latched the fault; ClearFault required.
    StopMotion,
    /// Device shut down outputs.
    Shutdown,
}

/// A typed fault report (device -> host topic).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault {
    /// Origin.
    pub source: FaultSource,
    /// Code.
    pub code: FaultCode,
    /// Severity.
    pub severity: Severity,
    /// Device tick when raised.
    pub tick: Tick,
    /// Code-specific detail (e.g. expected/got seq packed as `exp<<16|got`).
    pub detail: u32,
}

// ---------------------------------------------------------------- endpoints

/// Response of [`ScheduleToggleEp`].
pub type ToggleResult = Result<(), PinError>;
/// Response of [`ConfigureSensor`].
pub type SensorResult = Result<(), SensorError>;
/// Response of [`Enqueue`].
pub type EnqueueResult = Result<EnqueueAck, EnqueueError>;
/// Response of [`Position`].
pub type PositionResult = Result<PositionReport, MotorError>;
/// Response of [`GroupJoinEp`].
pub type JoinResult = Result<(), GroupError>;
/// Response of [`TriggerArmEp`].
pub type ArmResult = Result<ArmAck, GroupError>;
/// Response of [`MotorEnableEp`].
pub type EnableResult = Result<EnableAck, EnableError>;
/// Response of [`DriverInfoEp`].
pub type DriverInfoResult = Result<DriverInfo, DriverError>;
/// Response of [`DriverRegEp`]: the value read, or the value written.
pub type DriverRegResult = Result<u32, DriverError>;
/// Response of [`DriverConfiguredEp`].
pub type ConfiguredResult = Result<(), DriverError>;
/// Request of [`PwmConfigEp`].
pub type PwmConfigReq = PwmConfig;

/// A 1-byte message key as sent in the header. Keys are assigned by hand,
/// next to each endpoint/topic declaration below, so they never depend on
/// the path or type schema: an endpoint is never renamed to dodge a key
/// collision, and adding one is a deliberate id assignment. An endpoint's
/// request and response use the same key (they travel in opposite
/// directions). Uniqueness per direction is checked at compile time
/// ([`KEYS_UNIQUE`]). The type schema still feeds [`SCHEMA_HASH`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WireKey(pub u8);

/// Kiseki's per-endpoint key assignment (on top of postcard-rpc's
/// [`Endpoint`], whose 8-byte schema keys only feed the schema hash).
pub trait EndpointId: Endpoint {
    /// Request key (host -> device).
    const REQ_ID: WireKey;
    /// Response key (device -> host); equal to [`Self::REQ_ID`].
    const RESP_ID: WireKey;
}

/// Kiseki's per-topic key assignment.
pub trait TopicId: Topic {
    /// Message key.
    const TOPIC_ID: WireKey;
}

/// One declared endpoint: path, key and postcard-rpc schema keys.
#[derive(Debug, Clone, Copy)]
pub struct EndpointDecl {
    /// Path.
    pub path: &'static str,
    /// Assigned wire key.
    pub id: WireKey,
    /// Schema key of the request type (path + type schema).
    pub req_schema: Key,
    /// Schema key of the response type.
    pub resp_schema: Key,
    /// Whether the request restarts the device's host-loss timer.
    pub liveness: Liveness,
}

/// One declared topic.
#[derive(Debug, Clone, Copy)]
pub struct TopicDecl {
    /// Path.
    pub path: &'static str,
    /// Assigned wire key.
    pub id: WireKey,
    /// Schema key of the message type.
    pub schema: Key,
    /// Whether the message restarts the device's host-loss timer
    /// ([`Liveness::Never`] for device -> host topics).
    pub liveness: Liveness,
}

/// Whether a host -> device message restarts the device's host-loss timer
/// (`docs/protocol.md` "Host liveness"). Every endpoint and host -> device
/// topic declares one in its row of [`ENDPOINTS`] / [`TOPICS_IN`], so none
/// can be added without deciding. The rule: a message that commands or
/// configures the device counts; a read never does, so reading a board
/// (identify, describe, the clock, position, inputs, status, statistics)
/// can never keep a dead host's drivers or heaters energised. A session
/// keeps the timer fed with [`HostAliveEp`] (a clock exchange that counts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// A command: restarts the timer.
    Counts,
    /// A read (or pre-session request): never restarts it.
    Never,
    /// A read-or-write request: restarts it when it writes (body `Some`:
    /// a register write, a timeout set), not when it reads.
    OnWrite,
}

/// The [`Liveness`] of a host -> device key; `None` for a key the host
/// never sends.
pub const fn host_liveness(key: WireKey) -> Option<Liveness> {
    let mut i = 0;
    while i < ENDPOINTS.len() {
        if ENDPOINTS[i].id.0 == key.0 {
            return Some(ENDPOINTS[i].liveness);
        }
        i += 1;
    }
    let mut i = 0;
    while i < TOPICS_IN.len() {
        if TOPICS_IN[i].id.0 == key.0 {
            return Some(TOPICS_IN[i].liveness);
        }
        i += 1;
    }
    None
}

macro_rules! kiseki_endpoints {
    ($list:ident; $( $id:literal $ep:ident : $req:ty => $resp:ty, $path:literal, $live:ident; )*) => {
        $(
            #[doc = concat!("Endpoint `", $path, "` (key ", stringify!($id), ").")]
            pub struct $ep;
            impl Endpoint for $ep {
                type Request = $req;
                type Response = $resp;
                const PATH: &'static str = $path;
                const REQ_KEY: Key = Key::for_path::<$req>($path);
                const RESP_KEY: Key = Key::for_path::<$resp>($path);
            }
            impl EndpointId for $ep {
                const REQ_ID: WireKey = WireKey($id);
                const RESP_ID: WireKey = WireKey($id);
            }
        )*
        /// Every endpoint, in schema-hash order.
        pub const $list: &[EndpointDecl] = &[$(EndpointDecl {
            path: $path,
            id: WireKey($id),
            req_schema: <$ep as Endpoint>::REQ_KEY,
            resp_schema: <$ep as Endpoint>::RESP_KEY,
            liveness: Liveness::$live,
        }),*];
    };
}

macro_rules! kiseki_topics {
    ($list:ident, $dir:expr; $( $id:literal $tp:ident : $msg:ty, $path:literal, $live:ident; )*) => {
        $(
            #[doc = concat!("Topic `", $path, "` (key ", stringify!($id), ").")]
            pub struct $tp;
            impl Topic for $tp {
                type Message = $msg;
                const PATH: &'static str = $path;
                const TOPIC_KEY: Key = Key::for_path::<$msg>($path);
            }
            impl TopicId for $tp {
                const TOPIC_ID: WireKey = WireKey($id);
            }
        )*
        /// Every topic of this direction, in schema-hash order.
        pub const $list: &[TopicDecl] = &[$(TopicDecl {
            path: $path,
            id: WireKey($id),
            schema: <$tp as Topic>::TOPIC_KEY,
            liveness: Liveness::$live,
        }),*];
        const _: TopicDirection = $dir;
    };
}

// Keys: endpoints 0x01.., device -> host topics 0x40.., host -> device
// topics 0x60..; 0x00 is the error reply. Never reuse a retired key within a
// protocol version; the compile-time check below rejects duplicates.
kiseki_endpoints! {
    ENDPOINTS;
    // 0x01 is the stable identify (see `identity`): its key, request and
    // response layout never change, whatever the schema.
    0x01 Identify: () => Identity, "kiseki/identify", Never;
    0x02 GetClock: () => ClockSample, "kiseki/clock", Never;
    // 0x17: the session's lifeline (ksk-ah7s): a clock exchange that
    // restarts the host-loss timer; `kiseki/clock` is a read and does not.
    0x17 HostAliveEp: () => ClockSample, "kiseki/host/alive", Counts;
    0x03 ScheduleToggleEp: ScheduleToggle => ToggleResult, "kiseki/pin/toggle", Counts;
    0x04 ConfigureSensor: SensorConfig => SensorResult, "kiseki/sensor/cfg", Counts;
    0x05 StartStream: StreamStart => EnqueueResult, "kiseki/motion/start", Counts;
    0x06 Enqueue: EnqueueSegment => EnqueueResult, "kiseki/motion/enq", Counts;
    0x07 EnqueueEnd: EnqueueSegment => EnqueueResult, "kiseki/motion/end", Counts;
    0x08 Position: GetPosition => PositionResult, "kiseki/motion/pos", Never;
    0x09 HaltEp: Halt => HaltAck, "kiseki/halt", Counts;
    0x0a ClearFaultEp: ClearFault => ClearFaultAck, "kiseki/fault/clear", Counts;
    0x0b GroupJoinEp: GroupJoin => JoinResult, "kiseki/group/join", Counts;
    0x0c TriggerArmEp: TriggerArm => ArmResult, "kiseki/trigger/arm", Counts;
    0x0d GroupDisarmEp: GroupRef => DisarmAck, "kiseki/group/disarm", Counts;
    0x0e GroupListEp: () => GroupList, "kiseki/group/list", Never;
    0x0f InputReadEp: () => InputLevels, "kiseki/input/levels", Never;
    0x10 MotorEnableEp: MotorEnable => EnableResult, "kiseki/motor/enable", Counts;
    0x11 DriverInfoEp: u8 => DriverInfoResult, "kiseki/driver/info", Never;
    0x12 DriverRegEp: DriverReg => DriverRegResult, "kiseki/driver/reg", OnWrite;
    0x13 DriverConfiguredEp: DriverConfigured => ConfiguredResult, "kiseki/driver/configured", Counts;
    // 0x16: retired (`kiseki/driver/attach`, removed with the build-time
    // driver table); never reassigned.
    0x14 HostTimeoutEp: HostTimeoutReq => HostTimeoutResult, "kiseki/host/timeout", OnWrite;
    // 0x1e/0x1f: chosen away from the next free key (0x15) on purpose, so
    // endpoints added in parallel work do not collide. 0x1e is frozen
    // beside identify (user decision 2026-12-16, K-924; `identity` module
    // docs): its key, request and response never change, whatever the
    // schema; its enums may only gain variants at their end.
    0x1e BootloaderEnterEp: BootloaderEnter => BootloaderResult, "kiseki/bootloader/enter", Counts;
    // 0x1d: the frozen chip id (K-924), readable on any schema like
    // identify; its reply may only gain appended fields.
    0x1d ChipIdEp: () => ChipId, "kiseki/chip-id", Never;
    0x1f SystemInfoEp: () => SystemInfo, "kiseki/system/info", Never;
    // 0x20: kept apart from the keys other work adds after 0x14.
    0x20 InputConfigEp: InputConfig => InputConfigResult, "kiseki/input/cfg", Counts;
    // 0x21: motion tick statistics (bench measurements, ksk-7h4j).
    0x21 TimingEp: TimingReq => TimingResult, "kiseki/system/timing", Never;
    // 0x22: receive counters of the link (K-1193).
    0x22 LinkStatsEp: () => LinkStats, "kiseki/link/stats", Never;
    0x15 Describe: () => DeviceInfo, "kiseki/describe", Never;
    // Thermal (0x28..; other ranges are taken by work in flight).
    0x28 ThermalInfoEp: () => ThermalInfo, "kiseki/thermal/info", Never;
    0x29 HeaterConfigEp: HeaterConfig => ThermalResult, "kiseki/heater/cfg", Counts;
    0x2a PwmConfigEp: PwmConfigReq => ThermalResult, "kiseki/pwm/cfg", Counts;
    // Eddy-current probe (0x30..).
    0x30 EddyProbeConfigEp: EddyProbeConfig => EddyProbeConfigResult, "kiseki/eddy-probe/cfg", Counts;
    0x31 EddyProbeStreamEp: EddyProbeStream => EddyProbeStreamResult, "kiseki/eddy-probe/stream", Counts;
    0x32 EddyProbeStatsEp: u8 => EddyProbeStatsResult, "kiseki/eddy-probe/stats", Never;
    // Load cell (0x34..).
    0x34 LoadCellConfigEp: LoadCellConfig => LoadCellConfigResult, "kiseki/load-cell/cfg", Counts;
    0x35 LoadCellStreamEp: LoadCellStream => LoadCellStreamResult, "kiseki/load-cell/stream", Counts;
    // Addressable LEDs (0x38..).
    0x38 LedInfoEp: () => LedInfo, "kiseki/led/info", Never;
    // Accelerometer (0x3c..; resonance measurement, ksk-qrcv).
    0x3c AccelConfigEp: AccelConfig => AccelConfigResult, "kiseki/accel/cfg", Counts;
    0x3d AccelStreamEp: AccelStream => AccelStreamResult, "kiseki/accel/stream", Counts;
    // Motor groups (0x24..; docs/protocol.md "Motor groups").
    0x24 MotorGroupSetEp: MotorGroupSet => MotorGroupResult, "kiseki/motor-group/set", Counts;
    0x25 MotorGroupGetEp: () => MotorGroupState, "kiseki/motor-group/get", Never;
}

kiseki_topics! {
    TOPICS_OUT, TopicDirection::ToClient;
    0x40 FaultTopic: Fault, "kiseki/fault", Never;
    0x41 CreditTopic: Credit, "kiseki/motion/credit", Never;
    0x42 SensorTopic: SensorBatch, "kiseki/sensor/batch", Never;
    0x43 TriggeredTopic: Triggered, "kiseki/trigger/fired", Never;
    0x44 TriggerAliveTopic: GroupRef, "kiseki/trigger/alive", Never;
    0x45 GroupStoppedTopic: GroupStopped, "kiseki/group/stopped", Never;
    0x48 ThermalTopic: ThermalReport, "kiseki/thermal/report", Never;
    0x4c EddyProbeTopic: EddyProbeBatch, "kiseki/eddy-probe/batch", Never;
    0x4d LoadCellTopic: LoadCellBatch, "kiseki/load-cell/batch", Never;
    0x50 AccelTopic: AccelBatch, "kiseki/accel/batch", Never;
}

kiseki_topics! {
    TOPICS_IN, TopicDirection::ToServer;
    0x60 GroupStopTopic: GroupRef, "kiseki/group/stop", Counts;
    0x61 GroupAliveTopic: GroupRef, "kiseki/group/alive", Counts;
    0x68 HeaterSetTopic: HeaterSet, "kiseki/heater/set", Counts;
    0x69 PwmSetTopic: PwmSet, "kiseki/pwm/set", Counts;
    0x6c LedWriteTopic: LedWrite, "kiseki/led/write", Counts;
}

/// Key of the error reply (unknown key, undecodable request); body
/// [`WireError`].
pub const ERROR_KEY: WireKey = WireKey(0x00);
pub use postcard_rpc::standard_icd::WireError;

const fn dup_in(keys: &[WireKey], start: usize, k: WireKey) -> bool {
    let mut i = start;
    while i < keys.len() {
        if keys[i].0 == k.0 {
            return true;
        }
        i += 1;
    }
    false
}

/// All keys one direction can carry: endpoint keys, the direction's topic
/// keys and (device -> host only) the error key.
const fn direction_keys<const N: usize>(topics: &[TopicDecl], error: bool) -> [WireKey; N] {
    let mut out = [ERROR_KEY; N];
    let mut n = 0;
    let mut i = 0;
    while i < ENDPOINTS.len() {
        out[n] = ENDPOINTS[i].id;
        n += 1;
        i += 1;
    }
    let mut i = 0;
    while i < topics.len() {
        out[n] = topics[i].id;
        n += 1;
        i += 1;
    }
    if error {
        n += 1; // the slot already holds ERROR_KEY
    }
    assert!(n == N);
    out
}

/// Keys the host sends (requests and host -> device topics).
pub const HOST_TO_DEVICE_KEYS: [WireKey; ENDPOINTS.len() + TOPICS_IN.len()] =
    direction_keys(TOPICS_IN, false);
/// Keys the device sends (responses, device -> host topics, error reply).
pub const DEVICE_TO_HOST_KEYS: [WireKey; ENDPOINTS.len() + TOPICS_OUT.len() + 1] =
    direction_keys(TOPICS_OUT, true);

const fn all_unique(keys: &[WireKey]) -> bool {
    let mut i = 0;
    while i < keys.len() {
        if dup_in(keys, i + 1, keys[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// Every key is unique within its direction (checked at compile time).
pub const KEYS_UNIQUE: bool = all_unique(&HOST_TO_DEVICE_KEYS) && all_unique(&DEVICE_TO_HOST_KEYS);
const _: () = assert!(KEYS_UNIQUE, "duplicate wire key in one direction");

const fn fnv_update(mut state: u64, bytes: &[u8]) -> u64 {
    let mut i = 0;
    while i < bytes.len() {
        state ^= bytes[i] as u64;
        state = state.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    state
}

const fn fnv_msg(h: u64, path: &str, id: WireKey, schema: Key) -> u64 {
    let h = fnv_update(h, path.as_bytes());
    let h = fnv_update(h, &[id.0]);
    fnv_update(h, &schema.to_bytes())
}

const fn compute_schema_hash() -> u64 {
    compute_schema_hash_rev(SEMANTIC_REVISION)
}

const fn compute_schema_hash_rev(rev: u16) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv_update(h, &PROTOCOL_VERSION.to_le_bytes());
    // Revision 0 adds nothing, so the hash of every schema before
    // SEMANTIC_REVISION existed is unchanged by this line.
    if rev != 0 {
        h = fnv_update(h, b"semantic-revision");
        h = fnv_update(h, &rev.to_le_bytes());
    }
    let mut i = 0;
    while i < ENDPOINTS.len() {
        let e = &ENDPOINTS[i];
        h = fnv_msg(h, e.path, e.id, e.req_schema);
        h = fnv_msg(h, e.path, e.id, e.resp_schema);
        i += 1;
    }
    let mut i = 0;
    while i < TOPICS_OUT.len() {
        h = fnv_msg(
            h,
            TOPICS_OUT[i].path,
            TOPICS_OUT[i].id,
            TOPICS_OUT[i].schema,
        );
        i += 1;
    }
    let mut i = 0;
    while i < TOPICS_IN.len() {
        h = fnv_msg(h, TOPICS_IN[i].path, TOPICS_IN[i].id, TOPICS_IN[i].schema);
        i += 1;
    }
    h
}

/// Hash identifying this exact schema (paths, keys, type schemas, version).
pub const SCHEMA_HASH: u64 = compute_schema_hash();

// ---------------------------------------------------------------- codec helpers

/// Errors from encoding/decoding a framed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    /// Output buffer too small.
    BufferTooSmall,
    /// Header could not be parsed.
    BadHeader,
    /// Body could not be decoded.
    BadBody,
}

/// Message header: discriminant byte, 1-byte key, sequence number. Same
/// bytes as a postcard-rpc `VarHeader` with a 1-byte key; wider keys are
/// not part of the Kiseki protocol and are rejected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    /// Message key.
    pub key: WireKey,
    /// Sequence number (any postcard-rpc width; requests are echoed).
    pub seq_no: VarSeq,
}

impl Header {
    /// Write into `buf`, returning the header length (`None`: too small).
    pub fn write_to_slice(&self, buf: &mut [u8]) -> Option<usize> {
        let mut tmp = [0u8; 6];
        tmp[1] = self.key.0;
        let len = match self.seq_no {
            VarSeq::Seq1(s) => {
                tmp[0] = VarHeader::KEY_ONE_BITS | VarHeader::SEQ_ONE_BITS;
                tmp[2] = s;
                3
            }
            VarSeq::Seq2(s) => {
                tmp[0] = VarHeader::KEY_ONE_BITS | VarHeader::SEQ_TWO_BITS;
                tmp[2..4].copy_from_slice(&s.to_le_bytes());
                4
            }
            VarSeq::Seq4(s) => {
                tmp[0] = VarHeader::KEY_ONE_BITS | VarHeader::SEQ_FOUR_BITS;
                tmp[2..6].copy_from_slice(&s.to_le_bytes());
                6
            }
        };
        buf.get_mut(..len)?.copy_from_slice(&tmp[..len]);
        Some(len)
    }

    /// Parse a header; `None` if malformed or the key is not 1 byte.
    pub fn take_from_slice(msg: &[u8]) -> Option<(Self, &[u8])> {
        let (h, rest) = VarHeader::take_from_slice(msg)?;
        match h.key {
            VarKey::Key1(k) => Some((
                Header {
                    key: WireKey(k.to_bytes()),
                    seq_no: h.seq_no,
                },
                rest,
            )),
            _ => None,
        }
    }
}

/// Encode header + body into `buf`, returning the used prefix length.
pub fn encode<T: Serialize + ?Sized>(
    buf: &mut [u8],
    key: WireKey,
    seq: u8,
    body: &T,
) -> Result<usize, CodecError> {
    let hdr = Header {
        key,
        seq_no: VarSeq::Seq1(seq),
    };
    encode_with_header(buf, &hdr, body)
}

/// Encode with an explicit header (e.g. echoing a request's seq width).
pub fn encode_with_header<T: Serialize + ?Sized>(
    buf: &mut [u8],
    hdr: &Header,
    body: &T,
) -> Result<usize, CodecError> {
    let hlen = hdr.write_to_slice(buf).ok_or(CodecError::BufferTooSmall)?;
    let rest = buf.get_mut(hlen..).ok_or(CodecError::BufferTooSmall)?;
    let used = postcard::to_slice(body, rest)
        .map_err(|_| CodecError::BufferTooSmall)?
        .len();
    Ok(hlen + used)
}

/// Split a message into header and body bytes.
pub fn split(msg: &[u8]) -> Result<(Header, &[u8]), CodecError> {
    Header::take_from_slice(msg).ok_or(CodecError::BadHeader)
}

/// Decode a body. Trailing bytes after the value are rejected.
pub fn decode<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, CodecError> {
    match postcard::take_from_bytes(body) {
        Ok((v, [])) => Ok(v),
        _ => Err(CodecError::BadBody),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// The one wrap rule every tick extender uses (host clock model, the
    /// machine's stream completions).
    #[test]
    fn extend_tick_takes_the_nearest_wrap() {
        const WRAP: u64 = 1 << 32;
        assert_eq!(extend_tick(5, 3), 5);
        assert_eq!(extend_tick(3, WRAP + 10), WRAP + 3);
        assert_eq!(extend_tick(7, WRAP - 2), WRAP + 7);
        assert_eq!(extend_tick(u32::MAX - 1, WRAP + 4), WRAP - 2);
        assert_eq!(extend_tick(100, 3 * WRAP + 90), 3 * WRAP + 100);
    }

    /// The host-liveness table, pinned (ksk-ah7s): a new endpoint or
    /// host -> device topic fails here until its class is written down.
    #[test]
    fn host_liveness_table_is_pinned() {
        use Liveness::*;
        let want: &[(&str, Liveness)] = &[
            ("kiseki/identify", Never),
            ("kiseki/clock", Never),
            ("kiseki/host/alive", Counts),
            ("kiseki/pin/toggle", Counts),
            ("kiseki/sensor/cfg", Counts),
            ("kiseki/motion/start", Counts),
            ("kiseki/motor-group/get", Never),
            ("kiseki/motor-group/set", Counts),
            ("kiseki/motion/enq", Counts),
            ("kiseki/motion/end", Counts),
            ("kiseki/motion/pos", Never),
            ("kiseki/halt", Counts),
            ("kiseki/fault/clear", Counts),
            ("kiseki/group/join", Counts),
            ("kiseki/trigger/arm", Counts),
            ("kiseki/group/disarm", Counts),
            ("kiseki/group/list", Never),
            ("kiseki/input/levels", Never),
            ("kiseki/motor/enable", Counts),
            ("kiseki/driver/info", Never),
            ("kiseki/driver/reg", OnWrite),
            ("kiseki/driver/configured", Counts),
            ("kiseki/host/timeout", OnWrite),
            ("kiseki/bootloader/enter", Counts),
            ("kiseki/chip-id", Never),
            ("kiseki/system/info", Never),
            ("kiseki/input/cfg", Counts),
            ("kiseki/system/timing", Never),
            ("kiseki/describe", Never),
            ("kiseki/thermal/info", Never),
            ("kiseki/heater/cfg", Counts),
            ("kiseki/pwm/cfg", Counts),
            ("kiseki/eddy-probe/cfg", Counts),
            ("kiseki/eddy-probe/stream", Counts),
            ("kiseki/eddy-probe/stats", Never),
            ("kiseki/led/info", Never),
            ("kiseki/accel/cfg", Counts),
            ("kiseki/accel/stream", Counts),
            ("kiseki/group/stop", Counts),
            ("kiseki/group/alive", Counts),
            ("kiseki/heater/set", Counts),
            ("kiseki/pwm/set", Counts),
            ("kiseki/led/write", Counts),
            ("kiseki/link/stats", Never),
            ("kiseki/load-cell/cfg", Counts),
            ("kiseki/load-cell/stream", Counts),
        ];
        let mut got: Vec<(&str, Liveness)> = ENDPOINTS
            .iter()
            .map(|e| (e.path, e.liveness))
            .chain(TOPICS_IN.iter().map(|t| (t.path, t.liveness)))
            .collect();
        let mut w = want.to_vec();
        got.sort_by_key(|x| x.0);
        w.sort_by_key(|x| x.0);
        assert_eq!(got, w);
        for e in ENDPOINTS {
            assert_eq!(host_liveness(e.id), Some(e.liveness), "{}", e.path);
        }
        for t in TOPICS_IN {
            assert_eq!(host_liveness(t.id), Some(t.liveness), "{}", t.path);
        }
        // Device -> host topics are never host traffic.
        assert!(TOPICS_OUT.iter().all(|t| t.liveness == Never));
        assert_eq!(host_liveness(ERROR_KEY), None);
    }

    #[test]
    fn keys_unique_per_direction_and_complete() {
        // Derived from the declarations: every endpoint and topic is in
        // its direction's key list exactly once, and the lists are unique.
        assert_eq!(HOST_TO_DEVICE_KEYS.len(), ENDPOINTS.len() + TOPICS_IN.len());
        assert_eq!(
            DEVICE_TO_HOST_KEYS.len(),
            ENDPOINTS.len() + TOPICS_OUT.len() + 1
        );
        for e in ENDPOINTS {
            assert!(HOST_TO_DEVICE_KEYS.contains(&e.id));
            assert!(DEVICE_TO_HOST_KEYS.contains(&e.id));
        }
        for t in TOPICS_IN {
            assert!(HOST_TO_DEVICE_KEYS.contains(&t.id));
        }
        for t in TOPICS_OUT {
            assert!(DEVICE_TO_HOST_KEYS.contains(&t.id));
        }
        assert!(DEVICE_TO_HOST_KEYS.contains(&ERROR_KEY));
        let mut h: Vec<u8> = HOST_TO_DEVICE_KEYS.iter().map(|k| k.0).collect();
        let mut d: Vec<u8> = DEVICE_TO_HOST_KEYS.iter().map(|k| k.0).collect();
        h.sort_unstable();
        h.dedup();
        d.sort_unstable();
        d.dedup();
        assert_eq!(h.len(), HOST_TO_DEVICE_KEYS.len());
        assert_eq!(d.len(), DEVICE_TO_HOST_KEYS.len());
        // The duplicate check itself works.
        assert!(!all_unique(&[WireKey(3), WireKey(4), WireKey(3)]));
    }

    #[test]
    fn header_bytes_match_postcard_rpc() {
        let mut a = [0u8; 8];
        let n = Header {
            key: WireKey(0x11),
            seq_no: VarSeq::Seq2(0x1234),
        }
        .write_to_slice(&mut a)
        .unwrap();
        let (v, rest) = VarHeader::take_from_slice(&a[..n]).unwrap();
        assert!(rest.is_empty());
        assert_eq!(v.seq_no, VarSeq::Seq2(0x1234));
        assert_eq!(a[1], 0x11);
        // A wider (8-byte) key is rejected.
        let wide = VarHeader {
            key: VarKey::Key8(<Identify as Endpoint>::REQ_KEY),
            seq_no: VarSeq::Seq1(0),
        };
        let mut b = [0u8; 16];
        let (used, _) = wide.write_to_slice(&mut b).unwrap();
        let used = used.len();
        assert!(split(&b[..used]).is_err());
    }

    #[test]
    fn roundtrip_segment() {
        let msg = EnqueueSegment {
            motor: 0,
            seq: 5,
            segment: WireSegment {
                duration: 100,
                d1: 1 << 31,
                d2: -12345,
                d3: 7,
            },
        };
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let n = encode(&mut buf, Enqueue::REQ_ID, 9, &msg).unwrap();
        let (hdr, body) = split(&buf[..n]).unwrap();
        assert!(hdr.key == Enqueue::REQ_ID);
        assert_eq!(hdr.seq_no, VarSeq::Seq1(9));
        assert_eq!(decode::<EnqueueSegment>(body).unwrap(), msg);
    }

    #[test]
    fn max_messages_fit() {
        // Every fixed-size message, at its worst case, fits MIN_LINK_MESSAGE.
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let worst = StreamStart {
            motor: u8::MAX,
            seq: u8::MAX,
            start: u32::MAX,
            end: true,
            segment: WireSegment {
                duration: u32::MAX,
                d1: i64::MIN,
                d2: i64::MIN,
                d3: i64::MIN,
            },
        };
        assert!(encode(&mut buf, StartStream::REQ_ID, 0, &worst).is_ok());
        let batch = SensorBatch {
            sensor: 255,
            first_tick: u32::MAX,
            interval_ticks: u32::MAX,
            samples: [u16::MAX; SENSOR_BATCH_LEN],
        };
        assert!(encode(&mut buf, SensorTopic::TOPIC_ID, 0, &batch).is_ok());
        let fault = Fault {
            source: FaultSource::Sensor(255),
            code: FaultCode::TxOverflow,
            severity: Severity::Shutdown,
            tick: u32::MAX,
            detail: u32::MAX,
        };
        let cleared = ClearFaultAck {
            tick: u32::MAX,
            cleared: Some(fault),
            watched: u32::MAX,
        };
        assert!(encode(&mut buf, ClearFaultEp::RESP_ID, 0, &cleared).is_ok());
        let pos: PositionResult = Ok(PositionReport {
            motor: 255,
            tick: u32::MAX,
            stream_ticks: u32::MAX,
            last_completed_seq: Some(255),
            position: i128::MIN,
            moving: true,
            enabled: true,
        });
        assert!(encode(&mut buf, Position::RESP_ID, 0, &pos).is_ok());
        let info = DeviceInfo {
            schema_hash: u64::MAX,
            protocol_version: u16::MAX,
            board_hash: u64::MAX,
            link: LinkKind::Virtual,
            caps: Capabilities {
                tick_rate_hz: u32::MAX,
                motion_tick_ticks: u32::MAX,
                max_segment_order: 3,
                motors: 255,
                queue_depth: u16::MAX,
                pins: 255,
                pin_schedule_depth: 255,
                sensors: 255,
                inputs: 255,
                groups: 255,
                max_message: u16::MAX,
                max_steps_per_tick: u8::MAX,
                unavailable_motors: u8::MAX,
                sensor_dma_shared: true,
                step_both_edges: true,
            },
            uid_hash: u64::MAX,
        };
        assert!(encode(&mut buf, Describe::RESP_ID, 0, &info).is_ok());
        // Motor groups (`docs/protocol.md`): the
        // request and both replies at their worst case.
        let set = MotorGroupSet {
            group: u8::MAX,
            joined: true,
            invert: u8::MAX,
        };
        assert!(encode(&mut buf, MotorGroupSetEp::REQ_ID, 0, &set).is_ok());
        let st = MotorGroupState {
            groups: [u8::MAX; MAX_MOTOR_GROUPS],
            joined: u8::MAX,
            invert: u8::MAX,
            limit: u8::MAX,
            limit_joined: u8::MAX,
        };
        let ok: MotorGroupResult = Ok(st);
        assert!(encode(&mut buf, MotorGroupSetEp::RESP_ID, 0, &ok).is_ok());
        assert!(encode(&mut buf, MotorGroupGetEp::RESP_ID, 0, &st).is_ok());
        // The body is 8 bytes (every field a plain byte, no varint).
        let n = encode_with_header(
            &mut buf,
            &Header {
                key: MotorGroupGetEp::RESP_ID,
                seq_no: VarSeq::Seq1(0),
            },
            &st,
        )
        .unwrap();
        assert_eq!(n, 3 + 8);
        let id = Identity {
            protocol_version: u16::MAX,
            schema_hash: u64::MAX,
            build_hash: u64::MAX,
            device_id: DeviceId::new("a".repeat(DEVICE_ID_MAX).as_str()).unwrap(),
            firmware: FirmwareVersion::new("9".repeat(FIRMWARE_MAX).as_str()).unwrap(),
            image_id: ImageId::from_u32(u32::MAX),
        };
        let n = encode(&mut buf, Identify::RESP_ID, 0, &id).unwrap();
        assert!(n <= IDENTITY_MAX_MESSAGE, "{n}");
        let all = ResetCause {
            power: true,
            pin: true,
            software: true,
            independent_watchdog: true,
            window_watchdog: true,
            low_power: true,
            option_byte: true,
        };
        let sys = SystemInfo {
            bootloader: BootloaderKind::Simulated,
            reset_cause: all,
            watchdog: true,
            bench: true,
        };
        assert!(encode(&mut buf, SystemInfoEp::RESP_ID, 0, &sys).is_ok());
        let full = TickTiming {
            period: u32::MAX,
            ticks: u32::MAX,
            tick_max: u32::MAX,
            tick_typical: u32::MAX,
            fast_max: u32::MAX,
            fast_typical: u32::MAX,
            chore_max: [u32::MAX; TIMING_CHORES],
            chore_typical: [u32::MAX; TIMING_CHORES],
            late_max: u32::MAX,
            lost: u32::MAX,
            rx_dropped: u32::MAX,
            late_site: u8::MAX,
            late_own: u32::MAX,
            holds: [u32::MAX; TIMING_SITES],
            overruns: u32::MAX,
            tripped: true,
            stale: true,
            start_fast_max: u32::MAX,
            start_fast_typical: u32::MAX,
            plain_fast_max: u32::MAX,
            plain_fast_typical: u32::MAX,
            start_ticks: u32::MAX,
            seg_hold: u32::MAX,
            seg_work: u32::MAX,
            rx_bad: u32::MAX,
            tx_dropped: u32::MAX,
            catch_up: u32::MAX,
            rx_reset: u32::MAX,
            precise_interrupt: true,
            step_entries: u32::MAX,
            step_pulses: u32::MAX,
            step_steps: u32::MAX,
            step_busy: u32::MAX,
            step_run_max: u32::MAX,
            step_late_max: u32::MAX,
            step_late_hist: [u32::MAX; STEP_LATE_BINS],
            step_late_steps: u32::MAX,
            step_dirs: u32::MAX,
            step_capped: u32::MAX,
            step_held: u32::MAX,
            step_merged: u32::MAX,
            step_lost: u32::MAX,
            step_fill: [u32::MAX; 3],
            step_fill_ticks: u32::MAX,
            step_queue_max: [u8::MAX; 4],
            dma: DmaTiming {
                on: true,
                steps: u32::MAX,
                moved: u32::MAX,
                late: u32::MAX,
                dir_changes: u32::MAX,
                lost: u32::MAX,
                dropped: u32::MAX,
                ahead_max: u32::from(u16::MAX),
                gate_trips: u32::MAX,
                rearms: u32::MAX,
                desyncs: u32::MAX,
                fill: [u32::from(u16::MAX); 2],
            },
        };
        for page in 0..TIMING_PAGES {
            let mut back = TickTiming::default();
            back.apply(&full.page(page).unwrap());
            if page == 5 {
                assert_eq!(back.dma, full.dma);
            }
            let t: TimingResult = full.page(page).ok_or(TimingError::NoSuchPage);
            assert!(encode(&mut buf, TimingEp::RESP_ID, 0, &t).is_ok());
        }
        let b: BootloaderResult = Ok(BootloaderAck {
            kind: BootloaderKind::Simulated,
            reboot_after_ms: u16::MAX,
        });
        assert!(encode(&mut buf, BootloaderEnterEp::RESP_ID, 0, &b).is_ok());
    }

    #[test]
    fn enqueue_ack_is_one_can_frame() {
        // 6 bytes = the CAN single-frame payload.
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let ack: EnqueueResult = Ok(EnqueueAck {
            free: MAX_QUEUE_DEPTH,
            completed: 255,
        });
        assert!(encode(&mut buf, Enqueue::RESP_ID, 0, &ack).unwrap() <= 6);
    }

    /// Every length a `u32` varint can have, at both ends.
    const WORD_EDGES: [u32; 11] = [
        0,
        1,
        0x7f,
        0x80,
        0x3fff,
        0x4000,
        0x1f_ffff,
        0x20_0000,
        0xfff_ffff,
        0x1000_0000,
        u32::MAX,
    ];

    /// `wire` gives postcard's bytes of `msg`, reads back as `msg`, and is
    /// refused by every buffer too short for it.
    fn assert_wire<T>(msg: &T, wire: &WireWords)
    where
        T: Serialize + for<'a> Deserialize<'a> + PartialEq + core::fmt::Debug,
    {
        let (mut x, mut y) = ([0u8; 64], [0u8; 64]);
        let want = &*postcard::to_slice(msg, &mut x).unwrap();
        assert_eq!(&*postcard::to_slice(wire, &mut y).unwrap(), want, "{msg:?}");
        assert_eq!(&postcard::from_bytes::<T>(want).unwrap(), msg);
        for n in 0..want.len() {
            assert_eq!(
                postcard::to_slice(wire, &mut y[..n]),
                Err(postcard::Error::SerializeBufferFull),
                "{msg:?} in {n} bytes"
            );
        }
        assert!(postcard::to_slice(wire, &mut y[..want.len()]).is_ok());
    }

    #[test]
    fn wire_words_encode_as_the_derive() {
        // Every edge value of every field against every other: different
        // values in any two fields too, so none can swap unseen.
        for count in [0, 1, 0x7f, 0x80, 0xff] {
            for levels in WORD_EDGES {
                for configured in WORD_EDGES {
                    for watched in WORD_EDGES {
                        let l = InputLevels {
                            count,
                            levels,
                            configured,
                            watched,
                        };
                        assert_wire(&l, &l.wire());
                    }
                }
            }
        }
        // Each edge value in each field once, nine different ones a time.
        for k in 0..WORD_EDGES.len() {
            let v = |i: usize| WORD_EDGES[(k + i) % WORD_EDGES.len()];
            let l = LinkStats {
                line_overrun: v(0),
                line_framing: v(1),
                line_noise: v(2),
                line_parity: v(3),
                rx_overruns: v(4),
                frames_dropped: v(5),
                rx_bad: v(6),
                alive_unmatched: v(7),
                rx_gap_max: v(8),
            };
            assert_wire(&l, &l.wire());
        }
        // Known vectors: the declared order itself.
        let l = InputLevels {
            count: 200,
            levels: 1,
            configured: 300,
            watched: 2,
        };
        let mut y = [0u8; 16];
        assert_eq!(
            postcard::to_slice(&l.wire(), &mut y).unwrap(),
            &[200, 1, 0xac, 2, 2]
        );
        let l = LinkStats {
            line_overrun: 1,
            line_framing: 2,
            line_noise: 3,
            line_parity: 4,
            rx_overruns: 5,
            frames_dropped: 6,
            rx_bad: 7,
            alive_unmatched: 8,
            rx_gap_max: 9,
        };
        assert_eq!(
            postcard::to_slice(&l.wire(), &mut y).unwrap(),
            &[1, 2, 3, 4, 5, 6, 7, 8, 9]
        );
    }

    #[test]
    fn group_messages_are_small() {
        // Stop and keepalive are one classic CAN single frame (6 bytes).
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let r = GroupRef {
            group: 255,
            seq: 255,
        };
        let stop = encode(&mut buf, GroupStopTopic::TOPIC_ID, 255, &r).unwrap();
        let alive = encode(&mut buf, TriggerAliveTopic::TOPIC_ID, 255, &r).unwrap();
        assert_eq!((stop, alive), (5, 5));
        let t = Triggered {
            group: r,
            tick: u32::MAX,
        };
        assert_eq!(
            encode(&mut buf, TriggeredTopic::TOPIC_ID, 0, &t).unwrap(),
            10
        );
        let s = GroupStopped {
            group: r,
            tick: u32::MAX,
            cause: StopCause::KeepaliveLost,
            alives: u16::MAX,
            last_alive: u32::MAX,
            deadline: u32::MAX,
        };
        assert_eq!(
            encode(&mut buf, GroupStoppedTopic::TOPIC_ID, 0, &s).unwrap(),
            24
        );
        let l = LinkStats {
            line_overrun: u32::MAX,
            line_framing: u32::MAX,
            line_noise: u32::MAX,
            line_parity: u32::MAX,
            rx_overruns: u32::MAX,
            frames_dropped: u32::MAX,
            rx_bad: u32::MAX,
            alive_unmatched: u32::MAX,
            rx_gap_max: u32::MAX,
        };
        assert!(encode(&mut buf, LinkStatsEp::RESP_ID, 255, &l).unwrap() <= MIN_LINK_MESSAGE);
        let j = GroupJoin {
            group: r,
            motors: 255,
            keepalive_ticks: u32::MAX,
        };
        assert_eq!(encode(&mut buf, GroupJoinEp::REQ_ID, 0, &j).unwrap(), 11);
        let a = TriggerArm {
            group: r,
            condition: TriggerCondition::Digital {
                input: 255,
                level: true,
                min_ticks: u32::MAX,
            },
            alive_ticks: u32::MAX,
        };
        assert_eq!(encode(&mut buf, TriggerArmEp::REQ_ID, 0, &a).unwrap(), 18);
        let d = DisarmAck {
            triggered: Some(u32::MAX),
            stopped: Some((u32::MAX, StopCause::KeepaliveLost)),
            max_lag: u32::MAX,
        };
        assert_eq!(encode(&mut buf, GroupDisarmEp::RESP_ID, 0, &d).unwrap(), 21);
    }

    #[test]
    fn timing_pages_fit() {
        // Every page with every field at its maximum, incl. the header and
        // the Result wrapper: each reply fits MIN_LINK_MESSAGE.
        let mut buf = [0u8; 256];
        let pages = [
            TimingPage::Costs {
                period: u16::MAX,
                ticks: u32::MAX,
                tick: [u16::MAX; 2],
                fast: [u16::MAX; 2],
                chore_max: [u16::MAX; TIMING_CHORES],
                chore_typical: [u16::MAX; TIMING_CHORES],
            },
            TimingPage::Waits {
                late_max: u32::MAX,
                lost: u32::MAX,
                rx_dropped: u32::MAX,
                late_site: u8::MAX,
                late_own: u32::MAX,
                holds: [u16::MAX; TIMING_SITES],
                overruns: u32::MAX,
                tripped: true,
                stale: true,
            },
            TimingPage::Motion {
                start_fast: [u16::MAX; 2],
                plain_fast: [u16::MAX; 2],
                start_ticks: u32::MAX,
                seg: [u16::MAX; 2],
                rx_bad: u32::MAX,
                tx_dropped: u32::MAX,
                rx_reset: u32::MAX,
                catch_up: u32::MAX,
            },
            TimingPage::StepEvents {
                precise_interrupt: true,
                entries: u32::MAX,
                steps: u32::MAX,
                busy: u32::MAX,
                run_max: u16::MAX,
                late_max: u16::MAX,
                late_hist: [u32::MAX; STEP_LATE_BINS],
            },
            TimingPage::StepFill {
                pulses: u32::MAX,
                dirs: u32::MAX,
                capped: u32::MAX,
                held: u32::MAX,
                merged: u32::MAX,
                lost: u32::MAX,
                fill: [u16::MAX; 3],
                fill_ticks: u32::MAX,
                queue_max: [u8::MAX; 4],
            },
            TimingPage::StepDma {
                precise_dma: true,
                steps: u32::MAX,
                moved: u32::MAX,
                late: u32::MAX,
                dir_changes: u32::MAX,
                lost: u32::MAX,
                dropped: u32::MAX,
                ahead_max: u16::MAX,
                gate_trips: u32::MAX,
                rearms: u32::MAX,
                desyncs: u32::MAX,
                fill: [u16::MAX; 2],
            },
        ];
        for p in pages {
            let r: Result<TimingPage, TimingError> = Ok(p);
            let n = encode(&mut buf, TimingEp::RESP_ID, 255, &r).unwrap();
            assert!(n <= MIN_LINK_MESSAGE, "{n}: {p:?}");
        }
    }

    #[test]
    fn accel_kinds_name_their_facts() {
        assert_eq!(AccelKind::Adxl345.chip_id(), 0xE5);
        assert_eq!(AccelKind::Lis2dw12.chip_id(), 0x44);
        for k in AccelKind::ALL {
            assert_eq!(AccelKind::from_board_kind(k.board_kind()), Some(k));
            assert_eq!(k.fifo_depth(), ACCEL_MAX_LEFT);
            assert!(k.has_rate(AccelRate::Hz800) && k.has_rate(AccelRate::Hz1600));
        }
        assert_eq!(AccelKind::from_board_kind("lis2dw"), None);
        assert!(AccelKind::Adxl345.has_rate(AccelRate::Hz3200));
        assert!(!AccelKind::Lis2dw12.has_rate(AccelRate::Hz3200));
        // ADXL345 full resolution: one scale; LIS2DW12: DS11811 Rev 9 Table
        // 3 p. 6 over 4 (left justified 14 bits).
        for r in [AccelRange::G2, AccelRange::G16] {
            assert_eq!(AccelKind::Adxl345.g_per_lsb(r), 0.0039);
        }
        assert_eq!(AccelKind::Lis2dw12.g_per_lsb(AccelRange::G2), 0.000061);
        assert_eq!(AccelKind::Lis2dw12.g_per_lsb(AccelRange::G16), 0.000488);
        assert_eq!(lis2dw12::RATES.map(|r| r <= 1600), [true, true]);
    }

    #[test]
    fn accel_batch_is_exactly_min_link_message_at_worst() {
        let mut buf = [0u8; 256];
        let worst = AccelBatch {
            accel: u8::MAX,
            stream: u8::MAX,
            first: u16::MAX,
            dropped: u8::MAX,
            left: u8::MAX,
            status: AccelStatus::NotConfigured,
            tick: [0xFF; 4],
            count: u8::MAX,
            data: [[0xFF; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN],
        };
        let n = encode(&mut buf, AccelTopic::TOPIC_ID, 255, &worst).unwrap();
        assert_eq!(n, MIN_LINK_MESSAGE, "the design's 64 B worst case");
        let (h, body) = split(&buf[..n]).unwrap();
        assert_eq!(h.key, AccelTopic::TOPIC_ID);
        assert_eq!(decode::<AccelBatch>(body).unwrap(), worst);
        // Typical: first and tick mid-range, small counters.
        let typ = AccelBatch {
            accel: 0,
            first: 4000,
            dropped: 0,
            left: 0,
            stream: 7,
            status: AccelStatus::Ok,
            tick: 0x1234_5678u32.to_le_bytes(),
            ..worst
        };
        let n = encode(&mut buf, AccelTopic::TOPIC_ID, 7, &typ).unwrap();
        assert_eq!(n, 63);
        assert_eq!(typ.read_tick(), 0x1234_5678);
        for r in [
            AccelConfig {
                accel: u8::MAX,
                kind: AccelKind::Adxl345,
                rate: AccelRate::Hz3200,
                range: AccelRange::G16,
            },
            AccelConfig {
                accel: 0,
                kind: AccelKind::Adxl345,
                rate: AccelRate::Hz800,
                range: AccelRange::G2,
            },
        ] {
            let n = encode(&mut buf, AccelConfigEp::REQ_ID, 255, &r).unwrap();
            assert!(n <= MIN_LINK_MESSAGE);
            assert_eq!(decode::<AccelConfig>(&buf[3..n]).unwrap(), r);
        }
        for res in [
            Ok(AccelChipId { devid: 0xE5 }),
            Err(AccelError::WrongChip(0xFF)),
            Err(AccelError::Streaming),
            Err(AccelError::Faulted),
        ] {
            let res: AccelConfigResult = res;
            let n = encode(&mut buf, AccelConfigEp::RESP_ID, 255, &res).unwrap();
            assert!(n <= MIN_LINK_MESSAGE);
            assert_eq!(decode::<AccelConfigResult>(&buf[3..n]).unwrap(), res);
        }
        let s = AccelStream {
            accel: 3,
            on: true,
            seconds: u16::MAX,
            stream: u8::MAX,
        };
        let n = encode(&mut buf, AccelStreamEp::REQ_ID, 1, &s).unwrap();
        assert_eq!(decode::<AccelStream>(&buf[3..n]).unwrap(), s);
        let res: AccelStreamResult = Err(AccelError::NotConfigured);
        let n = encode(&mut buf, AccelStreamEp::RESP_ID, 1, &res).unwrap();
        assert_eq!(decode::<AccelStreamResult>(&buf[3..n]).unwrap(), res);
        // A trailing or truncated body is refused, never a panic.
        assert!(decode::<AccelBatch>(&[0u8; 5]).is_err());
    }

    #[test]
    fn accel_batch_samples_decode_little_endian_and_bounded() {
        let mut data = [[0u8; ACCEL_SAMPLE_BYTES]; ACCEL_BATCH_LEN];
        data[0] = [0x01, 0x00, 0xFF, 0xFF, 0x00, 0x80];
        data[7] = [0x00, 0x01, 0x02, 0x00, 0xFE, 0x7F];
        let mut b = AccelBatch {
            accel: 0,
            stream: 0,
            first: 0,
            dropped: 0,
            left: 0,
            status: AccelStatus::Ok,
            tick: [0; 4],
            count: 8,
            data,
        };
        assert_eq!(b.sample(0), Some([1, -1, i16::MIN]));
        assert_eq!(b.sample(7), Some([256, 2, 0x7FFE]));
        assert_eq!(b.sample(8), None);
        b.count = 255; // a bad count never reads past the array
        assert_eq!(b.sample(8), None);
        b.count = 2;
        assert_eq!(b.sample(2), None);
        assert!(AccelStatus::Bus.terminal() && AccelStatus::NotConfigured.terminal());
        assert!(!AccelStatus::Overflow.terminal() && !AccelStatus::Ok.terminal());
        assert!(AccelStatus::TimeLimit.terminal() && AccelStatus::TriggerArmed.terminal());
        // The bus share (review F3): 50 % of the bus at 1250 bit per batch.
        assert_eq!(accel_batch_min_us(0), ACCEL_BATCH_MIN_US);
        assert_eq!(accel_batch_min_us(1_000_000), 2_500);
        assert_eq!(accel_batch_min_us(500_000), 5_000);
        assert_eq!(accel_batch_min_us(10_000_000), ACCEL_BATCH_MIN_US);
        assert_eq!(accel_batch_min_us(1), 2_500_000_000);
        // Rounded up (delta review D3): 3000.0012 µs at 833 333 bit/s.
        assert_eq!(accel_batch_min_us(833_333), 3_001);
        assert_eq!(accel_batch_min_us(125_000), 20_000);
        assert_eq!(accel_batch_min_us(300_001), 8_334);
        assert!(accel_rate_fits(AccelRate::Hz3200, 1_000_000));
        assert!(!accel_rate_fits(AccelRate::Hz3200, 500_000));
        assert!(accel_rate_fits(AccelRate::Hz1600, 500_000));
        assert!(!accel_rate_fits(AccelRate::Hz1600, 250_000));
        assert!(accel_rate_fits(AccelRate::Hz800, 250_000));
        assert!(accel_rate_fits(AccelRate::Hz3200, 0));
        assert_eq!(AccelRate::Hz1600.hz(), 1600);
        assert_eq!(AccelRange::G16.g(), 16);
        assert_eq!(host_liveness(AccelStreamEp::REQ_ID), Some(Liveness::Counts));
    }

    #[test]
    fn eddy_probe_messages_fit() {
        // Worst cases incl. the header: the batch fits MIN_LINK_MESSAGE.
        let mut buf = [0u8; 256];
        let worst = EddyProbeSample {
            tick: u32::MAX,
            reading: EddyProbeReading::Data(u32::MAX),
        };
        let b = EddyProbeBatch {
            eddy_probe: 255,
            dropped: u16::MAX,
            count: 255,
            samples: [worst; EDDY_PROBE_BATCH_LEN],
        };
        let n = encode(&mut buf, EddyProbeTopic::TOPIC_ID, 255, &b).unwrap();
        assert!(n <= MIN_LINK_MESSAGE, "{n}");
        let c = EddyProbeConfig {
            eddy_probe: 255,
            bus: EddyProbeBus::Pins { scl: 255, sda: 255 },
            bus_mode: u8::MAX,
            address: 255,
            channel: 255,
            rcount: u16::MAX,
            settlecount: u16::MAX,
            clock_dividers: u16::MAX,
            idrive: 255,
            clock: EddyProbeClock::External,
            deglitch: 255,
            sample_offset_ticks: u32::MAX,
            stale_ticks: u32::MAX,
            far_status: u16::MAX,
        };
        let n = encode(&mut buf, EddyProbeConfigEp::REQ_ID, 255, &c).unwrap();
        assert!(n <= MIN_LINK_MESSAGE, "{n}");
        let a = TriggerArm {
            group: GroupRef {
                group: 255,
                seq: 255,
            },
            condition: TriggerCondition::EddyProbe {
                eddy_probe: 255,
                above: true,
                threshold: u32::MAX,
                count: 255,
            },
            alive_ticks: u32::MAX,
        };
        assert!(encode(&mut buf, TriggerArmEp::REQ_ID, 0, &a).unwrap() <= 20);
        let a = TriggerArm {
            condition: TriggerCondition::EddyContact {
                eddy_probe: 255,
                drop: u16::MAX,
                from: u32::MAX,
                first: u32::MAX,
                second: u32::MAX,
            },
            ..a
        };
        // Header 3 + group 2 + condition 1 + 1 + 3 + 3 x 5 + alive 5.
        assert!(encode(&mut buf, TriggerArmEp::REQ_ID, 0, &a).unwrap() <= 30);
        assert_eq!(
            EddyProbeReading::Data(0x0123_4567).value(),
            Some(0x0123_4567)
        );
        assert_eq!(EddyProbeReading::Data(0x1123_4567).value(), None);
        assert_eq!(EddyProbeReading::Bus.value(), None);
    }

    #[test]
    fn load_cell_messages_fit() {
        let mut buf = [0u8; 256];
        let worst = LoadCellSample {
            tick: u32::MAX,
            reading: LoadCellReading::Raw(i32::MIN),
        };
        let b = LoadCellBatch {
            load_cell: 255,
            dropped: u16::MAX,
            count: 255,
            samples: [worst; LOAD_CELL_BATCH_LEN],
        };
        let n = encode(&mut buf, LoadCellTopic::TOPIC_ID, 255, &b).unwrap();
        assert!(n <= MIN_LINK_MESSAGE, "{n}");
        let c = LoadCellConfig {
            load_cell: 255,
            gain: LoadCellGain::A64,
            sample_offset_ticks: u32::MAX,
            ready_timeout_us: u32::MAX,
            stale_ticks: u32::MAX,
        };
        let n = encode(&mut buf, LoadCellConfigEp::REQ_ID, 255, &c).unwrap();
        assert!(n <= MIN_LINK_MESSAGE, "{n}");
        let a = TriggerArm {
            group: GroupRef {
                group: 255,
                seq: 255,
            },
            condition: TriggerCondition::LoadCell {
                load_cell: 255,
                tare: i32::MIN,
                direction: LoadCellDirection::Either,
                threshold: u32::MAX,
                limit: u32::MAX,
                count: 255,
            },
            alive_ticks: u32::MAX,
        };
        // Header 3 + group 2 + condition 1 + 1 + 5 + 1 + 5 + 5 + 1 + alive 5.
        assert!(encode(&mut buf, TriggerArmEp::REQ_ID, 0, &a).unwrap() <= 29);
        for f in [
            LoadCellFailure::NoDataReady,
            LoadCellFailure::DoutStuckLow,
            LoadCellFailure::SaturatedHigh,
            LoadCellFailure::SaturatedLow,
            LoadCellFailure::Stuck,
        ] {
            assert_eq!(LoadCellFailure::from_code(f.code()), Some(f));
        }
        assert_eq!(LoadCellFailure::from_code(0), None);
        assert_eq!(LoadCellGain::A128.pulses(), 25);
        assert_eq!(LoadCellGain::B32.pulses(), 26);
        assert_eq!(LoadCellGain::A64.pulses(), 27);
    }

    #[test]
    fn driver_messages_are_small() {
        // Worst cases incl. the 3-byte header. Two classic CAN frames at most.
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let w = DriverReg {
            motor: 255,
            reg: 0x7f,
            write: Some(u32::MAX),
        };
        assert_eq!(encode(&mut buf, DriverRegEp::REQ_ID, 0, &w).unwrap(), 11);
        let r = DriverReg {
            motor: 255,
            reg: 0x7f,
            write: None,
        };
        assert_eq!(encode(&mut buf, DriverRegEp::REQ_ID, 0, &r).unwrap(), 6);
        let ok: DriverRegResult = Ok(u32::MAX);
        assert_eq!(encode(&mut buf, DriverRegEp::RESP_ID, 0, &ok).unwrap(), 9);
        let err: DriverRegResult = Err(DriverError::BadEcho);
        assert_eq!(encode(&mut buf, DriverRegEp::RESP_ID, 0, &err).unwrap(), 5);
        let e = MotorEnable {
            motor: 255,
            enable: true,
        };
        assert_eq!(encode(&mut buf, MotorEnableEp::REQ_ID, 0, &e).unwrap(), 5);
        let a: EnableResult = Ok(EnableAck {
            since: u32::MAX,
            enabled: true,
        });
        assert_eq!(encode(&mut buf, MotorEnableEp::RESP_ID, 0, &a).unwrap(), 10);
        let i: DriverInfoResult = Ok(DriverInfo {
            kind: DriverKind::Tmc2209,
            address: 255,
            configured: true,
        });
        assert_eq!(encode(&mut buf, DriverInfoEp::RESP_ID, 0, &i).unwrap(), 7);
        let c = DriverConfigured {
            motor: 255,
            configured: true,
        };
        assert_eq!(
            encode(&mut buf, DriverConfiguredEp::REQ_ID, 0, &c).unwrap(),
            5
        );
        let r: ConfiguredResult = Err(DriverError::NotWritten);
        assert_eq!(
            encode(&mut buf, DriverConfiguredEp::RESP_ID, 0, &r).unwrap(),
            5
        );
        let r: ConfiguredResult = Ok(());
        assert_eq!(
            encode(&mut buf, DriverConfiguredEp::RESP_ID, 0, &r).unwrap(),
            4
        );
    }

    #[test]
    fn host_timeout_messages_are_small() {
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let set = Some(HostTimeout::Millis(HOST_TIMEOUT_MAX_MS));
        assert_eq!(encode(&mut buf, HostTimeoutEp::REQ_ID, 0, &set).unwrap(), 9);
        let q: Option<HostTimeout> = None;
        assert_eq!(encode(&mut buf, HostTimeoutEp::REQ_ID, 0, &q).unwrap(), 4);
        let r: HostTimeoutResult = Ok(HostTimeout::Millis(HOST_TIMEOUT_MAX_MS));
        assert_eq!(encode(&mut buf, HostTimeoutEp::RESP_ID, 0, &r).unwrap(), 9);
        let r: HostTimeoutResult = Ok(HostTimeout::Off);
        assert_eq!(encode(&mut buf, HostTimeoutEp::RESP_ID, 0, &r).unwrap(), 5);
    }

    #[test]
    fn thermal_messages_are_small() {
        // Worst cases incl. the 3-byte header.
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let r = ThermalReport {
            tick: u32::MAX,
            raw: [u16::MAX; MAX_WIRE_ADC],
            duty: [u16::MAX; MAX_WIRE_HEATERS],
            outputs_forced: 255,
            armed: 255,
        };
        assert_eq!(encode(&mut buf, ThermalTopic::TOPIC_ID, 0, &r).unwrap(), 34);
        let h = HeaterSet {
            heater: 255,
            duty: u16::MAX,
            until: u32::MAX,
        };
        assert_eq!(
            encode(&mut buf, HeaterSetTopic::TOPIC_ID, 0, &h).unwrap(),
            12
        );
        let f = PwmSet {
            output: 255,
            duty: u16::MAX,
        };
        assert_eq!(encode(&mut buf, PwmSetTopic::TOPIC_ID, 0, &f).unwrap(), 7);
        let c = HeaterConfig {
            heater: 255,
            channel: 255,
            rising: true,
            raw_min: u16::MAX,
            raw_max: u16::MAX,
            raw_hot: u16::MAX,
            max_duty: u16::MAX,
            pwm_period_ms: u16::MAX,
            max_jump: u16::MAX,
            stuck_reports: u16::MAX,
            runaway: RunawayRule {
                min_duty: u16::MAX,
                window_ms: u32::MAX,
                min_rise: u16::MAX,
            },
        };
        assert_eq!(encode(&mut buf, HeaterConfigEp::REQ_ID, 0, &c).unwrap(), 38);
        let i = ThermalInfo {
            adc_channels: 255,
            adc_bits: 255,
            oversample: 255,
            heaters: 255,
            pwm_outputs: 255,
            report_ticks: u32::MAX,
            configured: 255,
            watchdog: true,
            heat_without_watchdog: true,
        };
        assert_eq!(encode(&mut buf, ThermalInfoEp::RESP_ID, 0, &i).unwrap(), 16);
        let e: ThermalResult = Err(ThermalError::WouldWeaken);
        assert_eq!(encode(&mut buf, HeaterConfigEp::RESP_ID, 0, &e).unwrap(), 5);
        let fc = PwmConfig {
            output: 255,
            max_duty: u16::MAX,
            link: Some(FanLink {
                channel: 255,
                rising: true,
                raw_on: u16::MAX,
                duty: u16::MAX,
            }),
        };
        assert_eq!(encode(&mut buf, PwmConfigEp::REQ_ID, 0, &fc).unwrap(), 16);
    }

    #[test]
    fn led_messages_are_small() {
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let w = LedWrite {
            chain: 255,
            offset: u16::MAX,
            len: 255,
            data: [255; LED_CHUNK_BYTES],
            show: Some(u16::MAX),
        };
        assert_eq!(
            encode(&mut buf, LedWriteTopic::TOPIC_ID, 0, &w).unwrap(),
            44
        );
        let i = LedInfo {
            chains: 255,
            max_bytes: u16::MAX,
            frames: u16::MAX,
            refused: u16::MAX,
        };
        assert_eq!(encode(&mut buf, LedInfoEp::RESP_ID, 0, &i).unwrap(), 13);
    }

    #[test]
    fn hash_is_stable_nonzero() {
        assert_ne!(SCHEMA_HASH, 0);
        // The meaning change of `uid_hash` (revision 1) changes the hash
        // although no type changed.
        assert_ne!(SCHEMA_HASH, compute_schema_hash_rev(0));
        assert_ne!(SCHEMA_HASH, compute_schema_hash_rev(SEMANTIC_REVISION + 1));
    }
}
