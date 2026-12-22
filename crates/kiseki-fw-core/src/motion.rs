// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! M, the motion core: per-motor evaluators and the consumer side of the
//! segment rings, the pin schedule, stop groups and triggers, driver
//! enables, the tick-overrun lockout and M's fault latch
//! (`docs/proposals/firmware-contexts-proposal.md` sections 2 and 3).
//!
//! Reaches the other cores only through its [`MotionPort`]: it consumes
//! segments and [`MotionCmd`]s, reads the stop words of H and L, and
//! publishes its state in [`crate::shared::MotionWords`]. Requests L
//! forwards here are answered here (into the same outbox).

use crate::Queued;
use crate::groups::{Group, Trigger, Watch};
use crate::load_cell::{
    self, LoadCellCheck, LoadCellSnap, LoadCellTrigger, LoadCells, MAX_LOAD_CELLS,
};
use crate::shared::{
    ACTIVE, ENABLED, EddyProbeSnap, G_IN_USE, G_PINS, MotionPort, STOP_HALT, STOP_HEAT,
    STOP_MOTION, STOP_RELEASE, StopSeen,
};
#[cfg(test)]
use crate::shared::{HouseWords, LinkWords};
use crate::{
    Clock, EddyProbes, MAX_EDDY_PROBES, MAX_GROUPS, Outbox, Pins, StepOutput, Thermal, TickPhase,
    send_topic_with, send_with,
};
use kiseki_motion_eval::Evaluator;
use kiseki_proto::*;
use serde::Serialize;

/// What M needs of the board.
pub trait MotionHal: Clock + Pins + StepOutput + Thermal + EddyProbes + LoadCells {}
impl<T: Clock + Pins + StepOutput + Thermal + EddyProbes + LoadCells> MotionHal for T {}

/// Commands from L to M. Requests carry their header: M answers them.
#[derive(Debug, Clone, Copy)]
pub(crate) enum MotionCmd {
    Toggle(Header, ScheduleToggle),
    Position(Header, u8),
    Halt(Header),
    Enable {
        hdr: Header,
        r: MotorEnable,
        gated: bool,
        writing: bool,
    },
    /// Release one driver (it was marked unconfigured).
    Release(u8),
    GroupStop(GroupRef),
    /// A renewal and its arrival tick.
    GroupAlive(GroupRef, Tick),
    Join(Header, GroupJoin),
    Arm(Header, TriggerArm),
    List(Header),
    Disarm(Header, GroupRef),
    ClearFault,
    /// `lock_out` raised in another context.
    LockOut(Fault),
    /// `kiseki/motor-group/set`.
    MotorGroupSet(Header, MotorGroupSet),
    /// `kiseki/motor-group/get`.
    MotorGroupGet(Header),
}

/// The motor groups as M holds them (`docs/proposals/motor-groups-proposal.md`
/// sections 4 and 5): which are joined, and per joined member other than
/// its leader (a **follower**) its leader and its offset `K` in whole
/// microsteps. A follower's evaluator is not run while joined: its
/// position is derived from its leader's ([`MotionCore::motor_position`]).
#[derive(Debug)]
struct MotorGroups<const M: usize> {
    /// Joined groups (bit per group).
    joined: u8,
    /// Inverted members (relative to their leader) of the joined groups.
    invert: u8,
    /// Joined members other than their leader.
    followers: u8,
    /// Per follower its leader's index.
    leader: [u8; M],
    /// Per follower `K`: plain `floor(m) - floor(l)`, inverted
    /// `floor(m) + floor(l)` at the join (`m`, `l` the member's and the
    /// leader's positions then).
    k: [i64; M],
}

impl<const M: usize> MotorGroups<M> {
    const SPLIT: Self = Self {
        joined: 0,
        invert: 0,
        followers: 0,
        leader: [0; M],
        k: [0; M],
    };

    fn is_follower(&self, i: usize) -> bool {
        i < 8 && self.followers & (1u8 << i) != 0
    }
}

/// A follower's position from its leader's raw position `l` and its `K`:
/// plain `l + K`, inverted `K - floor(l) + 1/2` (on whole microsteps, so
/// an inverted member steps on the same samples as the leader, mirrored;
/// `docs/proposals/motor-groups-proposal.md` section 4). Wrapping, as the
/// evaluator's own position arithmetic.
fn derived_position(l: kiseki_motion_eval::RawPosition, k: i64, inverted: bool) -> i128 {
    use kiseki_motion_eval::{FRAC_BITS, ONE, whole_steps};
    if inverted {
        i128::from(k.wrapping_sub(whole_steps(l))).wrapping_shl(FRAC_BITS) | i128::from(ONE / 2)
    } else {
        l.wrapping_add(i128::from(k).wrapping_shl(FRAC_BITS))
    }
}

/// Commands M applies per motion tick at most (bounded work); the step-2
/// wrapper drains the queue completely after every request.
pub(crate) const CMDS_PER_TICK: usize = 4;

#[derive(Debug)]
struct MMotor {
    eval: Evaluator,
    /// Stop epoch as published (even).
    epoch: u32,
    current_seq: u8,
    current_end: bool,
    active: bool,
    next_sample: Tick,
    last_sample: Tick,
    stream_ticks: u32,
    completed: u8,
    last_completed_seq: Option<u8>,
    enabled: bool,
    enabled_since: Tick,
    /// The next segment, taken out of the ring ahead of its start by
    /// [`MotionCore::stage_one`] (one motor per tick), so the tick in
    /// which a segment ends only switches terms: four motors starting
    /// segments in the same tick no longer pop four rings in it (ksk-afus).
    /// Always of the motor's epoch when set (cleared on every stop).
    staged: Option<Queued>,
}

impl MMotor {
    const fn new() -> Self {
        Self {
            eval: Evaluator::new(0),
            epoch: 0,
            current_seq: 0,
            current_end: false,
            active: false,
            next_sample: 0,
            last_sample: 0,
            stream_ticks: 0,
            completed: 0,
            last_completed_seq: None,
            enabled: false,
            enabled_since: 0,
            staged: None,
        }
    }
    fn status(&self) -> u8 {
        (if self.active { ACTIVE } else { 0 }) | (if self.enabled { ENABLED } else { 0 })
    }
}

/// The motion core: `M` motors, ring depth `Q`, `P` pin slots.
#[derive(Debug)]
pub struct MotionCore<const M: usize, const Q: usize, const P: usize> {
    motors: [MMotor; M],
    pins: [Option<(u8, Tick)>; P],
    groups: [Option<Group>; MAX_GROUPS],
    fault: Option<Fault>,
    locked_out: bool,
    motion_tick_ticks: u32,
    tick_rate_hz: u32,
    /// Fast-path hints: `false` only when M saw nothing of the kind.
    hint_pins: bool,
    /// The pin slot due first (the largest `tick_diff(now, t)` when it was
    /// computed), or the tick the slots were cleared: the fast path scans
    /// the slots only once `tick_diff(now, pins_due) >= 0`. Every slot's
    /// `tick_diff(now, t)` grows by the same amount as `now` advances, so
    /// no slot is due before this one; a clear sets it to the clear's
    /// tick, so the next scan (hint and `G_PINS` cleared) runs on the
    /// same tick as it did without the gate.
    pins_due: Tick,
    hint_motion: bool,
    hint_groups: bool,
    /// Any hint or `backlog` is set (one load for the idle check; kept in
    /// step by `sync_busy` after every write of those).
    busy: bool,
    seen_pushes: u32,
    /// L's news word as last taken in, and commands still queued after a
    /// bounded drain.
    seen_news: u32,
    backlog: bool,
    seen_h: StopSeen,
    seen_l: StopSeen,
    /// Last consistent copy of each eddy probe cell.
    eddy_probes: [EddyProbeSnap; MAX_EDDY_PROBES],
    /// Last consistent copy of each load-cell cell.
    load_cells: [LoadCellSnap; MAX_LOAD_CELLS],
    /// Segments started (wrapping; statistics only).
    starts: u32,
    /// Segment starts that found nothing staged and popped the ring in the
    /// boundary tick (stream starts, and a segment queued too late to be
    /// staged).
    start_pops: u32,
    /// Motor ticks that hit the catch-up cap ([`CATCH_UP`]) still behind.
    catch_up_capped: u32,
    /// Next motor [`MotionCore::stage_one`] looks at.
    stage_rr: u8,
    /// Motor groups (all split at boot).
    mg: MotorGroups<M>,
    /// [`crate::Config::max_steps_per_tick`]: the limit reported for an
    /// image without motor groups, and where the board gives none.
    max_steps: u8,
}

/// Largest tick parameter: wrapping tick arithmetic compares signed
/// 32-bit differences.
const MAX_PARAM_TICKS: u32 = i32::MAX as u32;

impl<const M: usize, const Q: usize, const P: usize> MotionCore<M, Q, P> {
    /// Not inlined, every large field a constant: built straight into the
    /// caller's result, no stack copy (`ctx::MotionStore::init`, K-615).
    #[inline(never)]
    pub(crate) fn new(motion_tick_ticks: u32, tick_rate_hz: u32, max_steps: u8) -> Self {
        Self {
            motors: const { [const { MMotor::new() }; M] },
            pins: const { [None; P] },
            groups: const { [None; MAX_GROUPS] },
            fault: None,
            locked_out: false,
            motion_tick_ticks,
            tick_rate_hz,
            // No slot armed: nothing to scan (the hint is exact).
            hint_pins: false,
            pins_due: 0,
            hint_motion: true,
            hint_groups: true,
            busy: true,
            seen_pushes: 0,
            seen_news: 0,
            backlog: false,
            seen_h: StopSeen::ZERO,
            seen_l: StopSeen::ZERO,
            eddy_probes: const { [EddyProbeSnap::EMPTY; MAX_EDDY_PROBES] },
            load_cells: const { [LoadCellSnap::EMPTY; MAX_LOAD_CELLS] },
            starts: 0,
            start_pops: 0,
            catch_up_capped: 0,
            stage_rr: 0,
            mg: MotorGroups::SPLIT,
            max_steps,
        }
    }

