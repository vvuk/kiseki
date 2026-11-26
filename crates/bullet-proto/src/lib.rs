// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bullet wire protocol: the single schema shared by host and devices.
//!
//! All messages are `postcard`-encoded Rust types. Request/response pairs and
//! one-way streams are declared as `postcard-rpc` endpoints and topics, which
//! gives every message a key derived from its path *and* its type schema.
//!
//! # Message framing on a link
//!
//! Each datagram on a link is one `postcard-rpc` [`VarHeader`] (1 discriminant
//! byte + key + sequence number) followed by the postcard body. Bullet uses
//! 1-byte keys and 1-byte sequence numbers by default ([`KEY_KIND`],
//! 3 header bytes in total); a unit test proves the 1-byte keys are
//! collision-free for this schema. Devices accept any key width.
//!
//! # Schema hash
//!
//! [`SCHEMA_HASH`] is an FNV-1a-64 over every endpoint/topic path and key in
//! a fixed order. The device reports it in [`DeviceInfo`]; the host looks up
//! the matching schema file (see the `std` feature and the
//! `bullet-schema-dump` binary). Small chips do not store the schema.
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
pub const PROTOCOL_VERSION: u16 = 0;

/// Default key width used by both sides when *sending*.
pub const KEY_KIND: VarKeyKind = VarKeyKind::Key1;

/// Maximum encoded message (header + body) any Bullet message may occupy.
/// Chosen to fit the CAN framing's 1-byte length field. PROVISIONAL.
pub const MAX_MESSAGE: usize = 255;

/// Number of samples carried in one [`SensorBatch`]. PROVISIONAL.
pub const SENSOR_BATCH_LEN: usize = 8;

/// Device tick, wrapping `u32` on the wire.
pub type Tick = u32;

/// Signed distance `a - b` between two wrapping ticks.
pub const fn tick_diff(a: Tick, b: Tick) -> i32 {
    a.wrapping_sub(b) as i32
}

// ---------------------------------------------------------------- identify

/// Device capability tier.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Sensors and pins only.
    Sensor,
    /// Motion (steppers) plus sensors/pins.
    Motion,
    /// Everything, including heavier features.
    Full,
}

/// What the device can do. Sent in response to [`Identify`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Capability tier.
    pub tier: Tier,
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
    /// Largest message the device accepts (header + body).
    pub max_message: u16,
}

/// Response to [`Identify`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    /// [`SCHEMA_HASH`] the firmware was built with.
    pub schema_hash: u64,
    /// [`PROTOCOL_VERSION`] the firmware was built with.
    pub protocol_version: u16,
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
/// `bullet-motion-eval`). PROVISIONAL widths: i64 Q32.32 microsteps per
/// motion tick^k, relying on postcard zig-zag varints for compactness;
/// u32 duration in motion ticks.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireSegment {
    /// Duration in motion ticks (>= 1).
    pub duration: u32,
    /// First forward difference, Q32.32 microsteps/tick.
    pub d1: i64,
    /// Second forward difference.
    pub d2: i64,
    /// Third forward difference.
    pub d3: i64,
}

/// Append a segment to a motor's queue.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnqueueSegment {
    /// Motor index.
    pub motor: u8,
    /// Per-motor segment sequence number (wrapping u16). Must be exactly
    /// previous + 1; a gap is a fault.
    pub seq: u16,
    /// Absolute start tick: required on the first segment of a stream
    /// (motor idle), forbidden otherwise.
    pub start: Option<Tick>,
    /// The segment.
    pub segment: WireSegment,
}

/// Successful enqueue: current credit state.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnqueueAck {
    /// Free queue slots after this enqueue.
    pub free: u16,
    /// Total segments this motor has completed since boot (wrapping).
    pub completed: u32,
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
        expected: u16,
        /// Received seq.
        got: u16,
    },
    /// Segment exceeds documented evaluator ranges or order.
    BadSegment,
    /// `start` missing on a new stream, or present mid-stream.
    BadStart,
    /// Start tick is already in the past.
    StartInPast,
    /// Device is faulted; halt to clear.
    Faulted,
}

/// Credit / progress report (device -> host topic), sent when segments
/// complete.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credit {
    /// Motor index.
    pub motor: u8,
    /// Free queue slots.
    pub free: u16,
    /// Total completed segments (wrapping).
    pub completed: u32,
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
    pub last_completed_seq: Option<u16>,
    /// Position, Q32.32 microsteps.
    pub position: i64,
    /// True if a stream is active.
    pub moving: bool,
}

/// Motor error for non-enqueue requests.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotorError {
    /// No such motor.
    NoSuchMotor,
}

/// Request: immediate halt. Discards all queues and scheduled toggles,
/// stops motion where it is, and clears a latched fault.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Halt;

/// Halt acknowledgement.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HaltAck {
    /// Device tick when halted.
    pub tick: Tick,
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
}

/// Fault severity, ordered from mildest.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Informational; nothing stopped.
    Warning,
    /// Host should pause the job.
    Pause,
    /// Device stopped all motion; halt required.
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

