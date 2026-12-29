// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki host library.
//!
//! * [`Client`] — postcard-rpc style request/response + topic handling over
//!   any [`Link`] (synchronous; our own client rather than postcard-rpc's
//!   tokio `HostClient`, so the host does not depend on an async runtime and
//!   works over any datagram link, including the CAN framing).
//! * [`clock`] — per-device offset/rate estimation and tick conversion.
//! * [`motion`] — segment streaming under credit, and the bit-exact position
//!   mirror using the shared evaluator.
//! * [`relay`] — per-link reader threads with the host-relayed stop path
//!   for triggered stops.
//! * [`trigger`] — triggered moves (homing, probing) across devices.
//! * [`tmc2209`] — TMC2209 settings from physical units, applied and
//!   verified over the device's driver register bus.
//! * [`dynamic`] — call an endpoint by name with JSON values using only a
//!   dumped schema file.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod accel;
mod accel_fit;
pub mod can_discovery;
pub mod clock;
pub mod contact;
pub mod dynamic;
pub mod inflight;
pub mod lift_fit;
pub mod load_cell;
pub mod motion;
pub mod relay;
pub mod sensitivity;
pub mod tmc2209;
pub mod tmc5160;
pub mod trigger;

use kiseki_link::BlockingLink;
use kiseki_proto::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub use kiseki_time::{Clock, Joiner, Monitor, World};

/// Host-side errors.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// Link failure.
    #[error("link: {0}")]
    Link(String),
    /// A link's clock is not the time source of the hub it joins.
    #[error("every link of a hub must use the same clock (real or one virtual world)")]
    ClockMismatch,
    /// No response in time.
    #[error("timeout waiting for {0}")]
    Timeout(&'static str),
    /// Encoding failed.
    #[error("encode: {0:?}")]
    Encode(CodecError),
    /// Response body did not decode.
    #[error("decode of {0} failed")]
    Decode(&'static str),
    /// Device returned a protocol-level error.
    #[error("device wire error: {0:?}")]
    Wire(WireError),
    /// Schema hash mismatch (read from the stable identify).
    #[error(
        "device {who} runs incompatible firmware (schema hash {device:#018x}, host {host:#018x}): reflash it"
    )]
    SchemaMismatch {
        /// Reported by device.
        device: u64,
        /// Built into host.
        host: u64,
        /// The device: `` `id` (firmware version) ``.
        who: String,
    },
    /// A CAN bus is in use by another host: node ids not reset.
    #[error("{0}")]
    BusInUse(String),
    /// Protocol version mismatch.
    #[error(
        "device `{id}` runs incompatible firmware (protocol version {version}, host {PROTOCOL_VERSION}): reflash it"
    )]
    VersionMismatch {
        /// Reported by the device.
        version: u16,
        /// Device id.
        id: String,
    },
    /// Schema file problem.
    #[error("schema: {0}")]
    Schema(String),
    /// Device rejected a motion request.
    #[error("enqueue rejected: {0:?}")]
    Enqueue(EnqueueError),
    /// Device reported a fault.
    #[error("device fault: {0:?}")]
    Fault(Fault),
    /// Mirror and device disagree.
    #[error("position mismatch: device {device}, mirror {mirror} at stream tick {stream_ticks}")]
    PositionMismatch {
        /// Device position.
        device: i128,
        /// Host mirror.
        mirror: i128,
        /// Stream tick.
        stream_ticks: u32,
    },
    /// Device violated the protocol (e.g. inconsistent credit).
    #[error("protocol violation: {0}")]
    Protocol(String),
    /// Invalid argument / segment.
    #[error("invalid: {0}")]
    Invalid(String),
    /// The device's stream stopped before all segments completed, without
    /// a fault (e.g. halted by another client).
    #[error("stream stopped after {completed} of {total} segments")]
    StreamStopped {
        /// Segments completed.
        completed: usize,
        /// Segments in the stream.
        total: usize,
    },
    /// The operation was aborted by the caller (abort flag set); motion it
    /// started was stopped.
    #[error("aborted")]
    Aborted,
    /// The device's stream did not advance within the stall timeout.
    #[error("stream stalled at stream tick {stream_ticks}")]
    Stalled {
        /// Last reported stream tick.
        stream_ticks: u32,
    },
    /// The device advertises a queue depth the streamer cannot use.
    #[error("unsupported queue depth {0} (need 2..={max})", max = MAX_QUEUE_DEPTH)]
    QueueDepth(u16),
    /// Device rejected a stop-group or trigger request.
    #[error("group request rejected: {0:?}")]
    Group(GroupError),
    /// Device rejected a motor enable request.
    #[error("motor enable rejected: {0:?}")]
    Enable(EnableError),
    /// The motor's driver must be configured before this command.
    #[error(
        "motor {0}: driver not configured since the device started; run `ks-device driver setup {0} --current <A>` first"
    )]
    NotConfigured(u8),
    /// A driver register transaction failed.
    #[error("driver register access failed: {0:?}")]
    Driver(DriverError),
    /// Driver configuration or status check failed (see `tmc2209`).
    #[error("driver: {0}")]
    DriverCheck(String),
    /// A device's clock model is too old or too poor for a triggered move,
    /// even after re-syncing.
    #[error("clock model of device {device} too poor: uncertainty {uncertainty:?}")]
    ClockQuality {
        /// Device index.
        device: usize,
        /// Estimated uncertainty after re-sync.
        uncertainty: std::time::Duration,
    },
    /// Message larger than the link/device limit.
    #[error("message does not fit the {limit}-byte link/device limit")]
    TooLarge {
        /// Effective limit in bytes.
        limit: usize,
    },
}

/// Asynchronous messages from the device.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Fault topic.
    Fault(Fault),
    /// Credit topic.
    Credit(Credit),
    /// Sensor topic.
    Sensor(SensorBatch),
    /// A trigger fired.
    Triggered(Triggered),
    /// A trigger's keepalive (normally consumed by [`relay`]).
    TriggerAlive(GroupRef),
    /// A stop group's motors stopped.
    GroupStopped(GroupStopped),
    /// A response that nobody was waiting for (key bytes as received, seq, body).
    Response {
        /// Header.
        key: WireKey,
        /// Sequence number.
        seq: VarSeq,
        /// Raw body.
        body: Vec<u8>,
        /// When it was read from the link ([`BlockingLink::recv_timeout_at`];
        /// asynchronous clock samples use it).
        at: Instant,
    },
}

enum Recv {
    Timeout,
    Topic,
    Response(Header, Vec<u8>, Instant),
}

/// Longest gap between host messages to a device while a long host-side
/// wait runs (the streamer waiting on a long segment, a triggered move
/// waiting for its trigger): a fire-and-forget `kiseki/host/alive`
/// ([`Client::send_alive`]) is sent at this interval so the device's
/// host-loss timeout (at least `HOST_TIMEOUT_MIN_MS`, 1 s) never expires
/// under a healthy host. Its reply becomes an ignored [`Event::Response`].
/// PROPOSED.
pub const HOST_ALIVE_INTERVAL: Duration = Duration::from_millis(250);

/// The lifeline rule (ksk-ah7s, protocol.md "Host liveness"): every
/// period at which a session sends `kiseki/host/alive` is at most a
/// quarter of the shortest host-loss timeout a config or device accepts
/// (`HOST_TIMEOUT_MIN_MS`, 1 s). This bounds the SEND interval only: at
/// that interval three lifelines in a row could be lost or late before a
/// healthy host trips a 1 s timeout. The gap the device sees can be
/// longer where the host blocks (measured up to 260 ms while Faulted and
/// 296 ms on a device outside a homing move, at the trigger wait's setup
/// and read-back), and there two lost lifelines would already trip a 1 s
/// timeout.
pub const LIFELINE_MAX_PERIOD: Duration =
    Duration::from_millis(kiseki_proto::HOST_TIMEOUT_MIN_MS as u64 / 4);
