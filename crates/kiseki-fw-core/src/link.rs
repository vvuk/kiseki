// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! L, the link core: request decode and routing, replies for L-owned
//! requests, configuration and identity, stream bookkeeping (expected
//! sequence, tail position, closed) and the producer side of the segment
//! rings, driver and eddy probe jobs, eddy probe sampling and batches, input
//! configuration, and the single publisher of `Fault` records (user
//! decision 2026-11-28) and of H's messages
//! (`docs/firmware-contexts-proposal.md` sections 2 and 3).
//!
//! Requests owned by M or H are forwarded as commands; the owner answers.
//! Nothing L does for a request needs M to be held off: decode, checks
//! against published words, serialisation and clock reads are L's.

use crate::Leds;
use crate::eddy_probe::{self, EddyProbeState, PendingEddyProbe};
use crate::house::HouseCmd;
use crate::motion::{MotionCmd, heaters_safe};
use crate::ring::Ring;
use crate::shared::{
    ACTIVE, ENABLED, EddyProbeSnap, G_IN_USE, G_PINS, HouseMsg, LinkPort, STOP_HALT, STOP_HEAT,
    STOP_MOTION, STOP_RELEASE, TopicSeq,
};
use crate::{
    BOOTLOADER_REBOOT_DELAY_MS, Clock, Config, DeviceIdentity, DriverJob, EddyProbeJob, EddyProbes,
    MAX_EDDY_PROBES, MAX_GROUPS, MAX_SENSORS, Outbox, Pins, Queued, Sensors, StepOutput, Thermal,
    send_topic_with, send_with,
};
use kiseki_motion_eval::{
    EvalError, Prepared, Segment, State, ends_at_rest, prepare, prepared_end_state,
};
use kiseki_proto::*;
use serde::Serialize;

/// Tries `sync_epoch` gives M to finish writing a stop position (a few
/// stores) before the enqueue is refused as retryable.
const SYNC_EPOCH_TRIES: usize = 64;

/// What L needs of the board.
pub trait LinkHal:
    Clock + Pins + StepOutput + Sensors + DeviceIdentity + Thermal + EddyProbes + Leds
{
}
impl<T: Clock + Pins + StepOutput + Sensors + DeviceIdentity + Thermal + EddyProbes + Leds> LinkHal
    for T
{
}

#[derive(Debug, Clone, Copy)]
struct PendingDriver {
    hdr: Header,
    job: DriverJob,
    taken: bool,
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

/// The wide arithmetic of one segment request ([`prepare`] and
/// [`prepared_end_state`]), done by the receiving task before it takes the
/// device lock (`docs/motion.md` "Validation at enqueue").
///
/// Pure: a function of the motor, the tail position it was computed at and
/// the segment. The hand-over under the lock uses it only when all three
/// equal what the enqueue sees there; otherwise the enqueue computes the
/// same thing inline. Either way every check runs in the same order with
/// the same result.
#[derive(Clone, Copy, Debug)]
pub struct SegmentWork {
    motor: u8,
    tail: i128,
    seg: Segment,
    prep: Result<Prepared, EvalError>,
    end: Result<State, EvalError>,
}

impl SegmentWork {
    /// Compute the work for `seg` starting at `tail`. Out of line: one
    /// copy for the receiving task and the enqueue's inline fallback
    /// (flash on the 128 KiB images).
    #[inline(never)]
    pub fn compute(motor: u8, tail: i128, seg: Segment) -> Self {
        let prep = prepare(tail, &seg);
        let end = match &prep {
            Ok(p) => prepared_end_state(tail, p),
            Err(e) => Err(*e),
        };
        Self {
            motor,
            tail,
            seg,
            prep,
            end,
        }
    }
}

/// The receiving task's copy of each motor's tail position (where the next
/// segment starts), as of the last segment request it handed over: what it
/// needs to compute [`SegmentWork`] without the device lock. A stale entry
/// (a stop moved the tail) only costs the inline computation.
#[derive(Clone, Copy, Debug)]
pub struct EnqueuePrep<const M: usize> {
    tails: [Option<i128>; M],
}

impl<const M: usize> Default for EnqueuePrep<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const M: usize> EnqueuePrep<M> {
    /// No tail known yet.
    pub const fn new() -> Self {
        Self { tails: [None; M] }
    }

    /// Outside the lock: if `msg` is a segment request (stream start,
    /// enqueue, enqueue-end) for a motor whose tail is known, its work.
    pub fn work(&self, msg: &[u8]) -> Option<SegmentWork> {
        let (motor, seg) = segment_request(msg)?;
        let tail = (*self.tails.get(usize::from(motor))?)?;
        Some(SegmentWork::compute(motor, tail, seg))
    }

    /// Work for `seg` on `motor` at the tail known for it.
    #[cfg(test)]
    pub(crate) fn work_at(&self, motor: u8, seg: Segment) -> Option<SegmentWork> {
        let tail = (*self.tails.get(usize::from(motor))?)?;
        Some(SegmentWork::compute(motor, tail, seg))
    }

    pub(crate) fn set_tail(&mut self, motor: u8, tail: i128) {
        if let Some(t) = self.tails.get_mut(usize::from(motor)) {
            *t = Some(tail);
        }
    }
}

/// The motor and segment of a segment request (decoded as `handle` does).
pub(crate) fn segment_request(msg: &[u8]) -> Option<(u8, Segment)> {
    let (hdr, body) = split(msg).ok()?;
    let k = &hdr.key;
    let (motor, w) = if key_matches(k, StartStream::REQ_ID) {
        let r = decode::<StreamStart>(body).ok()?;
        (r.motor, r.segment)
    } else if key_matches(k, Enqueue::REQ_ID) || key_matches(k, EnqueueEnd::REQ_ID) {
        let r = decode::<EnqueueSegment>(body).ok()?;
        (r.motor, r.segment)
    } else {
        return None;
    };
    Some((motor, wire_segment(&w)))
}

fn wire_segment(w: &WireSegment) -> Segment {
    Segment {
        duration: w.duration,
        d1: w.d1,
        d2: w.d2,
        d3: w.d3,
    }
}

#[derive(Debug, Clone, Copy)]
struct LMotor {
    /// The last queued segment closed the stream.
    closed: bool,
    tail_position: i128,
    expected_seq: Option<u8>,
    /// M's stop epoch this bookkeeping belongs to.
    epoch: u32,
    configured: bool,
    wrote: bool,
    attached: Option<DriverInfo>,
}

impl LMotor {
    const fn new() -> Self {
        Self {
            closed: false,
            tail_position: 0,
            expected_seq: None,
            epoch: 0,
            configured: false,
            wrote: false,
            attached: None,
        }
    }
}

/// The link core for `M` motors with ring depth `Q`, `P` pin slots.
#[derive(Debug)]
pub struct LinkCore<const M: usize, const Q: usize, const P: usize> {
    pub(crate) cfg: Config,
    motors: [LMotor; M],
    driver_job: Option<PendingDriver>,
    eddy_probes: [EddyProbeState; MAX_EDDY_PROBES],
    eddy_probe_job: Option<PendingEddyProbe>,
    eddy_probe_batch_min: u32,
    bootloader_pending: bool,
    host_seen: bool,
    inputs_configured: u32,
    bad_messages: u32,
    tx_dropped: u32,
    /// The latched fault (L's own, or the first one M or H published);
    /// "faulted" is this or M's or H's latch word.
    latched: Option<Fault>,
    pending: Ring<Fault, 4>,
    /// `MotionStalled` raised since the last `ClearFault`.
    motion_stalled: bool,
    /// Test-only entry points (`test_api`) are not host traffic.
    #[cfg(test)]
    pub(crate) not_host: bool,
    /// M's fault records popped (wrapping), matched against
    /// `MotionWords::lockout_at`.
    m_popped: u32,
    /// Work for the request being handled, computed outside the lock
    /// ([`SegmentWork`]); taken by the enqueue.
    work: Option<SegmentWork>,
    /// The motor of the segment request just handled (any result), for
    /// the receiving task's tail copy.
    touched: Option<u8>,
    /// Enqueues that used work computed before the lock.
    #[cfg(test)]
    pub(crate) work_hits: u32,
}

/// [`EDDY_PROBE_BATCH_MIN_MS`] in device ticks.
fn eddy_probe_batch_min(tick_rate_hz: u32) -> u32 {
    let min = u64::from(tick_rate_hz).saturating_mul(u64::from(EDDY_PROBE_BATCH_MIN_MS)) / 1000;
    u32::try_from(min).unwrap_or(u32::MAX)
}

impl<const M: usize, const Q: usize, const P: usize> LinkCore<M, Q, P> {
    pub(crate) fn new(cfg: Config) -> Self {
        Self {
            cfg,
            motors: [const { LMotor::new() }; M],
            driver_job: None,
            eddy_probes: [const { EddyProbeState::new() }; MAX_EDDY_PROBES],
            eddy_probe_job: None,
            eddy_probe_batch_min: eddy_probe_batch_min(cfg.tick_rate_hz),
            bootloader_pending: false,
            host_seen: false,
            inputs_configured: 0,
            bad_messages: 0,
            tx_dropped: 0,
            latched: None,
            pending: Ring::new(),
            motion_stalled: false,
            #[cfg(test)]
            not_host: false,
            m_popped: 0,
            work: None,
            touched: None,
            #[cfg(test)]
            work_hits: 0,
        }
    }