    // ------------------------------------------------------------ getters

    #[cfg(test)]
    pub(crate) fn fault(&self) -> Option<Fault> {
        self.fault
    }
    pub(crate) fn locked_out(&self) -> bool {
        self.locked_out
    }
    pub(crate) fn motion_hint(&self) -> bool {
        self.hint_motion
    }
    pub(crate) fn segment_starts(&self) -> u32 {
        self.starts
    }
    /// Motor ticks that hit the catch-up cap still behind (since boot,
    /// wrapping; reported in the timing statistics; a fault for a lag
    /// past the lead is OPEN).
    pub(crate) fn catch_up_capped(&self) -> u32 {
        self.catch_up_capped
    }
    /// Segment starts that popped the ring in their own tick.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn segment_start_pops(&self) -> u32 {
        self.start_pops
    }
    pub(crate) fn motor_active(&self, motor: u8) -> bool {
        self.motors
            .get(usize::from(motor))
            .is_some_and(|m| m.active)
    }

    /// The instant of `motor`'s next sample while it has a stream (the
    /// start of the next window it will evaluate; a queued stream's start
    /// from the moment `scan_starts` takes it in), else `None`.
    pub(crate) fn next_sample(&self, motor: u8) -> Option<Tick> {
        self.motors
            .get(usize::from(motor))
            .and_then(|m| m.active.then_some(m.next_sample))
    }

    /// [`crate::MotionCtx::motor_motion`].
    pub(crate) fn motor_motion<H: StepOutput>(&self, motor: u8) -> Option<crate::MotorMotion> {
        use kiseki_motion_eval::{FRAC_BITS, State};
        let i = usize::from(motor);
        let own = self.motors.get(i)?;
        // A joined follower moves as its leader, mirrored if inverted: the
        // whole-step mirror of `derived_position` (`K - floor(l) + 1/2`)
        // is `K + 1 - l` between the steps.
        let follower = self.is_follower::<H>(i);
        let (m, k) = if follower {
            let l = self.mg.leader.get(i)?;
            (self.motors.get(usize::from(*l))?, *self.mg.k.get(i)?)
        } else {
            (own, 0)
        };
        let mut s = m.eval.state();
        let started = m.active && !(m.eval.is_idle() && m.stream_ticks == 0);
        if !started {
            s = State::at_rest(s.position);
        }
        if follower && self.mg.invert & (1u8 << i) != 0 {
            s.position = i128::from(k.wrapping_add(1))
                .wrapping_shl(FRAC_BITS)
                .wrapping_sub(s.position);
            s.d1 = s.d1.wrapping_neg();
            s.d2 = s.d2.wrapping_neg();
            s.d3 = s.d3.wrapping_neg();
        } else {
            s.position = s
                .position
                .wrapping_add(i128::from(k).wrapping_shl(FRAC_BITS));
        }
        Some(crate::MotorMotion {
            state: s,
            next_sample: m.next_sample,
            moving: started,
        })
    }

    fn faulted(&self, p: &MotionPort<'_, M, Q>) -> bool {
        self.fault.is_some() || p.hw().latched() || p.lw().latched()
    }

    fn busy(&self, p: &MotionPort<'_, M, Q>, i: usize) -> bool {
        self.motors
            .get(i)
            .is_some_and(|m| m.active || m.staged.is_some())
            || p.seg_len(i) != 0
    }

    /// Motor `i` is a joined group's follower. Always `false` on an image
    /// without motor groups: every follower path below compiles out there.
    #[inline(always)]
    fn is_follower<H: StepOutput>(&self, i: usize) -> bool {
        H::MOTOR_GROUPS && self.mg.is_follower(i)
    }

    /// [`MotionCore::busy`], a joined group's follower also while its
    /// leader is (its driver steps with the leader's stream).
    fn busy_with_leader<H: StepOutput>(&self, p: &MotionPort<'_, M, Q>, i: usize) -> bool {
        self.busy(p, i)
            || (self.is_follower::<H>(i)
                && self
                    .mg
                    .leader
                    .get(i)
                    .is_some_and(|&l| self.busy(p, usize::from(l))))
    }

    /// Motor `i`'s raw position: its evaluator's, or for a joined
    /// group's follower the one derived from its leader's.
    fn motor_position<H: StepOutput>(&self, i: usize) -> kiseki_motion_eval::RawPosition {
        let own = self.motors.get(i).map_or(0, |m| m.eval.position());
        if !self.is_follower::<H>(i) {
            return own;
        }
        let (Some(&l), Some(&k)) = (self.mg.leader.get(i), self.mg.k.get(i)) else {
            return own;
        };
        let Some(lm) = self.motors.get(usize::from(l)) else {
            return own;
        };
        derived_position(lm.eval.position(), k, self.mg.invert & (1u8 << i) != 0)
    }

    fn unavailable<H: MotionHal>(hal: &H, motor: u8) -> bool {
        usize::from(motor) < M && !hal.motor_available(motor)
    }

    fn unavailable_mask<H: MotionHal>(hal: &H) -> u8 {
        (0..M.min(8) as u8)
            .filter(|&i| !hal.motor_available(i))
            .fold(0u8, |a, i| a | (1u8 << i))
    }

    // ------------------------------------------------------------ output

    fn reply<T: Serialize>(
        &self,
        p: &MotionPort<'_, M, Q>,
        out: &mut impl Outbox,
        req: &Header,
        key: WireKey,
        body: &T,
    ) {
        let hdr = Header {
            key,
            seq_no: req.seq_no,
        };
        if !send_with(out, &hdr, body) {
            p.mw().count_dropped(p.tok());
        }
    }

    fn publish<T: Serialize>(
        &mut self,
        p: &MotionPort<'_, M, Q>,
        out: &mut impl Outbox,
        key: WireKey,
        body: &T,
    ) -> bool {
        // Split contexts: a placeholder, L's transmit path numbers it.
        let hdr = Header {
            key,
            seq_no: VarSeq::Seq1(p.topic().map_or(0, crate::shared::TopicSeq::peek)),
        };
        let ok = send_topic_with(out, &hdr, body);
        if ok {
            if let Some(t) = p.topic() {
                t.advance();
            }
        } else {
            p.mw().count_dropped(p.tok());
        }
        ok
    }

    /// Publish every summary word from the state (after a change).
    fn publish_summary(&self, p: &MotionPort<'_, M, Q>) {
        let (mut member, mut stopped, mut armed) = (0u32, 0u32, 0u32);
        let (mut inputs, mut eddy_probes, mut load_cells) = (0u32, 0u8, 0u8);
        let mut in_use = false;
        for g in self.groups.iter().flatten() {
            in_use = true;
            let m = u32::from(g.motors);
            member |= m;
            if g.stopped.is_some() {
                stopped |= m;
            }
            let ok = if g.keepalive_ticks > 0 {
                g.alive_seen
            } else {
                g.trigger.is_some()
            };
            if ok {
                armed |= m;
            }
            if let Some(t) = g.trigger
                && t.fired.is_none()
            {
                match t.watch {
                    Watch::Digital { input, .. } if input < 32 => inputs |= 1 << input,
                    Watch::EddyProbe { eddy_probe, .. } if eddy_probe < 8 => {
                        eddy_probes |= 1 << eddy_probe
                    }
                    Watch::LoadCell { load_cell, .. } if load_cell < 8 => {
                        load_cells |= 1 << load_cell
                    }
                    _ => {}
                }
            }
        }
        let mut w = member | (stopped << 8) | (armed << 16);
        if in_use {
            w |= G_IN_USE;
        }
        if self.pins.iter().any(Option::is_some) {
            w |= G_PINS;
        }
        p.mw()
            .set_groups(p.tok(), w, inputs, eddy_probes, load_cells);
        for (i, m) in self.motors.iter().enumerate() {
            p.mw().set_status(p.tok(), i, m.status());
        }
    }

    fn refresh_hints(&mut self) {
        self.hint_pins = self.pins.iter().any(Option::is_some);
        self.hint_motion = self.motors.iter().any(|m| m.active);
        self.hint_groups = self.groups.iter().any(Option::is_some);
        self.sync_busy();
    }

    #[inline(always)]
    fn sync_busy(&mut self) {
        self.busy = self.hint_pins || self.hint_motion || self.hint_groups || self.backlog;
    }

    // ------------------------------------------------------------ absorb

    /// Apply what H and L asked for: their stop words, up to `max`
    /// commands, and stream starts L pushed. Returns whether anything
    /// changed.
    ///
    /// Nothing-new path (inline): one load of L's news word, one of H's
    /// stop word, no stores. Everything else is out of line.
    #[inline(always)]
    pub(crate) fn absorb<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        out: &mut impl Outbox,
        max: usize,
    ) -> bool {
        let news = p.lw().news_m();
        if news == self.seen_news && !self.backlog && self.seen_h.same(p.hw().stop.load_relaxed()) {
            return false;
        }
        self.absorb_news(hal, p, &mut crate::DynOutbox(out), max, news)
    }

    /// Whether [`MotionCore::absorb`] has anything to take in (the step-2
    /// test wrapper's settle), the same two loads, without a port.
    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn has_news(&self, hw: &HouseWords<M>, lw: &LinkWords<M>) -> bool {
        lw.news_m() != self.seen_news || self.backlog || !self.seen_h.same(hw.stop.load_relaxed())
    }

    #[inline(never)]
    fn absorb_news<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        out: &mut crate::DynOutbox<'_>,
        max: usize,
        news: u32,
    ) -> bool {
        // Pairs with the Release bump of the news words read Relaxed.
        core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
        // Read before the sources below: anything L publishes after this
        // load bumps the word again and is seen next time.
        self.seen_news = news;
        let mut changed = false;
        let bits = self.seen_h.take(p.hw().stop.load()) | self.seen_l.take(p.lw().stop.load());
        if bits & ((1 << STOP_MOTION) | (1 << STOP_HALT) | (1 << STOP_RELEASE)) != 0 {
            if bits & ((1 << STOP_MOTION) | (1 << STOP_HALT)) != 0 {
                self.stop_all::<H>(p);
                if ORDINARY_STOP_DROPS_STEPS {
                    hal.discard_steps();
                }
                self.clear_pins(hal.now());
            }
            if bits & (1 << STOP_HALT) != 0 {
                self.groups = [None; MAX_GROUPS];
            }
            if bits & (1 << STOP_RELEASE) != 0 {
                self.release_all(hal, p);
            }
            changed = true;
        }
        let mut n = 0;
        while n < max {
            // Taken off the ring only once applied (and answered): L's
            // `ready` then cannot see an empty ring before the reply,
            // whatever the interleaving (two threads, a later second core).
            let Some(c) = p.cmds().peek() else { break };
            self.apply(c, hal, p, out);
            // Its effect published (status and group words) before the
            // command leaves the ring: L reads them for the next request.
            self.publish_summary(p);
            crate::preempt::point(crate::preempt::Point::MPop);
            let _ = p.cmds().pop();
            n = n.saturating_add(1);
            changed = true;
        }
        // Commands left over (bounded drain): look again next time.
        self.backlog = !p.cmds().is_empty();
        self.sync_busy();
        let pushes = p.lw().pushes();
        if pushes != self.seen_pushes {
            self.seen_pushes = pushes;
            self.scan_starts::<H>(p);
            changed = true;
        }
        if changed {
            self.refresh_hints();
            self.publish_summary(p);
        }
        changed
    }

    /// Activate idle motors whose ring starts with a stream start of the
    /// current epoch; drop entries that cannot belong to a stream (stale
    /// epoch, or a continuation for an idle motor: pushed across a stop).
    fn scan_starts<H: StepOutput>(&mut self, p: &mut MotionPort<'_, M, Q>) {
        let followers = self.mg.followers;
        for i in 0..M {
            let Some(m) = self.motors.get_mut(i) else {
                continue;
            };
            if m.active {
                continue;
            }
            // A joined follower never runs a stream of its own (L refuses
            // them; a push racing the join carries the old epoch): drop.
            if H::MOTOR_GROUPS && i < 8 && followers & (1u8 << i) != 0 {
                while p.segs().pop(i).is_some() {}
                continue;
            }
            while let Some(q) = p.segs().peek(i) {
                if q.epoch != m.epoch || q.start().is_none() {
                    let _ = p.segs().pop(i);
                    continue;
                }
                if let Some(t) = q.start() {
                    m.active = true;
                    m.next_sample = t;
                    m.last_sample = t;
                    m.stream_ticks = 0;
                }
                break;
            }
        }
    }

    fn apply<H: MotionHal>(
        &mut self,
        c: MotionCmd,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        out: &mut impl Outbox,
    ) {
        match c {
            MotionCmd::Toggle(hdr, r) if P > 0 => {
                let res = self.schedule_toggle(hal, p, r);
                self.reply(p, out, &hdr, ScheduleToggleEp::RESP_ID, &res);
            }
            // Never constructed without schedule slots (the link core
            // answers `kiseki/pin/toggle` like an unknown key there).
            MotionCmd::Toggle(..) => {}
            MotionCmd::Position(hdr, motor) => {
                let res = self.position(hal, motor);
                self.reply(p, out, &hdr, Position::RESP_ID, &res);
            }
            MotionCmd::Halt(hdr) => {
                self.halt::<H>(p, hal.now());
                if ORDINARY_STOP_DROPS_STEPS {
                    hal.discard_steps();
                }
                let ack = HaltAck { tick: hal.now() };
                self.reply(p, out, &hdr, HaltEp::RESP_ID, &ack);
            }
            MotionCmd::Enable {
                hdr,
                r,
                gated,
                writing,
            } => {
                let res = self.motor_enable(hal, p, r, gated, writing);
                self.reply(p, out, &hdr, MotorEnableEp::RESP_ID, &res);
            }
            // Not while a joined follower's group moves: the link core
            // refuses that release (`MotorActive`); kept here too so the
            // invariant does not rest on one caller (the driver stays
            // energised with its group; the leader's next stream start is
            // refused while the member is unconfigured).
            MotionCmd::Release(motor)
                if self.is_follower::<H>(usize::from(motor))
                    && self.busy_with_leader::<H>(p, usize::from(motor)) => {}
            MotionCmd::Release(motor) => {
                let now = hal.now();
                if let Some(m) = self.motors.get_mut(usize::from(motor))
                    && m.enabled
                {
                    m.enabled = false;
                    m.enabled_since = now;
                    hal.set_enabled(motor, false);
                }
            }
            MotionCmd::GroupStop(r) => {
                let now = hal.now();
                self.stop_group::<H>(p, r, StopCause::StopMessage, now);
            }
            MotionCmd::GroupAlive(r, at) => {
                let mut held = false;
                for g in self.groups.iter_mut().flatten() {
                    if g.id != r {
                        continue;
                    }
                    held = true;
                    if g.keepalive_ticks > 0 && g.stopped.is_none() {
                        g.alive_seen = true;
                        g.deadline = at.wrapping_add(g.keepalive_ticks);
                        g.alives = g.alives.saturating_add(1);
                        g.last_alive = at;
                    }
                }
                if !held {
                    p.mw().count_alive_unmatched(p.tok());
                }
            }
            MotionCmd::Join(hdr, r) => {
                let res = self.group_join(hal, p, r);
                self.reply(p, out, &hdr, GroupJoinEp::RESP_ID, &res);
            }
            MotionCmd::Arm(hdr, r) => {
                let res = self.trigger_arm(hal, p, r);
                self.reply(p, out, &hdr, TriggerArmEp::RESP_ID, &res);
            }
            MotionCmd::List(hdr) => {
                let mut l = GroupList {
                    armings: [None; MAX_WIRE_GROUPS],
                };
                for (dst, g) in l.armings.iter_mut().zip(self.groups.iter()) {
                    *dst = g.map(|g| g.id);
                }
                self.reply(p, out, &hdr, GroupListEp::RESP_ID, &l);
            }
            MotionCmd::Disarm(hdr, r) => {
                let ack = self.group_disarm(hal, p, r);
                self.reply(p, out, &hdr, GroupDisarmEp::RESP_ID, &ack);
            }
            MotionCmd::ClearFault => {
                if !self.locked_out {
                    self.fault = None;
                    p.mw().set_latched(p.tok(), false);
                }
            }
            MotionCmd::LockOut(f) => self.lock_out(hal, p, f),
            // Never constructed on an image without motor groups (the link
            // core answers both requests itself there).
            MotionCmd::MotorGroupSet(hdr, r) if H::MOTOR_GROUPS => {
                let res = self.motor_group_set(hal, p, r);
                self.reply(p, out, &hdr, MotorGroupSetEp::RESP_ID, &res);
            }
            MotionCmd::MotorGroupGet(hdr) if H::MOTOR_GROUPS => {
                let st = self.motor_group_state(hal);
                self.reply(p, out, &hdr, MotorGroupGetEp::RESP_ID, &st);
            }
            MotionCmd::MotorGroupSet(..) | MotionCmd::MotorGroupGet(_) => {}
        }
    }

    // ------------------------------------------------------------ motor groups

    /// The motor groups and the grouping in force
    /// (`kiseki/motor-group/get`, and every successful set's reply).
    fn motor_group_state<H: MotionHal>(&self, hal: &H) -> MotorGroupState {
        if !H::MOTOR_GROUPS {
            return MotorGroupState {
                groups: [0; MAX_MOTOR_GROUPS],
                joined: 0,
                invert: 0,
                limit: self.max_steps,
                limit_joined: self.max_steps,
            };
        }
        let groups = hal.motor_groups();
        let all = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| **g != 0)
            .fold(0u8, |a, (i, _)| a | (1u8 << i));
        MotorGroupState {
            groups,
            joined: self.mg.joined,
            invert: self.mg.invert,
            limit: hal.grouping_limit(self.mg.joined).unwrap_or(self.max_steps),
            limit_joined: hal.grouping_limit(all).unwrap_or(self.max_steps),
        }
    }

    /// `kiseki/motor-group/set` (`docs/proposals/motor-groups-proposal.md` section
    /// 5): refusals first, in this order, each changing nothing:
    /// `NoSuchGroup`, `BadInvert` (bits outside the group's followers),
    /// `Faulted`, `Busy` (any motor of the device busy, or a member in a
    /// stop group other than the leader on a join), then a repeat is
    /// answered as it stands (a join with the same mask keeps `K`; with
    /// another mask `Mismatch`; a split of a split group), then the step
    /// output's rewrite (which may refuse, `BadInvert` for members sharing
    /// a DIR pin). On a change: `K` per follower (join) or each
    /// follower's evaluator at its derived position (split), and every
    /// member's epoch bumped with its position, so L resynchronises each
    /// member's tail and an enqueue racing the switch is refused.
    fn motor_group_set<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        r: MotorGroupSet,
    ) -> MotorGroupResult {
        if !H::MOTOR_GROUPS {
            return Err(MotorGroupError::NoSuchGroup);
        }
        let groups = hal.motor_groups();
        let all: u8 = if M >= 8 {
            u8::MAX
        } else {
            (1u8 << M).wrapping_sub(1)
        };
        let g = match groups.get(usize::from(r.group)) {
            Some(&g) if g != 0 && g & !all == 0 => g,
            _ => return Err(MotorGroupError::NoSuchGroup),
        };
        let lead_bit = g & g.wrapping_neg();
        let lead = g.trailing_zeros() as usize;
        let followers = g & !lead_bit;
        if r.joined && r.invert & !followers != 0 {
            return Err(MotorGroupError::BadInvert);
        }
        if self.faulted(p) {
            return Err(MotorGroupError::Faulted);
        }
        if (0..M).any(|i| self.busy(p, i)) {
            return Err(MotorGroupError::Busy);
        }
        let may = if r.joined { lead_bit } else { 0 };
        if self
            .groups
            .iter()
            .flatten()
            .any(|s| s.motors & g & !may != 0)
        {
            return Err(MotorGroupError::Busy);
        }
        let bit = 1u8 << (r.group & 7);
        let is_joined = self.mg.joined & bit != 0;
        if r.joined && is_joined {
            return if self.mg.invert & g == r.invert {
                Ok(self.motor_group_state(hal))
            } else {
                Err(MotorGroupError::Mismatch)
            };
        }
        if !r.joined && !is_joined {
            return Ok(self.motor_group_state(hal));
        }
        hal.motor_group_switch(r.group, r.joined.then_some(r.invert))?;
        if r.joined {
            let l = self.motors.get(lead).map_or(0, |m| m.eval.whole_steps());
            for i in 0..M.min(8) {
                if followers & (1u8 << i) == 0 {
                    continue;
                }
                let m = self.motors.get(i).map_or(0, |m| m.eval.whole_steps());
                let inverted = r.invert & (1u8 << i) != 0;
                if let (Some(k), Some(ld)) = (self.mg.k.get_mut(i), self.mg.leader.get_mut(i)) {
                    *k = if inverted {
                        m.wrapping_add(l)
                    } else {
                        m.wrapping_sub(l)
                    };
                    *ld = lead as u8;
                }
            }
            self.mg.followers |= followers;
            self.mg.invert = (self.mg.invert & !g) | r.invert;
            self.mg.joined |= bit;
        } else {
            for i in 0..M.min(8) {
                if followers & (1u8 << i) == 0 {
                    continue;
                }
                let pos = self.motor_position::<H>(i);
                if let Some(m) = self.motors.get_mut(i) {
                    m.eval = Evaluator::new(pos);
                }
            }
            self.mg.followers &= !followers;
            self.mg.invert &= !g;
            self.mg.joined &= !bit;
        }
        // The followers word before the epochs: an enqueue that sees a
        // member's new epoch also sees whether it is a follower.
        p.mw().set_followers(p.tok(), self.mg.followers);
        for i in 0..M.min(8) {
            if g & (1u8 << i) != 0 {
                self.stop_motor::<H>(p, i);
            }
        }
        Ok(self.motor_group_state(hal))
    }

    // ------------------------------------------------------------ requests

    fn schedule_toggle<H: MotionHal>(
        &mut self,
        hal: &H,
        p: &MotionPort<'_, M, Q>,
        r: ScheduleToggle,
    ) -> ToggleResult {
        if self.faulted(p) {
            return Err(PinError::Faulted);
        }
        if r.pin >= hal.pin_count() {
            return Err(PinError::NoSuchPin);
        }
        if tick_diff(r.tick, hal.now()) < 0 {
            return Err(PinError::InPast);
        }
        let slot = self
            .pins
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(PinError::ScheduleFull)?;
        *slot = Some((r.pin, r.tick));
        self.rearm_pins_due(hal.now());
        Ok(())
    }

    pub(crate) fn position<H: MotionHal>(&self, hal: &H, motor: u8) -> PositionResult {
        if Self::unavailable(hal, motor) {
            return Err(MotorError::Unavailable);
        }
        let i = usize::from(motor);
        let own = self.motors.get(i).ok_or(MotorError::NoSuchMotor)?;
        // A joined group's follower: its derived position with the
        // leader's stream state (the group's stream is the leader's).
        let m = if self.is_follower::<H>(i) {
            self.mg
                .leader
                .get(i)
                .and_then(|&l| self.motors.get(usize::from(l)))
                .unwrap_or(own)
        } else {
            own
        };
        Ok(PositionReport {
            motor,
            tick: if m.active { m.last_sample } else { hal.now() },
            stream_ticks: m.stream_ticks,
            last_completed_seq: m.last_completed_seq,
            position: self.motor_position::<H>(i),
            moving: m.active,
            enabled: own.enabled,
        })
    }

    fn motor_enable<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &MotionPort<'_, M, Q>,
        r: MotorEnable,
        gated: bool,
        writing: bool,
    ) -> EnableResult {
        if Self::unavailable(hal, r.motor) {
            return Err(EnableError::Unavailable);
        }
        let now = hal.now();
        let faulted = self.faulted(p);
        let i = usize::from(r.motor);
        // A joined follower counts as busy while its leader is: its driver
        // steps with the group's stream (`docs/proposals/motor-groups-proposal.md`
        // section 5, "Member enable and disable").
        let busy = self.busy_with_leader::<H>(p, i);
        let m = self.motors.get_mut(i).ok_or(EnableError::NoSuchMotor)?;
        if r.enable != m.enabled {
            if r.enable && gated {
                return Err(EnableError::NotConfigured);
            }
            if r.enable && writing {
                return Err(EnableError::DriverBusy);
            }
            if r.enable && faulted {
                return Err(EnableError::Faulted);
            }
            if !r.enable && busy {
                return Err(EnableError::Busy);
            }
            m.enabled = r.enable;
            m.enabled_since = now;
            hal.set_enabled(r.motor, r.enable);
        }
        Ok(EnableAck {
            since: m.enabled_since,
            enabled: m.enabled,
        })
    }

    /// Release every driver (a `Shutdown` fault, bootloader entry).
    fn release_all<H: MotionHal>(&mut self, hal: &mut H, p: &MotionPort<'_, M, Q>) {
        let now = hal.now();
        for (i, m) in self.motors.iter_mut().enumerate() {
            if m.enabled {
                m.enabled = false;
                m.enabled_since = now;
                hal.set_enabled(i as u8, false);
                p.mw().set_status(p.tok(), i, m.status());
            }
        }
    }

    // ------------------------------------------------------------ stops

    /// Stop motor `i`: discard its ring in O(1), publish the new epoch
    /// and the stop position (L resets its stream bookkeeping from them).
    fn stop_motor<H: StepOutput>(&mut self, p: &mut MotionPort<'_, M, Q>, i: usize) {
        let had = self.busy(p, i);
        // A joined follower's stop position is its derived one (its own
        // evaluator is not run while joined).
        let follower = self
            .is_follower::<H>(i)
            .then(|| self.motor_position::<H>(i));
        let Some(m) = self.motors.get_mut(i) else {
            return;
        };
        if had {
            p.mw().kick_credit(p.tok(), i);
        }
        m.eval.stop();
        m.active = false;
        m.staged = None;
        p.mw()
            .publish_stop(p.tok(), i, follower.unwrap_or_else(|| m.eval.position()));
        m.epoch = p.mw().epoch(i);
        // Store (epoch) then load (the ring's tail in `discard`), against
        // L's store (push) then load (epoch recheck in `enqueue`): with
        // both fences SeqCst, either L sees the new epoch and refuses, or
        // this discard sees its push. An acknowledged segment is never
        // dropped as stale. Stop path only (not the idle path).
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        p.segs().discard(i);
        p.mw().set_status(p.tok(), i, m.status());
    }

    /// Drop every scheduled toggle at `now` (see `pins_due`).
    fn clear_pins(&mut self, now: Tick) {
        self.pins = [None; P];
        self.pins_due = now;
    }

    /// `pins_due` from the armed slots at `now`: the one with the largest
    /// `tick_diff(now, t)` (unchanged with no slot armed).
    fn rearm_pins_due(&mut self, now: Tick) {
        let mut best: Option<(i32, Tick)> = None;
        for &(_, t) in self.pins.iter().flatten() {
            let d = tick_diff(now, t);
            if best.is_none_or(|(b, _)| d > b) {
                best = Some((d, t));
            }
        }
        if let Some((_, t)) = best {
            self.pins_due = t;
        }
    }

    fn stop_all<H: StepOutput>(&mut self, p: &mut MotionPort<'_, M, Q>) {
        for i in 0..M {
            self.stop_motor::<H>(p, i);
        }
    }

    /// Immediate halt: discard queues and scheduled toggles, and disarm
    /// every stop group and trigger. A latched fault stays latched.
    pub(crate) fn halt<H: StepOutput>(&mut self, p: &mut MotionPort<'_, M, Q>, now: Tick) {
        self.stop_all::<H>(p);
        self.clear_pins(now);
        self.groups = [None; MAX_GROUPS];
        self.refresh_hints();
        self.publish_summary(p);
    }

    /// Latch and act on a fault raised by M (or reported to M by board
    /// code); the record goes to L for publishing.
    pub(crate) fn raise<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        f: Fault,
    ) {
        if f.severity >= Severity::StopMotion {
            self.stop_all::<H>(p);
            // Pending timed steps: dropped only where the firmware no
            // longer trusts itself (a lock-out, set before this call) or
            // releases the drivers (Shutdown); an ordinary fault lets
            // them play out (see `ORDINARY_STOP_DROPS_STEPS`).
            if ORDINARY_STOP_DROPS_STEPS || self.locked_out || f.severity >= Severity::Shutdown {
                hal.discard_steps();
            }
            self.clear_pins(hal.now());
            // Every heater off at once: announce first (H's write-then-
            // check sees it), then the pin writes; H disarms on its run.
            p.mw().stop_req(p.tok(), &[STOP_HEAT]);
            heaters_safe(hal);
            if self.fault.is_none() {
                self.fault = Some(f);
            }
            p.mw().set_latched(p.tok(), true);
        }
        if f.severity >= Severity::Shutdown {
            self.release_all(hal, p);
        }
        p.push_fault(f);
        self.publish_summary(p);
    }

    /// Board code: the motion interrupt overran its budget.
    pub(crate) fn tick_overrun<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        cost: u32,
    ) {
        let f = Fault {
            source: FaultSource::System,
            code: FaultCode::TickOverrun,
            severity: Severity::Shutdown,
            tick: hal.now(),
            detail: cost,
        };
        self.lock_out(hal, p, f);
    }

    /// Latch `f` with the tick-overrun lock-out: raised at once, replaces
    /// any latched fault, never cleared until reset ([`MotionCtx::lock_out`],
    /// ksk-dhie step 1).
    pub(crate) fn lock_out<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        f: Fault,
    ) {
        // Published before the record, so L, taking the record, knows it
        // is the lock-out fault (it replaces L's latched one).
        self.locked_out = true;
        p.mw().set_locked_out(p.tok());
        p.mw().mark_next_lockout(p.tok());
        self.raise(hal, p, f);
        self.fault = Some(f);
    }

    // ------------------------------------------------------------ groups

    fn group_slot(&mut self, id: GroupRef) -> Result<&mut Group, GroupError> {
        let idx = match self
            .groups
            .iter()
            .position(|g| g.is_some_and(|g| g.id.group == id.group))
        {
            Some(i) => i,
            None => self
                .groups
                .iter()
                .position(Option::is_none)
                .ok_or(GroupError::NoSlot)?,
        };
        let slot = self.groups.get_mut(idx).ok_or(GroupError::NoSlot)?;
        match slot {
            Some(g) if g.id != id => return Err(GroupError::GroupBusy),
            Some(_) => {}
            None => *slot = Some(Group::new(id)),
        }
        slot.as_mut().ok_or(GroupError::NoSlot)
    }

    fn group_join<H: MotionHal>(
        &mut self,
        hal: &H,
        p: &MotionPort<'_, M, Q>,
        r: GroupJoin,
    ) -> JoinResult {
        if self.faulted(p) {
            return Err(GroupError::Faulted);
        }
        let all: u8 = if M >= 8 {
            u8::MAX
        } else {
            (1u8 << M).wrapping_sub(1)
        };
        if r.motors == 0 || r.motors & !all != 0 {
            return Err(GroupError::NoSuchMotor);
        }
        if r.motors & Self::unavailable_mask(hal) != 0 {
            return Err(GroupError::Unavailable);
        }
        // A stop group names a joined motor group by its leader: stopping
        // the leader stops the group's stream.
        if H::MOTOR_GROUPS && r.motors & self.mg.followers != 0 {
            return Err(GroupError::Grouped);
        }
        if r.keepalive_ticks > MAX_PARAM_TICKS {
            return Err(GroupError::BadParameter);
        }
        let other = self
            .groups
            .iter()
            .flatten()
            .any(|g| g.id.group != r.group.group && g.motors & r.motors != 0);
        if other {
            return Err(GroupError::MotorInOtherGroup);
        }
        let busy = (0..M.min(8)).any(|i| r.motors & (1u8 << i) != 0 && self.busy(p, i));
        if busy {
            return Err(GroupError::MotorBusy);
        }
        if r.motors & p.lw().gated() != 0 {
            return Err(GroupError::NotConfigured);
        }
        let g = self.group_slot(r.group)?;
        if g.stopped.is_some() || g.trigger.is_some_and(|t| t.fired.is_some()) {
            *g = Group::new(r.group);
        } else if g.motors != 0 || g.alive_seen {
            return Err(GroupError::AlreadyJoined);
        }
        g.motors |= r.motors;
        g.keepalive_ticks = r.keepalive_ticks;
        g.alive_seen = false;
        Ok(())
    }

    /// EddyProbe `eddy probe` as L last published it (the last consistent copy on
    /// a collision with L's write).
    fn eddy_probe_snap(
        &mut self,
        p: &MotionPort<'_, M, Q>,
        eddy_probe: u8,
    ) -> Option<EddyProbeSnap> {
        let i = usize::from(eddy_probe);
        let slot = self.eddy_probes.get_mut(i)?;
        if let Some(s) = p.lw().eddy_probe(i) {
            *slot = s;
        }
        Some(*slot)
    }

    /// Load cell `load_cell` as L last published it (the last consistent
    /// copy on a collision with L's write).
    fn load_cell_snap(&mut self, p: &MotionPort<'_, M, Q>, load_cell: u8) -> Option<LoadCellSnap> {
        let i = usize::from(load_cell);
        let slot = self.load_cells.get_mut(i)?;
        if let Some(s) = p.lw().load_cell(i) {
            *slot = s;
        }
        Some(*slot)
    }

    fn trigger_arm<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &MotionPort<'_, M, Q>,
        r: TriggerArm,
    ) -> ArmResult {
        if self.faulted(p) {
            return Err(GroupError::Faulted);
        }
        let min_alive = (self.tick_rate_hz / 1000).max(1);
        if r.alive_ticks > MAX_PARAM_TICKS || (r.alive_ticks > 0 && r.alive_ticks < min_alive) {
            return Err(GroupError::BadParameter);
        }
        let now = hal.now();
        let watch = match r.condition {
            TriggerCondition::Digital {
                input,
                level,
                min_ticks,
            } => {
                if input >= hal.input_count() {
                    return Err(GroupError::NoSuchInput);
                }
                if !(input < 32 && p.lw().inputs_configured() & (1u32 << input) != 0) {
                    return Err(GroupError::InputNotConfigured);
                }
                if min_ticks > MAX_PARAM_TICKS {
                    return Err(GroupError::BadParameter);
                }
                if hal.read_input(input) == level {
                    return Err(GroupError::AlreadyTriggered);
                }
                Watch::Digital {
                    input,
                    level,
                    min_ticks,
                }
            }
            TriggerCondition::EddyProbe {
                eddy_probe,
                above,
                threshold,
                count,
            } => {
                if eddy_probe >= hal.eddy_probe_count().min(MAX_EDDY_PROBES as u8) {
                    return Err(GroupError::NoSuchInput);
                }
                if count == 0 || count > EDDY_PROBE_MAX_COUNT || threshold >= 1 << 28 {
                    return Err(GroupError::BadParameter);
                }
                let st = self
                    .eddy_probe_snap(p, eddy_probe)
                    .ok_or(GroupError::NoSuchInput)?;
                let stale = st.stale_ticks.ok_or(GroupError::EddyProbeNotReady)?;
                let s = st.latest.ok_or(GroupError::EddyProbeNotReady)?;
                let v = match s.reading {
                    EddyProbeReading::Far(_) => None,
                    r => Some(r.value().ok_or(GroupError::EddyProbeNotReady)?),
                };
                let age = tick_diff(now, s.tick);
                if age < 0 || age as u32 > stale {
                    return Err(GroupError::EddyProbeNotReady);
                }
                if v.is_some_and(|v| eddy_probe_past(v, above, threshold)) {
                    return Err(GroupError::AlreadyTriggered);
                }
                Watch::EddyProbe {
                    eddy_probe,
                    above,
                    threshold,
                    count,
                    run: 0,
                    seen: st.seq,
                }
            }
            TriggerCondition::LoadCell {
                load_cell,
                tare,
                direction,
                threshold,
                limit,
                count,
            } => {
                // No reader in the image: nothing below is compiled in.
                if !H::LOAD_CELL || load_cell >= hal.load_cell_count().min(MAX_LOAD_CELLS as u8) {
                    return Err(GroupError::NoSuchInput);
                }
                if count == 0
                    || count > LOAD_CELL_MAX_COUNT
                    || threshold == 0
                    || threshold >= 1 << 24
                    || limit <= threshold
                    || limit >= 1 << 25
                {
                    return Err(GroupError::BadParameter);
                }
                let trigger = LoadCellTrigger {
                    tare,
                    direction,
                    threshold,
                    limit,
                };
                let st = self
                    .load_cell_snap(p, load_cell)
                    .ok_or(GroupError::NoSuchInput)?;
                let stale = st.stale_ticks.ok_or(GroupError::LoadCellNotReady)?;
                let s = st.latest.ok_or(GroupError::LoadCellNotReady)?;
                let age = tick_diff(now, s.tick);
                if age < 0 || age as u32 > stale {
                    return Err(GroupError::LoadCellNotReady);
                }
                let LoadCellReading::Raw(v) = s.reading else {
                    return Err(GroupError::LoadCellNotReady);
                };
                let (signed, size) = load_cell::force(v, tare, direction);
                if size >= u64::from(limit) {
                    return Err(GroupError::LoadCellNotReady);
                }
                if signed >= i64::from(threshold) {
                    return Err(GroupError::AlreadyTriggered);
                }
                Watch::LoadCell {
                    load_cell,
                    trigger,
                    count,
                    run: 0,
                    seen: st.seq,
                }
            }
        };
        let g = self.group_slot(r.group)?;
        if g.stopped.is_some() || g.trigger.is_some_and(|t| t.fired.is_some()) {
            return Err(GroupError::GroupBusy);
        }
        if g.trigger.is_some() {
            return Err(GroupError::AlreadyArmed);
        }
        g.trigger = Some(Trigger {
            watch,
            since: None,
            since_lag: 0,
            alive_ticks: r.alive_ticks,
            next_alive: now,
            fired: None,
        });
        Ok(ArmAck { tick: now })
    }

    fn group_disarm<H: MotionHal>(
        &mut self,
        hal: &H,
        p: &mut MotionPort<'_, M, Q>,
        r: GroupRef,
    ) -> DisarmAck {
        let now = hal.now();
        let none = DisarmAck {
            triggered: None,
            stopped: None,
            max_lag: 0,
        };
        let Some(idx) = self
            .groups
            .iter()
            .position(|g| g.is_some_and(|g| g.id == r))
        else {
            return none;
        };
        let Some(mut g) = self.groups.get_mut(idx).and_then(Option::take) else {
            return none;
        };
        if g.stopped.is_none() && g.motors != 0 {
            let mut any = false;
            for i in 0..M.min(8) {
                if g.motors & (1u8 << i) != 0 && self.busy(p, i) {
                    self.stop_motor::<H>(p, i);
                    any = true;
                }
            }
            if any {
                g.stopped = Some((now, StopCause::Disarm));
            }
        }
        DisarmAck {
            triggered: g.trigger.and_then(|t| t.fired),
            stopped: g.stopped,
            max_lag: g.max_lag,
        }
    }

    /// Stop the member motors of arming `r` now, once.
    fn stop_group<H: StepOutput>(
        &mut self,
        p: &mut MotionPort<'_, M, Q>,
        r: GroupRef,
        cause: StopCause,
        now: Tick,
    ) {
        let Some(g) = self
            .groups
            .iter_mut()
            .flatten()
            .find(|g| g.id == r && g.motors != 0)
        else {
            return;
        };
        if g.stopped.is_some() {
            return;
        }
        g.stopped = Some((now, cause));
        g.report_stopped = true;
        let mask = g.motors;
        for i in 0..M.min(8) {
            if mask & (1u8 << i) != 0 {
                self.stop_motor::<H>(p, i);
            }
        }
    }

    // ------------------------------------------------------------ tick

    /// The fast path: absorb (bounded), then pins, motion, triggers and
    /// the group reports. Returns `now`. Faults go to L's ring.
    ///
    /// `maybe_news`: something was announced since M last took its news in.
    /// Every caller (the split contexts and the test wrapper) passes
    /// `true`, so the `false` branch is unreachable today; without it M's
    /// news words would be unchanged since M last took them in, so only a
    /// command backlog could need the intake.
    pub(crate) fn fast_path<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        out: &mut impl Outbox,
        maybe_news: bool,
    ) -> Tick {
        if maybe_news || self.backlog {
            self.absorb(hal, p, out, crate::motion::CMDS_PER_TICK);
        } else {
            #[cfg(test)]
            assert!(
                !self.has_news(p.hw(), p.lw()),
                "intake skipped with news for M"
            );
        }
        hal.mark(TickPhase::MotionIntake);
        #[cfg(test)]
        {
            assert!(self.hint_pins || self.pins.iter().all(Option::is_none));
            assert!(self.hint_motion || self.motors.iter().all(|m| !m.active));
            assert!(self.hint_groups || self.groups.iter().all(Option::is_none));
            assert_eq!(
                self.busy,
                self.hint_pins || self.hint_motion || self.hint_groups || self.backlog
            );
        }
        let now = hal.now();
        #[cfg(test)]
        assert!(
            (self.hint_pins && tick_diff(now, self.pins_due) >= 0)
                || !self
                    .pins
                    .iter()
                    .flatten()
                    .any(|&(_, t)| tick_diff(now, t) >= 0),
            "a due pin slot behind the gate"
        );
        if self.hint_pins && tick_diff(now, self.pins_due) >= 0 {
            self.run_pins(hal, p, now);
        }
        hal.mark(TickPhase::Pins);
        if self.hint_motion {
            // Due samples against the tick's scheduled time, not `now`
            // (read after the intake): the sample count per tick must not
            // depend on intake work (ksk-dphk).
            let at = hal.tick_time();
            self.run_motion(hal, p, at);
        }
        hal.mark(TickPhase::Motion);
        if self.hint_groups {
            self.run_groups(hal, p, now);
            self.flush_group_reports(p, out);
        }
        hal.mark(TickPhase::Groups);
        now
    }

    fn run_pins<H: MotionHal>(&mut self, hal: &mut H, p: &MotionPort<'_, M, Q>, now: Tick) {
        let mut left = false;
        let mut best = i32::MIN;
        let mut due = self.pins_due;
        for slot in &mut self.pins {
            if let Some((pin, t)) = *slot {
                let d = tick_diff(now, t);
                if d >= 0 {
                    hal.toggle(pin);
                    *slot = None;
                } else {
                    if !left || d > best {
                        best = d;
                        due = t;
                    }
                    left = true;
                }
            }
        }
        if !left {
            p.mw().set_pins(p.tok(), false);
        }
        self.pins_due = due;
        self.hint_pins = left;
        self.sync_busy();
    }

    /// Per moving motor and tick: the due check, the inline evaluator
    /// step ([`Evaluator::advance`]), the step hand-over when it crossed a
    /// microstep and three stores. Segment start (a copy of the terms L
    /// prepared) and segment end (completion, credit, stream end) are out
    /// of line; nothing here depends on the queue depth or reads a shared
    /// word unless a segment starts or ends.
    fn run_motion<H: MotionHal>(&mut self, hal: &mut H, p: &mut MotionPort<'_, M, Q>, now: Tick) {
        let mut live = false;
        let mut stepped = false;
        let mut from = 0;
        // One pass over the motors; a segment end with a fault leaves the
        // pass, raises (which may stop every motor) and resumes with the
        // next motor, the order of the per-motor loop with the raise
        // inside it.
        loop {
            let fault = self.motion_pass(hal, p, now, from, &mut live, &mut stepped);
            let Some((i, f)) = fault else { break };
            self.raise(hal, p, f);
            from = i.wrapping_add(1);
        }
        if stepped {
            hal.flush_steps();
        }
        if live {
            self.stage_one(p);
        }
        if !live {
            // Entered with the hint set: only a change needs the stores.
            self.hint_motion = false;
            self.sync_busy();
        }
    }

    /// Stage the next segment of one active motor (round robin, one per
    /// tick): its ring entry is popped now, so the tick its current segment
    /// ends in only copies terms. Out of line and cold: a pop per segment,
    /// spread over the ticks.
    #[inline(never)]
    #[cold]
    fn stage_one(&mut self, p: &mut MotionPort<'_, M, Q>) {
        for _ in 0..M {
            let i = usize::from(self.stage_rr);
            let n = i.wrapping_add(1);
            self.stage_rr = if n >= M { 0 } else { n as u8 };
            let Some(m) = self.motors.get_mut(i) else {
                continue;
            };
            // A stream not yet started (evaluator idle, first sample
            // ahead) is staged too (ksk-3kkc review C, major 3): its first
            // segment is popped in a tick before the start, one motor per
            // tick, so motors starting together pop nothing in their start
            // tick.
            if !m.active || m.staged.is_some() || (m.eval.is_idle() && m.stream_ticks != 0) {
                continue;
            }
            let q = loop {
                match p.segs().pop(i) {
                    Some(q) if q.epoch != m.epoch => continue,
                    q => break q,
                }
            };
            if q.is_some() {
                m.staged = q;
                return;
            }
        }
    }

    /// The motors from `from` on; returns at the first segment end with a
    /// fault (its motor and the fault). Per moving motor: one load of
    /// `active`, the due compare, the inline evaluator step and the stores
    /// of the sample; the fields come from one base (the motor).
    #[inline(always)]
    fn motion_pass<H: MotionHal>(
        &mut self,
        hal: &mut H,
        p: &mut MotionPort<'_, M, Q>,
        now: Tick,
        from: usize,
        live: &mut bool,
        stepped: &mut bool,
    ) -> Option<(usize, Fault)> {
        let mt = self.motion_tick_ticks.max(1);
        // Timed output evaluates `lead` ahead; the burst output's lead is
        // the constant 0 (inlined), so its path is the one before timed
        // output existed.
        let lead = hal.step_lead();
        let due = now.wrapping_add(lead);
        let starts = &mut self.starts;
        let pops = &mut self.start_pops;
        for i in from..M {
            let Some(m) = self.motors.get_mut(i) else {
                break;
            };
            if !m.active {
                continue;
            }
            // Catch-up bounded per tick ([`CATCH_UP`]): a late tick costs
            // at most that many samples per motor, the rest follow in the
            // next ticks, so an overrun cannot feed itself.
            let mut n = 0u32;
            while tick_diff(due, m.next_sample) >= 0 && n < CATCH_UP {
                n = n.wrapping_add(1);
                if m.eval.is_idle() {
                    if m.staged.is_none() {
                        *pops = pops.wrapping_add(1);
                    }
                    match start_segment(m, p, i) {
                        Start::Loaded => *starts = starts.wrapping_add(1),
                        Start::Empty => break,
                        Start::Mismatch => return Some((i, mismatch_fault(m, i))),
                    }
                }
                let steps = m.eval.advance();
                if steps != 0 {
                    if lead == 0 {
                        step_out(hal, i, steps);
                    } else {
                        step_timed_out(hal, i, steps, m.next_sample, &m.eval);
                    }
                    *stepped = true;
                }
                m.last_sample = m.next_sample;
                m.next_sample = m.next_sample.wrapping_add(mt);
                m.stream_ticks = m.stream_ticks.wrapping_add(1);
                if m.eval.is_idle() {
                    let fault = segment_done::<M, Q>(m, p, i);
                    if let Some(f) = fault {
                        *live |= m.active;
                        return Some((i, f));
                    }
                    if !m.active {
                        break;
                    }
                }
            }
            // Still behind after the cap: counted, never a silent drift
            // (review C, minor 8; whether a lag past the lead should stop
            // motion is OPEN, `docs/decisions.md`).
            if m.active && n >= CATCH_UP && tick_diff(due, m.next_sample) >= 0 {
                self.catch_up_capped = self.catch_up_capped.wrapping_add(1);
            }
            *live |= m.active;
        }
        None
    }

    /// One look at an armed load-cell trigger (`run_groups`): the stop it
    /// asks for and the fault to raise.
    fn load_cell_watch(
        &mut self,
        p: &MotionPort<'_, M, Q>,
        t: &mut Trigger,
        lag: u32,
        now: Tick,
    ) -> (Option<StopCause>, Option<(FaultSource, FaultCode, u32)>) {
        let Watch::LoadCell {
            load_cell,
            trigger,
            count,
            run,
            seen,
        } = &mut t.watch
        else {
            return (None, None);
        };
        let k = usize::from(*load_cell);
        let snap = match self.load_cells.get_mut(k) {
            Some(slot) => {
                if let Some(s) = p.lw().load_cell(k) {
                    *slot = s;
                }
                Some(*slot)
            }
            None => None,
        };
        match load_cell::check_sample(snap.as_ref(), now, trigger, seen) {
            LoadCellCheck::Nothing => (None, None),
            LoadCellCheck::Below => {
                *run = 0;
                t.since = None;
                (None, None)
            }
            LoadCellCheck::Past(tick) => {
                // As for the eddy probe: the lag now stands for the lag at
                // the sample.
                if t.since.is_none() {
                    t.since_lag = lag;
                }
                let since = *t.since.get_or_insert(tick);
                *run = run.saturating_add(1);
                if *run >= *count {
                    t.fired = Some(since.wrapping_sub(t.since_lag));
                    (Some(StopCause::LocalTrigger), None)
                } else {
                    (None, None)
                }
            }
            LoadCellCheck::Fault(code, detail) => (
                Some(StopCause::LoadCellFault),
                Some((FaultSource::LoadCell(*load_cell), code, detail)),
            ),
        }
    }

    fn run_groups<H: MotionHal>(&mut self, hal: &mut H, p: &mut MotionPort<'_, M, Q>, now: Tick) {
        self.hint_groups = self.groups.iter().any(Option::is_some);
        self.sync_busy();
        let mut changed = false;
        // The motion pass of this tick ran just before (`fast_path`):
        // a motor still has a sample due against `due` only if it hit the
        // catch-up cap.
        let tick_time = hal.tick_time();
        let due = tick_time.wrapping_add(hal.step_lead());
        for i in 0..MAX_GROUPS {
            if !matches!(self.groups.get(i), Some(Some(_))) {
                continue;
            }
            let Some(Some(mut g)) = self.groups.get(i).copied() else {
                continue;
            };
            let behind = self.behind_since(g.motors, due);
            // The stamp: lag at the input's read (`now`). The report: lag
            // at the tick's scheduled time, so it does not include the
            // intake's time and the host's bound sees the same value on
            // hardware as in the simulator (where the two are equal).
            let lag = lag_at(behind, now);
            g.max_lag = g.max_lag.max(lag_at(behind, tick_time));
            let mut stop = None;
            let mut eddy_probe_fault = None;
            let mut sensor_fault = None;
            if let Some(t) = g.trigger.as_mut() {
                let mut load_cell = false;
                if t.fired.is_none() {
                    match &mut t.watch {
                        Watch::Digital {
                            input,
                            level,
                            min_ticks,
                        } => {
                            if hal.read_input(*input) == *level {
                                if t.since.is_none() {
                                    t.since_lag = lag;
                                }
                                let since = *t.since.get_or_insert(now);
                                if tick_diff(now, since) >= 0
                                    && tick_diff(now, since) as u32 >= *min_ticks
                                {
                                    t.fired = Some(since.wrapping_sub(t.since_lag));
                                    g.report_triggered = true;
                                    stop = Some(StopCause::LocalTrigger);
                                }
                            } else {
                                t.since = None;
                            }
                        }
                        Watch::EddyProbe {
                            eddy_probe,
                            above,
                            threshold,
                            count,
                            run,
                            seen,
                        } => {
                            let snap = {
                                let k = usize::from(*eddy_probe);
                                match self.eddy_probes.get_mut(k) {
                                    Some(slot) => {
                                        if let Some(s) = p.lw().eddy_probe(k) {
                                            *slot = s;
                                        }
                                        Some(*slot)
                                    }
                                    None => None,
                                }
                            };
                            match eddy_probe_check(snap.as_ref(), now, *above, *threshold, seen) {
                                EddyProbeCheck::Nothing => {}
                                EddyProbeCheck::Below => {
                                    *run = 0;
                                    t.since = None;
                                }
                                EddyProbeCheck::Past(tick) => {
                                    // Only the lag now is known, not the
                                    // lag at the sample's tick: taken as
                                    // the same (an approximation; the host
                                    // refuses a reference after a large
                                    // lag on an eddy trigger).
                                    if t.since.is_none() {
                                        t.since_lag = lag;
                                    }
                                    let since = *t.since.get_or_insert(tick);
                                    *run = run.saturating_add(1);
                                    if *run >= *count {
                                        t.fired = Some(since.wrapping_sub(t.since_lag));
                                        g.report_triggered = true;
                                        stop = Some(StopCause::LocalTrigger);
                                    }
                                }
                                EddyProbeCheck::Fault(code, detail) => {
                                    stop = Some(StopCause::EddyProbeFault);
                                    eddy_probe_fault = Some((*eddy_probe, code, detail));
                                }
                            }
                        }
                        // Handled after the match (`load_cell_watch`): the
                        // match keeps two live arms, so the motion tick gets
                        // no jump table (`fw/check-rp-ram.sh`).
                        Watch::LoadCell { .. } => load_cell = true,
                    }
                }
                // Never armed without a reader (`trigger_arm`).
                if H::LOAD_CELL && load_cell {
                    let (s, f) = self.load_cell_watch(p, t, lag, now);
                    if s == Some(StopCause::LocalTrigger) {
                        g.report_triggered = true;
                    }
                    if s.is_some() {
                        stop = s;
                    }
                    sensor_fault = f;
                }
                if t.alive_ticks > 0 && tick_diff(now, t.next_alive) >= 0 {
                    if t.fired.is_some() {
                        g.report_triggered = true;
                    } else {
                        g.alive_due = true;
                    }
                    t.next_alive = t.next_alive.wrapping_add(t.alive_ticks);
                    if tick_diff(now, t.next_alive) >= 0 {
                        t.next_alive = now.wrapping_add(t.alive_ticks);
                    }
                }
            }
            let expired = stop.is_none()
                && g.keepalive_ticks > 0
                && g.alive_seen
                && g.stopped.is_none()
                && g.motors != 0
                && tick_diff(now, g.deadline) > 0;
            if expired {
                stop = Some(StopCause::KeepaliveLost);
            }
            if let Some(slot) = self.groups.get_mut(i) {
                *slot = Some(g);
            }
            if let Some(cause) = stop {
                self.stop_group::<H>(p, g.id, cause, now);
                changed = true;
            }
            let sensor_fault = eddy_probe_fault
                .map(|(e, code, detail)| (FaultSource::EddyProbe(e), code, detail))
                .or(sensor_fault);
            if let Some((source, code, detail)) = sensor_fault {
                if let Some(Some(slot)) = self.groups.get_mut(i)
                    && let Some(t) = slot.trigger.as_mut()
                {
                    t.fired = None;
                    slot.trigger = None;
                }
                self.raise(
                    hal,
                    p,
                    Fault {
                        source,
                        code,
                        severity: Severity::StopMotion,
                        tick: now,
                        detail,
                    },
                );
            }
            if expired {
                self.raise(
                    hal,
                    p,
                    Fault {
                        source: FaultSource::Group(g.id.group),
                        code: FaultCode::KeepaliveLost,
                        severity: Severity::StopMotion,
                        tick: now,
                        detail: u32::from(g.id.seq),
                    },
                );
                // After the fault: stop everything first, then talk.
                keepalive_lost(hal, &g, now);
            }
        }
        if changed {
            self.publish_summary(p);
        }
    }

    /// After this tick's motion pass, the earliest last stepped-out sample
    /// (`last_sample`) of the motors `mask` still behind, or `None` when
    /// none is. A motor is behind when a sample due against `due` (the
    /// tick time plus the timed output's lead) was not evaluated, which
    /// after a pass happens only at the catch-up cap ([`CATCH_UP`]). The
    /// step lag at a tick is how far this trails it ([`lag_at`]).
    /// `docs/triggered-stops.md` "Late motion ticks".
    fn behind_since(&self, mask: u8, due: Tick) -> Option<Tick> {
        let mut earliest: Option<Tick> = None;
        for (i, m) in self.motors.iter().enumerate().take(8) {
            if mask & (1u8 << i) != 0 && m.active && tick_diff(due, m.next_sample) >= 0 {
                earliest = match earliest {
                    Some(e) if tick_diff(e, m.last_sample) <= 0 => Some(e),
                    _ => Some(m.last_sample),
                };
            }
        }
        earliest
    }

    /// The `GroupStopped` of arming `g`. Not inlined: once per arming, and
    /// its encoder would otherwise sit in the motion tick, whose code size
    /// the firmware bounds (`check-tick-code.sh`).
    #[cold]
    #[inline(never)]
    fn publish_stopped(
        &mut self,
        p: &MotionPort<'_, M, Q>,
        out: &mut impl Outbox,
        g: &Group,
        tick: Tick,
        cause: StopCause,
    ) -> bool {
        let m = GroupStopped {
            group: g.id,
            tick,
            cause,
            alives: g.alives,
            last_alive: g.last_alive,
            deadline: if g.alive_seen { g.deadline } else { 0 },
        };
        self.publish(p, out, GroupStoppedTopic::TOPIC_ID, &m)
    }

    /// `Triggered`, `GroupStopped`, `TriggerAlive`: M's own path.
    pub(crate) fn flush_group_reports(&mut self, p: &MotionPort<'_, M, Q>, out: &mut impl Outbox) {
        for i in 0..MAX_GROUPS {
            if !matches!(self.groups.get(i), Some(Some(g))
                if g.report_triggered || g.report_stopped || g.alive_due)
            {
                continue;
            }
            let Some(Some(g)) = self.groups.get(i).copied() else {
                continue;
            };
            let mut g2 = g;
            if g.report_triggered
                && let Some(tick) = g.trigger.and_then(|t| t.fired)
            {
                let m = Triggered { group: g.id, tick };
                if self.publish(p, out, TriggeredTopic::TOPIC_ID, &m) {
                    g2.report_triggered = false;
                }
            }
            if g.report_stopped
                && let Some((tick, cause)) = g.stopped
                && self.publish_stopped(p, out, &g, tick, cause)
            {
                g2.report_stopped = false;
            }
            if g.alive_due && self.publish(p, out, TriggerAliveTopic::TOPIC_ID, &g.id) {
                g2.alive_due = false;
            }
            if let Some(slot) = self.groups.get_mut(i) {
                *slot = Some(g2);
            }
        }
    }
}