const _: () = assert!(
    HOST_ALIVE_INTERVAL.as_millis() <= LIFELINE_MAX_PERIOD.as_millis(),
    "HOST_ALIVE_INTERVAL breaks the lifeline rule"
);

/// Most events kept; older ones are dropped (counted in
/// [`Client::events_dropped`]) when nobody drains the queue.
pub const MAX_EVENTS: usize = 1024;

/// How long the link must stay quiet before [`Client::identify`] sends its
/// request (stale input from an earlier session is discarded first).
pub const DRAIN_QUIET: Duration = Duration::from_millis(20);
/// Upper bound on that drain.
pub const DRAIN_MAX: Duration = Duration::from_millis(500);

/// Thermal reports a [`Client`] keeps until taken (4 Hz: 16 s).
pub const MAX_THERMAL_REPORTS: usize = 64;

/// Eddy-probe batches a [`Client`] keeps until taken (at most 50/s: 2 s).
pub const MAX_EDDY_PROBE_BATCHES: usize = 100;
/// Load-cell batches kept until taken (oldest dropped): 5 s at 80 SPS.
pub const MAX_LOAD_CELL_BATCHES: usize = 100;

/// Accelerometer batches a [`Client`] keeps until taken (at most about
/// 400/s at 3200 Hz: 5 s).
pub const MAX_ACCEL_BATCHES: usize = 2048;

/// A user-facing reason for an accelerometer refusal.
pub fn accel_error_text(e: AccelError) -> String {
    match e {
        AccelError::NoSuchAccel => {
            "this firmware image has no accelerometer (or not this one, or the chip lacks the rate)"
                .into()
        }
        AccelError::Busy => "a configuration is already running".into(),
        AccelError::NoChip => "no chip answers: wiring, power or chip select".into(),
        AccelError::WrongChip(id) => format!(
            "the chip id reads 0x{id:02x}, not the configured chip's ({}), or the firmware image reads another chip",
            kiseki_proto::AccelKind::ALL
                .map(|k| format!("{} 0x{:02x}", k.name(), k.chip_id()))
                .join(", ")
        ),
        AccelError::Bus => "bus error".into(),
        AccelError::NotConfigured => "not configured".into(),
        AccelError::Streaming => "it is streaming (stop it first)".into(),
        AccelError::Faulted => "the device holds a fault".into(),
        AccelError::BusShare => format!(
            "the rate needs more than {} % of the device's CAN bus (lower the sample rate)",
            kiseki_proto::ACCEL_CAN_SHARE_PCT
        ),
        AccelError::NoDuration => "a stream start needs a duration".into(),
        AccelError::TriggerArmed => {
            "a trigger is armed on the device (homing or probing): no stream until it ends".into()
        }
        AccelError::EddyProbeActive => {
            "the eddy probe on the same device is in use (its stream, a probing move or its \
             configuration): it shares the accelerometer's DMA channels, one sensor at a time; \
             try again when probing has finished"
                .into()
        }
    }
}

/// A user-facing reason for an eddy probe refusal that names the other
/// sensor ([`EddyProbeError::AccelActive`]); `None` for the others.
pub fn eddy_probe_busy_text(e: EddyProbeError) -> Option<&'static str> {
    match e {
        EddyProbeError::AccelActive => Some(
            "the accelerometer on the same device is in use (a measurement or its configuration): \
             it shares the eddy probe's DMA channels, one sensor at a time; try again when the \
             measurement has finished",
        ),
        _ => None,
    }
}

/// How long each try of a request that is asked again waits, in ms of the
/// default 500 ms of a request (in proportion with another
/// [`Client::timeout`]).
const TRIES_MS: [u32; 5] = [30, 30, 30, 60, 350];

/// A connection to one device over one link.
pub struct Client<L> {
    link: L,
    seq: u8,
    max_message: usize,
    /// Reused tx/rx buffer, sized to the link MTU.
    buf: Vec<u8>,
    events: VecDeque<Event>,
    events_dropped: u64,
    /// Thermal reports, kept apart from [`Event`]s so that operations
    /// draining events (moves, homing) never lose them.
    thermal: VecDeque<ThermalReport>,
    /// Probe batches, kept apart like `thermal`; `eddy_probe_dropped` counts
    /// batches dropped because nobody took them.
    eddy_probe: VecDeque<EddyProbeBatch>,
    eddy_probe_dropped: u64,
    /// Load-cell batches, kept apart like `eddy_probe`.
    load_cell: VecDeque<LoadCellBatch>,
    load_cell_dropped: u64,
    /// Accelerometer batches, kept apart like `thermal` (oldest dropped
    /// and counted past [`MAX_ACCEL_BATCHES`]).
    accel: VecDeque<AccelBatch>,
    accel_dropped: u64,
    /// The id of the last accelerometer stream started (wrapping; the
    /// next start uses the one after it).
    accel_stream: u8,
    clock: Clock,
    identity: Option<Identity>,
    /// `Capabilities::step_both_edges` of the last identify.
    step_both_edges: Option<bool>,
    /// A session: clock samples go out as `kiseki/host/alive` and restart
    /// the device's host-loss timer ([`Client::set_session`]).
    session: bool,
    /// The newest `group/stopped` whose cause was a lost keepalive, until
    /// taken ([`Client::take_keepalive_lost`]): kept apart from the events,
    /// which the operation that ends on the fault does not read to the end.
    keepalive_lost: Option<GroupStopped>,
    /// The inputs of the newest `StopInput` fault, until taken
    /// ([`Client::take_stop_pressed`]): kept apart from the events, which
    /// many loops drain and discard.
    stop_pressed: Option<u32>,
    /// The newest `kiseki/link/stats` reply nobody waited for (a
    /// fire-and-forget read), until taken ([`Client::take_link_stats`]):
    /// kept apart from the events, which many loops drain and discard.
    link_stats: Option<LinkStats>,
    /// See [`Client::take_asked_again`].
    asked_again: u32,
    /// Timeout for single requests.
    pub timeout: Duration,
}