    /// Advance the LED chain's transmit state ([`crate::led`]); `true`
    /// while a frame is on the wire, in its reset gap or waiting.
    pub(crate) fn led_poll<H: LinkHal>(&mut self, hal: &mut H, now: Tick) -> bool {
        H::LEDS && hal.led_poll(now)
    }

    /// Hand over `work` for the next request; afterwards
    /// [`LinkCore::end_work`].
    pub(crate) fn begin_work(&mut self, work: Option<SegmentWork>) {
        self.work = work;
        self.touched = None;
    }

    /// After the request: drop unused work and update `prep` with the tail
    /// of the motor the request was for.
    pub(crate) fn end_work<const N: usize>(&mut self, prep: &mut EnqueuePrep<N>) {
        self.work = None;
        if let Some(i) = self.touched.take()
            && let Some(m) = self.motors.get(usize::from(i))
        {
            prep.set_tail(i, m.tail_position);
        }
    }

    // ------------------------------------------------------------ getters

    pub(crate) fn bootloader_pending(&self) -> bool {
        self.bootloader_pending
    }
    pub(crate) fn host_seen(&self) -> bool {
        self.host_seen
    }
    pub(crate) fn fault(&self) -> Option<Fault> {
        self.latched
    }
    pub(crate) fn bad_messages(&self) -> u32 {
        self.bad_messages
    }
    pub(crate) fn tx_dropped(&self) -> u32 {
        self.tx_dropped
    }

    fn faulted(&self, p: &LinkPort<'_, M, Q>) -> bool {
        self.latched.is_some() || p.mw().latched() || p.hw().latched()
    }

    /// Motor `i` runs a stream or has segments queued. The ring first,
    /// then the status: the order `enqueue`'s idle decision argues
    /// (ksk-3kkc). The other way round, M taking a stream start in and
    /// popping its start segment between the two loads read as idle.
    fn busy(p: &LinkPort<'_, M, Q>, i: usize) -> bool {
        let queued = p.seg_len(i);
        queued != 0 || p.mw().status(i) & ACTIVE != 0
    }

    pub(crate) fn motion_idle(&self, p: &LinkPort<'_, M, Q>) -> bool {
        (0..M).all(|i| !Self::busy(p, i))
    }

    pub(crate) fn socket_quiet(&self, p: &LinkPort<'_, M, Q>) -> bool {
        self.motion_idle(p) && p.mw().groups() & (G_IN_USE | G_PINS) == 0
    }

    fn socket_job_taken(&self) -> bool {
        self.driver_job.is_some_and(|p| p.taken && p.job.socket)
    }

    pub(crate) fn identity<H: LinkHal>(&self, hal: &H) -> Identity {
        Identity {
            protocol_version: PROTOCOL_VERSION,
            schema_hash: SCHEMA_HASH,
            build_hash: self.cfg.board_hash,
            device_id: hal.device_id(),
            firmware: hal.firmware_version(),
        }
    }

    pub(crate) fn capabilities<H: LinkHal>(&self, hal: &H) -> Capabilities {
        Capabilities {
            tick_rate_hz: self.cfg.tick_rate_hz,
            motion_tick_ticks: self.cfg.motion_tick_ticks,
            max_segment_order: self.cfg.max_segment_order.min(3),
            motors: M as u8,
            queue_depth: Q as u16,
            pins: hal.pin_count(),
            pin_schedule_depth: P as u8,
            sensors: hal.sensor_count().min(MAX_SENSORS as u8),
            inputs: hal.input_count(),
            groups: MAX_GROUPS as u8,
            max_message: self.cfg.max_message.max(MIN_LINK_MESSAGE as u16),
            max_steps_per_tick: self.cfg.max_steps_per_tick,
            unavailable_motors: Self::unavailable_mask(hal),
        }
    }

    fn unavailable_mask<H: LinkHal>(hal: &H) -> u8 {
        (0..M.min(8) as u8)
            .filter(|&i| !hal.motor_available(i))
            .fold(0u8, |a, i| a | (1u8 << i))
    }

    fn unavailable<H: LinkHal>(hal: &H, motor: u8) -> bool {
        usize::from(motor) < M && !hal.motor_available(motor)
    }

    // ------------------------------------------------------------ output

    fn reply<T: Serialize>(&mut self, out: &mut impl Outbox, req: &Header, key: WireKey, body: &T) {
        let hdr = Header {
            key,
            seq_no: req.seq_no,
        };
        self.send(out, &hdr, body);
    }

    fn send<T: Serialize>(&mut self, out: &mut impl Outbox, hdr: &Header, body: &T) -> bool {
        let ok = send_with(out, hdr, body);
        if !ok {
            self.tx_dropped = self.tx_dropped.saturating_add(1);
        }
        ok
    }

    fn wire_error(&mut self, out: &mut impl Outbox, req: &Header, e: WireError) {
        self.bad_messages = self.bad_messages.saturating_add(1);
        self.reply(out, req, ERROR_KEY, &e);
    }

    fn publish<T: Serialize>(
        &mut self,
        ts: &TopicSeq,
        out: &mut impl Outbox,
        key: WireKey,
        body: &T,
    ) -> bool {
        let hdr = Header {
            key,
            seq_no: VarSeq::Seq1(ts.peek()),
        };
        let ok = send_topic_with(out, &hdr, body);
        if ok {
            ts.advance();
        } else {
            self.tx_dropped = self.tx_dropped.saturating_add(1);
        }
        ok
    }

    fn count_bad(&mut self) {
        self.bad_messages = self.bad_messages.saturating_add(1);
    }

