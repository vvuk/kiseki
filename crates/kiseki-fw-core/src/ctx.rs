// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The split contexts (`docs/proposals/firmware-contexts-proposal.md` step 3): the
//! cores as they run on a chip, each in its own execution context, joined
//! only by [`Shared`] split once ([`split`]).
//!
//! * [`MotionCtx`]: the motion interrupt. M every tick, then H's intake
//!   and one housekeeping chore of [`CHORE_ROTATION`] (H still runs in the
//!   motion interrupt in step 3; step 4 moves it to its own interrupt).
//!   It owns M's and H's state outright and takes no lock: nothing a
//!   lower-priority context does can hold it up. What it sends (M's and
//!   H's replies and topics) goes into the transmit ring ([`TX_RING`])
//!   through [`MotionCtx`]'s outbox, never into the board's transmit queue.
//! * [`LinkCtx`]: thread mode. L's request handling, its jobs, and its
//!   transmit path ([`LinkCtx::pump`]): the interrupt side's datagrams in
//!   ring order (topics numbered here: L is the only writer of the topic
//!   sequence), fault records, H's messages, L's own topics.
//!
//! Reply order: a request L forwards to M or H is answered by that core on
//! its next run, through the ring. Board code handles the next request only
//! once [`LinkCtx::ready`] holds (every forwarded command taken in, the ring
//! pumped), so replies leave in request order (the host matches them in
//! order, `docs/protocol.md`) and a stream start sent right after a
//! `GroupAlive` sees the group armed (ksk-gati). The wait is at most one
//! motion tick for M and one H slot for H.

use crate::shared::{TX_RING, TxConsumer, TxMsg, TxProducer};
use crate::*;
use core::mem::MaybeUninit;
use core::sync::atomic::Ordering;

/// Split `sh` once into the two contexts, M's core built in `store`. The
/// borrows last as long as the contexts: on a chip both are `'static`
/// (split at boot, before the motion interrupt starts); the simulator
/// leaks one of each per device.
///
/// [`split_parts`] then [`LinkParts::into_ctx`] and
/// [`MotionParts::into_ctx`], returned together.
pub fn split<'a, H: Hal, const M: usize, const Q: usize, const P: usize>(
    sh: &'a mut Shared<M, Q>,
    store: &'a mut MaybeUninit<MotionStore<M, Q, P>>,
    hal: &H,
    cfg: Config,
) -> (MotionCtx<'a, M, Q, P>, LinkCtx<'a, M, Q, P>) {
    let store = MotionStore::init(store, &cfg);
    let (m, l) = split_parts(sh, hal, cfg);
    let l = l.into_ctx();
    l.publish_gates(hal);
    (m.into_ctx(store), l)
}

/// [`split`] in steps, for a chip that stores each context in its own
/// static: [`MotionStore::init`]; the ports, the configuration and the
/// boot tick (a few words each); then each context built by its own
/// `into_ctx` where it is stored; then [`LinkCtx::publish_gates`]. A context is large (hundreds
/// of bytes to kilobytes), and the pair [`split`] returns was copied on
/// the stack once more before each half reached its static: at boot on
/// the STM32F103 those copies overflowed the stack (K-615). The motion
/// context is built by [`MotionParts::into_ctx`], not inlined, and H's
/// core by a constructor (not inlined either) that takes every large field
/// from a constant, so each level is built straight into its caller's
/// result and the only stack copy left is the caller's own, into its
/// static. M's core, the part that grows with the motor count (about 130
/// bytes a motor), is not in the context: it is a [`MotionStore`] in a
/// static of its own, built by [`MotionStore::init`] in a frame of its
/// own, so no frame holds both (the STM32F103 keeps every frame under 1.5
/// KiB, `fw/check-stack-frames.sh`). [`split`] is these steps, so both
/// paths build the same contexts.
pub fn split_parts<'a, H: Hal, const M: usize, const Q: usize>(
    sh: &'a mut Shared<M, Q>,
    hal: &H,
    cfg: Config,
) -> (MotionParts<'a, M, Q>, LinkParts<'a, M, Q>) {
    let boot = hal.now();
    let ports = sh.split(false);
    (
        MotionParts {
            mp: ports.motion,
            hp: ports.house,
            tx: ports.tx,
            cfg,
            boot,
        },
        LinkParts {
            p: ports.link,
            rx: ports.tx_rx,
            cfg,
        },
    )
}