/// The board's keepalive-lost hook for arming `g`, expired at `now`. Not
/// inlined, as [`MotionCore::publish_stopped`]: once per arming, in the
/// motion tick.
#[cold]
#[inline(never)]
fn keepalive_lost<H: MotionHal>(hal: &mut H, g: &Group, now: Tick) {
    hal.keepalive_lost(&crate::KeepaliveLost {
        group: g.id,
        alives: g.alives,
        last_alive: g.last_alive,
        deadline: g.deadline,
        expired: now,
    });
}

/// Result of [`start_segment`].
enum Start {
    Loaded,
    /// No entry (the motor is made inactive).
    Empty,
    /// The entry was prepared at another position (`PositionMismatch`;
    /// the motor is made inactive, nothing loaded).
    Mismatch,
}

/// Step lag at tick `at`, ticks: how far `behind` (the earliest last
/// sample of the motors still behind, `MotionCore::behind_since`) trails
/// it. 0 when no motor is behind, and when that sample is not before `at`
/// (timed output: steps placed ahead, played on time).
fn lag_at(behind: Option<Tick>, at: Tick) -> u32 {
    match behind.map(|s| tick_diff(at, s)) {
        Some(d) if d > 0 => d as u32,
        _ => 0,
    }
}

/// The `PositionMismatch` fault of motor `i` (cold; `current_seq` holds the
/// refused entry's sequence number).
#[inline(never)]
#[cold]
fn mismatch_fault(m: &MMotor, i: usize) -> Fault {
    Fault {
        source: FaultSource::Motor(i as u8),
        code: FaultCode::PositionMismatch,
        severity: Severity::StopMotion,
        tick: m.next_sample,
        detail: u32::from(m.current_seq),
    }
}

