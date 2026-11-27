// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki wire protocol: the single schema shared by host and devices.
//!
//! All messages are `postcard`-encoded Rust types. Request/response pairs and
//! one-way streams are declared as `postcard-rpc` endpoints and topics, which
//! gives every message a key derived from its path *and* its type schema.
//!
//! # Message framing on a link
//!
//! Each datagram on a link is one `postcard-rpc` [`VarHeader`] (1 discriminant
//! byte + key + sequence number) followed by the postcard body. Kiseki uses
//! 1-byte keys and 1-byte sequence numbers by default ([`KEY_KIND`],
//! 3 header bytes in total); a unit test proves the 1-byte keys are
//! collision-free for this schema. Devices accept any key width.
//!
//! # Schema hash
//!
//! [`SCHEMA_HASH`] is an FNV-1a-64 over every endpoint/topic path and key in
//! a fixed order. The device reports it in [`DeviceInfo`]; the host looks up
//! the matching schema file (see the `std` feature and the
//! `kiseki-schema-dump` binary). Small chips do not store the schema.
//!
//! # Time
//!
//! Device ticks are `u32` on the wire and wrap; the host extends them to u64.
//! "Is tick A before tick B" uses wrapping signed difference
//! ([`tick_diff`]). PROVISIONAL.
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use postcard_rpc::{TopicDirection, endpoints, topics};
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

pub use postcard_rpc::header::{VarHeader, VarKey, VarKeyKind, VarSeq};
pub use postcard_rpc::{Endpoint, Key, Topic};

#[cfg(feature = "std")]
pub mod schema_file;

/// Protocol version carried in [`DeviceInfo`]; bumped on incompatible
/// changes that the schema hash would not catch (semantics). PROVISIONAL.
pub const PROTOCOL_VERSION: u16 = 11;

/// Default key width used by both sides when *sending*.
pub const KEY_KIND: VarKeyKind = VarKeyKind::Key1;

/// Smallest message size (header + body) every Kiseki link and device must
/// accept. Every fixed-size protocol message fits in it (unit-tested); the
/// actual limit is a property of the link (`Link::mtu`, 255 bytes for the CAN
/// framing) and of the device, which reports its receive limit in
/// [`Capabilities::max_message`]. Variable-size traffic (batches, dynamic
/// calls) is sized by the host against `min(link, device)`.
pub const MIN_LINK_MESSAGE: usize = 64;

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
}

/// Response to [`Identify`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    /// [`SCHEMA_HASH`] the firmware was built with.
    pub schema_hash: u64,
    /// [`PROTOCOL_VERSION`] the firmware was built with.
    pub protocol_version: u16,
    /// Hash of the resolved board definition the firmware was built from
    /// (`kiseki_board::Board::hash`); 0 for a simulated device.
    pub board_hash: u64,
    /// Link the firmware was built for.
    pub link: LinkKind,
    /// Capabilities.
    pub caps: Capabilities,
}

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
    /// configured since boot ([`DriverConfiguredEp`]). The name is chosen so the
    /// 1-byte keys stay collision-free (the type schema feeds the key hash).
    DriverUnconfigured,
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
}

// ---------------------------------------------------------------- motor enable

/// Request: energise (`enable: true`) or release a motor's driver
/// ([`MotorEnableEp`]). Drivers start released at boot; the device never
/// enables one on its own. Halt and `StopMotion` faults leave the enable
/// state alone (an axis that falls when released, such as Z, keeps holding);
/// a `Shutdown` fault releases every driver.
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

// ---------------------------------------------------------------- driver register bus

/// Driver chip behind a motor's register bus.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverKind {
    /// Trinamic TMC2209 on a single-wire UART.
    Tmc2209,
}