/// M's core, apart from the motion context ([`split_parts`]): its state
/// grows with the motor count. A chip keeps it in a static of its own
/// ([`MotionStore::init`]); the context holds a reference to it.
#[derive(Debug)]
pub struct MotionStore<const M: usize, const Q: usize, const P: usize> {
    m: MotionCore<M, Q, P>,
}

impl<const M: usize, const Q: usize, const P: usize> MotionStore<M, Q, P> {
    /// M's core for `cfg` (its rates), empty, written into `slot`: the
    /// one stack copy of the core is this frame's (not inlined), never the
    /// caller's. Then hand it to [`MotionParts::into_ctx`] (`split` does
    /// both).
    #[inline(never)]
    pub fn init<'a>(slot: &'a mut MaybeUninit<Self>, cfg: &Config) -> &'a mut Self {
        slot.write(Self {
            m: MotionCore::new(
                cfg.motion_tick_ticks,
                cfg.tick_rate_hz,
                cfg.max_steps_per_tick,
            ),
        })
    }
}

/// The motion interrupt's share of a split ([`split_parts`]): its ports,
/// before [`MotionParts::into_ctx`] builds the context.
pub struct MotionParts<'a, const M: usize, const Q: usize> {
    mp: MotionPort<'a, M, Q>,
    hp: HousePort<'a, M, Q>,
    tx: TxProducer<'a>,
    cfg: Config,
    boot: Tick,
}

impl<'a, const M: usize, const Q: usize> MotionParts<'a, M, Q> {
    /// The motion interrupt's context, M's core in `store` (fresh from
    /// [`MotionStore::init`] with the same configuration). Not inlined: see
    /// [`split_parts`].
    #[inline(never)]
    pub fn into_ctx<const P: usize>(
        self,
        store: &'a mut MotionStore<M, Q, P>,
    ) -> MotionCtx<'a, M, Q, P> {
        const {
            assert!(
                Q <= MAX_QUEUE_DEPTH as usize,
                "queue depth above MAX_QUEUE_DEPTH"
            );
            assert!(Q >= 2, "queue depth below 2 cannot stream");
            assert!(M <= 255 && P <= 255, "motor/pin-slot counts must fit u8");
        }
        let cfg = self.cfg;
        MotionCtx {
            m: &mut store.m,
            h: HouseCore::new(
                self.boot,
                cfg.tick_rate_hz,
                cfg.motion_tick_ticks,
                cfg.watchdog,
            ),
            mp: self.mp,
            hp: self.hp,
            out: RingOutbox {
                p: self.tx,
                stage: TxMsg::EMPTY,
            },
        }
    }
}

/// Thread mode's share of a split ([`split_parts`]): its ports, before
/// [`LinkParts::into_ctx`] builds the context.
pub struct LinkParts<'a, const M: usize, const Q: usize> {
    p: LinkPort<'a, M, Q>,
    rx: TxConsumer<'a>,
    cfg: Config,
}

impl<'a, const M: usize, const Q: usize> LinkParts<'a, M, Q> {
    /// Thread mode's context (inlined: built in the caller's frame). Call
    /// [`LinkCtx::publish_gates`] on it before anything else.
    #[inline(always)]
    pub fn into_ctx<const P: usize>(self) -> LinkCtx<'a, M, Q, P> {
        const {
            assert!(
                Q <= MAX_QUEUE_DEPTH as usize,
                "queue depth above MAX_QUEUE_DEPTH"
            );
            assert!(Q >= 2, "queue depth below 2 cannot stream");
            assert!(M <= 255 && P <= 255, "motor/pin-slot counts must fit u8");
        }
        LinkCtx {
            l: LinkCore::new(self.cfg),
            p: self.p,
            rx: self.rx,
            replies_out: 0,
        }
    }
}