/// Segment start of an active motor whose evaluator is idle: pop the next
/// entry of its epoch, check its position word and copy its prepared terms
/// in. `Empty` (motor made inactive) when there is none, which cannot
/// happen by construction (the motor stops or faults at a segment end with
/// an empty ring). Out of line and cold: once per segment.
#[inline(never)]
#[cold]
fn start_segment<const M: usize, const Q: usize>(
    m: &mut MMotor,
    p: &mut MotionPort<'_, M, Q>,
    i: usize,
) -> Start {
    // The staged segment (popped ahead, of this epoch), else the ring;
    // entries of an older epoch were pushed across a stop: dropped.
    let q = match m.staged.take() {
        Some(q) if q.epoch == m.epoch => Some(q),
        _ => loop {
            match p.segs().pop(i) {
                Some(q) if q.epoch != m.epoch => continue,
                q => break q,
            }
        },
    };
    let Some(q) = q else {
        m.active = false;
        p.mw().set_status(p.tok(), i, m.status());
        return Start::Empty;
    };
    // The terms were validated by L at enqueue against the tail position,
    // which is this motor's position now by construction; checked anyway.
    if m.eval.position_check() != q.at {
        m.active = false;
        p.mw().set_status(p.tok(), i, m.status());
        m.current_seq = q.seq;
        return Start::Mismatch;
    }
    // `load_prepared` refuses only a busy evaluator (idle here).
    if m.eval.load_prepared(&q.prep).is_err() {
        m.active = false;
        p.mw().set_status(p.tok(), i, m.status());
        return Start::Empty;
    }
    m.current_seq = q.seq;
    m.current_end = q.end;
    Start::Loaded
}