    /// Forward a request to M; a full queue (never under the step-2
    /// lock) answers `FailedToSpawn`.
    fn forward_m(
        &mut self,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
        hdr: Option<&Header>,
        c: MotionCmd,
    ) {
        if !p.send_m(c) {
            match hdr {
                Some(h) => self.wire_error(out, h, WireError::FailedToSpawn),
                None => self.count_bad(),
            }
        }
    }

    fn forward_h(
        &mut self,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
        hdr: Option<&Header>,
        c: HouseCmd,
    ) {
        if !p.send_h(c) {
            match hdr {
                Some(h) => self.wire_error(out, h, WireError::FailedToSpawn),
                None => self.count_bad(),
            }
        }
    }

    // ------------------------------------------------------------ faults

    /// Latch and act on a fault raised by L.
    pub(crate) fn raise<H: LinkHal>(&mut self, hal: &mut H, p: &mut LinkPort<'_, M, Q>, f: Fault) {
        if f.severity >= Severity::StopMotion {
            p.lw().stop_req(p.tok(), &[STOP_MOTION, STOP_HEAT]);
            heaters_safe(hal);
            if self.latched.is_none() {
                self.latched = Some(f);
            }
            p.lw().set_latched(p.tok(), true);
        }
        if f.severity >= Severity::Shutdown {
            p.lw().stop_req(p.tok(), &[STOP_RELEASE]);
        }
        if self.pending.push(f).is_err() {
            self.tx_dropped = self.tx_dropped.saturating_add(1);
        }
    }

    /// Take M's and H's fault records into L's queue (raise order per
    /// producer; M first). The first `StopMotion` or worse is latched; a
    /// tick overrun replaces it (the root cause).
    pub(crate) fn collect_faults(&mut self, p: &mut LinkPort<'_, M, Q>) {
        loop {
            let (f, from_m) = match p.mfault().pop() {
                Some(f) => (f, true),
                None => match p.hfault().pop() {
                    Some(f) => (f, false),
                    None => break,
                },
            };
            // M's record at the marked index is the newest lock-out fault
            // (M marks the index before pushing): it replaces the latch.
            if from_m {
                self.m_popped = self.m_popped.wrapping_add(1);
            }
            let at = p.mw().lockout_at();
            let lock = from_m && at != 0 && self.m_popped == at;
            if lock || (f.severity >= Severity::StopMotion && self.latched.is_none()) {
                self.latched = Some(f);
            }
            if self.latched.is_some() {
                p.lw().set_latched(p.tok(), true);
            }
            if self.pending.push(f).is_err() {
                self.tx_dropped = self.tx_dropped.saturating_add(1);
            }
        }
    }