/// The interrupt side's outbox: datagrams into the transmit ring. A topic
/// is refused while no more than [`REPLY_RESERVE`] slots are free, so the
/// one reply a forwarded request can owe always fits ([`LinkCtx::ready`]).
pub(crate) struct RingOutbox<'a> {
    p: TxProducer<'a>,
    stage: TxMsg,
}

impl RingOutbox<'_> {
    fn free(&self) -> usize {
        TX_RING.saturating_sub(self.p.0.len())
    }
}

impl Outbox for RingOutbox<'_> {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.free() == 0 {
            return Err(OutboxFull);
        }
        self.stage.topic = false;
        Ok(&mut self.stage.buf)
    }
    fn grant_topic(&mut self) -> Result<&mut [u8], OutboxFull> {
        if self.free() <= REPLY_RESERVE {
            return Err(OutboxFull);
        }
        self.stage.topic = true;
        Ok(&mut self.stage.buf)
    }
    fn commit(&mut self, len: usize) {
        self.stage.len = len.min(self.stage.buf.len()) as u8;
        if !self.stage.topic {
            // Counted before the push (load and store: this end is the
            // only writer): L may see the count before the datagram,
            // never the reverse, so `LinkCtx::ready` errs on waiting.
            let n = self.p.1.load(Ordering::Relaxed);
            self.p.1.store(n.wrapping_add(1), Ordering::Release);
        }
        // Cannot fail: grant checked for room and only this end pushes.
        let _ = self.p.0.push(self.stage);
    }
}

/// What one [`MotionCtx::tick`] did, for board code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickDone {
    /// The chore of this tick ([`Chore::Board`]: board code runs its own;
    /// [`Chore::EddyProbeFlush`]: L's, board code wakes L).
    pub chore: Chore,
    /// `now` of the fast path.
    pub now: Tick,
    /// L has something to send or take in (wake its transmit path).
    pub link: bool,
}

/// Where a motor is between its microsteps ([`MotionCtx::motor_motion`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotorMotion {
    /// The evaluator after the last sample; at rest unless `moving`.
    pub state: kiseki_motion_eval::State,
    /// The instant of the sample after it (stale once the stream ended).
    pub next_sample: Tick,
    /// A stream has begun and not ended.
    pub moving: bool,
}

/// The motion interrupt's context: M, and H (step 3: in the same
/// interrupt, after M).
pub struct MotionCtx<'a, const M: usize, const Q: usize, const P: usize> {
    /// M's core, in its [`MotionStore`].
    m: &'a mut MotionCore<M, Q, P>,
    h: HouseCore<M, Q>,
    mp: MotionPort<'a, M, Q>,
    hp: HousePort<'a, M, Q>,
    out: RingOutbox<'a>,
}