/// The step hand-over, out of line: the board's per-motor buffer address
/// is computed here, not at the head of every moving motor's sample.
#[inline(never)]
fn step_out<H: MotionHal>(hal: &mut H, i: usize, steps: i32) {
    hal.step(i as u8, steps);
}

/// Timed step output (a non-zero [`crate::StepOutput::step_lead`]) on an
/// ordinary stop: a halt, a host-requested stop (`STOP_MOTION`,
/// `STOP_HALT`), the host going away, a `StopMotion` fault. DECIDED
/// (user, 2026-11-29; `docs/decisions.md`): `false`, the steps already
/// placed play out (at most three motion ticks, 300 us at 10 kHz) so the
/// reported position never leads the motor. Steps are dropped
/// ([`crate::StepOutput::discard_steps`]) only where the firmware no
/// longer trusts itself: lock-outs (overrun guard, internal error) and
/// `Shutdown` faults; a hard fault forces the pins in board code. The
/// burst output has nothing pending: no effect.
pub(crate) const ORDINARY_STOP_DROPS_STEPS: bool = false;

/// Most samples one motor evaluates per motion tick: a tick entered late
/// (held off, or after an overrunning tick) catches up at most this many,
/// so its cost stays bounded and an overrun cannot feed itself (ksk-afus);
/// the rest follow one extra per tick. Two: a tick merged into its
/// successor (one trigger lost) is caught up in that successor.
pub(crate) const CATCH_UP: u32 = 2;

