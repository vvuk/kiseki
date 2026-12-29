// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! L, the link core: request decode and routing, replies for L-owned
//! requests, configuration and identity, stream bookkeeping (expected
//! sequence, tail position, closed) and the producer side of the segment
//! rings, driver and eddy probe jobs, eddy probe sampling and batches, input
//! configuration, and the single publisher of `Fault` records (user
//! decision 2026-11-28) and of H's messages
//! (`docs/dev/05-firmware-architecture.md`).
//!
//! Requests owned by M or H are forwarded as commands; the owner answers.
//! Nothing L does for a request needs M to be held off: decode, checks
//! against published words, serialisation and clock reads are L's.

use crate::Leds;
use crate::accel::{
    self, AccelJob, AccelRun, AccelState, Accelerometers, MAX_ACCELS, PendingAccel,
};
use crate::eddy_probe::{self, EddyProbeState, PendingEddyProbe};
use crate::house::HouseCmd;
use crate::load_cell::{self, LoadCellSnap, LoadCellState, LoadCells, MAX_LOAD_CELLS};
use crate::motion::{MotionCmd, heaters_safe};
use crate::ring::Ring;
use crate::shared::{
    ACTIVE, ENABLED, EddyProbeSnap, G_PINS, HouseMsg, LinkPort, STOP_HALT, STOP_HEAT, STOP_MOTION,
    STOP_RELEASE, TopicSeq,
};
use crate::{
    BOOTLOADER_REBOOT_DELAY_MS, Clock, Config, DeviceIdentity, DriverJob, EddyProbeJob, EddyProbes,
    MAX_EDDY_PROBES, MAX_GROUPS, MAX_SENSORS, Outbox, Pins, Queued, Sensors, StepOutput, Thermal,
    send_stream_with, send_topic_with, send_with,
};
use kiseki_motion_eval::{
    EvalError, Prepared, Segment, State, ends_at_rest, prepare, prepared_end_state,
};
use kiseki_proto::*;
use serde::Serialize;

/// Tries `sync_epoch` gives M to finish writing a stop position (a few
/// stores) before the enqueue is refused as retryable.
const SYNC_EPOCH_TRIES: usize = 64;

/// The encoded [`MotorGroupResult`] an image without motor groups answers
/// every `kiseki/motor-group/set` with: `Err(NoSuchGroup)` (postcard: the
/// `Err` variant, then the error's; pinned by a test against the encoder).
pub(crate) const PLAIN_MOTOR_GROUP_SET: [u8; 2] = [1, 2];

/// The encoded [`MotorGroupState`] of an image without motor groups: no
/// group, none joined or inverted, `limit` for both limits (every field a
/// plain byte; pinned by a test against the encoder).
pub(crate) const fn plain_motor_group_state(limit: u8) -> [u8; 8] {
    [0, 0, 0, 0, 0, 0, limit, limit]
}

/// What L needs of the board.
pub trait LinkHal:
    Clock
    + Pins
    + StepOutput
    + Sensors
    + DeviceIdentity
    + Thermal
    + EddyProbes
    + LoadCells
    + Leds
    + Accelerometers
{
}
impl<
    T: Clock
        + Pins
        + StepOutput
        + Sensors
        + DeviceIdentity
        + Thermal
        + EddyProbes
        + LoadCells
        + Leds
        + Accelerometers,
> LinkHal for T
{
}

#[derive(Debug, Clone, Copy)]
struct PendingDriver {
    hdr: Header,
    job: DriverJob,
    taken: bool,
    /// A write accepted on an enabled (idle) motor: a retune of a
    /// configured driver, which keeps the motor configured if it is
    /// still enabled when the write finishes.
    retune: bool,
    /// The session ended while the bus task held this write
    /// ([`LinkCore::cancel_driver_job`]; a taken read is dropped instead):
    /// it stays here, so the write
    /// still counts as pending (enable and start refused, `Busy`), until
    /// the bus task finishes it, which then sends no reply.
    orphaned: bool,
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

    /// The tail known for `motor`.
    #[cfg(test)]
    pub(crate) fn tail(&self, motor: u8) -> Option<i128> {
        *self.tails.get(usize::from(motor))?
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
    let (motor, w) = if *k == StartStream::REQ_ID {
        let r = decode::<StreamStart>(body).ok()?;
        (r.motor, r.segment)
    } else if *k == Enqueue::REQ_ID || *k == EnqueueEnd::REQ_ID {
        let r = decode::<EnqueueSegment>(body).ok()?;
        (r.motor, r.segment)
    } else {
        return None;
    };
    Some((motor, wire_segment(&w)))
}

/// CHOPCONF, at the same address with dedge at the same bit on both chips
/// (TMC2209 datasheet Rev. 1.09 p. 33, TMC5160 Rev. 1.17 p. 52).
const CHOPCONF: u8 = 0x6C;
/// CHOPCONF.dedge: every STEP edge is a step.
const CHOPCONF_DEDGE: u32 = 1 << 29;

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
    /// CHOPCONF was written since boot or the last change of `configured`.
    wrote_chopconf: bool,
}