/// Reply to [`DriverInfoEp`]: what sits behind a motor's register bus.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DriverInfo {
    /// Chip.
    pub kind: DriverKind,
    /// Address on its bus (TMC2209: 0..=3).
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
pub enum DriverError {
    /// No such motor.
    NoSuchMotor,
    /// The motor has no driver register bus (plain STEP/DIR driver).
    NoBus,
    /// Register address out of range for the chip.
    BadRegister,
    /// Another driver transaction is in progress; retry.
    Busy,
    /// No (complete) reply within the timeout. On a TMC2209 this is also
    /// what an unpowered driver looks like: its logic runs from the motor
    /// supply.
    NoReply,
    /// Reply CRC wrong.
    BadCrc,
    /// Reply framing wrong (sync, master address or register mismatch).
    BadReply,
    /// The bytes read back while transmitting differ from those sent
    /// (single-wire bus: own transmission is echoed): wiring or collision.
    BadEcho,
    /// UART error (framing, overrun, noise) reported by the peripheral, or
    /// the bus could not be brought up.
    Bus,
    /// Register write or "configuration done" on a motor that is enabled
    /// or moving; release it first (reads are allowed).
    MotorActive,
    /// "Configuration done" without a successful register write to the
    /// driver since boot (or since the flag last changed).
    NotWritten,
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
        min_ticks: u32,
    },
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
}