/// The timed hand-over (a timed back end only), out of line as
/// [`step_out`].
#[inline(never)]
fn step_timed_out<H: MotionHal>(
    hal: &mut H,
    i: usize,
    steps: i32,
    at: Tick,
    eval: &kiseki_motion_eval::Evaluator,
) {
    hal.step_timed(i as u8, steps, at, eval);
}

/// Segment end bookkeeping: completion count, a credit kick when a
/// quarter of the ring came free, and the stream end (or an underrun
/// fault) when the ring is empty. Out of line and cold: once per segment.
#[inline(never)]
#[cold]
fn segment_done<const M: usize, const Q: usize>(
    m: &mut MMotor,
    p: &mut MotionPort<'_, M, Q>,
    i: usize,
) -> Option<Fault> {
    let step = (Q / 4).max(2) as u16;
    m.completed = m.completed.wrapping_add(1);
    m.last_completed_seq = Some(m.current_seq);
    p.mw().set_completed(p.tok(), i, m.completed);
    // The staged next segment is still to run (the stream has not ended),
    // but its ring slot is free: the credit counts the ring alone, the
    // same definition as the reported free count.
    let ring = p.seg_len(i);
    let left = ring.wrapping_add(usize::from(m.staged.is_some()));
    // A quarter of the queue came free since the last report: a Credit
    // is due (H sends it).
    let free = Q.saturating_sub(ring) as u16;
    if free >= p.lw().reported_free::<Q>(i).saturating_add(step) {
        p.mw().kick_credit(p.tok(), i);
    }
    if left != 0 {
        return None;
    }
    let fault = (!m.current_end).then(|| Fault {
        source: FaultSource::Motor(i as u8),
        code: FaultCode::QueueUnderrun,
        severity: Severity::StopMotion,
        tick: m.last_sample,
        detail: u32::from(m.current_seq),
    });
    m.active = false;
    p.mw().kick_credit(p.tok(), i);
    p.mw().set_status(p.tok(), i, m.status());
    m.eval.stop();
    fault
}