impl<L: BlockingLink> Client<L>
where
    L::Error: std::fmt::Debug,
{
    /// Wrap a link.
    pub fn new(link: L) -> Self {
        let clock = link.clock();
        Self {
            max_message: link.mtu(),
            buf: vec![0; link.mtu()],
            link,
            // Random start per session: a stale reply left from an earlier
            // session (same key, small seq) is unlikely to match. Seeded
            // (deterministic) in a virtual world.
            seq: clock.random_u64().to_le_bytes()[0],
            clock,
            events: VecDeque::new(),
            events_dropped: 0,
            identity: None,
            step_both_edges: None,
            session: false,
            keepalive_lost: None,
            stop_pressed: None,
            link_stats: None,
            asked_again: 0,
            thermal: VecDeque::new(),
            eddy_probe: VecDeque::new(),
            load_cell: VecDeque::new(),
            load_cell_dropped: 0,
            eddy_probe_dropped: 0,
            accel: VecDeque::new(),
            accel_dropped: 0,
            accel_stream: 0,
            timeout: Duration::from_millis(500),
        }
    }

    /// The newest `group/stopped` with cause `KeepaliveLost` received since
    /// the last call (what the device saw of the arming: the alives it
    /// took, the last one's tick, the deadline).
    pub fn take_keepalive_lost(&mut self) -> Option<GroupStopped> {
        self.keepalive_lost.take()
    }

    /// The pressed inputs (bit `i` = input `i`) of the newest
    /// [`FaultCode::StopInput`] fault received since the last call.
    pub fn take_stop_pressed(&mut self) -> Option<u32> {
        self.stop_pressed.take()
    }

    /// The newest `kiseki/link/stats` reply received for a request sent
    /// with [`Client::send_request`] and not waited for, since the last
    /// call.
    pub fn take_link_stats(&mut self) -> Option<LinkStats> {
        self.link_stats.take()
    }

    /// Requests sent again because no answer came in time
    /// ([`Client::clock_sample`], [`Client::motor_position`]) and then
    /// answered, since the last call. A device that never answered is the
    /// error of its request instead.
    pub fn take_asked_again(&mut self) -> u32 {
        std::mem::take(&mut self.asked_again)
    }

    /// Take the link back (e.g. after reading the identity).
    pub fn into_link(self) -> L {
        self.link
    }

    /// The time source (the link's): every timestamp, timeout and sleep
    /// of code using this client goes through it.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// The link.
    pub fn link(&self) -> &L {
        &self.link
    }

    /// Largest message (header + body) this client will send: the link's
    /// MTU, lowered to the device's receive limit once [`Client::identify`]
    /// has run. Callers sizing batches or variable-size messages use this.
    pub fn max_message(&self) -> usize {
        self.max_message
    }

    fn next_seq(&mut self) -> u8 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    /// Send a request without waiting; returns its seq.
    pub fn send_request<E: EndpointId>(&mut self, req: &E::Request) -> Result<u8, HostError>
    where
        E::Request: Serialize,
    {
        let seq = self.next_seq();
        self.send_raw(E::REQ_ID, seq, req)?;
        Ok(seq)
    }

    fn send_raw<T: Serialize + ?Sized>(
        &mut self,
        key: WireKey,
        seq: u8,
        body: &T,
    ) -> Result<(), HostError> {
        self.send_raw_at(key, seq, body).map(|_| ())
    }

    /// Encode and send; returns the instant just before the link write.
    fn send_raw_at<T: Serialize + ?Sized>(
        &mut self,
        key: WireKey,
        seq: u8,
        body: &T,
    ) -> Result<Instant, HostError> {
        let limit = self.max_message;
        let buf = self.buf.get_mut(..limit).unwrap_or_default();
        let n = encode(buf, key, seq, body).map_err(|e| match e {
            CodecError::BufferTooSmall => HostError::TooLarge { limit },
            e => HostError::Encode(e),
        })?;
        self.link
            .send_at(&buf[..n])
            .map_err(|e| HostError::Link(format!("{e:?}")))
    }

    /// Publish a host -> device topic message.
    pub fn send_topic<T: TopicId>(&mut self, msg: &T::Message) -> Result<(), HostError>
    where
        T::Message: Serialize,
    {
        let seq = self.next_seq();
        self.send_raw(T::TOPIC_ID, seq, msg)
    }

    /// Send pre-encoded body bytes under `key` (used by [`dynamic`]).
    pub fn send_raw_body(&mut self, key: WireKey, body: &[u8]) -> Result<u8, HostError> {
        let seq = self.next_seq();
        let hdr = Header {
            key,
            seq_no: VarSeq::Seq1(seq),
        };
        let limit = self.max_message;
        let buf = self.buf.get_mut(..limit).unwrap_or_default();
        let hl = hdr
            .write_to_slice(buf)
            .ok_or(HostError::Encode(CodecError::BufferTooSmall))?;
        let end = hl + body.len();
        buf.get_mut(hl..end)
            .ok_or(HostError::TooLarge { limit })?
            .copy_from_slice(body);
        self.link
            .send(&buf[..end])
            .map_err(|e| HostError::Link(format!("{e:?}")))?;
        Ok(seq)
    }

    /// Receive and classify one message (topics become events; responses
    /// are returned).
    fn recv_one(&mut self, timeout: Duration) -> Result<Recv, HostError> {
        // Receive buffer: whatever the link can deliver (sized at creation).
        let buf = &mut self.buf;
        let Some((n, at)) = self
            .link
            .recv_timeout_at(buf, timeout)
            .map_err(|e| HostError::Link(format!("{e:?}")))?
        else {
            return Ok(Recv::Timeout);
        };
        let (hdr, body) = split(&buf[..n]).map_err(HostError::Encode)?;
        if hdr.key == FaultTopic::TOPIC_ID {
            let f: Fault = decode(body).map_err(|_| HostError::Decode("Fault"))?;
            if f.code == FaultCode::StopInput {
                self.stop_pressed = Some(f.detail);
            }
            self.push_event(Event::Fault(f));
        } else if hdr.key == CreditTopic::TOPIC_ID {
            let c = decode(body).map_err(|_| HostError::Decode("Credit"))?;
            self.push_event(Event::Credit(c));
        } else if hdr.key == SensorTopic::TOPIC_ID {
            let s = decode(body).map_err(|_| HostError::Decode("SensorBatch"))?;
            self.push_event(Event::Sensor(s));
        } else if hdr.key == TriggeredTopic::TOPIC_ID {
            let t = decode(body).map_err(|_| HostError::Decode("Triggered"))?;
            self.push_event(Event::Triggered(t));
        } else if hdr.key == GroupStoppedTopic::TOPIC_ID {
            let t: GroupStopped = decode(body).map_err(|_| HostError::Decode("GroupStopped"))?;
            if t.cause == StopCause::KeepaliveLost {
                self.keepalive_lost = Some(t);
            }
            self.push_event(Event::GroupStopped(t));
        } else if hdr.key == ThermalTopic::TOPIC_ID {
            let r = decode(body).map_err(|_| HostError::Decode("ThermalReport"))?;
            if self.thermal.len() >= MAX_THERMAL_REPORTS {
                self.thermal.pop_front();
            }
            self.thermal.push_back(r);
        } else if hdr.key == EddyProbeTopic::TOPIC_ID {
            let b = decode(body).map_err(|_| HostError::Decode("EddyProbeBatch"))?;
            if self.eddy_probe.len() >= MAX_EDDY_PROBE_BATCHES {
                self.eddy_probe.pop_front();
                self.eddy_probe_dropped += 1;
            }
            self.eddy_probe.push_back(b);
        } else if hdr.key == LoadCellTopic::TOPIC_ID {
            let mut b: LoadCellBatch =
                decode(body).map_err(|_| HostError::Decode("LoadCellBatch"))?;
            // `count` indexes `samples`: never more than there are.
            b.count = b.count.min(LOAD_CELL_BATCH_LEN as u8);
            if self.load_cell.len() >= MAX_LOAD_CELL_BATCHES
                && let Some(old) = self.load_cell.pop_front()
            {
                self.load_cell_dropped += u64::from(old.count);
            }
            self.load_cell.push_back(b);
        } else if hdr.key == AccelTopic::TOPIC_ID {
            let b = decode(body).map_err(|_| HostError::Decode("AccelBatch"))?;
            if self.accel.len() >= MAX_ACCEL_BATCHES {
                self.accel.pop_front();
                self.accel_dropped += 1;
            }
            self.accel.push_back(b);
        } else if hdr.key == TriggerAliveTopic::TOPIC_ID {
            let t = decode(body).map_err(|_| HostError::Decode("TriggerAlive"))?;
            self.push_event(Event::TriggerAlive(t));
        } else {
            return Ok(Recv::Response(hdr, body.to_vec(), at));
        }
        Ok(Recv::Topic)
    }

    /// Wait for the response with `key`/`seq`; other responses become events.
    pub fn wait_raw(
        &mut self,
        key: WireKey,
        seq: u8,
        what: &'static str,
    ) -> Result<Vec<u8>, HostError> {
        self.wait_raw_at(key, seq, what).map(|(b, _)| b)
    }

    /// [`Client::wait_raw`], also returning when the response was read
    /// from the link ([`BlockingLink::recv_timeout_at`]).
    pub fn wait_raw_at(
        &mut self,
        key: WireKey,
        seq: u8,
        what: &'static str,
    ) -> Result<(Vec<u8>, Instant), HostError> {
        let deadline = self.clock.now() + self.timeout;
        loop {
            let left = deadline.saturating_duration_since(self.clock.now());
            if left.is_zero() {
                return Err(HostError::Timeout(what));
            }
            let Recv::Response(hdr, body, at) = self.recv_one(left)? else {
                continue;
            };
            if hdr.seq_no == VarSeq::Seq1(seq) {
                if hdr.key == key {
                    return Ok((body, at));
                }
                if hdr.key == ERROR_KEY {
                    let e = decode(&body).map_err(|_| HostError::Decode("WireError"))?;
                    return Err(HostError::Wire(e));
                }
            }
            self.push_event(Event::Response {
                key: hdr.key,
                seq: hdr.seq_no,
                body,
                at,
            });
        }
    }

    /// Typed blocking request.
    pub fn request<E: EndpointId>(&mut self, req: &E::Request) -> Result<E::Response, HostError>
    where
        E::Request: Serialize,
        E::Response: DeserializeOwned,
    {
        let seq = self.send_request::<E>(req)?;
        let body = self.wait_raw(E::RESP_ID, seq, E::PATH)?;
        decode(&body).map_err(|_| HostError::Decode(E::PATH))
    }

    /// [`Client::request`] with its own timeout instead of
    /// [`Client::timeout`]. Returns the request's sequence number with the
    /// result; a reply that comes after the timeout is kept as an
    /// [`Event::Response`] by the next wait on this client, and
    /// [`Client::take_response`] finds it. The outer error is a failed send.
    pub fn request_within<E: EndpointId>(
        &mut self,
        req: &E::Request,
        timeout: Duration,
    ) -> Result<(u8, Result<E::Response, HostError>), HostError>
    where
        E::Request: Serialize,
        E::Response: DeserializeOwned,
    {
        let seq = self.send_request::<E>(req)?;
        let saved = std::mem::replace(&mut self.timeout, timeout);
        let body = self.wait_raw(E::RESP_ID, seq, E::PATH);
        self.timeout = saved;
        let r = body.and_then(|b| decode(&b).map_err(|_| HostError::Decode(E::PATH)));
        Ok((seq, r))
    }

    /// Take the late reply to request `seq` of `E` from the queued events
    /// (see [`Client::request_within`]), if it has arrived.
    pub fn take_response<E: EndpointId>(
        &mut self,
        seq: u8,
    ) -> Option<Result<E::Response, HostError>>
    where
        E::Response: DeserializeOwned,
    {
        let i = self.events.iter().position(|e| {
            matches!(e, Event::Response { key, seq: s, .. }
                if *key == E::RESP_ID && *s == VarSeq::Seq1(seq))
        })?;
        let Some(Event::Response { body, .. }) = self.events.remove(i) else {
            return None;
        };
        Some(decode(&body).map_err(|_| HostError::Decode(E::PATH)))
    }

    /// Typed blocking request, timed for clock sampling: returns the
    /// response, the instant right before the request's own write
    /// ([`BlockingLink::send_at`]: for a hub link inside the send lock, after
    /// any queued priority messages) and the instant the response was read
    /// ([`BlockingLink::recv_timeout_at`]).
    pub fn request_timed<E: EndpointId>(
        &mut self,
        req: &E::Request,
    ) -> Result<(E::Response, Instant, Instant), HostError>
    where
        E::Request: Serialize,
        E::Response: DeserializeOwned,
    {
        let seq = self.next_seq();
        let sent = self.send_raw_at(E::REQ_ID, seq, req)?;
        let (body, at) = self.wait_raw_at(E::RESP_ID, seq, E::PATH)?;
        let r = decode(&body).map_err(|_| HostError::Decode(E::PATH))?;
        Ok((r, sent, at))
    }

    /// Make this client a session (or not). A session's clock samples
    /// ([`Client::clock_sample`]) go out as `kiseki/host/alive`, which
    /// restarts the device's host-loss timer; otherwise they are the plain
    /// `kiseki/clock` read, which never does (ksk-ah7s, protocol.md "Host
    /// liveness"). The machine layer's clients are sessions; a debug tool
    /// that only reads a board is not, so polling it cannot keep a dead
    /// host's drivers enabled.
    pub fn set_session(&mut self, on: bool) {
        self.session = on;
    }

    /// See [`Client::set_session`].
    pub fn is_session(&self) -> bool {
        self.session
    }

    /// Take one clock sample: `(sent, tick, received)` for
    /// [`clock::ClockModel::add`]. A session's sample is also its
    /// lifeline ([`Client::set_session`]).
    ///
    /// It is asked for again when no answer comes: a link can lose one
    /// message of a device that is well. All tries together wait as long as
    /// one request ([`Client::timeout`]), so a dead device is found as fast;
    /// the first are short, because a caller may have other devices to
    /// feed. Each try has its own sequence number, so an answer that comes
    /// late is never paired with a later request's send time.
    pub fn clock_sample(&mut self) -> Result<(Instant, Tick, Instant), HostError> {
        self.ask_again(Self::clock_sample_once)
    }

    /// Where `motor` is. A read changes nothing on the device, so it is
    /// asked for again as [`Client::clock_sample`] is, within the time of
    /// one request.
    ///
    /// The answer is always to a request sent after this call began, so what
    /// it says is not older than the call (a stop that was confirmed before
    /// is in it): one to an earlier try that comes late is not used, by its
    /// sequence number.
    pub fn motor_position(&mut self, motor: u8) -> Result<PositionResult, HostError> {
        self.ask_again(|c| c.request::<Position>(&GetPosition { motor }))
    }

    /// `ask` up to five times, each a request of its own, while no answer
    /// comes; together as long as [`Client::timeout`]. Only for requests
    /// that the device may get twice.
    ///
    /// The first tries are short: a caller that streams has about 100 ms of
    /// motion queued on its devices, and a few messages in a row can be
    /// lost. They still leave room for a round trip of 20 ms. A link too
    /// slow for them gets its answer in the last.
    fn ask_again<T>(
        &mut self,
        mut ask: impl FnMut(&mut Self) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let whole = self.timeout;
        let mut r = Err(HostError::Timeout("an answer"));
        for (again, ms) in (0..).zip(TRIES_MS) {
            self.timeout = whole * ms / TRIES_MS.iter().sum();
            r = ask(self);
            if !matches!(r, Err(HostError::Timeout(_))) {
                self.asked_again += again;
                break;
            }
        }
        self.timeout = whole;
        r
    }

    fn clock_sample_once(&mut self) -> Result<(Instant, Tick, Instant), HostError> {
        let (s, t0, t1) = if self.session {
            self.request_timed::<HostAliveEp>(&())?
        } else {
            self.request_timed::<GetClock>(&())?
        };
        Ok((t0, s.tick, t1))
    }

    /// Send a clock request without waiting for the reply (the sample
    /// key of [`Client::clock_sample`]: `kiseki/host/alive` for a
    /// session); returns its sequence number.
    pub fn send_clock(&mut self) -> Result<u8, HostError> {
        if self.session {
            self.send_request::<HostAliveEp>(&())
        } else {
            self.send_request::<GetClock>(&())
        }
    }

    /// Fire-and-forget `kiseki/host/alive`: restarts the device's
    /// host-loss timer whatever the client is (an operation that keeps
    /// outputs energised on purpose: a stream, a triggered move).
    pub fn send_alive(&mut self) -> Result<u8, HostError> {
        self.send_request::<HostAliveEp>(&())
    }

    /// Process whatever is waiting (up to `timeout` for the first message).
    pub fn pump(&mut self, timeout: Duration) -> Result<(), HostError> {
        let mut t = timeout;
        loop {
            match self.recv_one(t)? {
                Recv::Timeout => break,
                Recv::Topic => {}
                Recv::Response(hdr, body, at) => self.push_event(Event::Response {
                    key: hdr.key,
                    seq: hdr.seq_no,
                    body,
                    at,
                }),
            }
            t = Duration::ZERO;
        }
        Ok(())
    }

    fn push_event(&mut self, e: Event) {
        if let Event::Response { key, body, .. } = &e
            && *key == LinkStatsEp::RESP_ID
            && let Ok(s) = decode::<LinkStats>(body)
        {
            self.link_stats = Some(s);
            return;
        }
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_front();
            self.events_dropped += 1;
        }
        self.events.push_back(e);
    }

    /// Events dropped because the queue held [`MAX_EVENTS`].
    pub fn events_dropped(&self) -> u64 {
        self.events_dropped
    }

    /// Discard all input until the link has been quiet for `quiet` (at most
    /// `max` in total). Removes replies and topics left over from an earlier
    /// session on the same device.
    pub fn drain_input(&mut self, quiet: Duration, max: Duration) -> Result<usize, HostError> {
        let mut n = 0;
        self.drain_input_with(quiet, max, |_| n += 1)?;
        Ok(n)
    }

    /// [`Client::drain_input`], showing `each` every discarded message.
    pub(crate) fn drain_input_with(
        &mut self,
        quiet: Duration,
        max: Duration,
        mut each: impl FnMut(&[u8]),
    ) -> Result<(), HostError> {
        let end = self.clock.now() + max;
        loop {
            let left = end.saturating_duration_since(self.clock.now());
            if left.is_zero() {
                return Ok(());
            }
            match self
                .link
                .recv_timeout(&mut self.buf, quiet.min(left))
                .map_err(|e| HostError::Link(format!("{e:?}")))?
            {
                Some(n) => each(self.buf.get(..n).unwrap_or_default()),
                None => return Ok(()),
            }
        }
    }

    /// Queued events, without removing them.
    pub fn peek_events(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }

    /// Next queued event.
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Drain queued events.
    pub fn drain_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    /// Identify and check the schema hash and protocol version.
    pub fn identify(&mut self) -> Result<DeviceInfo, HostError> {
        self.drain_input(DRAIN_QUIET, DRAIN_MAX)?;
        self.identify_no_drain()
    }

    /// The stable identify only ([`Identity`]: protocol version, schema
    /// hash, board hash, device id, firmware), readable from any Kiseki
    /// firmware whatever its schema. No compatibility check.
    pub fn identify_stable(&mut self) -> Result<Identity, HostError> {
        self.identify_stable_seq()?.1
    }

    /// [`Client::identify_stable`] with the request's sequence number; the
    /// outer error is a failed send.
    pub(crate) fn identify_stable_seq(
        &mut self,
    ) -> Result<(u8, Result<Identity, HostError>), HostError> {
        let seq = self.send_request::<Identify>(&())?;
        let id = self
            .wait_raw(Identify::RESP_ID, seq, Identify::PATH)
            .and_then(|body| {
                identity::decode_identity(&body).map_err(|_| HostError::Decode(Identify::PATH))
            });
        if let Ok(id) = &id {
            self.identity = Some(*id);
        }
        Ok((seq, id))
    }

    /// Discard the messages received so far that are kept outside the event
    /// queue; how many there were.
    pub(crate) fn discard_reports(&mut self) -> usize {
        let n = self.thermal.len()
            + self.eddy_probe.len()
            + self.load_cell.len()
            + self.accel.len()
            + usize::from(self.link_stats.is_some());
        self.thermal.clear();
        self.eddy_probe.clear();
        self.load_cell.clear();
        self.accel.clear();
        self.link_stats = None;
        n
    }

    /// The frozen chip id (`kiseki/chip-id`, K-924), readable from any
    /// Kiseki firmware since the message whatever its schema; no
    /// compatibility check. Older firmware answers
    /// `HostError::Wire(WireError::UnknownKey)`.
    pub fn chip_id_stable(&mut self) -> Result<ChipId, HostError> {
        let seq = self.send_request::<ChipIdEp>(&())?;
        let body = self.wait_raw(ChipIdEp::RESP_ID, seq, ChipIdEp::PATH)?;
        identity::decode_chip_id(&body)
            .map(|(c, _rest)| c)
            .map_err(|_| HostError::Decode(ChipIdEp::PATH))
    }

    /// The identity read by the last identify, if any.
    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// Whether the device steps on both edges of STEP
    /// (`Capabilities::step_both_edges`), from the last identify (asks if
    /// there was none).
    pub fn step_both_edges(&mut self) -> Result<bool, HostError> {
        match self.step_both_edges {
            Some(b) => Ok(b),
            None => Ok(self.identify_no_drain()?.caps.step_both_edges),
        }
    }

    /// [`Client::identify`] without the initial drain.
    pub(crate) fn identify_no_drain(&mut self) -> Result<DeviceInfo, HostError> {
        let id = self.identify_stable()?;
        if id.schema_hash != SCHEMA_HASH {
            return Err(HostError::SchemaMismatch {
                device: id.schema_hash,
                host: SCHEMA_HASH,
                who: format!("`{}` (firmware {})", id.device_id, id.firmware),
            });
        }
        if id.protocol_version != PROTOCOL_VERSION {
            return Err(HostError::VersionMismatch {
                version: id.protocol_version,
                id: id.device_id.to_string(),
            });
        }
        let info = self.request::<Describe>(&())?;
        if !(2..=MAX_QUEUE_DEPTH).contains(&info.caps.queue_depth) {
            return Err(HostError::QueueDepth(info.caps.queue_depth));
        }
        if usize::from(info.caps.max_message) < MIN_LINK_MESSAGE {
            return Err(HostError::Protocol(format!(
                "device max_message {} below {MIN_LINK_MESSAGE}",
                info.caps.max_message
            )));
        }
        self.max_message = self.link.mtu().min(usize::from(info.caps.max_message));
        self.step_both_edges = Some(info.caps.step_both_edges);
        Ok(info)
    }

    /// Halt: stop all motion, discard queues and scheduled toggles. Does not
    /// clear a latched fault.
    pub fn halt(&mut self) -> Result<HaltAck, HostError> {
        self.request::<HaltEp>(&Halt)
    }

    /// Clear the latched fault and re-arm the device; returns what was
    /// cleared.
    pub fn clear_fault(&mut self) -> Result<Option<Fault>, HostError> {
        Ok(self.clear_fault_ack()?.cleared)
    }

    /// [`Client::clear_fault`] with the device's whole answer.
    pub fn clear_fault_ack(&mut self) -> Result<ClearFaultAck, HostError> {
        self.request::<ClearFaultEp>(&ClearFault)
    }

    /// Energise (`true`) or release a motor's driver. Before the first step
    /// after an enable leave the driver's settle time from `EnableAck::since`
    /// (`tmc2209::ENABLE_SETTLE` for a TMC2209).
    pub fn enable_motor(&mut self, motor: u8, enable: bool) -> Result<EnableAck, HostError> {
        self.request::<MotorEnableEp>(&MotorEnable { motor, enable })?
            .map_err(|e| match e {
                EnableError::NotConfigured => HostError::NotConfigured(motor),
                e => HostError::Enable(e),
            })
    }

    /// Set (`Some`) or query (`None`) the device's host-loss timeout;
    /// returns the setting in force. `Invalid` if the device rejects the
    /// value (outside `HOST_TIMEOUT_MIN_MS..=HOST_TIMEOUT_MAX_MS`).
    pub fn host_timeout(&mut self, set: Option<HostTimeout>) -> Result<HostTimeout, HostError> {
        self.request::<HostTimeoutEp>(&set)?.map_err(|e| {
            HostError::Invalid(format!(
                "host-loss timeout {set:?} rejected ({e:?}); allowed {HOST_TIMEOUT_MIN_MS}..={HOST_TIMEOUT_MAX_MS} ms or off"
            ))
        })
    }

    /// Configure digital input `input` with MCU pull `pull` (`Some`), or
    /// release it (`None`). Returns the setting in force.
    pub fn configure_input(
        &mut self,
        input: u8,
        pull: Option<InputPull>,
    ) -> Result<Option<InputPull>, HostError> {
        self.input_config(&InputConfig {
            input,
            pull,
            stop: None,
        })
    }

    /// Configure digital input `c.input`, possibly as an emergency stop
    /// button. Returns the pull in force.
    pub fn input_config(&mut self, c: &InputConfig) -> Result<Option<InputPull>, HostError> {
        let InputConfig { input, pull, .. } = *c;
        self.request::<InputConfigEp>(c)?.map_err(|e| {
            HostError::Invalid(format!(
                "input {input}: configuration {pull:?} rejected ({e:?})"
            ))
        })
    }

    /// Take the thermal reports received so far (oldest first; at most
    /// [`MAX_THERMAL_REPORTS`] are kept).
    pub fn take_thermal(&mut self) -> Vec<ThermalReport> {
        self.thermal.drain(..).collect()
    }

    /// Configure an eddy probe (the chip is written and its ids checked;
    /// sampling starts).
    pub fn configure_eddy_probe(
        &mut self,
        c: &EddyProbeConfig,
    ) -> Result<EddyProbeChipId, HostError> {
        self.request::<EddyProbeConfigEp>(c)?.map_err(|e| {
            HostError::Invalid(format!(
                "eddy probe {}: configuration refused: {}",
                c.eddy_probe,
                match e {
                    EddyProbeError::NoSuchEddyProbe =>
                        "this firmware image has no eddy-probe bus (or not this one): rebuild with `cargo fw build --config <printer config> --device <name>`".to_string(),
                    EddyProbeError::NoChip => format!(
                        "no chip answers at 0x{:02x}: wiring, power or address",
                        c.address
                    ),
                    EddyProbeError::WrongChip(id) =>
                        format!("ids 0x{id:08x} are not an LDC1612's (0x54493055)"),
                    EddyProbeError::Bus =>
                        "I2C bus error, or this firmware image was built for other I2C bus pins \
                         than the config's (rebuild it with `cargo fw build --config <printer config> --device <name>`, \
                         which takes the bus pins from the config; the clock and pull-ups are set at run time; \
                         the device log names the pins it was built for)"
                            .to_string(),
                    e => eddy_probe_busy_text(e).map_or_else(|| format!("{e:?}"), str::to_string),
                }
            ))
        })
    }

    /// Stream every `decimate`-th sample of eddy probe `eddy_probe` (0 = off).
    pub fn eddy_probe_stream(&mut self, eddy_probe: u8, decimate: u16) -> Result<(), HostError> {
        self.request::<EddyProbeStreamEp>(&EddyProbeStream {
            eddy_probe,
            decimate,
        })?
        .map_err(|e| {
            HostError::Invalid(format!(
                "eddy probe {eddy_probe}: stream refused: {}",
                eddy_probe_busy_text(e).map_or_else(|| format!("{e:?}"), str::to_string)
            ))
        })
    }

    /// The eddy-probe task's poll timing since the previous call (each call
    /// starts a new window on the device; ksk-yr89).
    pub fn eddy_probe_stats(&mut self, probe: u8) -> Result<EddyProbeStats, HostError> {
        self.request::<EddyProbeStatsEp>(&probe)?
            .map_err(|e| HostError::Invalid(format!("eddy probe {probe}: stats refused: {e:?}")))
    }

    /// Take the eddy-probe batches received so far (oldest first).
    pub fn take_eddy_probe(&mut self) -> Vec<EddyProbeBatch> {
        self.eddy_probe.drain(..).collect()
    }

    /// Eddy-probe batches dropped because they were not taken in time.
    pub fn eddy_probe_batches_dropped(&self) -> u64 {
        self.eddy_probe_dropped
    }

    /// Configure a load cell (the device resets the chip and starts
    /// reading; readings arrive after the chip's settling time).
    pub fn configure_load_cell(&mut self, c: &LoadCellConfig) -> Result<(), HostError> {
        self.request::<LoadCellConfigEp>(c)
            .map_err(|e| no_load_cell_reader(e, c.load_cell))?
            .map_err(|e| {
                HostError::Invalid(format!(
                    "load cell {}: configuration refused: {}",
                    c.load_cell,
                    load_cell_error_text(e)
                ))
            })
    }

    /// Stream every `decimate`-th sample of load cell `load_cell` (0 = off).
    pub fn load_cell_stream(&mut self, load_cell: u8, decimate: u16) -> Result<(), HostError> {
        self.request::<LoadCellStreamEp>(&LoadCellStream {
            load_cell,
            decimate,
        })
        .map_err(|e| no_load_cell_reader(e, load_cell))?
        .map_err(|e| {
            HostError::Invalid(format!(
                "load cell {load_cell}: stream refused: {}",
                load_cell_error_text(e)
            ))
        })
    }

    /// Take the load-cell batches received so far (oldest first).
    pub fn take_load_cell(&mut self) -> Vec<LoadCellBatch> {
        self.load_cell.drain(..).collect()
    }

    /// Load-cell readings dropped because their batch was not taken in
    /// time (the readings of every batch dropped, not the batches).
    pub fn load_cell_readings_dropped(&self) -> u64 {
        self.load_cell_dropped
    }

    /// Configure an accelerometer (the chip id is checked, rate and range
    /// set); the reply comes once the device's bus job finished.
    pub fn configure_accel(&mut self, c: &AccelConfig) -> Result<AccelChipId, HostError> {
        self.request::<AccelConfigEp>(c)?.map_err(|e| {
            HostError::Invalid(format!(
                "accelerometer {}: configuration refused: {}",
                c.accel,
                accel_error_text(e)
            ))
        })
    }

    /// Start accelerometer `accel`'s stream for `seconds` (the device clamps
    /// it to [`kiseki_proto::ACCEL_STREAM_MAX_S`] and ends the stream by
    /// itself then, [`kiseki_proto::AccelStatus::TimeLimit`]; 0 is refused).
    /// Batches arrive as topics: [`Client::take_accel`].
    ///
    /// Every batch of `accel` still queued here, and every one received
    /// before the reply, belongs to an earlier stream (the device sends
    /// nothing of the new one before its reply, and the link keeps order):
    /// they are dropped, so after `Ok` [`Client::take_accel`] yields only
    /// the new stream's batches. Take the old stream's tail before
    /// starting again.
    ///
    /// Returns the stream's id, a new one at every start (wrapping
    /// `u8`): every batch of the stream carries it
    /// ([`kiseki_proto::AccelBatch::stream`]); give it to the stream's
    /// assembler ([`accel::AccelStream::with_stream`]).
    pub fn accel_start(&mut self, accel: u8, seconds: u16) -> Result<u8, HostError> {
        self.accel.retain(|b| b.accel != accel);
        let stream = self.accel_stream.wrapping_add(1);
        self.accel_stream = stream;
        let r = self.request::<AccelStreamEp>(&AccelStream {
            accel,
            on: true,
            seconds,
            stream,
        });
        self.accel.retain(|b| b.accel != accel);
        r?.map_err(|e| {
            HostError::Invalid(format!(
                "accelerometer {accel}: stream start refused: {}",
                accel_error_text(e)
            ))
        })?;
        Ok(stream)
    }

    /// [`Client::accel_stop`] without waiting for the answer.
    pub fn send_accel_stop(&mut self, accel: u8) -> Result<(), HostError> {
        self.send_request::<AccelStreamEp>(&AccelStream {
            accel,
            on: false,
            seconds: 0,
            stream: 0,
        })
        .map(|_| ())
    }

    /// Stop accelerometer `accel`'s stream (`Ok` if it was not running).
    /// Batches already received stay until taken.
    pub fn accel_stop(&mut self, accel: u8) -> Result<(), HostError> {
        self.request::<AccelStreamEp>(&AccelStream {
            accel,
            on: false,
            seconds: 0,
            stream: 0,
        })?
        .map_err(|e| {
            HostError::Invalid(format!(
                "accelerometer {accel}: stream stop refused: {}",
                accel_error_text(e)
            ))
        })
    }

    /// Take the accelerometer batches received so far (arrival order; feed
    /// them to an [`accel::AccelStream`]).
    pub fn take_accel(&mut self) -> Vec<AccelBatch> {
        self.accel.drain(..).collect()
    }

    /// Accelerometer batches dropped because they were not taken in time.
    pub fn accel_batches_dropped(&self) -> u64 {
        self.accel_dropped
    }

    /// The device's thermal resources.
    pub fn thermal_info(&mut self) -> Result<ThermalInfo, HostError> {
        self.request::<ThermalInfoEp>(&())
    }

    /// Bind a heater to its sensor and limits.
    pub fn configure_heater(&mut self, c: &HeaterConfig) -> Result<(), HostError> {
        self.request::<HeaterConfigEp>(c)?.map_err(|e| match e {
            ThermalError::NoWatchdog => HostError::Invalid(format!(
                "heater {}: the device refuses to heat because it runs no hardware watchdog \
                 (a hung motion interrupt could leave the heater on). The image was built with \
                 the watchdog off (`firmware {{ watchdog #false }}`): \
                 rebuild without that opt-out and flash (or, accepting the risk, set \
                 `heat-without-watchdog #true` on the device and rebuild with `cargo fw`)",
                c.heater
            )),
            ThermalError::WouldWeaken => HostError::Invalid(format!(
                "heater {}: the device refuses a configuration that loosens a limit while the \
                 heater is on: turn it off, then configure again",
                c.heater
            )),
            e => HostError::Invalid(format!("heater {} configuration refused: {e:?}", c.heater)),
        })
    }

    /// Set a PWM output's device-side heater link (the fan backstop).
    pub fn configure_pwm(&mut self, c: &PwmConfig) -> Result<(), HostError> {
        self.request::<PwmConfigEp>(c)?.map_err(|e| {
            HostError::Invalid(format!(
                "PWM output {} configuration refused: {e:?}",
                c.output
            ))
        })
    }

    /// Heater command (fire and forget): `duty` until device tick `until`.
    pub fn set_heater(&mut self, heater: u8, duty: u16, until: Tick) -> Result<(), HostError> {
        self.send_topic::<HeaterSetTopic>(&HeaterSet {
            heater,
            duty,
            until,
        })
    }

    /// PWM output command (fire and forget).
    pub fn set_pwm(&mut self, output: u8, duty: u16) -> Result<(), HostError> {
        self.send_topic::<PwmSetTopic>(&PwmSet { output, duty })
    }

    /// The device's addressable LED chains. A device whose image was
    /// built without the LED code answers "unknown key"
    /// ([`HostError`]'s wire error).
    pub fn led_info(&mut self) -> Result<LedInfo, HostError> {
        self.request::<LedInfoEp>(&())
    }

    /// One LED write (fire and forget; refusals are counted in
    /// [`LedInfo::refused`]).
    pub fn led_write(&mut self, w: &LedWrite) -> Result<(), HostError> {
        self.send_topic::<LedWriteTopic>(w)
    }

    /// Send `frame` (colour bytes in wire order) to `chain` in chunks of
    /// [`LED_CHUNK_BYTES`] and latch it with the last one: the chain
    /// changes in one step. An empty frame sends nothing.
    pub fn led_frame(&mut self, chain: u8, frame: &[u8]) -> Result<(), HostError> {
        let total = u16::try_from(frame.len()).unwrap_or(u16::MAX);
        let chunks = frame.chunks(LED_CHUNK_BYTES);
        let last = chunks.len().saturating_sub(1);
        for (i, c) in chunks.enumerate() {
            let mut data = [0u8; LED_CHUNK_BYTES];
            if let Some(d) = data.get_mut(..c.len()) {
                d.copy_from_slice(c);
            }
            self.led_write(&LedWrite {
                chain,
                offset: u16::try_from(i.saturating_mul(LED_CHUNK_BYTES)).unwrap_or(u16::MAX),
                len: c.len() as u8,
                data,
                show: (i == last).then_some(total),
            })?;
        }
        Ok(())
    }

    /// Levels of every digital input now (protocol 10). Unconfigured
    /// inputs read 0; `configured` says which are configured.
    pub fn read_inputs(&mut self) -> Result<InputLevels, HostError> {
        self.request::<InputReadEp>(&())
    }

    /// Mark `motor`'s driver configured ("configuration done") or not.
    pub fn set_driver_configured(&mut self, motor: u8, configured: bool) -> Result<(), HostError> {
        self.request::<DriverConfiguredEp>(&DriverConfigured { motor, configured })?
            .map_err(HostError::Driver)
    }

    /// What drives `motor`: `None` for a plain STEP/DIR driver without a
    /// register bus.
    pub fn driver_info(&mut self, motor: u8) -> Result<Option<DriverInfo>, HostError> {
        match self.request::<DriverInfoEp>(&motor)? {
            Ok(i) => Ok(Some(i)),
            Err(DriverError::NoBus) => Ok(None),
            Err(e) => Err(HostError::Driver(e)),
        }
    }

    /// Read driver register `reg` of `motor`.
    pub fn read_driver_reg(&mut self, motor: u8, reg: u8) -> Result<u32, HostError> {
        self.request::<DriverRegEp>(&DriverReg {
            motor,
            reg,
            write: None,
        })?
        .map_err(driver_reg_error)
    }

    /// Write driver register `reg` of `motor`. Success only means the
    /// datagram went out; check the chip's write counter to know it arrived.
    pub fn write_driver_reg(&mut self, motor: u8, reg: u8, value: u32) -> Result<(), HostError> {
        self.request::<DriverRegEp>(&DriverReg {
            motor,
            reg,
            write: Some(value),
        })?
        .map(|_| ())
        .map_err(driver_reg_error)
    }
}