impl<const M: usize, const Q: usize, const P: usize> MotionCtx<'_, M, Q, P> {
    /// One motion tick: M (its intake, pins, motion, triggers, reports),
    /// then H's intake and one chore of [`CHORE_ROTATION`].
    pub fn tick<H: MotionHal + HouseHal>(&mut self, hal: &mut H) -> TickDone {
        let now = self.fast_path(hal);
        let chore = self.h.next_chore();
        self.chore(hal, chore, now);
        hal.mark(TickPhase::Chore);
        TickDone {
            chore,
            now,
            link: self.link_due(),
        }
    }

    /// Where `motor` is between its microsteps (`None`: no such motor).
    /// For the simulator's rotor model; no firmware calls it.
    pub fn motor_motion<H: MotionHal>(&self, motor: u8) -> Option<crate::MotorMotion> {
        self.m.motor_motion::<H>(motor)
    }

    /// M alone (the fast path of [`MotionCtx::tick`]). Returns `now`.
    pub fn fast_path<H: MotionHal>(&mut self, hal: &mut H) -> Tick {
        let now = self.m.fast_path(hal, &mut self.mp, &mut self.out, true);
        hal.mark(TickPhase::HouseIntake);
        hal.mark(TickPhase::Reports);
        now
    }

    /// The next chore of [`CHORE_ROTATION`] (advances the rotation; for
    /// callers that run [`MotionCtx::fast_path`] and
    /// [`MotionCtx::chore`] separately).
    pub fn next_chore(&mut self) -> Chore {
        self.h.next_chore()
    }

    /// H alone: its intake, then chore `c` (nothing for
    /// [`Chore::EddyProbeFlush`], L's, and [`Chore::Board`]).
    pub fn chore<H: HouseHal>(&mut self, hal: &mut H, c: Chore, now: Tick) {
        self.h.absorb(hal, &mut self.hp, &mut self.out, usize::MAX);
        self.h.housekeeping(c, now, hal, &mut self.hp);
    }

    /// The tripped motion interrupt (overrun guard, `tick_overrun`): no
    /// fast path, no chore, only M's and H's intake, so the requests L
    /// forwards are still answered (refused, or read). Bounded: at most
    /// [`crate::motion::CMDS_PER_TICK`] commands for M.
    pub fn intake_only<H: MotionHal + HouseHal>(&mut self, hal: &mut H) -> bool {
        self.m.absorb(
            hal,
            &mut self.mp,
            &mut self.out,
            crate::motion::CMDS_PER_TICK,
        );
        self.h.absorb(hal, &mut self.hp, &mut self.out, usize::MAX);
        self.link_due()
    }

    /// Something for L: datagrams in the ring, fault records or H's
    /// messages (hint loads, no barrier).
    pub fn link_due(&self) -> bool {
        !self.out.p.0.is_empty() || self.mp.faults_queued() || self.hp.msgs_queued()
    }

    /// A fault detected by board code in the motion interrupt (M's
    /// fault handling).
    pub fn raise_fault<H: MotionHal>(&mut self, hal: &mut H, f: Fault) {
        self.m.raise(hal, &mut self.mp, f);
    }

    /// The motion interrupt overran its budget (see
    /// `tick_overrun`).
    pub fn tick_overrun<H: MotionHal>(&mut self, hal: &mut H, cost: u32) {
        self.m.tick_overrun(hal, &mut self.mp, cost);
    }

    /// The thread-mode supervisor stalled (H's, see
    /// `supervisor_lost`).
    pub fn supervisor_lost<H: HouseHal>(&mut self, hal: &mut H) {
        self.h.supervisor_lost(hal, &mut self.hp);
    }

    /// Board code in the motion interrupt (or before it starts): latch
    /// `f` with the tick-overrun lock-out (see `lock_out`).
    pub fn lock_out<H: MotionHal>(&mut self, hal: &mut H, f: Fault) {
        self.m.lock_out(hal, &mut self.mp, f);
    }

    /// Immediate halt from the motion context (see `halt`).
    pub fn halt<H: MotionHal>(&mut self, hal: &mut H) {
        let now = hal.now();
        self.m.halt::<H>(&mut self.mp, now);
        if crate::motion::ORDINARY_STOP_DROPS_STEPS {
            hal.discard_steps();
        }
    }

    /// A motor may be streaming (fast-path hint).
    pub fn motion_hint(&self) -> bool {
        self.m.motion_hint()
    }

    /// Segments started since boot (wrapping).
    pub fn segment_starts(&self) -> u32 {
        self.m.segment_starts()
    }

    /// Motor ticks that ended still behind after the catch-up cap, since
    /// boot (wrapping).
    pub fn catch_up_capped(&self) -> u32 {
        self.m.catch_up_capped()
    }

    /// Whether `motor` has a stream running or queued.
    pub fn motor_busy(&self, motor: u8) -> bool {
        usize::from(motor) < M
            && (self.m.motor_active(motor) || self.mp.seg_len(usize::from(motor)) != 0)
    }

    /// The tick-overrun lock-out is latched (until reset).
    pub fn locked_out(&self) -> bool {
        self.m.locked_out()
    }

    /// The instant of `motor`'s next sample: no step of its stream comes
    /// before it (samples without steps are not handed over). `Some` from
    /// the moment the stream's start is taken in from the ring (in the
    /// same tick as its message, usually), so also for a stream queued
    /// for later: then it is the stream's start, however far ahead. Once
    /// the stream runs and the tick has caught up, it is after the tick's
    /// evaluation instant (now plus the lead) by at most one motion
    /// period. `None` without a stream, for a motor past the table, and
    /// from the end of a stream (its last segment, or a stop). A timed
    /// back end that fills its output up to it caps the fill itself
    /// (`kiseki-fw-rp`'s precise-pio: at the newest window's end).
    pub fn next_sample(&self, motor: u8) -> Option<Tick> {
        self.m.next_sample(motor)
    }
}

