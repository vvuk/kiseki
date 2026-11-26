// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HAL-independent device logic for Bullet firmware.
//!
//! The firmware crate for a chip family (e.g. `fw/bullet-fw-stm32`, Embassy)
//! provides the small traits [`Clock`], [`Pins`], [`StepOutput`], [`Sensors`] and an [`Outbox`] for
//! outgoing messages, feeds every received datagram to [`Device::handle`] and
//! calls [`Device::poll`] often (on a real chip, motion sampling would move to
//! a timer interrupt; `poll` catches up on all samples that are due).
//!
//! No allocation, no panics on any input: every error is a typed protocol
//! response or a [`Fault`] message.
#![no_std]
#![forbid(unsafe_code)]
#![warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects
    )
)]

use bullet_motion_eval::{Evaluator, Segment, end_state, ends_at_rest, validate};
use bullet_proto::*;
use serde::Serialize;

mod ring;
pub use ring::Ring;

#[cfg(test)]
mod tests;

/// Maximum sensors handled by fw-core. PROVISIONAL.
pub const MAX_SENSORS: usize = 2;

/// Free-running device tick counter.
pub trait Clock {
    /// Current tick (wrapping).
    fn now(&self) -> Tick;
}

/// Digital output pins.
pub trait Pins {
    /// Number of pins.
    fn pin_count(&self) -> u8;
    /// Toggle pin `pin` (< `pin_count`).
    fn toggle(&mut self, pin: u8);
}

/// Step pulse generation.
pub trait StepOutput {
    /// Emit `steps` microsteps on `motor` (sign = direction) for one sample.
    fn step(&mut self, motor: u8, steps: i32);
}

/// Raw sensors.
pub trait Sensors {
    /// Number of sensors.
    fn sensor_count(&self) -> u8;
    /// Read sensor `sensor`.
    fn read(&mut self, sensor: u8) -> u16;
}

/// Everything a board provides.
pub trait Hal: Clock + Pins + StepOutput + Sensors {}
impl<T: Clock + Pins + StepOutput + Sensors> Hal for T {}

/// Outgoing message sink full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutboxFull;

/// Sink for outgoing datagrams, grant/commit style so the device encodes
/// straight into the transport's buffer (no per-message stack buffer).
pub trait Outbox {
    /// Borrow space for one datagram (at least [`MIN_LINK_MESSAGE`] bytes,
    /// which every fixed-size device message fits).
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull>;
    /// Commit the first `len` bytes of the last grant as one datagram.
    fn commit(&mut self, len: usize);
}

/// Static device configuration.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// Board hash reported at Identify (from the board file at build time).
    pub board_hash: u64,
    /// Link this image was built for, reported at Identify.
    pub link: LinkKind,
    /// Nominal tick rate.
    pub tick_rate_hz: u32,
    /// Device ticks per motion tick.
    pub motion_tick_ticks: u32,
    /// Max segment order accepted (<= 3).
    pub max_segment_order: u8,
    /// Largest datagram the board's link and receive buffer accept (header +
    /// body), reported at Identify. A property of the link: 255 for the CAN
    /// framing, larger for e.g. USB. Clamped to at least
    /// [`MIN_LINK_MESSAGE`] in the report (a smaller link cannot carry the
    /// protocol).
    pub max_message: u16,
}

/// Any of the three enqueue requests, normalised.
#[derive(Clone, Copy, Debug)]
struct SegReq {
    motor: u8,
    seq: u8,
    start: Option<Tick>,
    end: bool,
    segment: WireSegment,
}

#[derive(Clone, Copy, Debug, Default)]
struct Queued {
    seg: Segment,
    seq: u8,
    end: bool,
}