/// Trigger fired (device -> host, [`TriggeredTopic`]).
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Triggered {
    /// Which arming.
    pub group: GroupRef,
    /// Device tick of the trigger (see [`TriggerCondition`]).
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
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputLevels {
    /// Inputs on the device (`Capabilities::inputs`).
    pub count: u8,
    /// Bit `i` = input `i` reads high (inputs 0..32).
    pub levels: u32,
}

/// Reply to [`GroupDisarmEp`]: what happened to that arming on this device.
/// Disarming an arming the device does not hold returns all `None`.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisarmAck {
    /// Trigger tick, if a trigger of this arming fired here.
    pub triggered: Option<Tick>,
    /// Stop tick and cause, if member motors on this device were stopped.
    pub stopped: Option<(Tick, StopCause)>,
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

endpoints! {
    list = ENDPOINT_LIST;
    | EndpointTy      | RequestTy      | ResponseTy                           | Path                 |
    | ----------      | ---------      | ----------                           | ----                 |
    | Identify        | ()             | DeviceInfo                           | "kiseki/identify"    |
    | GetClock        | ()             | ClockSample                          | "kiseki/clock"       |
    | ScheduleToggleEp| ScheduleToggle | ToggleResult | "kiseki/pin/schedule" |
    | ConfigureSensor | SensorConfig   | SensorResult | "kiseki/sensor/cfg"  |
    | StartStream     | StreamStart    | EnqueueResult | "kiseki/motion/start" |
    | Enqueue         | EnqueueSegment | EnqueueResult | "kiseki/motion/enq"  |
    | EnqueueEnd      | EnqueueSegment | EnqueueResult | "kiseki/motion/end"  |
    | Position        | GetPosition    | PositionResult | "kiseki/motion/pos"  |
    | HaltEp          | Halt           | HaltAck                              | "kiseki/halt"        |
    | ClearFaultEp    | ClearFault     | ClearFaultAck                        | "kiseki/fault/clear" |
    | GroupJoinEp     | GroupJoin      | JoinResult                           | "kiseki/group/member"  |
    | TriggerArmEp    | TriggerArm     | ArmResult                            | "kiseki/trigger/arm" |
    | GroupDisarmEp   | GroupRef       | DisarmAck                            | "kiseki/group/disarm" |
    | GroupListEp     | ()             | GroupList                            | "kiseki/group/list"  |
    | InputReadEp     | ()             | InputLevels                          | "kiseki/input/levels"|
    | MotorEnableEp   | MotorEnable    | EnableResult                         | "kiseki/motor/enable" |
    | DriverInfoEp    | u8             | DriverInfoResult                     | "kiseki/motor/configured" |
    | DriverRegEp     | DriverReg      | DriverRegResult                      | "kiseki/driver/reg"  |
    | DriverConfiguredEp | DriverConfigured | ConfiguredResult                  | "kiseki/driver/configured" |
    | HostTimeoutEp   | HostTimeoutReq | HostTimeoutResult                    | "kiseki/host/timeout" |
}

topics! {
    list = TOPICS_OUT_LIST;
    direction = TopicDirection::ToClient;
    | TopicTy         | MessageTy      | Path                   |
    | -------         | ---------      | ----                   |
    | FaultTopic      | Fault          | "kiseki/fault"         |
    | CreditTopic     | Credit         | "kiseki/motion/credit" |
    | SensorTopic     | SensorBatch    | "kiseki/sensor/batch"  |
    | TriggeredTopic  | Triggered      | "kiseki/trigger/fired" |
    | TriggerAliveTopic | GroupRef     | "kiseki/trigger/alive" |
    | GroupStoppedTopic | GroupStopped | "kiseki/group/ended" |
}

topics! {
    list = TOPICS_IN_LIST;
    direction = TopicDirection::ToServer;
    | TopicTy         | MessageTy      | Path                   |
    | -------         | ---------      | ----                   |
    | GroupStopTopic  | GroupRef       | "kiseki/group/stop"    |
    | GroupAliveTopic | GroupRef       | "kiseki/group/keepalive" |
}

/// Key of the postcard-rpc standard error message (used for unknown keys
/// and undecodable requests).
pub const ERROR_KEY: Key = postcard_rpc::standard_icd::ERROR_KEY;
pub use postcard_rpc::standard_icd::WireError;

/// Every Kiseki key, in schema-hash order: (path, key). Request and response
/// keys of an endpoint are listed separately with "/req" and "/resp".
pub const ALL_KEYS: [(&str, Key); 48] = [
    (Identify::PATH, Identify::REQ_KEY),
    (Identify::PATH, Identify::RESP_KEY),
    (GetClock::PATH, GetClock::REQ_KEY),
    (GetClock::PATH, GetClock::RESP_KEY),
    (ScheduleToggleEp::PATH, ScheduleToggleEp::REQ_KEY),
    (ScheduleToggleEp::PATH, ScheduleToggleEp::RESP_KEY),
    (ConfigureSensor::PATH, ConfigureSensor::REQ_KEY),
    (ConfigureSensor::PATH, ConfigureSensor::RESP_KEY),
    (StartStream::PATH, StartStream::REQ_KEY),
    (StartStream::PATH, StartStream::RESP_KEY),
    (Enqueue::PATH, Enqueue::REQ_KEY),
    (Enqueue::PATH, Enqueue::RESP_KEY),
    (EnqueueEnd::PATH, EnqueueEnd::REQ_KEY),
    (EnqueueEnd::PATH, EnqueueEnd::RESP_KEY),
    (Position::PATH, Position::REQ_KEY),
    (Position::PATH, Position::RESP_KEY),
    (HaltEp::PATH, HaltEp::REQ_KEY),
    (HaltEp::PATH, HaltEp::RESP_KEY),
    (ClearFaultEp::PATH, ClearFaultEp::REQ_KEY),
    (ClearFaultEp::PATH, ClearFaultEp::RESP_KEY),
    (GroupJoinEp::PATH, GroupJoinEp::REQ_KEY),
    (GroupJoinEp::PATH, GroupJoinEp::RESP_KEY),
    (TriggerArmEp::PATH, TriggerArmEp::REQ_KEY),
    (TriggerArmEp::PATH, TriggerArmEp::RESP_KEY),
    (GroupDisarmEp::PATH, GroupDisarmEp::REQ_KEY),
    (GroupDisarmEp::PATH, GroupDisarmEp::RESP_KEY),
    (GroupListEp::PATH, GroupListEp::REQ_KEY),
    (GroupListEp::PATH, GroupListEp::RESP_KEY),
    (InputReadEp::PATH, InputReadEp::REQ_KEY),
    (InputReadEp::PATH, InputReadEp::RESP_KEY),
    (MotorEnableEp::PATH, MotorEnableEp::REQ_KEY),
    (MotorEnableEp::PATH, MotorEnableEp::RESP_KEY),
    (DriverInfoEp::PATH, DriverInfoEp::REQ_KEY),
    (DriverInfoEp::PATH, DriverInfoEp::RESP_KEY),
    (DriverRegEp::PATH, DriverRegEp::REQ_KEY),
    (DriverRegEp::PATH, DriverRegEp::RESP_KEY),
    (DriverConfiguredEp::PATH, DriverConfiguredEp::REQ_KEY),
    (DriverConfiguredEp::PATH, DriverConfiguredEp::RESP_KEY),
    (HostTimeoutEp::PATH, HostTimeoutEp::REQ_KEY),
    (HostTimeoutEp::PATH, HostTimeoutEp::RESP_KEY),
    (FaultTopic::PATH, FaultTopic::TOPIC_KEY),
    (CreditTopic::PATH, CreditTopic::TOPIC_KEY),
    (SensorTopic::PATH, SensorTopic::TOPIC_KEY),
    (TriggeredTopic::PATH, TriggeredTopic::TOPIC_KEY),
    (TriggerAliveTopic::PATH, TriggerAliveTopic::TOPIC_KEY),
    (GroupStoppedTopic::PATH, GroupStoppedTopic::TOPIC_KEY),
    (GroupStopTopic::PATH, GroupStopTopic::TOPIC_KEY),
    (GroupAliveTopic::PATH, GroupAliveTopic::TOPIC_KEY),
];

const fn fnv_update(mut state: u64, bytes: &[u8]) -> u64 {
    let mut i = 0;
    while i < bytes.len() {
        state ^= bytes[i] as u64;
        state = state.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    state
}

const fn compute_schema_hash() -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv_update(h, &PROTOCOL_VERSION.to_le_bytes());
    let mut i = 0;
    while i < ALL_KEYS.len() {
        h = fnv_update(h, ALL_KEYS[i].0.as_bytes());
        h = fnv_update(h, &ALL_KEYS[i].1.to_bytes());
        i += 1;
    }
    h
}

/// Hash identifying this exact schema (paths + type schemas + version).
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

/// Encode header + body into `buf`, returning the used prefix length.
pub fn encode<T: Serialize + ?Sized>(
    buf: &mut [u8],
    key: Key,
    seq: u8,
    body: &T,
) -> Result<usize, CodecError> {
    let mut vk = VarKey::Key8(key);
    vk.shrink_to(KEY_KIND);
    let hdr = VarHeader {
        key: vk,
        seq_no: VarSeq::Seq1(seq),
    };
    encode_with_header(buf, &hdr, body)
}

/// Encode with an explicit header (e.g. echoing a request's key width/seq).
pub fn encode_with_header<T: Serialize + ?Sized>(
    buf: &mut [u8],
    hdr: &VarHeader,
    body: &T,
) -> Result<usize, CodecError> {
    let hlen = match hdr.write_to_slice(buf) {
        Some((used, _)) => used.len(),
        None => return Err(CodecError::BufferTooSmall),
    };
    let rest = buf.get_mut(hlen..).ok_or(CodecError::BufferTooSmall)?;
    let used = postcard::to_slice(body, rest)
        .map_err(|_| CodecError::BufferTooSmall)?
        .len();
    Ok(hlen + used)
}

/// Split a message into header and body bytes.
pub fn split(msg: &[u8]) -> Result<(VarHeader, &[u8]), CodecError> {
    VarHeader::take_from_slice(msg).ok_or(CodecError::BadHeader)
}

/// Decode a body. Trailing bytes after the value are rejected.
pub fn decode<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, CodecError> {
    match postcard::take_from_bytes(body) {
        Ok((v, [])) => Ok(v),
        _ => Err(CodecError::BadBody),
    }
}

/// Does header key `k` match `key` (compared at the header's key width)?
pub fn key_matches(k: &VarKey, key: Key) -> bool {
    *k == VarKey::Key8(key)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    #[test]
    fn short_keys_unique_per_direction() {
        // Host -> device: request keys. Device -> host: response + topic keys.
        // Endpoints come first (request, response), then the 6 device ->
        // host topics, then the 2 host -> device topics.
        // (ENDPOINT_LIST also holds postcard-rpc's standard endpoints.)
        let n_ep = ALL_KEYS.len() - 8;
        let host_to_dev: Vec<usize> = (0..n_ep)
            .step_by(2)
            .chain([ALL_KEYS.len() - 2, ALL_KEYS.len() - 1])
            .collect();
        let dev_idx: Vec<usize> = (1..n_ep)
            .step_by(2)
            .chain(n_ep..ALL_KEYS.len() - 2)
            .collect();
        let mut dev_to_host: Vec<Key> = vec![ERROR_KEY; dev_idx.len() + 1];
        for (i, idx) in dev_idx.iter().enumerate() {
            dev_to_host[i] = ALL_KEYS[*idx].1;
        }
        let shrink = |k: Key| {
            let mut v = VarKey::Key8(k);
            v.shrink_to(KEY_KIND);
            v
        };
        for (i, a) in host_to_dev.iter().enumerate() {
            for b in host_to_dev.iter().skip(i + 1) {
                assert_ne!(shrink(ALL_KEYS[*a].1), shrink(ALL_KEYS[*b].1));
            }
        }
        for (i, a) in dev_to_host.iter().enumerate() {
            for b in dev_to_host.iter().skip(i + 1) {
                assert_ne!(shrink(*a), shrink(*b), "collision");
            }
        }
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
        let n = encode(&mut buf, Enqueue::REQ_KEY, 9, &msg).unwrap();
        let (hdr, body) = split(&buf[..n]).unwrap();
        assert!(key_matches(&hdr.key, Enqueue::REQ_KEY));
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
        assert!(encode(&mut buf, StartStream::REQ_KEY, 0, &worst).is_ok());
        let batch = SensorBatch {
            sensor: 255,
            first_tick: u32::MAX,
            interval_ticks: u32::MAX,
            samples: [u16::MAX; SENSOR_BATCH_LEN],
        };
        assert!(encode(&mut buf, SensorTopic::TOPIC_KEY, 0, &batch).is_ok());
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
        };
        assert!(encode(&mut buf, ClearFaultEp::RESP_KEY, 0, &cleared).is_ok());
        let pos: PositionResult = Ok(PositionReport {
            motor: 255,
            tick: u32::MAX,
            stream_ticks: u32::MAX,
            last_completed_seq: Some(255),
            position: i128::MIN,
            moving: true,
            enabled: true,
        });
        assert!(encode(&mut buf, Position::RESP_KEY, 0, &pos).is_ok());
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
            },
        };
        assert!(encode(&mut buf, Identify::RESP_KEY, 0, &info).is_ok());
    }

    #[test]
    fn enqueue_ack_is_one_can_frame() {
        // 6 bytes = the CAN single-frame payload.
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let ack: EnqueueResult = Ok(EnqueueAck {
            free: MAX_QUEUE_DEPTH,
            completed: 255,
        });
        assert!(encode(&mut buf, Enqueue::RESP_KEY, 0, &ack).unwrap() <= 6);
    }

    #[test]
    fn group_messages_are_small() {
        // Stop and keepalive are one classic CAN single frame (6 bytes).
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let r = GroupRef {
            group: 255,
            seq: 255,
        };
        let stop = encode(&mut buf, GroupStopTopic::TOPIC_KEY, 255, &r).unwrap();
        let alive = encode(&mut buf, TriggerAliveTopic::TOPIC_KEY, 255, &r).unwrap();
        assert_eq!((stop, alive), (5, 5));
        let t = Triggered {
            group: r,
            tick: u32::MAX,
        };
        assert_eq!(
            encode(&mut buf, TriggeredTopic::TOPIC_KEY, 0, &t).unwrap(),
            10
        );
        let s = GroupStopped {
            group: r,
            tick: u32::MAX,
            cause: StopCause::KeepaliveLost,
        };
        assert_eq!(
            encode(&mut buf, GroupStoppedTopic::TOPIC_KEY, 0, &s).unwrap(),
            11
        );
        let j = GroupJoin {
            group: r,
            motors: 255,
            keepalive_ticks: u32::MAX,
        };
        assert_eq!(encode(&mut buf, GroupJoinEp::REQ_KEY, 0, &j).unwrap(), 11);
        let a = TriggerArm {
            group: r,
            condition: TriggerCondition::Digital {
                input: 255,
                level: true,
                min_ticks: u32::MAX,
            },
            alive_ticks: u32::MAX,
        };
        assert_eq!(encode(&mut buf, TriggerArmEp::REQ_KEY, 0, &a).unwrap(), 18);
        let d = DisarmAck {
            triggered: Some(u32::MAX),
            stopped: Some((u32::MAX, StopCause::KeepaliveLost)),
        };
        assert_eq!(
            encode(&mut buf, GroupDisarmEp::RESP_KEY, 0, &d).unwrap(),
            16
        );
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
        assert_eq!(encode(&mut buf, DriverRegEp::REQ_KEY, 0, &w).unwrap(), 11);
        let r = DriverReg {
            motor: 255,
            reg: 0x7f,
            write: None,
        };
        assert_eq!(encode(&mut buf, DriverRegEp::REQ_KEY, 0, &r).unwrap(), 6);
        let ok: DriverRegResult = Ok(u32::MAX);
        assert_eq!(encode(&mut buf, DriverRegEp::RESP_KEY, 0, &ok).unwrap(), 9);
        let err: DriverRegResult = Err(DriverError::BadEcho);
        assert_eq!(encode(&mut buf, DriverRegEp::RESP_KEY, 0, &err).unwrap(), 5);
        let e = MotorEnable {
            motor: 255,
            enable: true,
        };
        assert_eq!(encode(&mut buf, MotorEnableEp::REQ_KEY, 0, &e).unwrap(), 5);
        let a: EnableResult = Ok(EnableAck {
            since: u32::MAX,
            enabled: true,
        });
        assert_eq!(
            encode(&mut buf, MotorEnableEp::RESP_KEY, 0, &a).unwrap(),
            10
        );
        let i: DriverInfoResult = Ok(DriverInfo {
            kind: DriverKind::Tmc2209,
            address: 255,
            configured: true,
        });
        assert_eq!(encode(&mut buf, DriverInfoEp::RESP_KEY, 0, &i).unwrap(), 7);
        let c = DriverConfigured {
            motor: 255,
            configured: true,
        };
        assert_eq!(
            encode(&mut buf, DriverConfiguredEp::REQ_KEY, 0, &c).unwrap(),
            5
        );
        let r: ConfiguredResult = Err(DriverError::NotWritten);
        assert_eq!(
            encode(&mut buf, DriverConfiguredEp::RESP_KEY, 0, &r).unwrap(),
            5
        );
        let r: ConfiguredResult = Ok(());
        assert_eq!(
            encode(&mut buf, DriverConfiguredEp::RESP_KEY, 0, &r).unwrap(),
            4
        );
    }

    #[test]
    fn host_timeout_messages_are_small() {
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let set = Some(HostTimeout::Millis(HOST_TIMEOUT_MAX_MS));
        assert_eq!(
            encode(&mut buf, HostTimeoutEp::REQ_KEY, 0, &set).unwrap(),
            9
        );
        let q: Option<HostTimeout> = None;
        assert_eq!(encode(&mut buf, HostTimeoutEp::REQ_KEY, 0, &q).unwrap(), 4);
        let r: HostTimeoutResult = Ok(HostTimeout::Millis(HOST_TIMEOUT_MAX_MS));
        assert_eq!(encode(&mut buf, HostTimeoutEp::RESP_KEY, 0, &r).unwrap(), 9);
        let r: HostTimeoutResult = Ok(HostTimeout::Off);
        assert_eq!(encode(&mut buf, HostTimeoutEp::RESP_KEY, 0, &r).unwrap(), 5);
    }

    #[test]
    fn hash_is_stable_nonzero() {
        assert_ne!(SCHEMA_HASH, 0);
        assert_eq!(SCHEMA_HASH, compute_schema_hash());
    }
}