/// Every heater pin inactive, from any context (register writes; the
/// state stays H's, which disarms on its next run).
pub(crate) fn heaters_safe<H: Thermal>(hal: &mut H) {
    for i in 0..hal.heater_count() {
        hal.set_heater(i, false);
    }
}

/// `v` is past `threshold` in the trigger's direction.
pub(crate) fn eddy_probe_past(v: u32, above: bool, threshold: u32) -> bool {
    if above {
        v >= threshold
    } else {
        v <= threshold
    }
}

enum EddyProbeCheck {
    Nothing,
    Below,
    Past(Tick),
    Fault(FaultCode, u32),
}

fn eddy_probe_check(
    st: Option<&EddyProbeSnap>,
    now: Tick,
    above: bool,
    threshold: u32,
    seen: &mut u32,
) -> EddyProbeCheck {
    let Some(st) = st else {
        return EddyProbeCheck::Fault(FaultCode::EddyProbeError, u32::MAX);
    };
    let (Some(stale), Some(s)) = (st.stale_ticks, st.latest) else {
        return EddyProbeCheck::Fault(FaultCode::EddyProbeError, u32::MAX);
    };
    if st.seq != *seen {
        *seen = st.seq;
        if let EddyProbeReading::Far(_) = s.reading {
            return EddyProbeCheck::Below;
        }
        return match s.reading.value() {
            Some(v) if eddy_probe_past(v, above, threshold) => EddyProbeCheck::Past(s.tick),
            Some(_) => EddyProbeCheck::Below,
            None => EddyProbeCheck::Fault(FaultCode::EddyProbeError, s.reading.code()),
        };
    }
    let age = tick_diff(now, s.tick);
    if age > 0 && age as u32 > stale {
        return EddyProbeCheck::Fault(FaultCode::EddyProbeStale, age as u32);
    }
    EddyProbeCheck::Nothing
}