#[derive(Debug)]
struct Motor<const Q: usize> {
    queue: Ring<Queued, Q>,
    eval: Evaluator,
    current_seq: u8,
    current_end: bool,
    active: bool,
    /// The last queued segment closed the stream.
    closed: bool,
    next_sample: Tick,
    last_sample: Tick,
    stream_ticks: u32,
    tail_position: i128,
    expected_seq: Option<u8>,
    completed: u8,
    last_completed_seq: Option<u8>,
    /// Free slots as last reported to the host (ack or Credit).
    reported_free: u16,
    /// A Credit wake-up is due.
    credit_due: bool,
}

impl<const Q: usize> Motor<Q> {
    const fn new() -> Self {
        Self {
            queue: Ring::new(),
            eval: Evaluator::new(0),
            current_seq: 0,
            current_end: false,
            active: false,
            closed: false,
            next_sample: 0,
            last_sample: 0,
            stream_ticks: 0,
            tail_position: 0,
            expected_seq: None,
            completed: 0,
            last_completed_seq: None,
            reported_free: Q as u16,
            credit_due: false,
        }
    }

    fn stop(&mut self) {
        // Only a motor that had something to stop changes its credit state.
        if self.active || !self.queue.is_empty() {
            self.credit_due = true;
        }
        self.queue.clear();
        self.eval.stop();
        self.active = false;
        self.closed = false;
        self.tail_position = self.eval.position();
        self.expected_seq = None;
    }

    fn free(&self) -> u16 {
        Q.saturating_sub(self.queue.len()) as u16
    }

    /// After a completion: wake the host once half the queue came free
    /// since its last report.
    fn note_completion(&mut self) {
        let step = (Q / 2).max(1) as u16;
        if self.free() >= self.reported_free.saturating_add(step) {
            self.credit_due = true;
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct SensorState {
    interval: u32,
    next: Tick,
    first: Tick,
    fill: usize,
    buf: [u16; SENSOR_BATCH_LEN],
}

/// Diagnostic counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Messages that could not be queued for sending.
    pub tx_dropped: u32,
    /// Requests that failed to decode or had unknown keys.
    pub bad_messages: u32,
}

/// The device: `M` motors, segment queue depth `Q`, `P` scheduled toggles.
#[derive(Debug)]
pub struct Device<H, const M: usize, const Q: usize, const P: usize> {
    hal: H,
    cfg: Config,
    motors: [Motor<Q>; M],
    pins: [Option<(u8, Tick)>; P],
    sensors: [SensorState; MAX_SENSORS],
    fault: Option<Fault>,
    pending_faults: Ring<Fault, 4>,
    topic_seq: u8,
    counters: Counters,
}

impl<H: Hal, const M: usize, const Q: usize, const P: usize> Device<H, M, Q, P> {
    /// Create a device.
    pub fn new(hal: H, cfg: Config) -> Self {
        const {
            assert!(
                Q <= MAX_QUEUE_DEPTH as usize,
                "queue depth above MAX_QUEUE_DEPTH"
            );
            assert!(Q >= 2, "queue depth below 2 cannot stream");
            assert!(M <= 255 && P <= 255, "motor/pin-slot counts must fit u8");
        }
        Self {
            hal,
            cfg,
            motors: [const { Motor::new() }; M],
            pins: [None; P],
            sensors: [SensorState::default(); MAX_SENSORS],
            fault: None,
            pending_faults: Ring::new(),
            topic_seq: 0,
            counters: Counters::default(),
        }
    }

    /// Board access.
    pub fn hal(&self) -> &H {
        &self.hal
    }

    /// Mutable board access.
    pub fn hal_mut(&mut self) -> &mut H {
        &mut self.hal
    }

    /// Latched fault, if any.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// Diagnostic counters.
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Whether `motor` has a stream: running or with queued segments.
    /// Board code uses it for the enable pin (the protocol has no
    /// motor-enable concept yet). `false` for a motor that does not exist.
    pub fn motor_busy(&self, motor: u8) -> bool {
        self.motors
            .get(usize::from(motor))
            .is_some_and(|m| m.active || !m.queue.is_empty())
    }

    /// Raise a fault detected by board code (for example a step burst the
    /// board cannot emit in one motion tick). Same handling as a fault
    /// raised inside fw-core: severity >= `StopMotion` stops all motion and
    /// latches; the `Fault` message goes out on the next `poll` or `handle`.
    pub fn raise_fault(&mut self, f: Fault) {
        self.raise(f);
    }

    /// Capabilities advertised by this device.
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            tick_rate_hz: self.cfg.tick_rate_hz,
            motion_tick_ticks: self.cfg.motion_tick_ticks,
            max_segment_order: self.cfg.max_segment_order.min(3),
            motors: M as u8,
            queue_depth: Q as u16,
            pins: self.hal.pin_count(),
            pin_schedule_depth: P as u8,
            sensors: self.hal.sensor_count().min(MAX_SENSORS as u8),
            max_message: self.cfg.max_message.max(MIN_LINK_MESSAGE as u16),
        }
    }