/// A refused register job. `Busy` gets its full meaning: another job is
/// running; firmware from before the DMA-timed socket lines (ksk-exc3)
/// also answered it on a socket line while the device was not quiet.
fn driver_reg_error(e: DriverError) -> HostError {
    match e {
        DriverError::Busy => HostError::DriverCheck(
            "driver register access refused (Busy): another driver transaction is running on the device; retry (firmware built before socket lines were timed by DMA also refuses socket-line jobs while a stop group, trigger, keepalive or pin toggle is active)".into(),
        ),
        DriverError::StepEdges => HostError::DriverCheck(
            "CHOPCONF write refused (StepEdges): its dedge bit (29) does not match the firmware's `step-edges` (1 for \"both\", 0 for \"rising\")".into(),
        ),
        e => HostError::Driver(e),
    }
}

/// Resolve a device's schema file from a directory by hash, verifying it.
pub fn load_schema(dir: &std::path::Path, hash: u64) -> Result<schema_file::SchemaFile, HostError> {
    let p = dir.join(schema_file::SchemaFile::file_name(hash));
    let s = std::fs::read_to_string(&p)
        .map_err(|e| HostError::Schema(format!("{}: {e}", p.display())))?;
    let f = schema_file::SchemaFile::from_json(&s).map_err(|e| HostError::Schema(e.to_string()))?;
    if f.schema_hash != hash || f.recompute_hash() != hash {
        return Err(HostError::Schema(format!(
            "{} does not match hash {hash:#x}",
            p.display()
        )));
    }
    Ok(f)
}