endpoints! {
    list = ENDPOINT_LIST;
    | EndpointTy      | RequestTy      | ResponseTy                           | Path                 |
    | ----------      | ---------      | ----------                           | ----                 |
    | Identify        | ()             | DeviceInfo                           | "bullet/identify"    |
    | GetClock        | ()             | ClockSample                          | "bullet/clock"       |
    | ScheduleToggleEp| ScheduleToggle | ToggleResult | "bullet/pin/toggle"  |
    | ConfigureSensor | SensorConfig   | SensorResult | "bullet/sensor/cfg"  |
    | Enqueue         | EnqueueSegment | EnqueueResult | "bullet/motion/enq"  |
    | Position        | GetPosition    | PositionResult | "bullet/motion/pos"  |
    | HaltEp          | Halt           | HaltAck                              | "bullet/halt"        |
}

topics! {
    list = TOPICS_OUT_LIST;
    direction = TopicDirection::ToClient;
    | TopicTy         | MessageTy      | Path                   |
    | -------         | ---------      | ----                   |
    | FaultTopic      | Fault          | "bullet/fault"         |
    | CreditTopic     | Credit         | "bullet/motion/credit" |
    | SensorTopic     | SensorBatch    | "bullet/sensor/batch"  |
}

topics! {
    list = TOPICS_IN_LIST;
    direction = TopicDirection::ToServer;
    | TopicTy         | MessageTy      | Path                   |
    | -------         | ---------      | ----                   |
}

/// Key of the postcard-rpc standard error message (used for unknown keys
/// and undecodable requests).
pub const ERROR_KEY: Key = postcard_rpc::standard_icd::ERROR_KEY;
pub use postcard_rpc::standard_icd::WireError;

/// Every Bullet key, in schema-hash order: (path, key). Request and response
/// keys of an endpoint are listed separately with "/req" and "/resp".
pub const ALL_KEYS: [(&str, Key); 17] = [
    (Identify::PATH, Identify::REQ_KEY),
    (Identify::PATH, Identify::RESP_KEY),
    (GetClock::PATH, GetClock::REQ_KEY),
    (GetClock::PATH, GetClock::RESP_KEY),
    (ScheduleToggleEp::PATH, ScheduleToggleEp::REQ_KEY),
    (ScheduleToggleEp::PATH, ScheduleToggleEp::RESP_KEY),
    (ConfigureSensor::PATH, ConfigureSensor::REQ_KEY),
    (ConfigureSensor::PATH, ConfigureSensor::RESP_KEY),
    (Enqueue::PATH, Enqueue::REQ_KEY),
    (Enqueue::PATH, Enqueue::RESP_KEY),
    (Position::PATH, Position::REQ_KEY),
    (Position::PATH, Position::RESP_KEY),
    (HaltEp::PATH, HaltEp::REQ_KEY),
    (HaltEp::PATH, HaltEp::RESP_KEY),
    (FaultTopic::PATH, FaultTopic::TOPIC_KEY),
    (CreditTopic::PATH, CreditTopic::TOPIC_KEY),
    (SensorTopic::PATH, SensorTopic::TOPIC_KEY),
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

/// Decode a body.
pub fn decode<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, CodecError> {
    postcard::from_bytes(body).map_err(|_| CodecError::BadBody)
}

/// Does header key `k` match `key` (compared at the header's key width)?
pub fn key_matches(k: &VarKey, key: Key) -> bool {
    *k == VarKey::Key8(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_keys_unique_per_direction() {
        // Host -> device: request keys. Device -> host: response + topic keys.
        let host_to_dev = [0usize, 2, 4, 6, 8, 10, 12];
        let mut dev_to_host: [Key; 11] = [ERROR_KEY; 11];
        for (i, idx) in [1usize, 3, 5, 7, 9, 11, 13, 14, 15, 16].iter().enumerate() {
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
            start: None,
            segment: WireSegment {
                duration: 100,
                d1: 1 << 31,
                d2: -12345,
                d3: 7,
            },
        };
        let mut buf = [0u8; MAX_MESSAGE];
        let n = encode(&mut buf, Enqueue::REQ_KEY, 9, &msg).unwrap();
        let (hdr, body) = split(&buf[..n]).unwrap();
        assert!(key_matches(&hdr.key, Enqueue::REQ_KEY));
        assert_eq!(hdr.seq_no, VarSeq::Seq1(9));
        assert_eq!(decode::<EnqueueSegment>(body).unwrap(), msg);
    }

    #[test]
    fn max_messages_fit() {
        let mut buf = [0u8; MAX_MESSAGE];
        let worst = EnqueueSegment {
            motor: u8::MAX,
            seq: u16::MAX,
            start: Some(u32::MAX),
            segment: WireSegment {
                duration: u32::MAX,
                d1: i64::MIN,
                d2: i64::MIN,
                d3: i64::MIN,
            },
        };
        assert!(encode(&mut buf, Enqueue::REQ_KEY, 0, &worst).unwrap() <= MAX_MESSAGE);
        let batch = SensorBatch {
            sensor: 255,
            first_tick: u32::MAX,
            interval_ticks: u32::MAX,
            samples: [u16::MAX; SENSOR_BATCH_LEN],
        };
        assert!(encode(&mut buf, SensorTopic::TOPIC_KEY, 0, &batch).unwrap() <= MAX_MESSAGE);
    }

    #[test]
    fn hash_is_stable_nonzero() {
        assert_ne!(SCHEMA_HASH, 0);
        assert_eq!(SCHEMA_HASH, compute_schema_hash());
    }
}