    // ------------------------------------------------------------ dispatch

    /// Handle one received datagram, sending the response to `out`.
    pub fn handle(&mut self, msg: &[u8], out: &mut impl Outbox) {
        let Ok((hdr, body)) = split(msg) else {
            self.counters.bad_messages = self.counters.bad_messages.saturating_add(1);
            return;
        };
        let k = &hdr.key;
        if key_matches(k, Identify::REQ_KEY) {
            let info = DeviceInfo {
                schema_hash: SCHEMA_HASH,
                protocol_version: PROTOCOL_VERSION,
                board_hash: self.cfg.board_hash,
                link: self.cfg.link,
                caps: self.capabilities(),
            };
            self.reply(out, &hdr, Identify::RESP_KEY, &info);
        } else if key_matches(k, GetClock::REQ_KEY) {
            let s = ClockSample {
                tick: self.hal.now(),
            };
            self.reply(out, &hdr, GetClock::RESP_KEY, &s);
        } else if key_matches(k, ScheduleToggleEp::REQ_KEY) {
            match decode::<ScheduleToggle>(body) {
                Ok(r) => {
                    let res = self.schedule_toggle(r);
                    self.reply(out, &hdr, ScheduleToggleEp::RESP_KEY, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, ConfigureSensor::REQ_KEY) {
            match decode::<SensorConfig>(body) {
                Ok(r) => {
                    let res = self.configure_sensor(r);
                    self.reply(out, &hdr, ConfigureSensor::RESP_KEY, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, StartStream::REQ_KEY) {
            match decode::<StreamStart>(body) {
                Ok(r) => {
                    let req = SegReq {
                        motor: r.motor,
                        seq: r.seq,
                        start: Some(r.start),
                        end: r.end,
                        segment: r.segment,
                    };
                    let res = self.enqueue(req);
                    self.reply(out, &hdr, StartStream::RESP_KEY, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, Enqueue::REQ_KEY) || key_matches(k, EnqueueEnd::REQ_KEY) {
            let end = key_matches(k, EnqueueEnd::REQ_KEY);
            let resp = if end {
                EnqueueEnd::RESP_KEY
            } else {
                Enqueue::RESP_KEY
            };
            match decode::<EnqueueSegment>(body) {
                Ok(r) => {
                    let req = SegReq {
                        motor: r.motor,
                        seq: r.seq,
                        start: None,
                        end,
                        segment: r.segment,
                    };
                    let res = self.enqueue(req);
                    self.reply(out, &hdr, resp, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, Position::REQ_KEY) {
            match decode::<GetPosition>(body) {
                Ok(r) => {
                    let res = self.position(r.motor);
                    self.reply(out, &hdr, Position::RESP_KEY, &res);
                }
                Err(_) => self.wire_error(out, &hdr, WireError::DeserFailed),
            }
        } else if key_matches(k, HaltEp::REQ_KEY) {
            self.halt();
            let ack = HaltAck {
                tick: self.hal.now(),
            };
            self.reply(out, &hdr, HaltEp::RESP_KEY, &ack);
        } else if key_matches(k, ClearFaultEp::REQ_KEY) {
            let cleared = self.clear_fault();
            let ack = ClearFaultAck {
                tick: self.hal.now(),
                cleared,
            };
            self.reply(out, &hdr, ClearFaultEp::RESP_KEY, &ack);
        } else {
            self.wire_error(out, &hdr, WireError::UnknownKey);
        }
        // Faults raised while handling go out right away.
        self.flush_faults(out);
    }

    fn reply<T: Serialize>(&mut self, out: &mut impl Outbox, req: &VarHeader, key: Key, body: &T) {
        let mut vk = VarKey::Key8(key);
        vk.shrink_to(req.key.kind());
        let hdr = VarHeader {
            key: vk,
            seq_no: req.seq_no,
        };
        let _ = self.send_with(out, &hdr, body);
    }

    fn wire_error(&mut self, out: &mut impl Outbox, req: &VarHeader, e: WireError) {
        self.counters.bad_messages = self.counters.bad_messages.saturating_add(1);
        self.reply(out, req, ERROR_KEY, &e);
    }

    fn publish<T: Serialize>(&mut self, out: &mut impl Outbox, key: Key, body: &T) -> bool {
        let mut vk = VarKey::Key8(key);
        vk.shrink_to(KEY_KIND);
        let hdr = VarHeader {
            key: vk,
            seq_no: VarSeq::Seq1(self.topic_seq),
        };
        self.topic_seq = self.topic_seq.wrapping_add(1);
        self.send_with(out, &hdr, body)
    }

    /// Returns whether the message was handed to the outbox.
    fn send_with<T: Serialize>(
        &mut self,
        out: &mut impl Outbox,
        hdr: &VarHeader,
        body: &T,
    ) -> bool {
        let ok = match out.grant() {
            Ok(buf) => match encode_with_header(buf, hdr, body) {
                Ok(n) => {
                    out.commit(n);
                    true
                }
                Err(_) => false,
            },
            Err(OutboxFull) => false,
        };
        if !ok {
            self.counters.tx_dropped = self.counters.tx_dropped.saturating_add(1);
        }
        ok
    }

    // ------------------------------------------------------------ handlers

    fn schedule_toggle(&mut self, r: ScheduleToggle) -> ToggleResult {
        if self.fault.is_some() {
            return Err(PinError::Faulted);
        }
        if r.pin >= self.hal.pin_count() {
            return Err(PinError::NoSuchPin);
        }
        if tick_diff(r.tick, self.hal.now()) < 0 {
            return Err(PinError::InPast);
        }
        let slot = self
            .pins
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(PinError::ScheduleFull)?;
        *slot = Some((r.pin, r.tick));
        Ok(())
    }

    fn configure_sensor(&mut self, r: SensorConfig) -> SensorResult {
        let n = usize::from(self.hal.sensor_count()).min(MAX_SENSORS);
        let s = self
            .sensors
            .get_mut(usize::from(r.sensor))
            .filter(|_| usize::from(r.sensor) < n);
        let s = s.ok_or(SensorError::NoSuchSensor)?;
        let now = self.hal.now();
        *s = SensorState {
            interval: r.interval_ticks,
            next: now,
            first: now,
            ..SensorState::default()
        };
        Ok(())
    }

    fn enqueue(&mut self, r: SegReq) -> EnqueueResult {
        if self.fault.is_some() {
            return Err(EnqueueError::Faulted);
        }
        let now = self.hal.now();
        let max_order = self.cfg.max_segment_order;
        let m = self
            .motors
            .get_mut(usize::from(r.motor))
            .ok_or(EnqueueError::NoSuchMotor)?;
        let idle = !m.active && m.queue.is_empty();
        // A start segment on an idle motor (re)sets the sequence, whatever
        // ended the previous stream (clean stop, halt, clear-fault).
        let restart = idle && r.start.is_some();
        // A start on a busy motor is a plain rejection: it never touches the
        // running stream or latches a fault, whatever its sequence number.
        if r.start.is_some() && !idle {
            return Err(EnqueueError::BadStart);
        }
        if let Some(exp) = m.expected_seq
            && !restart
            && r.seq != exp
        {
            let f = Fault {
                source: FaultSource::Motor(r.motor),
                code: FaultCode::SequenceGap,
                severity: Severity::StopMotion,
                tick: now,
                detail: (u32::from(exp) << 16) | u32::from(r.seq),
            };
            self.raise(f);
            return Err(EnqueueError::SequenceGap {
                expected: exp,
                got: r.seq,
            });
        }
        if m.queue.is_full() {
            return Err(EnqueueError::QueueFull);
        }
        let seg = Segment {
            duration: r.segment.duration,
            d1: r.segment.d1,
            d2: r.segment.d2,
            d3: r.segment.d3,
        };
        if seg.order() > max_order || validate(m.tail_position, &seg).is_err() {
            return Err(EnqueueError::BadSegment);
        }
        let start = r.start;
        match (idle, start) {
            (true, Some(t)) => {
                if tick_diff(t, now) < 0 {
                    return Err(EnqueueError::StartInPast);
                }
            }
            (false, None) if !m.closed => {}
            _ => return Err(EnqueueError::BadStart),
        }
        let end = end_state(m.tail_position, &seg).map_err(|_| EnqueueError::BadSegment)?;
        let is_end = r.end;
        if is_end && !ends_at_rest(&end) {
            return Err(EnqueueError::EndNotAtRest);
        }
        let q = Queued {
            seg,
            seq: r.seq,
            end: is_end,
        };
        if m.queue.push(q).is_err() {
            return Err(EnqueueError::QueueFull);
        }
        if let (true, Some(t)) = (idle, start) {
            m.active = true;
            m.next_sample = t;
            m.last_sample = t;
            m.stream_ticks = 0;
        }
        m.closed = is_end;
        m.tail_position = end.position;
        m.expected_seq = Some(r.seq.wrapping_add(1));
        m.reported_free = m.free();
        Ok(EnqueueAck {
            free: m.free(),
            completed: m.completed,
        })
    }

    fn position(&self, motor: u8) -> PositionResult {
        let m = self
            .motors
            .get(usize::from(motor))
            .ok_or(MotorError::NoSuchMotor)?;
        Ok(PositionReport {
            motor,
            tick: if m.active {
                m.last_sample
            } else {
                self.hal.now()
            },
            stream_ticks: m.stream_ticks,
            last_completed_seq: m.last_completed_seq,
            position: m.eval.position(),
            moving: m.active,
        })
    }

    /// Immediate halt: discard queues and scheduled toggles. A latched fault
    /// stays latched (see [`Device::clear_fault`]).
    pub fn halt(&mut self) {
        for m in &mut self.motors {
            m.stop();
        }
        self.pins = [None; P];
    }

    /// Clear the latched fault (re-arm), returning it. Motion is already
    /// stopped while a fault is latched.
    pub fn clear_fault(&mut self) -> Option<Fault> {
        self.fault.take()
    }

    fn raise(&mut self, f: Fault) {
        if f.severity >= Severity::StopMotion {
            for m in &mut self.motors {
                m.stop();
            }
            self.pins = [None; P];
            if self.fault.is_none() {
                self.fault = Some(f);
            }
        }
        if self.pending_faults.push(f).is_err() {
            self.counters.tx_dropped = self.counters.tx_dropped.saturating_add(1);
        }
    }

    fn flush_faults(&mut self, out: &mut impl Outbox) {
        while let Some(f) = self.pending_faults.pop() {
            let _ = self.publish(out, FaultTopic::TOPIC_KEY, &f);
        }
    }

    // ------------------------------------------------------------ poll

    /// Run everything that is due at the current tick.
    pub fn poll(&mut self, out: &mut impl Outbox) {
        let now = self.hal.now();
        self.run_pins(now);
        self.run_motion(now);
        self.run_sensors(now, out);
        self.flush_faults(out);
        for i in 0..M {
            let Some(m) = self.motors.get_mut(i) else {
                continue;
            };
            if m.credit_due {
                let c = Credit {
                    motor: i as u8,
                    free: m.free(),
                    completed: m.completed,
                };
                // Only a Credit that went out counts as reported; otherwise
                // it is retried on the next poll.
                if self.publish(out, CreditTopic::TOPIC_KEY, &c)
                    && let Some(m) = self.motors.get_mut(i)
                {
                    m.credit_due = false;
                    m.reported_free = c.free;
                }
            }
        }
    }

    fn run_pins(&mut self, now: Tick) {
        for slot in &mut self.pins {
            if let Some((pin, t)) = *slot
                && tick_diff(now, t) >= 0
            {
                self.hal.toggle(pin);
                *slot = None;
            }
        }
    }

    fn run_motion(&mut self, now: Tick) {
        let mt = self.cfg.motion_tick_ticks.max(1);
        for i in 0..M {
            let mut fault = None;
            if let Some(m) = self.motors.get_mut(i) {
                while m.active && tick_diff(now, m.next_sample) >= 0 {
                    if m.eval.is_idle() {
                        let Some(q) = m.queue.pop() else {
                            // Unreachable by construction (we stop or fault at
                            // segment end), kept as a defensive stop.
                            m.active = false;
                            break;
                        };
                        if m.eval.load(&q.seg).is_err() {
                            // Cannot happen: validated at enqueue from tail.
                            m.active = false;
                            break;
                        }
                        m.current_seq = q.seq;
                        m.current_end = q.end;
                    }
                    let Some(s) = m.eval.tick() else { break };
                    if s.steps != 0 {
                        self.hal.step(i as u8, s.steps);
                    }
                    m.last_sample = m.next_sample;
                    m.next_sample = m.next_sample.wrapping_add(mt);
                    m.stream_ticks = m.stream_ticks.wrapping_add(1);
                    if s.segment_done {
                        m.completed = m.completed.wrapping_add(1);
                        m.last_completed_seq = Some(m.current_seq);
                        m.note_completion();
                        if m.queue.is_empty() {
                            // Clean stop only after a segment flagged End
                            // (which enqueue checked ends at rest); anything
                            // else running dry is an underrun.
                            if !m.current_end {
                                fault = Some(Fault {
                                    source: FaultSource::Motor(i as u8),
                                    code: FaultCode::QueueUnderrun,
                                    severity: Severity::StopMotion,
                                    tick: m.last_sample,
                                    detail: u32::from(m.current_seq),
                                });
                            }
                            m.active = false;
                            m.closed = false;
                            m.credit_due = true;
                            // Drops the residual (<= END_D1_TOLERANCE)
                            // velocity of an end segment; position stays.
                            m.eval.stop();
                            break;
                        }
                    }
                }
            }
            if let Some(f) = fault {
                self.raise(f);
            }
        }
    }

    fn run_sensors(&mut self, now: Tick, out: &mut impl Outbox) {
        let n = usize::from(self.hal.sensor_count()).min(MAX_SENSORS);
        for i in 0..n {
            let Some(s) = self.sensors.get(i).copied() else {
                continue;
            };
            if s.interval == 0 || tick_diff(now, s.next) < 0 {
                continue;
            }
            let v = self.hal.read(i as u8);
            let mut s = s;
            if s.fill == 0 {
                s.first = s.next;
            }
            if let Some(slot) = s.buf.get_mut(s.fill) {
                *slot = v;
            }
            s.fill = s.fill.saturating_add(1);
            s.next = s.next.wrapping_add(s.interval);
            if s.fill >= SENSOR_BATCH_LEN {
                let b = SensorBatch {
                    sensor: i as u8,
                    first_tick: s.first,
                    interval_ticks: s.interval,
                    samples: s.buf,
                };
                s.fill = 0;
                let _ = self.publish(out, SensorTopic::TOPIC_KEY, &b);
            }
            if let Some(slot) = self.sensors.get_mut(i) {
                *slot = s;
            }
        }
    }
}