/// An image without a load-cell reader does not know the load-cell
/// endpoints (`UnknownKey`): say so the way [`LoadCellError::NoSuchLoadCell`]
/// does. Other errors pass unchanged.
fn no_load_cell_reader(e: HostError, load_cell: u8) -> HostError {
    match e {
        HostError::Wire(WireError::UnknownKey) => HostError::Invalid(format!(
            "load cell {load_cell}: {}",
            load_cell_error_text(LoadCellError::NoSuchLoadCell)
        )),
        e => e,
    }
}

/// A load-cell refusal in words.
pub fn load_cell_error_text(e: LoadCellError) -> &'static str {
    match e {
        LoadCellError::NoSuchLoadCell => {
            "this firmware image has no load cell: rebuild it with `cargo fw build` from the printer config"
        }
        LoadCellError::BadParameter => "a timing parameter is out of range",
        LoadCellError::Armed => "a load-cell trigger is armed",
        LoadCellError::Faulted => "the device is faulted",
    }
}

#[cfg(test)]
mod load_cell_error_tests {
    use super::*;

    #[test]
    fn an_image_without_the_endpoint_names_the_rebuild() {
        let e = no_load_cell_reader(HostError::Wire(WireError::UnknownKey), 0);
        let HostError::Invalid(text) = e else {
            panic!("{e:?}");
        };
        assert!(
            text.contains("no load cell") && text.contains("cargo fw build"),
            "{text}"
        );
        assert!(matches!(
            no_load_cell_reader(HostError::Decode("x"), 0),
            HostError::Decode("x")
        ));
    }
}