impl LMotor {
    const fn new() -> Self {
        Self {
            closed: false,
            tail_position: 0,
            expected_seq: None,
            epoch: 0,
            configured: false,
            wrote_chopconf: false,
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
    /// The eddy streams were ended for the current host-loss timer expiry
    /// (cleared when H clears the expiry): a stream the returning host starts
    /// before then is kept (K-553 delta review D1).
    eddy_ended_for_expiry: bool,
    eddy_probe_job: Option<PendingEddyProbe>,
    eddy_probe_batch_min: u32,
    load_cells: [LoadCellState; MAX_LOAD_CELLS],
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

/// [`EDDY_PROBE_BATCH_MIN_MS`] in device ticks (also the load cell's,
/// [`LOAD_CELL_BATCH_MIN_MS`]).
const _: () = assert!(LOAD_CELL_BATCH_MIN_MS == EDDY_PROBE_BATCH_MIN_MS);
fn eddy_probe_batch_min(tick_rate_hz: u32) -> u32 {
    let min = u64::from(tick_rate_hz).saturating_mul(u64::from(EDDY_PROBE_BATCH_MIN_MS)) / 1000;
    u32::try_from(min).unwrap_or(u32::MAX)
}

impl<const M: usize, const Q: usize, const P: usize> LinkCore<M, Q, P> {
    /// Not inlined, every large field a constant: built straight into the
    /// caller's result, no stack copy (`ctx::split_parts`, K-615).
    #[inline(never)]
    pub(crate) fn new(cfg: Config) -> Self {
        Self {
            cfg,
            motors: const { [const { LMotor::new() }; M] },
            driver_job: None,
            eddy_probes: const { [const { EddyProbeState::new() }; MAX_EDDY_PROBES] },
            eddy_ended_for_expiry: false,
            eddy_probe_job: None,
            eddy_probe_batch_min: eddy_probe_batch_min(cfg.tick_rate_hz),
            load_cells: const { [const { LoadCellState::new() }; MAX_LOAD_CELLS] },
            bootloader_pending: false,
            host_seen: false,
            inputs_configured: 0,
            bad_messages: 0,
            tx_dropped: 0,
            latched: None,
            pending: const { Ring::new() },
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

    pub(crate) fn identity<H: LinkHal>(&self, hal: &H) -> Identity {
        Identity {
            protocol_version: PROTOCOL_VERSION,
            schema_hash: hal.schema_hash(),
            build_hash: self.cfg.board_hash,
            device_id: hal.device_id(),
            firmware: hal.firmware_version(),
            image_id: hal.image_id(),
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
            sensor_dma_shared: hal.shares_dma_with_accel(),
            step_both_edges: hal.step_both_edges(),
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

    /// [`Self::reply`] with a body already encoded.
    fn reply_raw(&mut self, out: &mut impl Outbox, req: &Header, key: WireKey, body: &[u8]) {
        let hdr = Header {
            key,
            seq_no: req.seq_no,
        };
        let ok = match out.grant() {
            Ok(buf) => {
                let n = hdr
                    .write_to_slice(buf)
                    .map(|h| (h, h.saturating_add(body.len())));
                match n.and_then(|(h, n)| Some((buf.get_mut(h..n)?, n))) {
                    Some((dst, n)) => {
                        dst.copy_from_slice(body);
                        out.commit(n);
                        true
                    }
                    None => false,
                }
            }
            Err(_) => false,
        };
        if !ok {
            self.tx_dropped = self.tx_dropped.saturating_add(1);
        }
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

    /// [`Self::forward_m`] for the largest of the commands. Out of line and by
    /// reference: moved about in the dispatch it takes 200 bytes of flash.
    #[inline(never)]
    fn forward_arm(
        &mut self,
        p: &mut LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
        hdr: Header,
        r: &TriggerArm,
    ) {
        self.forward_m(p, out, Some(&hdr), MotionCmd::Arm(hdr, *r));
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
    /// tick overrun replaces it (the root cause), and an emergency stop
    /// button a `HostLost`.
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
            // A button pressed after the host was lost: the host that comes
            // back takes `HostLost` for harmless, and must hear of the press.
            let free = self
                .latched
                .is_none_or(|l| l.code == FaultCode::HostLost && f.code == FaultCode::StopInput);
            if lock || (f.severity >= Severity::StopMotion && free) {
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
                        p.lw().credit_sent::<Q>(p.tok(), i, c.free, kick);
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
        if H::ACCEL {
            Self::stop_accels(hal);
        }
        if hal.shares_dma_with_accel() {
            // An eddy stream no host will stop would hold the shared DMA
            // channels for good (K-553).
            self.stop_eddy_probe_streams();
        }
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
    pub(crate) fn publish_gates<H: LinkHal>(&self, hal: &H, p: &LinkPort<'_, M, Q>) {
        let mut g = 0u8;
        for i in 0..M.min(8) {
            if self.gated(hal, i as u8) {
                g |= 1 << i;
            }
        }
        p.lw().set_gated(p.tok(), g);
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
        if *k == Identify::REQ_ID {
            let id = self.identity(hal);
            self.reply(out, &hdr, Identify::RESP_ID, &id);
        } else if *k == Describe::REQ_ID {
            let info = DeviceInfo {
                schema_hash: hal.schema_hash(),
                protocol_version: PROTOCOL_VERSION,
                board_hash: self.cfg.board_hash,
                link: self.cfg.link,
                caps: self.capabilities(hal),
                uid_hash: kiseki_proto::identity::uid_hash(hal.unique_id()),
            };
            self.reply(out, &hdr, Describe::RESP_ID, &info);
        } else if *k == ChipIdEp::REQ_ID && hal.answers_chip_id() {
            // The frozen chip id (K-924): readable on any schema.
            let c = ChipId {
                uid_hash: kiseki_proto::identity::uid_hash(hal.unique_id()),
            };
            self.reply(out, &hdr, ChipIdEp::RESP_ID, &c);
        } else if *k == GetClock::REQ_ID {
            let s = ClockSample { tick: now };
            self.reply(out, &hdr, GetClock::RESP_ID, &s);
        } else if *k == HostAliveEp::REQ_ID {
            // The session's lifeline: the same sample, and it counts.
            let s = ClockSample { tick: now };
            self.reply(out, &hdr, HostAliveEp::RESP_ID, &s);
        } else if P > 0 && *k == ScheduleToggleEp::REQ_ID {
            req!(ScheduleToggle, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Toggle(hdr, r)
            ));
        } else if H::SENSORS && *k == ConfigureSensor::REQ_ID {
            req!(SensorConfig, |r| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::Sensor(hdr, r)
            ));
        } else if *k == StartStream::REQ_ID {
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
        } else if *k == Enqueue::REQ_ID || *k == EnqueueEnd::REQ_ID {
            let end = *k == EnqueueEnd::REQ_ID;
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
        } else if *k == Position::REQ_ID {
            req!(GetPosition, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Position(hdr, r.motor)
            ));
        } else if *k == HaltEp::REQ_ID {
            if H::ACCEL {
                Self::stop_accels(hal);
            }
            self.forward_m(p, out, Some(&hdr), MotionCmd::Halt(hdr));
        } else if *k == ClearFaultEp::REQ_ID {
            if H::ACCEL {
                Self::stop_accels(hal);
            }
            let cleared = self.clear_fault(p);
            // A locked-out device's fault goes out ahead of the ack (L is
            // the only fault publisher, so the order is decided here).
            self.flush_faults(p.topic(), out);
            let ack = ClearFaultAck {
                tick: hal.now(),
                cleared,
                watched: p.lw().stop_inputs().0,
            };
            self.reply(out, &hdr, ClearFaultEp::RESP_ID, &ack);
        } else if *k == GroupStopTopic::TOPIC_ID {
            topic!(GroupRef, |r| self.forward_m(
                p,
                out,
                None,
                MotionCmd::GroupStop(r)
            ));
        } else if *k == GroupAliveTopic::TOPIC_ID {
            topic!(GroupRef, |r| self.forward_m(
                p,
                out,
                None,
                // Stamped on arrival: M renews from it, not from when it
                // takes the command in (a late M must not extend it).
                MotionCmd::GroupAlive(r, now)
            ));
        } else if *k == GroupJoinEp::REQ_ID {
            req!(GroupJoin, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Join(hdr, r)
            ));
        } else if *k == TriggerArmEp::REQ_ID {
            req!(TriggerArm, |r| {
                // A stream would queue its batches ahead of the trigger's
                // messages on the link: arming ends it (review F1).
                if H::ACCEL {
                    Self::end_accels(hal, AccelStatus::TriggerArmed);
                }
                self.forward_arm(p, out, hdr, &r)
            });
        } else if *k == GroupListEp::REQ_ID {
            self.forward_m(p, out, Some(&hdr), MotionCmd::List(hdr));
        } else if !H::MOTOR_GROUPS
            && (*k == MotorGroupSetEp::REQ_ID || *k == MotorGroupGetEp::REQ_ID)
        {
            // An image without motor groups: both answered here, M not
            // involved, as fixed bytes (no serializer for them in the
            // image): `get` no group and the configured limit twice, `set`
            // refused `NoSuchGroup` without decoding its body (a malformed
            // one is refused the same way).
            let l = self.cfg.max_steps_per_tick;
            let st = plain_motor_group_state(l);
            let (key, body) = if *k == MotorGroupGetEp::REQ_ID {
                (MotorGroupGetEp::RESP_ID, &st[..])
            } else {
                (MotorGroupSetEp::RESP_ID, &PLAIN_MOTOR_GROUP_SET[..])
            };
            self.reply_raw(out, &hdr, key, body);
        } else if *k == MotorGroupSetEp::REQ_ID {
            req!(MotorGroupSet, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::MotorGroupSet(hdr, r)
            ));
        } else if *k == MotorGroupGetEp::REQ_ID {
            self.forward_m(p, out, Some(&hdr), MotionCmd::MotorGroupGet(hdr));
        } else if *k == InputReadEp::REQ_ID {
            let count = hal.input_count();
            let configured = self.inputs_configured;
            let mut levels = 0u32;
            for i in 0..count.min(32) {
                if configured & (1 << i) != 0 && hal.read_input(i) {
                    levels |= 1 << i;
                }
            }
            let l = InputLevels {
                count,
                levels,
                configured,
                watched: p.lw().stop_inputs().0,
            };
            self.reply(out, &hdr, InputReadEp::RESP_ID, &l.wire());
        } else if *k == InputConfigEp::REQ_ID {
            req!(InputConfig, |r| {
                let res = self.configure_input(hal, p, r);
                self.reply(out, &hdr, InputConfigEp::RESP_ID, &res);
            });
        } else if *k == MotorEnableEp::REQ_ID {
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
        } else if *k == DriverInfoEp::REQ_ID {
            req!(u8, |motor| {
                let res = self.driver_info(hal, motor);
                self.reply(out, &hdr, DriverInfoEp::RESP_ID, &res);
            });
        } else if *k == DriverRegEp::REQ_ID {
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
        } else if *k == DriverConfiguredEp::REQ_ID {
            req!(DriverConfigured, |r| {
                let res = self.driver_configured(hal, p, out, r);
                self.reply(out, &hdr, DriverConfiguredEp::RESP_ID, &res);
            });
        } else if *k == GroupDisarmEp::REQ_ID {
            req!(GroupRef, |r| self.forward_m(
                p,
                out,
                Some(&hdr),
                MotionCmd::Disarm(hdr, r)
            ));
        } else if *k == ThermalInfoEp::REQ_ID {
            self.forward_h(p, out, Some(&hdr), HouseCmd::Info(hdr));
        } else if cfg!(feature = "bench")
            && self.cfg.bench
            && (*k == HeaterConfigEp::REQ_ID || *k == PwmConfigEp::REQ_ID)
        {
            // Bench image: nothing heats or blows. Configuring a heater
            // arms it and a fan link can force a PWM output on, so both are
            // refused; the thermal chore still samples and reports.
            let res: ThermalResult = Err(ThermalError::Bench);
            let id = if *k == HeaterConfigEp::REQ_ID {
                HeaterConfigEp::RESP_ID
            } else {
                PwmConfigEp::RESP_ID
            };
            self.reply(out, &hdr, id, &res);
        } else if cfg!(feature = "bench")
            && self.cfg.bench
            && (*k == HeaterSetTopic::TOPIC_ID || *k == PwmSetTopic::TOPIC_ID)
        {
            // Bench image: heater and PWM output commands are dropped.
        } else if *k == HeaterConfigEp::REQ_ID {
            req!(HeaterConfig, |r| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::HeaterConfig(hdr, r)
            ));
        } else if *k == PwmConfigEp::REQ_ID {
            req!(PwmConfig, |r| self.forward_h(
                p,
                out,
                Some(&hdr),
                HouseCmd::PwmConfig(hdr, r)
            ));
        } else if *k == HeaterSetTopic::TOPIC_ID {
            topic!(HeaterSet, |r| {
                if restart_first {
                    p.lw().heard_now(p.tok(), hal.now());
                }
                self.forward_h(p, out, None, HouseCmd::HeaterSet(r))
            });
        } else if *k == PwmSetTopic::TOPIC_ID {
            topic!(PwmSet, |r| self.forward_h(
                p,
                out,
                None,
                HouseCmd::PwmSet(r)
            ));
        } else if *k == HostTimeoutEp::REQ_ID {
            req!(HostTimeoutReq, |r| {
                writes = r.is_some();
                self.forward_h(p, out, Some(&hdr), HouseCmd::HostTimeout(hdr, r))
            });
        } else if *k == BootloaderEnterEp::REQ_ID && hal.answers_bootloader_request() {
            req!(BootloaderEnter, |r| {
                let res = self.enter_bootloader(hal, p, r);
                self.reply(out, &hdr, BootloaderEnterEp::RESP_ID, &res);
            });
        } else if H::EDDY_PROBE && *k == EddyProbeConfigEp::REQ_ID {
            req!(EddyProbeConfig, |r| {
                if let Err(e) = self.eddy_probe_request(hal, p, hdr, r) {
                    let res: EddyProbeConfigResult = Err(e);
                    self.reply(out, &hdr, EddyProbeConfigEp::RESP_ID, &res);
                }
            });
        } else if H::EDDY_PROBE && *k == EddyProbeStatsEp::REQ_ID {
            req!(u8, |eddy_probe| {
                let res = self.eddy_probe_stats(hal, eddy_probe);
                self.reply(out, &hdr, EddyProbeStatsEp::RESP_ID, &res);
            });
        } else if H::EDDY_PROBE && *k == EddyProbeStreamEp::REQ_ID {
            req!(EddyProbeStream, |r| {
                let res = self.eddy_probe_stream(hal, p, r);
                self.reply(out, &hdr, EddyProbeStreamEp::RESP_ID, &res);
            });
        } else if H::LOAD_CELL && *k == LoadCellConfigEp::REQ_ID {
            req!(LoadCellConfig, |r| {
                let res = self.load_cell_request(hal, p, r);
                self.reply(out, &hdr, LoadCellConfigEp::RESP_ID, &res);
            });
        } else if H::LOAD_CELL && *k == LoadCellStreamEp::REQ_ID {
            req!(LoadCellStream, |r| {
                let res = self.load_cell_stream(hal, p, r);
                self.reply(out, &hdr, LoadCellStreamEp::RESP_ID, &res);
            });
        } else if H::ACCEL && *k == AccelConfigEp::REQ_ID {
            req!(AccelConfig, |r| {
                if let Err(e) = self.accel_request(hal, p, hdr, r) {
                    let res: AccelConfigResult = Err(e);
                    self.reply(out, &hdr, AccelConfigEp::RESP_ID, &res);
                }
            });
        } else if H::ACCEL && *k == AccelStreamEp::REQ_ID {
            req!(AccelStream, |r| {
                let res = self.accel_stream(hal, p, r);
                self.reply(out, &hdr, AccelStreamEp::RESP_ID, &res);
            });
        } else if H::LEDS && *k == LedInfoEp::REQ_ID {
            let info = hal.led_info();
            self.reply(out, &hdr, LedInfoEp::RESP_ID, &info);
        } else if H::LEDS && *k == LedWriteTopic::TOPIC_ID {
            // Not safety-gated: LEDs work in every state (faulted, bench).
            topic!(LedWrite, |r| {
                hal.led_write(&r, now);
            });
        } else if *k == SystemInfoEp::REQ_ID {
            let info = SystemInfo {
                bootloader: self.cfg.bootloader,
                reset_cause: self.cfg.reset_cause,
                watchdog: self.cfg.watchdog,
                bench: cfg!(feature = "bench") && self.cfg.bench,
            };
            self.reply(out, &hdr, SystemInfoEp::RESP_ID, &info);
        } else if *k == LinkStatsEp::REQ_ID {
            let mut s = hal.link_counters();
            s.rx_bad = self.bad_messages();
            s.alive_unmatched = p.mw().alive_unmatched();
            self.reply(out, &hdr, LinkStatsEp::RESP_ID, &s.wire());
        } else if cfg!(feature = "bench") && *k == TimingEp::REQ_ID {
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

    /// The configuration gate: `motor` has a register-bus driver (an
    /// entry in the image's driver table, fixed at build time) that is not
    /// configured. True from boot for every entry.
    fn gated<H: LinkHal>(&self, hal: &H, motor: u8) -> bool {
        hal.driver(motor).is_some()
            && self
                .motors
                .get(usize::from(motor))
                .is_some_and(|m| !m.configured)
    }

    fn write_pending(&self, motor: u8) -> bool {
        self.driver_job
            .is_some_and(|p| p.job.motor == motor && p.job.write.is_some())
    }

    /// The followers of `motor` when it leads a joined motor group
    /// (`followers`: M's word of every joined group's followers), else 0.
    fn joined_followers_of<H: LinkHal>(hal: &H, followers: u8, motor: u8) -> u8 {
        // An empty group's `trailing_zeros` is 8: it leads nothing.
        hal.motor_groups()
            .iter()
            .find(|g| g.trailing_zeros() == u32::from(motor))
            .map_or(0, |g| g & followers)
    }

    /// [`Self::busy`], a joined group's follower also while its leader is:
    /// its driver steps with the group's stream (the leader's). Only
    /// [`Self::busy`] on an image without motor groups.
    fn busy_with_leader<H: LinkHal>(hal: &H, p: &LinkPort<'_, M, Q>, i: usize) -> bool {
        if Self::busy(p, i) {
            return true;
        }
        if !H::MOTOR_GROUPS || i >= 8 {
            return false;
        }
        let bit = 1u8 << i;
        p.mw().followers() & bit != 0
            && hal
                .motor_groups()
                .iter()
                .find(|g| *g & bit != 0)
                .is_some_and(|g| Self::busy(p, g.trailing_zeros() as usize))
    }

    fn motor_enabled(p: &LinkPort<'_, M, Q>, i: usize) -> bool {
        i < M && p.mw().status(i) & ENABLED != 0
    }

    /// The registers a write may change on an enabled motor at standstill
    /// (user decision 2026-12-06: current and chopper without a release).
    /// Left out: VACTUAL (it turns the motor without a stream), SLAVECONF
    /// (bus timing), OTP_PROG and FACTORY_CONF (permanent fuses, clock
    /// trim), and the read-only registers. MRES in CHOPCONF must not
    /// change on an energised motor (the rotor would jump to the nearest
    /// position of the new resolution): the host guards that
    /// (docs/tmc2209.md "Changing the drive of an enabled motor").
    fn retune_register(kind: DriverKind, reg: u8) -> bool {
        match kind {
            // GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS, TCOOLTHRS,
            // SGTHRS, COOLCONF, CHOPCONF, PWMCONF (TMC2209 datasheet Rev.
            // 1.09 pp. 23-37).
            DriverKind::Tmc2209 => matches!(
                reg,
                0x00 | 0x01 | 0x10 | 0x11 | 0x13 | 0x14 | 0x40 | 0x42 | 0x6C | 0x70
            ),
            // GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS, TCOOLTHRS,
            // THIGH, CHOPCONF, COOLCONF, PWMCONF (TMC5160 datasheet Rev.
            // 1.17 pp. 32-38, 51-56): the TMC2209's set carried over (the
            // 2026-12-06 decision was made for the TMC2209). Left out:
            // GLOBALSCALER (0 is full scale and 1..31 "not allowed for
            // operation", p. 36, and nothing on the host retunes a TMC5160
            // yet: a raw write on an energised motor could jump it to full
            // scale), OTP_PROG, FACTORY_CONF, SHORT_CONF and DRV_CONF
            // (protection and gate drive), the motion controller (0x20..),
            // DCCTRL and the read-only registers.
            DriverKind::Tmc5160 => matches!(
                reg,
                0x00 | 0x01 | 0x10 | 0x11 | 0x13 | 0x14 | 0x15 | 0x6C | 0x6D | 0x70
            ),
        }
    }

    fn driver_info<H: LinkHal>(&self, hal: &H, motor: u8) -> DriverInfoResult {
        if Self::unavailable(hal, motor) {
            return Err(DriverError::Unavailable);
        }
        let m = self
            .motors
            .get(usize::from(motor))
            .ok_or(DriverError::NoSuchMotor)?;
        let mut info = hal.driver(motor).ok_or(DriverError::NoBus)?;
        info.configured = m.configured;
        Ok(info)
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
        if r.reg > 0x7F {
            return Err(DriverError::BadRegister);
        }
        // The driver must step on the edges this image makes.
        if r.reg == CHOPCONF
            && let Some(v) = r.write
            && (v & CHOPCONF_DEDGE != 0) != hal.step_both_edges()
        {
            return Err(DriverError::StepEdges);
        }
        // Writes: refused while the motor moves (a stream queued or
        // running); on an enabled motor at standstill only to the retune
        // registers (user decision 2026-12-06), which keep it configured.
        let i = usize::from(r.motor);
        let retune = r.write.is_some() && Self::motor_enabled(p, i);
        if r.write.is_some() && Self::busy_with_leader(hal, p, i) {
            return Err(DriverError::MotorActive);
        }
        if retune && !Self::retune_register(driver.kind, r.reg) {
            return Err(DriverError::MotorActive);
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
            },
            taken: false,
            retune,
            orphaned: false,
        });
        Ok(())
    }

    pub(crate) fn take_driver_job(&mut self) -> Option<DriverJob> {
        let j = self.driver_job.as_mut()?;
        if j.taken {
            return None;
        }
        j.taken = true;
        Some(j.job)
    }

    pub(crate) fn finish_driver_job(
        &mut self,
        result: Result<u32, DriverError>,
        p: &LinkPort<'_, M, Q>,
        out: &mut impl Outbox,
    ) {
        let Some(j) = self.driver_job.filter(|j| j.taken) else {
            return;
        };
        self.driver_job = None;
        let i = usize::from(j.job.motor);
        if j.orphaned {
            // The session that asked for it is gone: no reply, and a write
            // (landed or not, nobody verifies it) leaves the driver in an
            // unknown state: unconfigured, and not counted as written.
            if j.job.write.is_some()
                && let Some(m) = self.motors.get_mut(i)
            {
                m.wrote_chopconf = false;
                m.configured = false;
            }
            return;
        }
        // A retune keeps the motor configured only while it stays enabled
        // (the host checks IFCNT after each write and, on a failure after
        // the first write, marks the motor unconfigured, which releases
        // it: `tmc2209::retune_motor`). Released in between (host, fault):
        // a new configuration, as for any write on a released motor.
        let retune = j.retune && Self::motor_enabled(p, i);
        if result.is_ok()
            && j.job.write.is_some()
            && !retune
            && let Some(m) = self.motors.get_mut(i)
        {
            m.wrote_chopconf |= j.job.reg == CHOPCONF;
            m.configured = false;
        }
        let res: DriverRegResult = result;
        self.reply(out, &j.hdr, DriverRegEp::RESP_ID, &res);
    }

    /// Session end: a job not yet taken is dropped, and so is a read the
    /// bus task holds (it changes nothing in the driver, and the next
    /// session's request is accepted at once, ksk-1kvk). A write the bus
    /// task holds is kept as orphaned until [`Self::finish_driver_job`], so
    /// it still blocks enables and stream starts and its finish leaves the
    /// motor unconfigured.
    ///
    /// The late finish of a dropped read is a no-op: one bus task serves
    /// every driver job, one at a time, so while it still runs the read the
    /// slot is empty or holds a job not yet taken, which
    /// [`Self::finish_driver_job`] ignores.
    pub(crate) fn cancel_driver_job(&mut self) {
        match &mut self.driver_job {
            Some(j) if j.taken && j.job.write.is_some() => j.orphaned = true,
            _ => self.driver_job = None,
        }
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
        let busy = Self::busy_with_leader(hal, p, i);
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
            if !m.wrote_chopconf {
                return Err(DriverError::NotWritten);
            }
            m.configured = true;
            m.wrote_chopconf = false;
        } else {
            m.configured = false;
            m.wrote_chopconf = false;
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
        let (mut stop, mut levels) = p.lw().stop_inputs();
        stop &= !bit;
        levels &= !bit;
        if let (Some(_), Some(high)) = (r.pull, r.stop) {
            stop |= bit;
            levels |= u32::from(high) << r.input;
        }
        p.lw().set_stop_inputs(p.tok(), stop, levels);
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
        // A joined group's follower takes no stream of its own (read
        // after the epoch sync: M stores the word before it bumps the
        // epochs of a switch).
        if H::MOTOR_GROUPS && r.motor < 8 && p.mw().followers() & (1u8 << r.motor) != 0 {
            return Err(EnqueueError::Grouped);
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
        // A pending register write counts as gated for a start (below).
        let gated = self.gated(hal, r.motor) || self.write_pending(r.motor);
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
        // A joined group's stream (to its leader) steps every member:
        // each must be enabled and configured, as the leader.
        if H::MOTOR_GROUPS && r.start.is_some() {
            let members = Self::joined_followers_of(hal, p.mw().followers(), r.motor);
            for j in 0..M.min(8) as u8 {
                if members & (1u8 << j) == 0 {
                    continue;
                }
                if self.gated(hal, j) || self.write_pending(j) {
                    return Err(EnqueueError::DriverUnconfigured);
                }
                if p.mw().status(usize::from(j)) & ENABLED == 0 {
                    return Err(EnqueueError::MotorDisabled);
                }
            }
            crate::preempt::point(crate::preempt::Point::GroupMembers);
        }
        let m = self.motors.get_mut(i).ok_or(EnqueueError::NoSuchMotor)?;
        let restart = idle && r.start.is_some();
        if r.start.is_some() && !idle {
            return Err(EnqueueError::BadStart);
        }
        // A register write pending on the motor (a retune of an enabled
        // motor): no stream may start under it, the write must land at
        // standstill. No `Busy` on the wire: refused as unconfigured, the
        // host never sends a start with its own write outstanding.
        if r.start.is_some() && gated {
            return Err(EnqueueError::DriverUnconfigured);
        }
        if r.start.is_some() && status & ENABLED == 0 {
            return Err(EnqueueError::MotorDisabled);
        }
        // A segment that is not the next one: refused, and nothing else. The
        // queue runs on and the host sends again from `exp` (it reads from
        // the answer whether a segment is missing or came twice); if that
        // comes too late the queue runs dry, which is the fault.
        if let Some(exp) = m.expected_seq
            && !restart
            && r.seq != exp
        {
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
        p.lw().publish_ack::<Q>(p.tok(), i, free);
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
        hal: &mut H,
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
        if hal.shares_dma_with_accel() && Self::accel_holds_dma(hal) {
            return Err(EddyProbeError::AccelActive);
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

    /// An eddy probe stream is on.
    fn eddy_probe_streams(&self) -> bool {
        self.eddy_probes.iter().any(|s| s.decimate != 0)
    }

    /// Every eddy probe stream off (shared DMA builds, on host link loss
    /// and on host-loss timer expiry).
    fn stop_eddy_probe_streams(&mut self) {
        for st in self.eddy_probes.iter_mut() {
            st.decimate = 0;
            st.fill = 0;
        }
    }

    /// The eddy probe holds the DMA channels it shares with the
    /// accelerometer (`shared`, [`crate::EddyProbes::shares_dma_with_accel`]):
    /// its configuration job runs, its stream is on or an eddy trigger is
    /// armed. Host link loss and host-loss timer expiry end the stream
    /// (`flush_accel_batches`), so the rule depends on this state alone.
    /// Builds without the sharing: always (the eddy probe samples whenever
    /// it is configured).
    pub(crate) fn eddy_probe_holds_dma(&self, shared: bool, p: &LinkPort<'_, M, Q>) -> bool {
        !shared
            || self.eddy_probe_job.is_some()
            || self.eddy_probe_streams()
            || p.mw().armed_eddy_probes() != 0
    }

    /// The accelerometer holds the shared DMA channels: its configuration
    /// job runs or a stream is on.
    fn accel_holds_dma<H: LinkHal>(hal: &mut H) -> bool {
        H::ACCEL
            && hal
                .accel_port()
                .is_some_and(|a| a.job.is_some() || a.accels.iter().any(|s| s.streaming))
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
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        r: EddyProbeStream,
    ) -> EddyProbeStreamResult {
        if p.mw().locked_out() {
            return Err(EddyProbeError::Faulted);
        }
        if r.eddy_probe >= Self::eddy_probe_count(hal) {
            return Err(EddyProbeError::NoSuchEddyProbe);
        }
        if r.decimate != 0
            && hal.shares_dma_with_accel()
            && !self.eddy_probe_streams()
            && Self::accel_holds_dma(hal)
        {
            return Err(EddyProbeError::AccelActive);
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

    // ------------------------------------------------------------ load cell

    fn load_cell_count<H: LinkHal>(hal: &H) -> u8 {
        hal.load_cell_count().min(MAX_LOAD_CELLS as u8)
    }

    fn publish_load_cell(&self, p: &LinkPort<'_, M, Q>, i: usize) {
        if let Some(st) = self.load_cells.get(i) {
            let s = LoadCellSnap {
                stale_ticks: st.cfg.map(|c| c.stale_ticks),
                latest: st.latest,
                seq: st.seq,
            };
            p.lw().set_load_cell(p.tok(), i, &s);
        }
    }

    fn load_cell_request<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        r: LoadCellConfig,
    ) -> LoadCellConfigResult {
        if p.mw().locked_out() {
            return Err(LoadCellError::Faulted);
        }
        if r.load_cell >= Self::load_cell_count(hal) {
            return Err(LoadCellError::NoSuchLoadCell);
        }
        load_cell::check(&r, (self.cfg.tick_rate_hz / 1000).max(1))?;
        if r.load_cell < 8 && p.mw().armed_load_cells() & (1 << r.load_cell) != 0 {
            return Err(LoadCellError::Armed);
        }
        let st = self
            .load_cells
            .get_mut(usize::from(r.load_cell))
            .ok_or(LoadCellError::NoSuchLoadCell)?;
        st.configure(r);
        self.publish_load_cell(p, usize::from(r.load_cell));
        Ok(())
    }

    /// The configuration of load cell `load_cell` and its generation (the
    /// reader resets the chip when the generation changes), if configured.
    pub(crate) fn load_cell_config(&self, load_cell: u8) -> Option<(LoadCellConfig, u32)> {
        let st = self.load_cells.get(usize::from(load_cell))?;
        st.cfg.map(|c| (c, st.generation))
    }

    /// A reading of load cell `load_cell` read at `read_tick` for the
    /// configuration of `generation` (a reading for an older one is
    /// dropped: it came from before the chip's reset).
    pub(crate) fn load_cell_sample(
        &mut self,
        p: &LinkPort<'_, M, Q>,
        load_cell: u8,
        generation: u32,
        read_tick: Tick,
        reading: LoadCellReading,
    ) {
        let Some(st) = self.load_cells.get_mut(usize::from(load_cell)) else {
            return;
        };
        let Some(cfg) = st.cfg else {
            return;
        };
        if st.generation != generation {
            return;
        }
        st.push(LoadCellSample {
            tick: read_tick.wrapping_sub(cfg.sample_offset_ticks),
            reading,
        });
        self.publish_load_cell(p, usize::from(load_cell));
    }

    fn load_cell_stream<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        r: LoadCellStream,
    ) -> LoadCellStreamResult {
        if p.mw().locked_out() {
            return Err(LoadCellError::Faulted);
        }
        if r.load_cell >= Self::load_cell_count(hal) {
            return Err(LoadCellError::NoSuchLoadCell);
        }
        let st = self
            .load_cells
            .get_mut(usize::from(r.load_cell))
            .ok_or(LoadCellError::NoSuchLoadCell)?;
        st.decimate = r.decimate;
        st.dec_count = 0;
        st.fill = 0;
        st.dropped = 0;
        Ok(())
    }

    /// Load-cell sample batches (board code calls it in the eddy probe's
    /// flush slot, [`crate::Chore::EddyProbeFlush`], only in an image with
    /// a load-cell reader, so the others carry no batch encoder; L's
    /// because L owns the samples).
    pub(crate) fn flush_load_cell_batches(
        &mut self,
        ts: &TopicSeq,
        now: Tick,
        out: &mut impl Outbox,
    ) {
        // The same bound as the eddy probe's.
        let min = self.eddy_probe_batch_min;
        for i in 0..MAX_LOAD_CELLS {
            let Some(st) = self.load_cells.get(i).copied() else {
                continue;
            };
            if usize::from(st.fill) < LOAD_CELL_BATCH_LEN {
                continue;
            }
            if let Some(last) = st.last_batch
                && tick_diff(now, last) >= 0
                && (tick_diff(now, last) as u32) < min
            {
                continue;
            }
            let b = LoadCellBatch {
                load_cell: i as u8,
                dropped: st.dropped,
                count: st.fill,
                samples: st.buf,
            };
            if self.publish(ts, out, LoadCellTopic::TOPIC_ID, &b)
                && let Some(st) = self.load_cells.get_mut(i)
            {
                st.fill = 0;
                st.dropped = 0;
                st.last_batch = Some(now);
            }
        }
    }

    // ------------------------------------------------------------ accelerometer

    fn accel_count<H: LinkHal>(hal: &H) -> u8 {
        if H::ACCEL {
            hal.accel_count().min(MAX_ACCELS as u8)
        } else {
            0
        }
    }

    /// The board's stream state of accelerometer `accel` (index checked).
    fn accel_state<H: LinkHal>(hal: &mut H, accel: u8) -> Option<&mut AccelState> {
        if !H::ACCEL || accel >= Self::accel_count(hal) {
            return None;
        }
        hal.accel_port()?.accels.get_mut(usize::from(accel))
    }

    /// Every stream off (halt, fault clear, host link lost, host-loss
    /// timeout, a latched fault).
    fn stop_accels<H: LinkHal>(hal: &mut H) {
        if let Some(port) = hal.accel_port() {
            for st in port.accels.iter_mut() {
                st.stop();
            }
        }
    }

    /// Every running stream ended with `status`, its unsent batches dropped
    /// (a trigger was armed): only the empty terminal batch still goes out.
    fn end_accels<H: LinkHal>(hal: &mut H, status: AccelStatus) {
        if let Some(port) = hal.accel_port() {
            for st in port.accels.iter_mut() {
                st.end(status, true);
            }
        }
    }

    /// The bit rate the stream's bus share is bounded by: `Some(0)` on a
    /// point-to-point link, `None` on a CAN link whose board gave none
    /// (every rate refused, [`Accelerometers::accel_bus_bit_rate`]).
    fn accel_bus<H: LinkHal>(&self, hal: &H) -> Option<u32> {
        let b = hal.accel_bus_bit_rate();
        (self.cfg.link != LinkKind::Can || b != 0).then_some(b)
    }

    /// A trigger is armed on this device (M's published words).
    fn trigger_armed(p: &LinkPort<'_, M, Q>) -> bool {
        p.mw().armed_inputs() != 0 || p.mw().armed_eddy_probes() != 0
    }

    fn accel_request<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        hdr: Header,
        r: AccelConfig,
    ) -> Result<(), AccelError> {
        if p.mw().locked_out() {
            return Err(AccelError::Faulted);
        }
        if Self::accel_state(hal, r.accel).is_none() {
            return Err(AccelError::NoSuchAccel);
        }
        // The device's own bound on the bus share (review F3), whoever asks.
        match self.accel_bus(hal) {
            Some(b) if kiseki_proto::accel_rate_fits(r.rate, b) => {}
            _ => return Err(AccelError::BusShare),
        }
        if hal.shares_dma_with_accel() && self.eddy_probe_holds_dma(true, p) {
            return Err(AccelError::EddyProbeActive);
        }
        let port = hal.accel_port().ok_or(AccelError::NoSuchAccel)?;
        if port.job.is_some() {
            return Err(AccelError::Busy);
        }
        let st = port
            .accels
            .get_mut(usize::from(r.accel))
            .ok_or(AccelError::NoSuchAccel)?;
        if st.streaming {
            return Err(AccelError::Streaming);
        }
        st.cfg = None;
        port.job = Some(PendingAccel {
            seq: hdr.seq_no,
            job: AccelJob { cfg: r },
            taken: false,
        });
        Ok(())
    }

    pub(crate) fn take_accel_job<H: LinkHal>(hal: &mut H) -> Option<AccelJob> {
        if !H::ACCEL {
            return None;
        }
        let j = hal.accel_port()?.job.as_mut()?;
        if j.taken {
            return None;
        }
        j.taken = true;
        Some(j.job)
    }

    pub(crate) fn finish_accel_job<H: LinkHal>(
        &mut self,
        hal: &mut H,
        result: AccelConfigResult,
        out: &mut impl Outbox,
    ) {
        if !H::ACCEL {
            return;
        }
        let Some(port) = hal.accel_port() else {
            return;
        };
        let Some(j) = port.job.filter(|j| j.taken) else {
            return;
        };
        port.job = None;
        if let Some(st) = port.accels.get_mut(usize::from(j.job.cfg.accel)) {
            st.cfg = result.ok().map(|_| j.job.cfg);
        }
        let hdr = Header {
            key: AccelConfigEp::RESP_ID,
            seq_no: j.seq,
        };
        self.send(out, &hdr, &result);
    }

    pub(crate) fn cancel_accel_job<H: LinkHal>(hal: &mut H) {
        if !H::ACCEL {
            return;
        }
        if let Some(port) = hal.accel_port() {
            port.job = None;
        }
    }

    pub(crate) fn accel_run<H: LinkHal>(hal: &mut H, accel: u8) -> Option<AccelRun> {
        let st = Self::accel_state(hal, accel)?;
        if !st.streaming {
            return None;
        }
        Some(AccelRun {
            cfg: st.cfg?,
            run: st.run,
        })
    }

    fn accel_stream<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        r: AccelStream,
    ) -> AccelStreamResult {
        let faulted = self.faulted(p);
        let armed = Self::trigger_armed(p);
        let eddy = hal.shares_dma_with_accel() && self.eddy_probe_holds_dma(true, p);
        let bus = self.accel_bus(hal).unwrap_or(1);
        let min = accel::batch_min_ticks(self.cfg.tick_rate_hz, bus);
        let limit = accel::limit_ticks(self.cfg.tick_rate_hz, r.seconds);
        let now = hal.now();
        let st = Self::accel_state(hal, r.accel).ok_or(AccelError::NoSuchAccel)?;
        if !r.on {
            st.stop();
            return Ok(());
        }
        if faulted {
            return Err(AccelError::Faulted);
        }
        if st.streaming {
            return Err(AccelError::Streaming);
        }
        if st.cfg.is_none() {
            return Err(AccelError::NotConfigured);
        }
        if r.seconds == 0 {
            return Err(AccelError::NoDuration);
        }
        if armed {
            return Err(AccelError::TriggerArmed);
        }
        if eddy {
            return Err(AccelError::EddyProbeActive);
        }
        st.start(r.stream, min, limit, now);
        Ok(())
    }

    pub(crate) fn accel_push<H: LinkHal>(
        hal: &mut H,
        accel: u8,
        read_tick: Tick,
        left: u8,
        raw: [u8; ACCEL_SAMPLE_BYTES],
    ) {
        if let Some(st) = Self::accel_state(hal, accel) {
            st.push(read_tick, left, raw);
        }
    }

    pub(crate) fn accel_event<H: LinkHal>(hal: &mut H, accel: u8, status: AccelStatus) {
        if let Some(st) = Self::accel_state(hal, accel) {
            st.event(status);
        }
    }

    /// Accelerometer batches (board code, from the L chore slot). Also
    /// where a stream that outlived its host or a fault is stopped (the
    /// host-loss timer expired, or a fault is latched), one that reached
    /// its time limit or found a trigger armed is ended.
    pub(crate) fn flush_accel_batches<H: LinkHal>(
        &mut self,
        hal: &mut H,
        p: &LinkPort<'_, M, Q>,
        now: Tick,
        out: &mut impl Outbox,
    ) {
        if !H::ACCEL {
            return;
        }
        if p.hw().host_expired() || self.faulted(p) {
            Self::stop_accels(hal);
        }
        if !p.hw().host_expired() {
            self.eddy_ended_for_expiry = false;
        } else if !self.eddy_ended_for_expiry && hal.shares_dma_with_accel() {
            // Ended like the accelerometer's, or the stream would hold the
            // shared channels again once the host is heard (K-553 review 1).
            // Once per expiry: a stream the returning host starts before H
            // clears the expiry stays (K-553 delta review D1).
            self.eddy_ended_for_expiry = true;
            self.stop_eddy_probe_streams();
        }
        // An arming that raced a start (M publishes it after L forwarded it).
        if Self::trigger_armed(p) {
            Self::end_accels(hal, AccelStatus::TriggerArmed);
        }
        let bus = self.accel_bus(hal).unwrap_or(1);
        let min = accel::batch_min_ticks(self.cfg.tick_rate_hz, bus);
        for i in 0..Self::accel_count(hal) {
            if let Some(st) = Self::accel_state(hal, i) {
                st.advance(now, min);
            }
            // At most every buffer per call (the bucket allows a burst), and
            // only into an outbox that holds nothing else
            // (`Outbox::grant_stream`): on a bounded link one batch per
            // call. A refusal is not a drop: the batch waits in its buffer
            // (samples that then find every buffer full are dropped and
            // counted in the stream), so it is not counted in `tx_dropped`.
            for _ in 0..accel::ACCEL_BUFS {
                let Some(b) = Self::accel_state(hal, i).and_then(|st| st.due(i, min)) else {
                    break;
                };
                let ts = p.topic();
                let hdr = Header {
                    key: AccelTopic::TOPIC_ID,
                    seq_no: VarSeq::Seq1(ts.peek()),
                };
                if !send_stream_with(out, &hdr, &b) {
                    break;
                }
                ts.advance();
                if let Some(st) = Self::accel_state(hal, i) {
                    st.sent(min);
                }
            }
        }
    }
}