    /// Publish every queued fault record. The nothing-queued check is
    /// inline (it runs every tick); the loop is out of line.
    #[inline(always)]
    pub(crate) fn faults_unsent(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn flush_faults(&mut self, ts: &TopicSeq, out: &mut impl Outbox) {
        if !self.pending.is_empty() {
            self.flush_faults_slow(ts, out);
        }
    }

    /// A record the outbox refuses stays queued (oldest first) and goes
    /// out on a later flush: a fault report is never lost to a full
    /// transmit queue (only to a full `pending`, counted).
    #[inline(never)]
    fn flush_faults_slow(&mut self, ts: &TopicSeq, out: &mut impl Outbox) {
        while let Some(f) = self.pending.peek().copied() {
            if !self.publish(ts, out, FaultTopic::TOPIC_ID, &f) {
                break;
            }
            let _ = self.pending.pop();
        }
    }

    /// Serialise and send what H handed over (thermal reports, credits,
    /// sensor batches), in H's order, at most `max` of them.
    pub(crate) fn flush_house(
        &mut self,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
        max: usize,
    ) {
        for _ in 0..max {
            let Some(m) = p.hmsg().pop() else { break };
            match m {
                HouseMsg::Thermal(r) => self.publish(p.topic(), out, ThermalTopic::TOPIC_ID, &r),
                HouseMsg::Credit(c) => {
                    // Rebuilt from the state now: H's snapshot may predate
                    // enqueue acknowledgements L sent since (deferred
                    // send), and the last report must be the newest, or
                    // M would wait for more free slots than the host was
                    // told about before the next Credit (an underrun found
                    // by `tests_schedule`).
                    let i = usize::from(c.motor);
                    // Every kick counted here happened before the reads
                    // below: this Credit covers it (H drops a Credit owed
                    // only for covered kicks).
                    let kick = p.mw().credit_kick(i);
                    let c = Credit {
                        motor: c.motor,
                        free: Q.saturating_sub(p.seg_len(i)) as u16,
                        completed: p.mw().completed(i),
                    };
                    // Only a Credit that went out counts as reported
                    // (an acknowledgement to H); otherwise H owes it again.
                    let ok = self.publish(p.topic(), out, CreditTopic::TOPIC_ID, &c);
                    if ok {
                        p.lw().credit_sent(p.tok(), i, c.free, kick);
                    } else {
                        p.lw().lose_credit(p.tok(), i);
                    }
                    ok
                }
                HouseMsg::Sensor(b) => self.publish(p.topic(), out, SensorTopic::TOPIC_ID, &b),
            };
        }
    }

    /// `ClearFault`: the latched fault, and every core's latch cleared
    /// (refused after a tick overrun).
    pub(crate) fn clear_fault(&mut self, p: &mut LinkPort<'_, M, Q>) -> Option<Fault> {
        self.collect_faults(p);
        if p.mw().locked_out() {
            // `tick_overrun`/`lock_out`: latched until reset; queued again
            // so a host that missed it (boot-time lock-out) learns why.
            // `latched` is M's lock-out record: `collect_faults` just took
            // it in (M announces the lock-out before pushing it, and its
            // run is atomic to L). The caller publishes it ahead of the ack.
            if let Some(f) = self.latched
                && self.pending.push(f).is_err()
            {
                self.tx_dropped = self.tx_dropped.saturating_add(1);
            }
            return None;
        }
        self.motion_stalled = false;
        p.lw().set_latched(p.tok(), false);
        // Never full under the step-2 lock; without it L would retry.
        let _ = p.send_m(MotionCmd::ClearFault);
        let _ = p.send_h(HouseCmd::ClearFault);
        self.latched.take()
    }

    /// Board code (supervisor task): the motion interrupt stalled.
    pub(crate) fn motion_stalled<H: LinkHal>(&mut self, hal: &mut H, p: &mut LinkPort<'_, M, Q>) {
        if self.motion_stalled {
            return;
        }
        self.motion_stalled = true;
        let tick = hal.now();
        self.raise(
            hal,
            p,
            Fault {
                source: FaultSource::System,
                code: FaultCode::MotionStalled,
                severity: Severity::StopMotion,
                tick,
                detail: 0,
            },
        );
    }

    /// Board code: the link reported a disconnect. Motion halts (M, next
    /// run), heater pins are forced off here at once (user decision
    /// 2026-11-28) and H disarms them on its next run.
    pub(crate) fn host_link_lost<H: LinkHal>(&mut self, hal: &mut H, p: &mut LinkPort<'_, M, Q>) {
        let busy = (0..M).any(|i| Self::busy(p, i))
            || p.mw().groups() & G_PINS != 0
            || p.hw().heaters_active();
        // The order matters: the stop is posted before the pins are forced
        // off, so a motion tick landing between the two already sees
        // STOP_HEAT and H cannot drive a heater on after this write.
        p.lw().stop_req(p.tok(), &[STOP_HALT, STOP_HEAT]);
        heaters_safe(hal);
        if busy {
            let tick = hal.now();
            self.raise(
                hal,
                p,
                Fault {
                    source: FaultSource::System,
                    code: FaultCode::HostLost,
                    severity: Severity::StopMotion,
                    tick,
                    detail: 0,
                },
            );
        }
    }

    // ------------------------------------------------------------ dispatch

    /// Handle one received datagram. `now` is the tick read on entry,
    /// before decoding (the `kiseki/clock` timestamp).
    pub(crate) fn handle<H: LinkHal>(
        &mut self,
        msg: &[u8],
        now: Tick,
        hal: &mut H,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
    ) {
        self.handle_inner(msg, now, hal, p, out);
        self.publish_gates(hal, p);
    }

    /// The per-motor configuration gate as M reads it.
    fn publish_gates<H: LinkHal>(&self, hal: &H, p: &LinkPort<'_, M, Q>) {
        let mut g = 0u8;
        for i in 0..M.min(8) {
            if self.gated(hal, i as u8) {
                g |= 1 << i;
            }
        }
        p.lw().set_gated(p.tok(), g);
        p.lw().set_socket_taken(p.tok(), self.socket_job_taken());
    }

    fn handle_inner<H: LinkHal>(
        &mut self,
        msg: &[u8],
        now: Tick,
        hal: &mut H,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
    ) {
        let Ok((hdr, body)) = split(msg) else {
            self.count_bad();
            return;
        };
        if self.bootloader_pending {
            return;
        }
        let k = &hdr.key;
        let mut known = true;
        // An `OnWrite` request that writes and was accepted (set by its
        // handler below).
        let mut writes = false;
        // False once the body failed to decode: a request that commanded
        // nothing never restarts the timer (ksk-ah7s review 6).
        let mut decoded = true;
        macro_rules! req {
            ($t:ty, |$r:ident| $e:expr) => {
                match decode::<$t>(body) {
                    Ok($r) => $e,
                    Err(_) => {
                        decoded = false;
                        self.wire_error(out, &hdr, WireError::DeserFailed)
                    }
                }
            };
        }
        macro_rules! topic {
            ($t:ty, |$r:ident| $e:expr) => {
                match decode::<$t>(body) {
                    Ok($r) => $e,
                    Err(_) => {
                        decoded = false;
                        self.count_bad()
                    }
                }
            };
        }
        // A message that energises an output (a driver enable, a heater
        // command) restarts the host-loss timer BEFORE it takes effect (once
        // its body decoded: see `restart_first` below), not
        // after: otherwise an enable that is the first counted message after
        // a long silence (pre-session identifies do not count) could be
        // applied by M and then, with H preempting L before the restart at
        // the end of this function, meet an expired timer and be released
        // at once as `HostLost` (review finding 3 of ksk-qung). Both keys are
        // in every image, so this never counts a key the image does not know.
        #[cfg(test)]
        let restart_first = !self.not_host;
        #[cfg(not(test))]
        let restart_first = true;
        if key_matches(k, Identify::REQ_ID) {
            let id = self.identity(hal);
            self.reply(out, &hdr, Identify::RESP_ID, &id);
        } else if key_matches(k, Describe::REQ_ID) {
            let info = DeviceInfo {
                schema_hash: SCHEMA_HASH,
                protocol_version: PROTOCOL_VERSION,
                board_hash: self.cfg.board_hash,
                link: self.cfg.link,
                caps: self.capabilities(hal),
                uid_hash: match hal.unique_id() {
                    [] => 0,
                    uid => kiseki_proto::identity::hash64(uid),
                },
            };
            self.reply(out, &hdr, Describe::RESP_ID, &info);
        } else if key_matches(k, GetClock::REQ_ID) {
            let s = ClockSample { tick: now };
            self.reply(out, &hdr, GetClock::RESP_ID, &s);
        } else if key_matches(k, HostAliveEp::REQ_ID) {
            // The session's lifeline: the same sample, and it counts.
            let s = ClockSample { tick: now };
            self.reply(out, &hdr, HostAliveEp::RESP_ID, &s);
        } else if key_matches(k, ScheduleToggleEp::REQ_ID) {
            req!(ScheduleToggle, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Toggle(hdr, r)
            ));
        } else if key_matches(k, ConfigureSensor::REQ_ID) {
            req!(SensorConfig, |r| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::Sensor(hdr, r)
            ));
        } else if key_matches(k, StartStream::REQ_ID) {
            req!(StreamStart, |r| {
                let q = SegReq {
                    motor: r.motor,
                    seq: r.seq,
                    start: Some(r.start),
                    end: r.end,
                    segment: r.segment,
                };
                let res = self.enqueue(hal, p, q);
                self.reply(out, &hdr, StartStream::RESP_ID, &res);
            });
        } else if key_matches(k, Enqueue::REQ_ID) || key_matches(k, EnqueueEnd::REQ_ID) {
            let end = key_matches(k, EnqueueEnd::REQ_ID);
            let resp = if end {
                EnqueueEnd::RESP_ID
            } else {
                Enqueue::RESP_ID
            };
            req!(EnqueueSegment, |r| {
                let q = SegReq {
                    motor: r.motor,
                    seq: r.seq,
                    start: None,
                    end,
                    segment: r.segment,
                };
                let res = self.enqueue(hal, p, q);
                self.reply(out, &hdr, resp, &res);
            });
        } else if key_matches(k, Position::REQ_ID) {
            req!(GetPosition, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Position(hdr, r.motor)
            ));
        } else if key_matches(k, HaltEp::REQ_ID) {
            self.forward_m(p, out, Some(&hdr), MotionCmd::Halt(hdr));
        } else if key_matches(k, ClearFaultEp::REQ_ID) {
            let cleared = self.clear_fault(p);
            // A locked-out device's fault goes out ahead of the ack (L is
            // the only fault publisher, so the order is decided here).
            self.flush_faults(p.topic(), out);
            let ack = ClearFaultAck {
                tick: hal.now(),
                cleared,
            };
            self.reply(out, &hdr, ClearFaultEp::RESP_ID, &ack);
        } else if key_matches(k, GroupStopTopic::TOPIC_ID) {
            topic!(GroupRef, |r| self.forward_m(
                p,
                out,
                None,
                MotionCmd::GroupStop(r)
            ));
        } else if key_matches(k, GroupAliveTopic::TOPIC_ID) {
            topic!(GroupRef, |r| self.forward_m(
                p,
                out,
                None,
                // Stamped on arrival: M renews from it, not from when it
                // takes the command in (a late M must not extend it).
                MotionCmd::GroupAlive(r, now)
            ));
        } else if key_matches(k, GroupJoinEp::REQ_ID) {
            req!(GroupJoin, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Join(hdr, r)
            ));
        } else if key_matches(k, TriggerArmEp::REQ_ID) {
            req!(TriggerArm, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Arm(hdr, r)
            ));
        } else if key_matches(k, GroupListEp::REQ_ID) {
            self.forward_m(p, out, Some(&hdr), MotionCmd::List(hdr));
        } else if key_matches(k, InputReadEp::REQ_ID) {
            let count = hal.input_count();
            let configured = self.inputs_configured;
            let mut levels = 0u32;
            for i in 0..count.min(32) {
                if configured & (1 << i) != 0 && hal.read_input(i) {
                    levels |= 1 << i;
                }
            }
            self.reply(
                out,
                &hdr,
                InputReadEp::RESP_ID,
                &InputLevels {
                    count,
                    levels,
                    configured,
                },
            );
        } else if key_matches(k, InputConfigEp::REQ_ID) {
            req!(InputConfig, |r| {
                let res = self.configure_input(hal, p, r);
                self.reply(out, &hdr, InputConfigEp::RESP_ID, &res);
            });
        } else if key_matches(k, MotorEnableEp::REQ_ID) {
            req!(MotorEnable, |r| {
                if restart_first {
                    p.lw().heard_now(p.tok(), hal.now());
                }
                let gated = self.gated(hal, r.motor);
                let writing = self.write_pending(r.motor);
                self.forward_m(
                    p,
                    out,
                    Some(&hdr),
                    MotionCmd::Enable {
                        hdr,
                        r,
                        gated,
                        writing,
                    },
                );
            });
        } else if key_matches(k, DriverInfoEp::REQ_ID) {
            req!(u8, |motor| {
                let res = self.driver_info(hal, motor);
                self.reply(out, &hdr, DriverInfoEp::RESP_ID, &res);
            });
        } else if key_matches(k, DriverRegEp::REQ_ID) {
            req!(DriverReg, |r| {
                let write = r.write.is_some();
                if let Err(e) = self.driver_request(hal, p, hdr, r) {
                    // Refused: it commanded nothing, so it does not count.
                    let res: DriverRegResult = Err(e);
                    self.reply(out, &hdr, DriverRegEp::RESP_ID, &res);
                } else {
                    writes = write;
                }
            });
        } else if key_matches(k, DriverAttachEp::REQ_ID) {
            req!(DriverAttach, |r| {
                let res = self.driver_attach(hal, p, r);
                self.reply(out, &hdr, DriverAttachEp::RESP_ID, &res);
            });
        } else if key_matches(k, DriverConfiguredEp::REQ_ID) {
            req!(DriverConfigured, |r| {
                let res = self.driver_configured(hal, p, out, r);
                self.reply(out, &hdr, DriverConfiguredEp::RESP_ID, &res);
            });
        } else if key_matches(k, GroupDisarmEp::REQ_ID) {
            req!(GroupRef, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Disarm(hdr, r)
            ));
        } else if key_matches(k, ThermalInfoEp::REQ_ID) {
            self.forward_h(p, out, Some(&hdr), HouseCmd::Info(hdr));
        } else if cfg!(feature = "bench")
            && self.cfg.bench
            && (key_matches(k, HeaterConfigEp::REQ_ID) || key_matches(k, FanConfigEp::REQ_ID))
        {
            // Bench image: nothing heats or blows. Configuring a heater
            // arms it and a fan link can force a fan on, so both are
            // refused; the thermal chore still samples and reports.
            let res: ThermalResult = Err(ThermalError::Bench);
            let id = if key_matches(k, HeaterConfigEp::REQ_ID) {
                HeaterConfigEp::RESP_ID
            } else {
                FanConfigEp::RESP_ID
            };
            self.reply(out, &hdr, id, &res);
        } else if cfg!(feature = "bench")
            && self.cfg.bench
            && (key_matches(k, HeaterSetTopic::TOPIC_ID) || key_matches(k, FanSetTopic::TOPIC_ID))
        {
            // Bench image: heater and fan commands are dropped.
        } else if key_matches(k, HeaterConfigEp::REQ_ID) {
            req!(HeaterConfig, |r| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::HeaterConfig(hdr, r)
            ));
        } else if key_matches(k, HeaterReleaseEp::REQ_ID) {
            req!(u8, |h| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::HeaterRelease(hdr, h)
            ));
        } else if key_matches(k, FanConfigEp::REQ_ID) {
            req!(FanConfig, |r| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::FanConfig(hdr, r)
            ));
        } else if key_matches(k, HeaterSetTopic::TOPIC_ID) {
            topic!(HeaterSet, |r| {
                if restart_first {
                    p.lw().heard_now(p.tok(), hal.now());
                }
                self.forward_h(p, out, None, HouseCmd::HeaterSet(r))
            });
        } else if key_matches(k, FanSetTopic::TOPIC_ID) {
            topic!(FanSet, |r| self.forward_h(
                p,
                out,
                None,
                HouseCmd::FanSet(r)
            ));
        } else if key_matches(k, HostTimeoutEp::REQ_ID) {
            req!(HostTimeoutReq, |r| {
                writes = r.is_some();
                self.forward_h(p, out, Some(&hdr), HouseCmd::HostTimeout(hdr, r))
            });
        } else if key_matches(k, BootloaderEnterEp::REQ_ID) {
            req!(BootloaderEnter, |r| {
                let res = self.enter_bootloader(hal, p, r);
                self.reply(out, &hdr, BootloaderEnterEp::RESP_ID, &res);
            });
        } else if key_matches(k, EddyProbeConfigEp::REQ_ID) {
            req!(EddyProbeConfig, |r| {
                if let Err(e) = self.eddy_probe_request(hal, p, hdr, r) {
                    let res: EddyProbeConfigResult = Err(e);
                    self.reply(out, &hdr, EddyProbeConfigEp::RESP_ID, &res);
                }
            });
        } else if H::EDDY_PROBE && key_matches(k, EddyProbeStatsEp::REQ_ID) {
            req!(u8, |eddy_probe| {
                let res = self.eddy_probe_stats(hal, eddy_probe);
                self.reply(out, &hdr, EddyProbeStatsEp::RESP_ID, &res);
            });
        } else if key_matches(k, EddyProbeStreamEp::REQ_ID) {
            req!(EddyProbeStream, |r| {
                let res = self.eddy_probe_stream(hal, p, r);
                self.reply(out, &hdr, EddyProbeStreamEp::RESP_ID, &res);
            });
        } else if H::LEDS && key_matches(k, LedInfoEp::REQ_ID) {
            let info = hal.led_info();
            self.reply(out, &hdr, LedInfoEp::RESP_ID, &info);
        } else if H::LEDS && key_matches(k, LedWriteTopic::TOPIC_ID) {
            // Not safety-gated: LEDs work in every state (faulted, bench).
            topic!(LedWrite, |r| {
                hal.led_write(&r, now);
            });
        } else if key_matches(k, SystemInfoEp::REQ_ID) {
            let info = SystemInfo {
                bootloader: self.cfg.bootloader,
                reset_cause: self.cfg.reset_cause,
                watchdog: self.cfg.watchdog,
                bench: cfg!(feature = "bench") && self.cfg.bench,
            };
            self.reply(out, &hdr, SystemInfoEp::RESP_ID, &info);
        } else if cfg!(feature = "bench") && key_matches(k, TimingEp::REQ_ID) {
            req!(TimingReq, |r| {
                // The reset applies after the last page.
                let last = TIMING_PAGES.saturating_sub(1);
                let res: TimingResult = if r.page > last {
                    Err(TimingError::NoSuchPage)
                } else {
                    hal.timing(r.page, r.reset && r.page == last)
                        .ok_or(TimingError::NotMeasured)
                        .and_then(|mut t| {
                            // fw-core's own receive and transmit counters.
                            t.rx_bad = self.bad_messages();
                            t.tx_dropped = self
                                .tx_dropped()
                                .saturating_add(p.mw().tx_dropped())
                                .saturating_add(p.hw().tx_dropped());
                            t.page(r.page).ok_or(TimingError::NoSuchPage)
                        })
                };
                self.reply(out, &hdr, TimingEp::RESP_ID, &res);
            });
        } else {
            known = false;
            self.wire_error(out, &hdr, WireError::UnknownKey);
        }
        #[cfg(test)]
        if self.not_host {
            known = false;
        }
        // Host liveness (ksk-ah7s, protocol.md "Host liveness"): only what
        // the endpoint table in kiseki-proto marks as counting restarts the
        // host-loss timer. Reads never do (identify, describe, the clock,
        // position, inputs, status, statistics: ksk-qung folded into the
        // table), so a tool polling a board whose host died cannot keep
        // its drivers enabled; a session feeds the timer with
        // `kiseki/host/alive`. Every known message still marks a host as
        // seen (held faults go out to whoever talks to the board).
        let counts = match host_liveness(*k) {
            Some(Liveness::Counts) => decoded,
            Some(Liveness::OnWrite) => writes && decoded,
            Some(Liveness::Never) | None => false,
        };
        if known {
            self.host_seen = true;
            if counts {
                p.lw().heard_now(p.tok(), hal.now());
            }
        }
    }

    // ------------------------------------------------------------ bootloader

    fn enter_bootloader<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &mut LinkPort<'_, M, Q>,
        r: BootloaderEnter,
    ) -> BootloaderResult {
        if r.magic != BOOTLOADER_MAGIC {
            return Err(BootloaderError::BadMagic);
        }
        if !self.cfg.bootloader.software_entry() {
            return Err(BootloaderError::NotSupported);
        }
        if (0..M).any(|i| Self::busy(p, i)) {
            return Err(BootloaderError::MotorsMoving);
        }
        p.lw()
            .stop_req(p.tok(), &[STOP_HALT, STOP_RELEASE, STOP_HEAT]);
        heaters_safe(hal);
        self.bootloader_pending = true;
        Ok(BootloaderAck {
            kind: self.cfg.bootloader,
            reboot_after_ms: BOOTLOADER_REBOOT_DELAY_MS,
        })
    }

    // ------------------------------------------------------------ drivers

    fn bus<H: LinkHal>(&self, hal: &H, motor: u8) -> Option<(DriverInfo, bool)> {
        if let Some(d) = hal.driver(motor) {
            return Some((d, false));
        }
        self.motors
            .get(usize::from(motor))
            .and_then(|m| m.attached)
            .map(|d| (d, true))
    }

    fn gated<H: LinkHal>(&self, hal: &H, motor: u8) -> bool {
        self.bus(hal, motor).is_some()
            && self
                .motors
                .get(usize::from(motor))
                .is_some_and(|m| !m.configured)
    }

    fn write_pending(&self, motor: u8) -> bool {
        self.driver_job
            .is_some_and(|p| p.job.motor == motor && p.job.write.is_some())
    }

    fn motor_active(p: &LinkPort<'_, M, Q>, motor: u8) -> bool {
        let i = usize::from(motor);
        i < M && (p.mw().status(i) & ENABLED != 0 || Self::busy(p, i))
    }

    fn driver_info<H: LinkHal>(&self, hal: &H, motor: u8) -> DriverInfoResult {
        if Self::unavailable(hal, motor) {
            return Err(DriverError::Unavailable);
        }
        let m = self
            .motors
            .get(usize::from(motor))
            .ok_or(DriverError::NoSuchMotor)?;
        let (mut info, _) = self.bus(hal, motor).ok_or(DriverError::NoBus)?;
        info.configured = m.configured;
        Ok(info)
    }

    fn driver_attach<H: LinkHal>(
        &mut self,
        hal: &H,
        p: &LinkPort<'_, M, Q>,
        r: DriverAttach,
    ) -> ConfiguredResult {
        if p.mw().locked_out() {
            return Err(DriverError::Faulted);
        }
        if Self::unavailable(hal, r.motor) {
            return Err(DriverError::Unavailable);
        }
        if usize::from(r.motor) >= M {
            return Err(DriverError::NoSuchMotor);
        }
        if hal.driver(r.motor).is_some() {
            return Err(DriverError::BoardDriver);
        }
        if !hal.comm_line(r.motor) {
            return Err(DriverError::NoBus);
        }
        let max = match r.kind {
            DriverKind::Tmc2209 => 3,
        };
        if r.address > max {
            return Err(DriverError::BadAddress);
        }
        if self.driver_job.is_some_and(|j| j.job.motor == r.motor) {
            return Err(DriverError::Busy);
        }
        let want = DriverInfo {
            kind: r.kind,
            address: r.address,
            configured: false,
        };
        let active = Self::motor_active(p, r.motor);
        let m = self
            .motors
            .get_mut(usize::from(r.motor))
            .ok_or(DriverError::NoSuchMotor)?;
        if m.attached == Some(want) {
            return Ok(());
        }
        if active {
            return Err(DriverError::MotorActive);
        }
        m.attached = Some(want);
        m.configured = false;
        m.wrote = false;
        Ok(())
    }

    fn driver_request<H: LinkHal>(
        &mut self,
        hal: &H,
        p: &LinkPort<'_, M, Q>,
        hdr: Header,
        r: DriverReg,
    ) -> Result<(), DriverError> {
        if p.mw().locked_out() {
            return Err(DriverError::Faulted);
        }
        let driver = self.driver_info(hal, r.motor)?;
        let socket = self.bus(hal, r.motor).is_some_and(|(_, s)| s);
        if r.reg > 0x7F {
            return Err(DriverError::BadRegister);
        }
        if r.write.is_some() && Self::motor_active(p, r.motor) {
            return Err(DriverError::MotorActive);
        }
        if socket && !self.motion_idle(p) {
            return Err(DriverError::MotorActive);
        }
        if socket && !self.socket_quiet(p) {
            return Err(DriverError::Busy);
        }
        if self.driver_job.is_some() {
            return Err(DriverError::Busy);
        }
        self.driver_job = Some(PendingDriver {
            hdr,
            job: DriverJob {
                motor: r.motor,
                driver,
                reg: r.reg,
                write: r.write,
                socket,
            },
            taken: false,
        });
        Ok(())
    }

    pub(crate) fn take_driver_job(&mut self, p: &LinkPort<'_, M, Q>) -> Option<DriverJob> {
        let j = self.driver_job.as_mut()?;
        if j.taken {
            return None;
        }
        j.taken = true;
        let job = j.job;
        p.lw().set_socket_taken(p.tok(), self.socket_job_taken());
        Some(job)
    }

    pub(crate) fn take_socket_job(
        &mut self,
        p: &LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
    ) -> Option<DriverJob> {
        let job = self.take_driver_job(p)?;
        if job.socket && !self.socket_quiet(p) {
            let e = if self.motion_idle(p) {
                DriverError::Busy
            } else {
                DriverError::MotorActive
            };
            self.finish_driver_job(p, Err(e), out);
            return None;
        }
        Some(job)
    }

    pub(crate) fn finish_driver_job(
        &mut self,
        p: &LinkPort<'_, M, Q>,
        result: Result<u32, DriverError>,
        out: &mut impl Outbox,
    ) {
        let Some(j) = self.driver_job.filter(|j| j.taken) else {
            return;
        };
        self.driver_job = None;
        p.lw().set_socket_taken(p.tok(), false);
        if result.is_ok()
            && j.job.write.is_some()
            && let Some(m) = self.motors.get_mut(usize::from(j.job.motor))
        {
            m.wrote = true;
            m.configured = false;
        }
        let res: DriverRegResult = result;
        self.reply(out, &j.hdr, DriverRegEp::RESP_ID, &res);
    }

    pub(crate) fn cancel_driver_job(&mut self, p: &LinkPort<'_, M, Q>) {
        self.driver_job = None;
        p.lw().set_socket_taken(p.tok(), false);
    }

    pub(crate) fn refresh_gates<H: LinkHal>(&self, hal: &H, p: &LinkPort<'_, M, Q>) {
        self.publish_gates(hal, p);
    }

    fn driver_configured<H: LinkHal>(
        &mut self,
        hal: &H,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
        r: DriverConfigured,
    ) -> ConfiguredResult {
        if p.mw().locked_out() {
            return Err(DriverError::Faulted);
        }
        self.driver_info(hal, r.motor)?;
        let writing = self.write_pending(r.motor);
        let i = usize::from(r.motor);
        let busy = Self::busy(p, i);
        let enabled = p.mw().status(i) & ENABLED != 0;
        let m = self.motors.get_mut(i).ok_or(DriverError::NoSuchMotor)?;
        if busy {
            return Err(DriverError::MotorActive);
        }
        if r.configured {
            if enabled {
                return Err(DriverError::MotorActive);
            }
            if writing {
                return Err(DriverError::Busy);
            }
            if !m.wrote {
                return Err(DriverError::NotWritten);
            }
            m.configured = true;
            m.wrote = false;
        } else {
            m.configured = false;
            m.wrote = false;
            if enabled {
                // The driver is in an unknown state: M releases it.
                self.forward_m(p, out, None, MotionCmd::Release(r.motor));
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ inputs

    fn configure_input<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        r: InputConfig,
    ) -> InputConfigResult {
        if p.mw().locked_out() {
            return Err(InputConfigError::Faulted);
        }
        if r.input >= hal.input_count() || r.input >= 32 {
            return Err(InputConfigError::NoSuchInput);
        }
        if p.mw().armed_inputs() & (1u32 << r.input) != 0 {
            return Err(InputConfigError::Armed);
        }
        if !hal.configure_input(r.input, r.pull) {
            return Err(InputConfigError::Unavailable);
        }
        let bit = 1u32 << r.input;
        match r.pull {
            Some(_) => self.inputs_configured |= bit,
            None => self.inputs_configured &= !bit,
        }
        p.lw()
            .set_inputs_configured(p.tok(), self.inputs_configured);
        Ok(r.pull)
    }

    // ------------------------------------------------------------ streams

    /// Stream bookkeeping of motor `i` after M stopped it: reset as the
    /// stop left it (no sequence expected, tail at the stop position).
    /// `false` when M was still writing the stop position after every
    /// try: the caller must not push (the segment would carry the old
    /// epoch, be acknowledged, and be dropped by M).
    fn sync_epoch(&mut self, p: &LinkPort<'_, M, Q>, i: usize) -> bool {
        let Some(m) = self.motors.get_mut(i) else {
            return true;
        };
        // M writes the stop position between an odd and an even epoch;
        // L never preempts M, so on one core this loop runs once. On two
        // cores it waits out M's few stores.
        for _ in 0..SYNC_EPOCH_TRIES {
            let e = p.mw().epoch(i);
            if e == m.epoch {
                return true;
            }
            if let Some(pos) = p.mw().stop_position(i, e) {
                m.epoch = e;
                m.tail_position = pos;
                m.expected_seq = None;
                m.closed = false;
                return true;
            }
        }
        false
    }

    fn enqueue<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &mut LinkPort<'_, M, Q>,
        r: SegReq,
    ) -> EnqueueResult {
        let work = self.work.take();
        self.touched = Some(r.motor);
        let i = usize::from(r.motor);
        if !self.sync_epoch(p, i) {
            // M is mid-stop. Retryable; the wire has no `Busy` yet (a
            // schema change, step 3 adds it), so `QueueFull`: nothing was
            // queued and a retry finds the stop settled.
            return Err(EnqueueError::QueueFull);
        }
        if self.faulted(p) {
            return Err(EnqueueError::Faulted);
        }
        if Self::unavailable(hal, r.motor) {
            return Err(EnqueueError::Unavailable);
        }
        if r.start.is_some() && self.socket_job_taken() {
            return Err(EnqueueError::SocketBusy);
        }
        if r.motor < 8 {
            let g = p.mw().groups();
            let bit = 1u32 << r.motor;
            if g & bit != 0 {
                if g & (bit << 8) != 0 {
                    return Err(EnqueueError::GroupStopped);
                }
                if r.start.is_some() && g & (bit << 16) == 0 {
                    return Err(EnqueueError::GroupNotArmed);
                }
            }
        }
        let gated = self.gated(hal, r.motor);
        let now = hal.now();
        let max_order = self.cfg.max_segment_order;
        if i >= M {
            return Err(EnqueueError::NoSuchMotor);
        }
        // Idle (this Enqueue may start a stream) only if no stream is in
        // progress, decided from two words M writes: the ring length,
        // then the status. Order matters (ksk-3kkc, Miri seed 2): M
        // publishes ACTIVE (release, `publish_summary` in its intake)
        // before it pops the start segment (release store of the ring's
        // head, staged ahead or at the start tick). Loaded the other way
        // round, an interrupt between the loads (or the other core)
        // could take the stream in and pop its start segment: an old
        // status and an empty ring, a plain Enqueue refused `BadStart`.
        // Ring first (acquire): an empty ring with the start segment
        // popped makes the ACTIVE written before that pop visible to the
        // status load; empty because nothing was pushed is truly idle;
        // ACTIVE cleared since is a stream that really ended. Load-load
        // order is kept by the acquire, so this holds on two cores too.
        let queued = p.seg_len(i);
        crate::preempt::point(crate::preempt::Point::IdleCheck);
        let status = p.mw().status(i);
        let idle = status & ACTIVE == 0 && queued == 0;
        let m = self.motors.get_mut(i).ok_or(EnqueueError::NoSuchMotor)?;
        let restart = idle && r.start.is_some();
        if r.start.is_some() && !idle {
            return Err(EnqueueError::BadStart);
        }
        if r.start.is_some() && gated {
            return Err(EnqueueError::DriverUnconfigured);
        }
        if r.start.is_some() && status & ENABLED == 0 {
            return Err(EnqueueError::MotorDisabled);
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
            self.raise(hal, p, f);
            return Err(EnqueueError::SequenceGap {
                expected: exp,
                got: r.seq,
            });
        }
        if queued >= Q {
            return Err(EnqueueError::QueueFull);
        }
        let seg = wire_segment(&r.segment);
        if seg.order() > max_order {
            return Err(EnqueueError::BadSegment);
        }
        // Validated once, against the tail position (where the segment
        // will start); M only copies the result in. Normally computed
        // before the lock (`SegmentWork`, used only for exactly this
        // motor, tail and segment); inline otherwise. Same results either
        // way, checked at the same points.
        let work = match work
            .filter(|w| w.motor == r.motor && w.tail == m.tail_position && w.seg == seg)
        {
            Some(w) => {
                #[cfg(test)]
                {
                    self.work_hits += 1;
                }
                w
            }
            None => SegmentWork::compute(r.motor, m.tail_position, seg),
        };
        let prep = work.prep.map_err(|_| EnqueueError::BadSegment)?;
        match (idle, r.start) {
            (true, Some(t)) => {
                if tick_diff(t, now) < 0 {
                    return Err(EnqueueError::StartInPast);
                }
            }
            (false, None) if !m.closed => {}
            _ => return Err(EnqueueError::BadStart),
        }
        let end = work.end.map_err(|_| EnqueueError::BadSegment)?;
        if r.end && !ends_at_rest(&end) {
            return Err(EnqueueError::EndNotAtRest);
        }
        let q = Queued {
            prep,
            seq: r.seq,
            end: r.end,
            start_at: r.start.unwrap_or(0),
            is_start: idle && r.start.is_some(),
            epoch: m.epoch,
            at: crate::pos_check(m.tail_position),
        };
        if !p.push_seg(i, q) {
            return Err(EnqueueError::QueueFull);
        }
        // Pairs with the fence in `MotionCore::stop_motor` (store then
        // load on both sides).
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        if p.mw().epoch(i) != m.epoch {
            // A stop landed between the epoch sync and the push: the entry
            // carries the old epoch and M drops it (on intake while the
            // motor is idle, `MotionCore::scan_starts`). Never acknowledge
            // a segment that will not run; L's bookkeeping is reset by the
            // next sync. Under the step-2 lock this cannot happen.
            return Err(EnqueueError::QueueFull);
        }
        m.closed = r.end;
        m.tail_position = end.position;
        m.expected_seq = Some(r.seq.wrapping_add(1));
        let free = Q.saturating_sub(p.seg_len(i)) as u16;
        p.lw().publish_ack(p.tok(), i, free);
        Ok(EnqueueAck {
            free,
            completed: p.mw().completed(i),
        })
    }

    // ------------------------------------------------------------ eddy probe

    fn eddy_probe_count<H: LinkHal>(hal: &H) -> u8 {
        hal.eddy_probe_count().min(MAX_EDDY_PROBES as u8)
    }

    fn publish_eddy_probe(&self, p: &LinkPort<'_, M, Q>, i: usize) {
        if let Some(st) = self.eddy_probes.get(i) {
            let s = EddyProbeSnap {
                stale_ticks: st.cfg.map(|c| c.stale_ticks),
                latest: st.latest,
                seq: st.seq,
            };
            p.lw().set_eddy_probe(p.tok(), i, &s);
        }
    }

    fn eddy_probe_request<H: LinkHal>(
        &mut self,
        hal: &H,
        p: &LinkPort<'_, M, Q>,
        hdr: Header,
        r: EddyProbeConfig,
    ) -> Result<(), EddyProbeError> {
        if p.mw().locked_out() {
            return Err(EddyProbeError::Faulted);
        }
        if r.eddy_probe >= Self::eddy_probe_count(hal) {
            return Err(EddyProbeError::NoSuchEddyProbe);
        }
        eddy_probe::check(&r, (self.cfg.tick_rate_hz / 1000).max(1))?;
        if r.eddy_probe < 8 && p.mw().armed_eddy_probes() & (1 << r.eddy_probe) != 0 {
            return Err(EddyProbeError::Armed);
        }
        if self.eddy_probe_job.is_some() {
            return Err(EddyProbeError::Busy);
        }
        if let Some(st) = self.eddy_probes.get_mut(usize::from(r.eddy_probe)) {
            st.cfg = None;
            st.latest = None;
        }
        self.publish_eddy_probe(p, usize::from(r.eddy_probe));
        self.eddy_probe_job = Some(PendingEddyProbe {
            seq: hdr.seq_no,
            job: EddyProbeJob {
                eddy_probe: r.eddy_probe,
                cfg: r,
            },
            taken: false,
        });
        Ok(())
    }

    pub(crate) fn take_eddy_probe_job(&mut self) -> Option<EddyProbeJob> {
        let j = self.eddy_probe_job.as_mut()?;
        if j.taken {
            return None;
        }
        j.taken = true;
        Some(j.job)
    }

    pub(crate) fn finish_eddy_probe_job(
        &mut self,
        p: &LinkPort<'_, M, Q>,
        result: EddyProbeConfigResult,
        out: &mut impl Outbox,
    ) {
        let Some(j) = self.eddy_probe_job.filter(|j| j.taken) else {
            return;
        };
        self.eddy_probe_job = None;
        if let Some(st) = self.eddy_probes.get_mut(usize::from(j.job.eddy_probe)) {
            st.cfg = result.ok().map(|_| j.job.cfg);
            st.latest = None;
        }
        self.publish_eddy_probe(p, usize::from(j.job.eddy_probe));
        let hdr = Header {
            key: EddyProbeConfigEp::RESP_ID,
            seq_no: j.seq,
        };
        self.send(out, &hdr, &result);
    }

    pub(crate) fn cancel_eddy_probe_job(&mut self) {
        self.eddy_probe_job = None;
    }

    pub(crate) fn eddy_probe_config(&self, eddy_probe: u8) -> Option<EddyProbeConfig> {
        self.eddy_probes
            .get(usize::from(eddy_probe))
            .and_then(|s| s.cfg)
    }

    pub(crate) fn eddy_probe_sample(
        &mut self,
        p: &LinkPort<'_, M, Q>,
        eddy_probe: u8,
        read_tick: Tick,
        reading: EddyProbeReading,
    ) {
        let Some(st) = self.eddy_probes.get_mut(usize::from(eddy_probe)) else {
            return;
        };
        let Some(cfg) = st.cfg else {
            return;
        };
        st.push(EddyProbeSample {
            tick: read_tick.wrapping_sub(cfg.sample_offset_ticks),
            reading,
        });
        self.publish_eddy_probe(p, usize::from(eddy_probe));
    }

    /// The sampling task's poll timing for `kiseki/eddy-probe/stats`
    /// (ksk-yr89): called with the reading of a poll that read DATA.
    pub(crate) fn eddy_probe_poll_time(&mut self, eddy_probe: u8, dur_us: u32, interval_us: u32) {
        if let Some(st) = self.eddy_probes.get_mut(usize::from(eddy_probe)) {
            st.eddy_poll.record(dur_us, interval_us);
        }
    }

    fn eddy_probe_stats<H: LinkHal>(&mut self, hal: &H, eddy_probe: u8) -> EddyProbeStatsResult {
        if eddy_probe >= Self::eddy_probe_count(hal) {
            return Err(EddyProbeError::NoSuchEddyProbe);
        }
        self.eddy_probes
            .get_mut(usize::from(eddy_probe))
            .map(|st| st.eddy_poll.take())
            .ok_or(EddyProbeError::NoSuchEddyProbe)
    }

    fn eddy_probe_stream<H: LinkHal>(
        &mut self,
        hal: &H,
        p: &LinkPort<'_, M, Q>,
        r: EddyProbeStream,
    ) -> EddyProbeStreamResult {
        if p.mw().locked_out() {
            return Err(EddyProbeError::Faulted);
        }
        if r.eddy_probe >= Self::eddy_probe_count(hal) {
            return Err(EddyProbeError::NoSuchEddyProbe);
        }
        let st = self
            .eddy_probes
            .get_mut(usize::from(r.eddy_probe))
            .ok_or(EddyProbeError::NoSuchEddyProbe)?;
        st.decimate = r.decimate;
        st.dec_count = 0;
        st.fill = 0;
        st.dropped = 0;
        Ok(())
    }

    /// EddyProbe sample batches (the `EddyProbeFlush` chore; L's because L owns
    /// the samples and their batch).
    pub(crate) fn flush_eddy_probe_batches(
        &mut self,
        ts: &TopicSeq,
        now: Tick,
        out: &mut impl Outbox,
    ) {
        let min = self.eddy_probe_batch_min;
        for i in 0..MAX_EDDY_PROBES {
            if !self
                .eddy_probes
                .get(i)
                .is_some_and(|st| usize::from(st.fill) >= EDDY_PROBE_BATCH_LEN)
            {
                continue;
            }
            let Some(st) = self.eddy_probes.get(i).copied() else {
                continue;
            };
            if let Some(last) = st.last_batch
                && tick_diff(now, last) >= 0
                && (tick_diff(now, last) as u32) < min
            {
                continue;
            }
            let b = EddyProbeBatch {
                eddy_probe: i as u8,
                dropped: st.dropped,
                count: st.fill,
                samples: st.buf,
            };
            if self.publish(ts, out, EddyProbeTopic::TOPIC_ID, &b)
                && let Some(st) = self.eddy_probes.get_mut(i)
            {
                st.fill = 0;
                st.dropped = 0;
                st.last_batch = Some(now);
            }
        }
    }
}