#[cfg(test)]
mod ask_again_tests {
    use super::*;
    use kiseki_link::{BlockingLink, Link, mem::MemError};
    use kiseki_proto::{ClockSample, EndpointId, GetClock, Position, PositionReport, VarSeq};
    use kiseki_proto::{encode, split};
    use kiseki_time::Clock;
    use std::time::{Duration, Instant};

    /// Answers request `i`, for the clock or a position, after `delays[i]`
    /// (`None`: never) with the tick `i`.
    struct Slow {
        clock: Clock,
        delays: Vec<Option<Duration>>,
        due: Vec<(Instant, u8, u32, bool)>,
        sent: u32,
    }

    impl Link for Slow {
        type Error = MemError;
        fn mtu(&self) -> usize {
            64
        }
        fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
            let (h, _) = split(msg).unwrap();
            let VarSeq::Seq1(seq) = h.seq_no else {
                panic!("{h:?}")
            };
            if let Some(d) = self.delays.get(self.sent as usize).copied().flatten() {
                let pos = h.key == Position::REQ_ID;
                self.due.push((self.clock.now() + d, seq, self.sent, pos));
            }
            self.sent += 1;
            Ok(())
        }
        fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, MemError> {
            self.recv_timeout(buf, Duration::ZERO)
        }
    }

    impl BlockingLink for Slow {
        fn clock(&self) -> Clock {
            self.clock.clone()
        }
        fn recv_timeout(&mut self, buf: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
            let now = self.clock.now();
            self.due.sort();
            if self.due.first().is_none_or(|d| d.0 > now + t) {
                self.clock.sleep(t);
                return Ok(None);
            }
            let (at, seq, tick, pos) = self.due.remove(0);
            self.clock.sleep(at.saturating_duration_since(now));
            if !pos {
                return Ok(encode(buf, GetClock::RESP_ID, seq, &ClockSample { tick }).ok());
            }
            let p = PositionReport {
                motor: 0,
                tick,
                stream_ticks: 0,
                last_completed_seq: None,
                position: 0,
                moving: false,
                enabled: true,
            };
            Ok(encode(buf, Position::RESP_ID, seq, &PositionResult::Ok(p)).ok())
        }
    }

    fn client(delays: &[Option<u64>]) -> (Client<Slow>, Clock) {
        let clock = kiseki_time::World::new(1);
        let c = Client::new(Slow {
            clock: clock.clone(),
            delays: delays
                .iter()
                .map(|d| d.map(Duration::from_millis))
                .collect(),
            due: Vec::new(),
            sent: 0,
        });
        (c, clock)
    }

    /// The sample (its tick, when its request went out, its round trip), or
    /// `None`; and the time it took.
    fn run(delays: &[Option<u64>]) -> (Option<(u32, Duration, Duration)>, Duration) {
        let (mut c, clock) = client(delays);
        let (t, whole) = (clock.now(), c.timeout);
        let r = c.clock_sample();
        assert_eq!(c.timeout, whole);
        let r = match r {
            Ok((sent, tick, got)) => Some((tick, sent - t, got - sent)),
            Err(HostError::Timeout(_)) => None,
            Err(e) => panic!("{e}"),
        };
        (r, clock.elapsed(t))
    }

    #[test]
    fn it_asks_again_within_the_time_of_one_request() {
        let ms = Duration::from_millis;
        assert_eq!(run(&[Some(2)]), (Some((0, ms(0), ms(2))), ms(2)));
        // The request or its answer lost, once and twice.
        assert_eq!(run(&[None, Some(2)]), (Some((1, ms(30), ms(2))), ms(32)));
        assert_eq!(run(&[None, None, Some(2)]).0, Some((2, ms(60), ms(2))));
        // A dead device: as long as one request waits.
        assert_eq!(run(&[None; 9]), (None, ms(500)));
    }

    #[test]
    fn a_late_answer_is_not_taken_for_a_later_one() {
        let ms = Duration::from_millis;
        // The first answer comes while the second is waited for: the sample
        // is the second one, with its own round trip.
        assert_eq!(run(&[Some(40), Some(20)]).0, Some((1, ms(30), ms(20))));
        // Only the late one comes: no sample.
        assert_eq!(run(&[Some(40), None, None]), (None, ms(500)));
    }

    /// Which request's answer a position read returns, and the time it took.
    fn position(delays: &[Option<u64>]) -> (Option<u32>, Duration) {
        let (mut c, clock) = client(delays);
        let (t, whole) = (clock.now(), c.timeout);
        let r = match c.motor_position(0) {
            Ok(p) => Some(p.unwrap().tick),
            Err(HostError::Timeout("kiseki/motion/pos")) => None,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(c.timeout, whole);
        (r, clock.elapsed(t))
    }

    #[test]
    fn a_position_is_asked_for_again() {
        let ms = Duration::from_millis;
        assert_eq!(position(&[Some(2)]), (Some(0), ms(2)));
        assert_eq!(position(&[None, Some(2)]), (Some(1), ms(32)));
        assert_eq!(position(&[None, None, Some(2)]), (Some(2), ms(62)));
        assert_eq!(position(&[None, None, None, Some(2)]), (Some(3), ms(92)));
        assert_eq!(
            position(&[None, None, None, None, Some(2)]),
            (Some(4), ms(152))
        );
        // A slow link: the fourth try waits for 60 ms, the last for the rest.
        assert_eq!(position(&[Some(50); 5]), (Some(3), ms(140)));
        assert_eq!(position(&[Some(200); 5]), (Some(4), ms(350)));
        // A dead device: as long as one request waits.
        assert_eq!(position(&[None; 9]), (None, ms(500)));
        // The answer to the first try comes during the second: not used.
        assert_eq!(position(&[Some(40), Some(20)]), (Some(1), ms(50)));
        assert_eq!(position(&[Some(40), None, None]), (None, ms(500)));
    }

    #[test]
    fn requests_sent_again_are_counted_once_answered() {
        let (mut c, _) = client(&[None, None, Some(2), Some(2), None, Some(2)]);
        c.motor_position(0).unwrap().unwrap();
        assert_eq!(c.take_asked_again(), 2);
        c.motor_position(0).unwrap().unwrap();
        assert_eq!(c.take_asked_again(), 0);
        c.clock_sample().unwrap();
        assert_eq!(c.take_asked_again(), 1);
        // A dead device: the request's error says it.
        c.motor_position(0).unwrap_err();
        assert_eq!(c.take_asked_again(), 0);
    }

    /// The answer to a try given up comes during the next read, which began
    /// after it: not used either.
    #[test]
    fn a_position_is_never_older_than_its_read() {
        let (mut c, _) = client(&[Some(50), Some(5), Some(25), Some(5)]);
        assert_eq!(c.motor_position(0).unwrap().unwrap().tick, 1);
        // At 35 ms; the first answer is due at 50 ms.
        assert_eq!(c.motor_position(0).unwrap().unwrap().tick, 2);
        assert_eq!(c.motor_position(0).unwrap().unwrap().tick, 3);
    }
}