/// Thread mode's context: L.
pub struct LinkCtx<'a, const M: usize, const Q: usize, const P: usize> {
    l: LinkCore<M, Q, P>,
    p: LinkPort<'a, M, Q>,
    rx: TxConsumer<'a>,
    /// Replies taken out of the transmit ring (wrapping; compared with
    /// the producer's count of replies pushed).
    replies_out: u32,
}

impl<const M: usize, const Q: usize, const P: usize> LinkCtx<'_, M, Q, P> {
    /// Publish which motors' drivers gate their enables (`hal`'s driver
    /// table, no motor configured yet): once, right after
    /// [`LinkParts::into_ctx`], before the motion interrupt starts
    /// ([`split`] does it).
    pub fn publish_gates<H: LinkHal>(&self, hal: &H) {
        self.l.publish_gates(hal, &self.p);
    }

    /// Handle one received datagram (`now`: read before decoding, the
    /// clock request's timestamp). Replies to `out`; a request for M or H
    /// is forwarded and answered by that core ([`LinkCtx::ready`]).
    pub fn handle<H: LinkHal>(
        &mut self,
        hal: &mut H,
        msg: &[u8],
        now: Tick,
        out: &mut impl Outbox,
    ) {
        self.l.handle(msg, now, hal, &mut self.p, out);
    }

    /// Received frames refused since boot (wrapping): no message, a body
    /// that does not decode, a topic the motion core had no room for.
    /// Board code compares it around a [`LinkCtx::handle`] to log a frame
    /// that went nowhere.
    pub fn bad_messages(&self) -> u32 {
        self.l.bad_messages()
    }

    /// [`LinkCtx::handle`] with the segment arithmetic done before
    /// (`prep.work(msg)`, see `handle_prepared`).
    pub fn handle_prepared<H: LinkHal>(
        &mut self,
        hal: &mut H,
        msg: &[u8],
        now: Tick,
        work: Option<SegmentWork>,
        prep: &mut EnqueuePrep<M>,
        out: &mut impl Outbox,
    ) {
        self.l.begin_work(work);
        self.l.handle(msg, now, hal, &mut self.p, out);
        self.l.end_work(prep);
    }

    /// The next request may be handled: M and H took in every command L
    /// forwarded and every reply they queued was pumped (call
    /// [`LinkCtx::pump`] while this is `false`), so a reply L sends itself
    /// cannot overtake one of theirs. Topics still in the ring do not hold
    /// the next request back (second review of ctx3, major 1: a relayed
    /// group stop must not wait behind telemetry while the link is at its
    /// topic limit); the ring keeps [`REPLY_RESERVE`] slots for the one
    /// reply a request can owe. On one core a context that took a command
    /// in has also answered it: it runs whole above thread mode.
    pub fn ready(&self) -> bool {
        !self.p.cmds_queued() && self.rx.1.load(Ordering::Acquire) == self.replies_out
    }

    /// Something to send or take in ([`LinkCtx::pump`] has work).
    pub fn pending(&self) -> bool {
        !self.rx.0.is_empty()
            || self.p.inbound_pending()
            || (self.l.faults_unsent() && self.l.host_seen())
    }

    /// L's transmit path: the interrupt side's datagrams in ring order
    /// (topics numbered now), the fault records, H's messages, the faults.
    /// Stops at the first datagram `out` refuses (kept for the next call).
    /// Returns [`LinkCtx::pending`].
    pub fn pump(&mut self, out: &mut impl Outbox) -> bool {
        while let Some(d) = self.rx.0.peek() {
            let g = if d.topic {
                out.grant_topic()
            } else {
                out.grant()
            };
            let Ok(buf) = g else { break };
            let n = usize::from(d.len);
            let (Some(dst), Some(src)) = (buf.get_mut(..n), d.buf.get(..n)) else {
                // Cannot happen (the outbox grants at least
                // MIN_LINK_MESSAGE); dropped rather than looping.
                self.take_head(d.topic);
                continue;
            };
            dst.copy_from_slice(src);
            if d.topic
                && let Some(s) = dst.get_mut(2)
            {
                // Seq1 header (M and H number nothing): key, then seq.
                *s = self.p.topic().peek();
            }
            out.commit(n);
            crate::preempt::point(crate::preempt::Point::PumpCommit);
            if d.topic {
                self.p.topic().advance();
                crate::preempt::point(crate::preempt::Point::PumpAdvance);
            }
            self.take_head(d.topic);
        }
        self.l.collect_faults(&mut self.p);
        // Faults before H's messages (as the fast path sent them before
        // the chore's Credits): a host learns of the fault before the
        // Credit of the stopped stream. They wait for the first host
        // message: one raised at boot (a boot check's lock-out) reaches
        // the host that connects, not the empty link before it. PROPOSED.
        if self.l.host_seen() {
            self.l.flush_faults(self.p.topic(), out);
        }
        self.l.flush_house(&mut self.p, out, usize::MAX);
        self.pending()
    }

    /// Datagrams in the transmit ring (tests).
    #[cfg(test)]
    pub(crate) fn ring_len(&self) -> usize {
        self.rx.0.len()
    }

    /// H's `heaters_active` word as L reads it (tests).
    #[cfg(test)]
    pub(crate) fn heaters_active(&self) -> bool {
        self.p.hw().heaters_active()
    }

    /// Remove the ring's head (a reply when `!topic`: counted out).
    fn take_head(&mut self, topic: bool) {
        let _ = self.rx.0.pop();
        if !topic {
            self.replies_out = self.replies_out.wrapping_add(1);
        }
    }

    /// L's eddy probe batch flush ([`Chore::EddyProbeFlush`]).
    pub fn flush_eddy_probe_batches(&mut self, now: Tick, out: &mut impl Outbox) {
        self.l.flush_eddy_probe_batches(self.p.topic(), now, out);
    }

    /// L's load-cell batch flush: board code with a load-cell reader calls
    /// it beside [`Self::flush_eddy_probe_batches`].
    pub fn flush_load_cell_batches(&mut self, now: Tick, out: &mut impl Outbox) {
        self.l.flush_load_cell_batches(self.p.topic(), now, out);
    }

    /// Accelerometer batches ([`crate::accel`]): board code calls this from
    /// the L chore slot ([`Chore::EddyProbeFlush`]). Nothing in an image
    /// without an accelerometer ([`crate::Accelerometers::ACCEL`]). The
    /// stream state is the board's ([`crate::AccelPort`], lent by `hal`), as
    /// for every accelerometer entry point below.
    pub fn flush_accel_batches<H: LinkHal>(
        &mut self,
        hal: &mut H,
        now: Tick,
        out: &mut impl Outbox,
    ) {
        self.l.flush_accel_batches(hal, &self.p, now, out);
    }
    /// Take the pending accelerometer configuration job, if one waits.
    pub fn take_accel_job<H: LinkHal>(&mut self, hal: &mut H) -> Option<crate::AccelJob> {
        LinkCore::<M, Q, P>::take_accel_job(hal)
    }
    /// Finish the taken accelerometer job and send its reply.
    pub fn finish_accel_job<H: LinkHal>(
        &mut self,
        hal: &mut H,
        result: AccelConfigResult,
        out: &mut impl Outbox,
    ) {
        self.l.finish_accel_job(hal, result, out);
    }
    /// Drop the pending or running accelerometer job without a reply.
    pub fn cancel_accel_job<H: LinkHal>(&mut self, hal: &mut H) {
        LinkCore::<M, Q, P>::cancel_accel_job(hal);
    }
    /// Accelerometer `accel`'s stream, if it runs: board code reads the
    /// chip only then, and empties its FIFO when `run` changes.
    pub fn accel_run<H: LinkHal>(&self, hal: &mut H, accel: u8) -> Option<crate::AccelRun> {
        LinkCore::<M, Q, P>::accel_run(hal, accel)
    }
    /// One FIFO entry of accelerometer `accel`: the device tick at which its
    /// read started, the entries left in the FIFO after it, the raw X, Y, Z
    /// bytes. Constant work; ignored unless the stream runs.
    pub fn accel_push<H: LinkHal>(
        &mut self,
        hal: &mut H,
        accel: u8,
        read_tick: Tick,
        left: u8,
        raw: [u8; 6],
    ) {
        LinkCore::<M, Q, P>::accel_push(hal, accel, read_tick, left, raw);
    }
    /// A FIFO overflow (`Overflow`: flagged in the next batch) or a bus
    /// error / lost configuration (`Bus`, `NotConfigured`: the stream stops,
    /// its last batch carries the status).
    pub fn accel_event<H: LinkHal>(
        &mut self,
        hal: &mut H,
        accel: u8,
        status: kiseki_proto::AccelStatus,
    ) {
        LinkCore::<M, Q, P>::accel_event(hal, accel, status);
    }

    /// Advance the addressable LED chain ([`crate::led`]): thread mode
    /// calls this after a frame was latched and then until it returns
    /// `false` (frame sent and the reset gap over, nothing waiting).
    pub fn led_poll<H: LinkHal>(&mut self, hal: &mut H, now: Tick) -> bool {
        self.l.led_poll(hal, now)
    }

    /// See `bootloader_pending`.
    pub fn bootloader_pending(&self) -> bool {
        self.l.bootloader_pending()
    }
    /// See `host_active`.
    pub fn host_active(&self) -> bool {
        self.l.host_seen() && !self.p.hw().host_expired()
    }
    /// (count, device tick) of the last message that restarted the
    /// host-loss timer (a test and simulator observer; read-only).
    pub fn host_heard(&self) -> (u32, Tick) {
        self.p.lw().heard()
    }
    /// See `host_link_lost` (heater pins forced off by L at once).
    pub fn host_link_lost<H: LinkHal>(&mut self, hal: &mut H) {
        self.l.host_link_lost(hal, &mut self.p);
    }
    /// See `identity`.
    pub fn identity<H: LinkHal>(&self, hal: &H) -> kiseki_proto::Identity {
        self.l.identity(hal)
    }
    /// See `capabilities`.
    pub fn capabilities<H: LinkHal>(&self, hal: &H) -> Capabilities {
        self.l.capabilities(hal)
    }
    /// Latched fault as L knows it (records collected by [`LinkCtx::pump`]).
    pub fn fault(&self) -> Option<Fault> {
        self.l.fault()
    }
    /// The tick-overrun lock-out is latched (M's word).
    pub fn locked_out(&self) -> bool {
        self.p.mw().locked_out()
    }
    /// Diagnostic counters (summed over the cores).
    pub fn counters(&self) -> Counters {
        Counters {
            tx_dropped: self
                .l
                .tx_dropped()
                .saturating_add(self.p.mw().tx_dropped())
                .saturating_add(self.p.hw().tx_dropped()),
            bad_messages: self.l.bad_messages(),
        }
    }
    /// Whether `motor`'s driver is enabled (M's status word).
    pub fn motor_enabled(&self, motor: u8) -> bool {
        self.p.mw().status(usize::from(motor)) & shared::ENABLED != 0
    }
    /// See `motion_idle`.
    pub fn motion_idle(&self) -> bool {
        self.l.motion_idle(&self.p)
    }
    /// See `take_driver_job`.
    pub fn take_driver_job(&mut self) -> Option<DriverJob> {
        self.l.take_driver_job()
    }
    /// See `finish_driver_job`.
    pub fn finish_driver_job<H: LinkHal>(
        &mut self,
        hal: &H,
        result: Result<u32, DriverError>,
        out: &mut impl Outbox,
    ) {
        self.l.finish_driver_job(result, &self.p, out);
        self.l.publish_gates(hal, &self.p);
    }
    /// See `cancel_driver_job`.
    pub fn cancel_driver_job(&mut self) {
        self.l.cancel_driver_job();
    }
    /// See `take_eddy_probe_job`.
    pub fn take_eddy_probe_job(&mut self) -> Option<EddyProbeJob> {
        self.l.take_eddy_probe_job()
    }
    /// See `finish_eddy_probe_job`.
    pub fn finish_eddy_probe_job(&mut self, result: EddyProbeConfigResult, out: &mut impl Outbox) {
        self.l.finish_eddy_probe_job(&self.p, result, out);
    }
    /// See `cancel_eddy_probe_job`.
    pub fn cancel_eddy_probe_job(&mut self) {
        self.l.cancel_eddy_probe_job();
    }
    /// See `eddy_probe_config`.
    pub fn eddy_probe_config(&self, eddy_probe: u8) -> Option<EddyProbeConfig> {
        self.l.eddy_probe_config(eddy_probe)
    }
    /// Whether the eddy probe task may hold its bus and sample: always,
    /// unless the image shares the bus's DMA channels with the
    /// accelerometer ([`crate::EddyProbes::shares_dma_with_accel`]); then
    /// only while its configuration job runs, its stream is on or an eddy
    /// trigger is armed (K-553). The task releases the channels otherwise.
    pub fn eddy_probe_holds_dma<H: LinkHal>(&self, hal: &H) -> bool {
        self.l
            .eddy_probe_holds_dma(hal.shares_dma_with_accel(), &self.p)
    }
    /// See `eddy_probe_sample`.
    pub fn eddy_probe_sample(
        &mut self,
        eddy_probe: u8,
        read_tick: Tick,
        reading: EddyProbeReading,
    ) {
        self.l
            .eddy_probe_sample(&self.p, eddy_probe, read_tick, reading);
    }
    /// See `load_cell_config`.
    pub fn load_cell_config(&self, load_cell: u8) -> Option<(LoadCellConfig, u32)> {
        self.l.load_cell_config(load_cell)
    }
    /// See `load_cell_sample`.
    pub fn load_cell_sample(
        &mut self,
        load_cell: u8,
        generation: u32,
        read_tick: Tick,
        reading: LoadCellReading,
    ) {
        self.l
            .load_cell_sample(&self.p, load_cell, generation, read_tick, reading);
    }
    /// See `eddy_probe_poll_time`.
    pub fn eddy_probe_poll_time(&mut self, eddy_probe: u8, dur_us: u32, interval_us: u32) {
        self.l.eddy_probe_poll_time(eddy_probe, dur_us, interval_us);
    }
    /// See `clear_fault`.
    pub fn clear_fault(&mut self) -> Option<Fault> {
        self.l.clear_fault(&mut self.p)
    }
    /// See `motion_stalled`.
    pub fn motion_stalled<H: LinkHal>(&mut self, hal: &mut H) {
        self.l.motion_stalled(hal, &mut self.p);
    }
    /// See `lock_out`, raised from thread mode.
    ///
    /// M owns the lock-out: it is forwarded ([`MotionCmd`]) and latched on
    /// M's next tick. `false`: the command queue is full, call again.
    pub fn lock_out(&mut self, f: Fault) -> bool {
        self.p.send_m(crate::motion::MotionCmd::LockOut(f))
    }
}
