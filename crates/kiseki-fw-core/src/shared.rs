// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cross-context mechanisms between the three cores
//! (`docs/proposals/firmware-contexts-proposal.md` section 3): single-writer atomic
//! words, stop words, sequence-locked cells and SPSC rings.
//!
//! Rules, each checked by construction:
//!
//! * Every atomic word has exactly one writing context. The words are
//!   grouped by writer ([`MotionWords`], [`HouseWords`], [`LinkWords`]);
//!   their setters take a writer token ([`MW`], [`HW`], [`LW`]) that only
//!   the matching port carries, so a core cannot store into another
//!   core's word. Readers use the plain getters.
//! * Only atomic `load` and `store` (no compare-and-swap, no
//!   read-modify-write): a counter is "load, add, store" by its sole
//!   writer. Correct on the Cortex-M0+ and between two cores. Release on
//!   publishing stores, Acquire on the loads that read what they publish.
//! * Nothing here relies on the device lock. Under today's lock (step 2)
//!   every exchange completes within the call that started it because the
//!   wrapper (`Device`) runs the receiving core right after; without it
//!   (steps 3 and 4) the receiver sees it on its next run.
//! * No `unsafe`: the rings' storage is in `kiseki_fw_support::spsc`.

use crate::Queued;
use crate::eddy_probe::MAX_EDDY_PROBES;
use crate::load_cell::{LoadCellSnap, MAX_LOAD_CELLS};
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering, fence};
use kiseki_fw_support::spsc::{self, Consumers, Observers, RingSet};
use kiseki_proto::{EddyProbeReading, EddyProbeSample, Fault, Tick};

pub(crate) use crate::house::HouseCmd;
pub(crate) use crate::motion::MotionCmd;

/// Motion command queue depth (L -> M).
pub(crate) const MOTION_CMDS: usize = 16;
/// Housekeeping command queue depth (L -> H).
pub(crate) const HOUSE_CMDS: usize = 8;
/// H's messages for L to serialise and send (coordinator measurement
/// 2026-11-28: building the thermal report inside the tick cost up to 442
/// device ticks; H now only hands over plain data).
#[derive(Debug, Clone, Copy)]
pub(crate) enum HouseMsg {
    Thermal(kiseki_proto::ThermalReport),
    Credit(kiseki_proto::Credit),
    Sensor(kiseki_proto::SensorBatch),
}

/// Depth of the H -> L message ring.
pub(crate) const HOUSE_MSGS: usize = 8;

/// Fault records per producing core waiting for L to publish them.
pub(crate) const FAULT_RING: usize = 4;

// ---------------------------------------------------------------- tokens

/// Writer token of the motion context: only [`MotionPort`] constructs one
/// (the field is private to this module), so no other context can write
/// M's words. The lifetime ties it to the port's borrow.
#[derive(Clone, Copy)]
pub(crate) struct MW<'a>(PhantomData<&'a ()>);
/// Writer token of the housekeeping context.
#[derive(Clone, Copy)]
pub(crate) struct HW<'a>(PhantomData<&'a ()>);
/// Writer token of the link context.
#[derive(Clone, Copy)]
pub(crate) struct LW<'a>(PhantomData<&'a ()>);

// ---------------------------------------------------------------- stop words

/// Stop requests from one context to the others: four wrapping byte
/// counters in one word, stored whole by the single writer. A reader keeps
/// the last value it acted on ([`StopSeen`]) and acts on every byte that
/// moved. Never full: a request made twice before the reader looked is
/// acted on once, which is all a stop needs.
///
/// Bound (review finding 5): exactly 256 bumps of one action between two
/// reads alias to "no change". Each bump is one request a context handled
/// (a fault, a halt, a shutdown, a host loss), and every reader takes the
/// word in at least once per motion tick (M) or H slot (H): far fewer than
/// 256 requests fit in that time, in step 2 (one context at a time) and in
/// step 3 (L handles one message in tens of microseconds; a motion tick is
/// at most a few hundred). Not widened: the readers' nothing-new check is
/// one load of this word.
pub(crate) struct StopWord(AtomicU32);

/// Stop the motion of every motor and drop the pin schedule (a fault of
/// severity `StopMotion` or higher).
pub(crate) const STOP_MOTION: u32 = 0;
/// Halt: as [`STOP_MOTION`], and disarm every stop group.
pub(crate) const STOP_HALT: u32 = 1;
/// Release every driver (`Shutdown`).
pub(crate) const STOP_RELEASE: u32 = 2;
/// Every heater off and disarmed.
pub(crate) const STOP_HEAT: u32 = 3;

/// Bump a wrapping "something new" counter (single writer). Readers load
/// news words `Relaxed` (the nothing-new path has no barrier); a reader that
/// sees a change issues `fence(Acquire)` before reading what it announces,
/// which synchronises with this `Release` store.
#[inline]
fn bump_news(a: &AtomicU32) {
    let v = a.load(Ordering::Relaxed);
    a.store(v.wrapping_add(1), Ordering::Release);
}

impl StopWord {
    const fn new() -> Self {
        Self(AtomicU32::new(0))
    }
    fn bump(&self, actions: &[u32]) {
        let mut w = self.0.load(Ordering::Relaxed);
        for &a in actions {
            let sh = a.wrapping_mul(8) & 31;
            let byte = (w >> sh).wrapping_add(1) & 0xFF;
            w = (w & !(0xFF << sh)) | (byte << sh);
        }
        self.0.store(w, Ordering::Release);
    }
    pub(crate) fn load(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }
    /// For a nothing-new check only: a reader that sees a change fences
    /// (`fence(Acquire)`) and loads again before acting.
    #[inline]
    pub(crate) fn load_relaxed(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }
}

/// The topic sequence number: one device-wide counter for every topic
/// message, whichever core serialises it (M: `Triggered`, `GroupStopped`,
/// `TriggerAlive`; L: everything else), exactly as before the split.
///
/// The one word with two writers (M and L). Sound in step 2: both run
/// inside the device lock, so a take (load, then store) is never
/// interleaved with another. Step 3 (L outside the lock) must give it a
/// single writer before L leaves the lock (proposal section 12, OPEN).
pub(crate) struct TopicSeq(AtomicU8);

impl TopicSeq {
    const fn new() -> Self {
        Self(AtomicU8::new(0))
    }
    /// The number the next topic message gets.
    pub(crate) fn peek(&self) -> u8 {
        self.0.load(Ordering::Relaxed)
    }
    /// The message numbered [`Self::peek`] was queued: the next number
    /// (wrapping). A refused attempt does not advance, so the host sees
    /// a gap only for a topic that was really dropped (review round 4,
    /// minor 3).
    pub(crate) fn advance(&self) {
        let v = self.0.load(Ordering::Relaxed);
        self.0.store(v.wrapping_add(1), Ordering::Relaxed);
    }
}

/// A reader's last seen value of one [`StopWord`].
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StopSeen(u32);

impl StopSeen {
    /// Nothing seen yet (`Default`, as a constant: K-615).
    pub(crate) const ZERO: Self = Self(0);
    /// `w` is the value last seen (nothing requested since).
    #[inline]
    pub(crate) fn same(&self, w: u32) -> bool {
        w == self.0
    }
    /// The actions requested since the last call (bit `a` = action `a`),
    /// and remember `w` as seen.
    #[inline]
    pub(crate) fn take(&mut self, w: u32) -> u8 {
        if w == self.0 {
            return 0;
        }
        let d = w ^ self.0;
        self.0 = w;
        let mut bits = 0u8;
        for a in 0..4u32 {
            if (d >> a.wrapping_mul(8)) & 0xFF != 0 {
                bits |= 1 << a;
            }
        }
        bits
    }
    /// Whether `w` moved in `action` since last seen (no update).
    pub(crate) fn moved(&self, w: u32, action: u32) -> bool {
        let sh = action.wrapping_mul(8) & 31;
        (w ^ self.0) >> sh & 0xFF != 0
    }
}

// ---------------------------------------------------------------- cells

/// A sequence-locked cell of `N` words with one writer; the reader never
/// spins: on a collision it gets `None` and keeps its last good copy
/// (one tick late at most, the writer cannot be interrupted by the
/// reader's context on one core for longer than the reader's run).
pub(crate) struct SeqCell<const N: usize> {
    ver: AtomicU32,
    words: [AtomicU32; N],
}

impl<const N: usize> SeqCell<N> {
    pub(crate) const fn new() -> Self {
        Self {
            ver: AtomicU32::new(0),
            words: [const { AtomicU32::new(0) }; N],
        }
    }
    /// Writer only (the owning words struct's setter checks the token).
    fn write(&self, w: [u32; N]) {
        let v = self.ver.load(Ordering::Relaxed);
        self.ver.store(v.wrapping_add(1), Ordering::Relaxed);
        // The odd version is visible before any word changes.
        fence(Ordering::Release);
        for (a, x) in self.words.iter().zip(w) {
            a.store(x, Ordering::Relaxed);
        }
        self.ver.store(v.wrapping_add(2), Ordering::Release);
    }
    #[cfg(test)]
    pub(crate) fn write_for_test(&self, w: [u32; N]) {
        self.write(w);
    }
    /// Tests: the writer is mid-way (`true`) or done (`false`).
    #[cfg(test)]
    pub(crate) fn hold_for_test(&self, mid: bool) {
        let v = self.ver.load(Ordering::Relaxed);
        if (v & 1 != 0) != mid {
            self.ver.store(v.wrapping_add(1), Ordering::Release);
        }
    }
    /// A consistent copy, or `None` if the writer was mid-way.
    pub(crate) fn read(&self) -> Option<[u32; N]> {
        let v1 = self.ver.load(Ordering::Acquire);
        if v1 & 1 != 0 {
            return None;
        }
        let mut out = [0u32; N];
        for (o, a) in out.iter_mut().zip(self.words.iter()) {
            *o = a.load(Ordering::Relaxed);
        }
        // The word loads complete before the second version load.
        fence(Ordering::Acquire);
        let v2 = self.ver.load(Ordering::Relaxed);
        (v1 == v2).then_some(out)
    }
}

/// What the motion core needs of an eddy probe (written by L).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct EddyProbeSnap {
    /// Configured (`EddyProbeConfig::stale_ticks`), `None` = not sampling.
    pub stale_ticks: Option<u32>,
    /// Latest sample (tick already offset).
    pub latest: Option<EddyProbeSample>,
    /// Samples since configuration (wrapping).
    pub seq: u32,
}

impl EddyProbeSnap {
    /// Not sampling, no sample (`Default`, as a constant: K-615).
    pub(crate) const EMPTY: Self = Self {
        stale_ticks: None,
        latest: None,
        seq: 0,
    };
    fn encode(&self) -> [u32; 6] {
        let (kind, val, tick) = match self.latest {
            None => (0, 0, 0),
            Some(s) => {
                let (k, v) = match s.reading {
                    EddyProbeReading::Data(v) => (1, v),
                    EddyProbeReading::Status(v) => (2, u32::from(v)),
                    EddyProbeReading::Bus => (3, 0),
                    EddyProbeReading::Far(v) => (4, u32::from(v)),
                };
                (k, v, s.tick)
            }
        };
        [
            u32::from(self.stale_ticks.is_some()),
            self.stale_ticks.unwrap_or(0),
            kind,
            val,
            tick,
            self.seq,
        ]
    }
    fn decode(w: [u32; 6]) -> Self {
        let [cfg, stale, kind, val, tick, seq] = w;
        let reading = match kind {
            1 => Some(EddyProbeReading::Data(val)),
            2 => Some(EddyProbeReading::Status(val as u16)),
            3 => Some(EddyProbeReading::Bus),
            4 => Some(EddyProbeReading::Far(val as u16)),
            _ => None,
        };
        Self {
            stale_ticks: (cfg != 0).then_some(stale),
            latest: reading.map(|reading| EddyProbeSample { tick, reading }),
            seq,
        }
    }
}

// ---------------------------------------------------------------- M words

/// Per-motor words written by M.
pub(crate) struct MotorWords {
    /// Stop epoch: +2 per stop (odd while the stop position is written);
    /// segments are stamped with the epoch L saw.
    epoch: AtomicU32,
    /// The motor's position at its last stop (an i128, 4 words), valid
    /// for the even epoch around it.
    stop_pos: [AtomicU32; 4],
    /// Segments completed (wrapping).
    completed: AtomicU8,
    /// [`ACTIVE`] | [`ENABLED`].
    status: AtomicU8,
    /// Wrapping count of "a Credit is due" events (stop with something to
    /// stop, stream end, a quarter of the queue freed). 32 bits: H reads
    /// it only when `kicks` moved, so the width costs the idle path
    /// nothing and no realistic count of kicks between two reads aliases.
    credit_kick: AtomicU32,
}

/// [`MotorWords`] status: a stream is running.
pub const ACTIVE: u8 = 1;
/// [`MotorWords`] status: the driver is energised.
pub const ENABLED: u8 = 2;

/// Group summary bits of [`MotionWords::groups`].
pub(crate) const G_IN_USE: u32 = 1 << 24;
/// A pin toggle is scheduled.
pub(crate) const G_PINS: u32 = 1 << 25;

/// Everything M publishes.
pub(crate) struct MotionWords<const M: usize> {
    motors: [MotorWords; M],
    /// Bits 0-7 group member motors, 8-15 motors of a stopped group,
    /// 16-23 motors whose group allows a stream start, [`G_IN_USE`],
    /// [`G_PINS`].
    groups: AtomicU32,
    /// Inputs watched by an unfired digital trigger.
    armed_inputs: AtomicU32,
    /// EddyProbes watched by an unfired eddy probe trigger.
    armed_eddy_probes: AtomicU8,
    /// Load cells watched by an unfired load-cell trigger.
    armed_load_cells: AtomicU8,
    /// M's fault latch is set.
    latched: AtomicBool,
    /// The tick-overrun lockout (until reset).
    locked_out: AtomicBool,
    /// Fault records M pushed into L's ring (wrapping; M only).
    fault_pushes: AtomicU32,
    /// The ring index (`fault_pushes` after its push) of the newest
    /// lock-out record, 0 for none.
    lockout_at: AtomicU32,
    /// Wrapping total of credit kicks (one load tells H nothing moved).
    kicks: AtomicU32,
    /// Wrapping count bumped after every M publication H or L takes in
    /// (stop requests, credit kicks, fault records): their nothing-new
    /// check is one load of it.
    news: AtomicU32,
    pub(crate) stop: StopWord,
    tx_dropped: AtomicU32,
    /// `group/alive` messages for an arming M does not hold (saturating).
    alive_unmatched: AtomicU32,
    /// Members of joined motor groups other than their leader (motor
    /// mask): L refuses their streams. Stored before the epochs a join or
    /// split bumps (`MotionCore::motor_group_set`).
    followers: AtomicU8,
}

impl<const M: usize> MotionWords<M> {
    const fn new() -> Self {
        Self {
            followers: AtomicU8::new(0),
            motors: [const {
                MotorWords {
                    epoch: AtomicU32::new(0),
                    stop_pos: [const { AtomicU32::new(0) }; 4],
                    completed: AtomicU8::new(0),
                    status: AtomicU8::new(0),
                    credit_kick: AtomicU32::new(0),
                }
            }; M],
            groups: AtomicU32::new(0),
            armed_inputs: AtomicU32::new(0),
            armed_eddy_probes: AtomicU8::new(0),
            armed_load_cells: AtomicU8::new(0),
            latched: AtomicBool::new(false),
            locked_out: AtomicBool::new(false),
            kicks: AtomicU32::new(0),
            news: AtomicU32::new(0),
            fault_pushes: AtomicU32::new(0),
            lockout_at: AtomicU32::new(0),
            stop: StopWord::new(),
            tx_dropped: AtomicU32::new(0),
            alive_unmatched: AtomicU32::new(0),
        }
    }
    pub(crate) fn kicks(&self) -> u32 {
        self.kicks.load(Ordering::Acquire)
    }
    fn m(&self, i: usize) -> Option<&MotorWords> {
        self.motors.get(i)
    }
    // ---- getters (any context)
    pub(crate) fn epoch(&self, i: usize) -> u32 {
        self.m(i).map_or(0, |m| m.epoch.load(Ordering::Acquire))
    }
    /// The stop position for an even `epoch`, or `None` if M moved on
    /// (or is mid-write): the caller retries.
    pub(crate) fn stop_position(&self, i: usize, epoch: u32) -> Option<i128> {
        let m = self.m(i)?;
        let mut w = [0u32; 4];
        for (o, a) in w.iter_mut().zip(m.stop_pos.iter()) {
            *o = a.load(Ordering::Relaxed);
        }
        fence(Ordering::Acquire);
        if epoch & 1 != 0 || m.epoch.load(Ordering::Relaxed) != epoch {
            return None;
        }
        let mut v = 0u128;
        for x in w.iter().rev() {
            v = (v << 32) | u128::from(*x);
        }
        Some(v as i128)
    }
    pub(crate) fn completed(&self, i: usize) -> u8 {
        self.m(i).map_or(0, |m| m.completed.load(Ordering::Acquire))
    }
    pub(crate) fn status(&self, i: usize) -> u8 {
        self.m(i).map_or(0, |m| m.status.load(Ordering::Acquire))
    }
    pub(crate) fn credit_kick(&self, i: usize) -> u32 {
        self.m(i)
            .map_or(0, |m| m.credit_kick.load(Ordering::Acquire))
    }
    pub(crate) fn groups(&self) -> u32 {
        self.groups.load(Ordering::Acquire)
    }
    pub(crate) fn armed_inputs(&self) -> u32 {
        self.armed_inputs.load(Ordering::Acquire)
    }
    pub(crate) fn armed_eddy_probes(&self) -> u8 {
        self.armed_eddy_probes.load(Ordering::Acquire)
    }
    pub(crate) fn armed_load_cells(&self) -> u8 {
        self.armed_load_cells.load(Ordering::Acquire)
    }
    pub(crate) fn latched(&self) -> bool {
        self.latched.load(Ordering::Acquire)
    }
    pub(crate) fn locked_out(&self) -> bool {
        self.locked_out.load(Ordering::Acquire)
    }
    pub(crate) fn tx_dropped(&self) -> u32 {
        self.tx_dropped.load(Ordering::Relaxed)
    }
    pub(crate) fn alive_unmatched(&self) -> u32 {
        self.alive_unmatched.load(Ordering::Relaxed)
    }
    /// Joined members other than their leader (see `followers`).
    pub(crate) fn followers(&self) -> u8 {
        self.followers.load(Ordering::Acquire)
    }
    // ---- setters (M only)
    pub(crate) fn set_followers(&self, _: MW<'_>, v: u8) {
        self.followers.store(v, Ordering::Release);
    }
    /// A stop of motor `i` at `position`: odd epoch, position, even epoch.
    /// Test only: leave motor `i` mid-stop (odd epoch) or end it, as M
    /// preempted inside `publish_stop` would.
    #[cfg(test)]
    pub(crate) fn test_set_epoch(&self, i: usize, e: u32) {
        if let Some(m) = self.m(i) {
            m.epoch.store(e, Ordering::Release);
        }
    }
    pub(crate) fn publish_stop(&self, _: MW<'_>, i: usize, position: i128) {
        let Some(m) = self.m(i) else { return };
        let e = m.epoch.load(Ordering::Relaxed);
        m.epoch.store(e.wrapping_add(1) | 1, Ordering::Relaxed);
        fence(Ordering::Release);
        let v = position as u128;
        for (k, a) in m.stop_pos.iter().enumerate() {
            a.store((v >> (k.wrapping_mul(32) & 127)) as u32, Ordering::Relaxed);
        }
        m.epoch.store(e.wrapping_add(2) & !1, Ordering::Release);
    }
    pub(crate) fn set_completed(&self, _: MW<'_>, i: usize, v: u8) {
        if let Some(m) = self.m(i) {
            m.completed.store(v, Ordering::Release);
        }
    }
    pub(crate) fn set_status(&self, _: MW<'_>, i: usize, v: u8) {
        if let Some(m) = self.m(i)
            && m.status.load(Ordering::Relaxed) != v
        {
            m.status.store(v, Ordering::Release);
        }
    }
    pub(crate) fn kick_credit(&self, _: MW<'_>, i: usize) {
        if let Some(m) = self.m(i) {
            let k = m.credit_kick.load(Ordering::Relaxed);
            m.credit_kick.store(k.wrapping_add(1), Ordering::Release);
            let n = self.kicks.load(Ordering::Relaxed);
            self.kicks.store(n.wrapping_add(1), Ordering::Release);
            bump_news(&self.news);
        }
    }
    /// M's "anything new" word (see `news`).
    #[inline]
    pub(crate) fn news(&self) -> u32 {
        self.news.load(Ordering::Relaxed)
    }
    /// M pushed a fault record (after the push).
    fn fault_pushed(&self, _: MW<'_>) {
        bump_news(&self.news);
    }
    pub(crate) fn set_groups(
        &self,
        _: MW<'_>,
        groups: u32,
        inputs: u32,
        eddy_probes: u8,
        load_cells: u8,
    ) {
        self.groups.store(groups, Ordering::Release);
        self.armed_inputs.store(inputs, Ordering::Release);
        self.armed_eddy_probes.store(eddy_probes, Ordering::Release);
        self.armed_load_cells.store(load_cells, Ordering::Release);
    }
    pub(crate) fn set_pins(&self, _: MW<'_>, pending: bool) {
        let g = self.groups.load(Ordering::Relaxed);
        let n = if pending { g | G_PINS } else { g & !G_PINS };
        if n != g {
            self.groups.store(n, Ordering::Release);
        }
    }
    pub(crate) fn set_latched(&self, _: MW<'_>, v: bool) {
        self.latched.store(v, Ordering::Release);
    }
    /// The index (1-based count of M's records, wrapping) of the newest
    /// lock-out record, 0 for none: L replaces its latched fault with
    /// the record it pops at that index, so the held fault is the last
    /// lock-out whatever else M queued around it.
    pub(crate) fn lockout_at(&self) -> u32 {
        self.lockout_at.load(Ordering::Acquire)
    }
    /// The next record M pushes is a lock-out (stored before the push:
    /// L can pop that record only after this is visible).
    pub(crate) fn mark_next_lockout(&self, _: MW<'_>) {
        let k = self.fault_pushes.load(Ordering::Relaxed).wrapping_add(1);
        self.lockout_at.store(k, Ordering::Release);
    }
    /// A record went into the ring (M only).
    fn count_fault_push(&self, _: MW<'_>) {
        let v = self.fault_pushes.load(Ordering::Relaxed);
        self.fault_pushes
            .store(v.wrapping_add(1), Ordering::Relaxed);
    }
    /// A push failed: if it was the marked lock-out record, unmark it so
    /// the next record is not taken for it (the lock-out still holds; L
    /// keeps the fault it has latched).
    fn unmark_failed_push(&self, _: MW<'_>) {
        let k = self.fault_pushes.load(Ordering::Relaxed).wrapping_add(1);
        if self.lockout_at.load(Ordering::Relaxed) == k {
            self.lockout_at.store(0, Ordering::Release);
        }
    }
    pub(crate) fn set_locked_out(&self, _: MW<'_>) {
        self.locked_out.store(true, Ordering::Release);
    }
    pub(crate) fn stop_req(&self, _: MW<'_>, actions: &[u32]) {
        self.stop.bump(actions);
        bump_news(&self.news);
    }
    pub(crate) fn count_dropped(&self, _: MW<'_>) {
        let v = self.tx_dropped.load(Ordering::Relaxed);
        self.tx_dropped
            .store(v.saturating_add(1), Ordering::Relaxed);
    }
    pub(crate) fn count_alive_unmatched(&self, _: MW<'_>) {
        let v = self.alive_unmatched.load(Ordering::Relaxed);
        self.alive_unmatched
            .store(v.saturating_add(1), Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- H words

/// Everything H publishes.
pub(crate) struct HouseWords<const M: usize> {
    latched: AtomicBool,
    host_expired: AtomicBool,
    heaters_active: AtomicBool,
    /// Wrapping count bumped after every H publication M or L takes in
    /// (stop requests, fault records, messages for L).
    news: AtomicU32,
    pub(crate) stop: StopWord,
    tx_dropped: AtomicU32,
}

impl<const M: usize> HouseWords<M> {
    const fn new() -> Self {
        Self {
            latched: AtomicBool::new(false),
            host_expired: AtomicBool::new(false),
            heaters_active: AtomicBool::new(false),
            news: AtomicU32::new(0),
            stop: StopWord::new(),
            tx_dropped: AtomicU32::new(0),
        }
    }
    pub(crate) fn latched(&self) -> bool {
        self.latched.load(Ordering::Acquire)
    }
    pub(crate) fn host_expired(&self) -> bool {
        self.host_expired.load(Ordering::Acquire)
    }
    pub(crate) fn heaters_active(&self) -> bool {
        self.heaters_active.load(Ordering::Acquire)
    }
    pub(crate) fn tx_dropped(&self) -> u32 {
        self.tx_dropped.load(Ordering::Relaxed)
    }
    pub(crate) fn set_latched(&self, _: HW<'_>, v: bool) {
        self.latched.store(v, Ordering::Release);
    }
    pub(crate) fn set_host_expired(&self, _: HW<'_>, v: bool) {
        self.host_expired.store(v, Ordering::Release);
    }
    pub(crate) fn set_heaters_active(&self, _: HW<'_>, v: bool) {
        self.heaters_active.store(v, Ordering::Release);
    }
    pub(crate) fn stop_req(&self, _: HW<'_>, actions: &[u32]) {
        self.stop.bump(actions);
        bump_news(&self.news);
    }
    /// H pushed a fault record or a message for L (after the push).
    fn published(&self, _: HW<'_>) {
        bump_news(&self.news);
    }
    pub(crate) fn count_dropped(&self, _: HW<'_>) {
        let v = self.tx_dropped.load(Ordering::Relaxed);
        self.tx_dropped
            .store(v.saturating_add(1), Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- L words

/// A queue depth as the `u16` the acknowledgements carry (`Q` is at most
/// `MAX_QUEUE_DEPTH`, checked where the contexts are built).
const fn queue_depth<const Q: usize>() -> u16 {
    if Q > u16::MAX as usize {
        u16::MAX
    } else {
        Q as u16
    }
}

/// Everything L publishes.
pub(crate) struct LinkWords<const M: usize> {
    /// L holds a latched fault (its own, or one M or H published).
    latched: AtomicBool,
    /// Wrapping count of host messages with a known key, and the tick of
    /// the last one (stored before the count).
    heard: AtomicU32,
    heard_tick: AtomicU32,
    host_seen: AtomicBool,
    /// Per motor: free slots last reported to the host (an enqueue
    /// acknowledgement or a Credit L sent). M reads it directly when it
    /// decides a Credit is due, so the decision never waits for H to take
    /// an acknowledgement in (a step-3 interleaving would otherwise miss a
    /// Credit for a whole segment: `tests_schedule`). Stored as the slots
    /// short of the queue depth (`Q - free`), so that the empty value is
    /// all zero and [`Shared::new`] can be a zero-filled static.
    ack_short: [AtomicU16; M],
    /// Per motor: wrapping count of Credits H handed over that L could
    /// not send (H owes the Credit again), and the total.
    credit_lost: [AtomicU32; M],
    lost: AtomicU32,
    /// Per motor: wrapping count of handed Credits L is done with (sent
    /// or lost). H hands no further Credit for a motor while one is in
    /// flight (handed, not done), so a lagging L never sees two.
    credit_done: [AtomicU32; M],
    /// Per motor: M's `credit_kick` count L read before building the last
    /// Credit it sent; that Credit covers every kick up to it, so H drops
    /// a Credit owed only for those.
    covered_kick: [AtomicU32; M],
    /// Segments pushed (wrapping): M scans for stream starts when it moves.
    pushes: AtomicU32,
    inputs_configured: AtomicU32,
    /// Per motor bit (< 8): a register bus and not configured.
    gated: AtomicU8,
    eddy_probes: [SeqCell<6>; MAX_EDDY_PROBES],
    load_cells: [SeqCell<6>; MAX_LOAD_CELLS],
    /// Wrapping counts bumped after every L write M's (`news_m`: stop
    /// requests, segment pushes, motion commands) and H's (`news_h`: stop
    /// requests, host heard, acknowledgements, lost Credits, house
    /// commands) intake reads: each core's nothing-new check is one load.
    news_m: AtomicU32,
    news_h: AtomicU32,
    pub(crate) stop: StopWord,
}

impl<const M: usize> LinkWords<M> {
    const fn new() -> Self {
        Self {
            latched: AtomicBool::new(false),
            heard: AtomicU32::new(0),
            heard_tick: AtomicU32::new(0),
            host_seen: AtomicBool::new(false),
            ack_short: [const { AtomicU16::new(0) }; M],
            credit_lost: [const { AtomicU32::new(0) }; M],
            lost: AtomicU32::new(0),
            credit_done: [const { AtomicU32::new(0) }; M],
            covered_kick: [const { AtomicU32::new(0) }; M],
            pushes: AtomicU32::new(0),
            inputs_configured: AtomicU32::new(0),
            gated: AtomicU8::new(0),
            eddy_probes: [const { SeqCell::new() }; MAX_EDDY_PROBES],
            load_cells: [const { SeqCell::new() }; MAX_LOAD_CELLS],
            news_m: AtomicU32::new(0),
            news_h: AtomicU32::new(0),
            stop: StopWord::new(),
        }
    }
    pub(crate) fn latched(&self) -> bool {
        self.latched.load(Ordering::Acquire)
    }
    /// (count, tick) of the last host message.
    pub(crate) fn heard(&self) -> (u32, Tick) {
        let c = self.heard.load(Ordering::Acquire);
        (c, self.heard_tick.load(Ordering::Relaxed))
    }
    pub(crate) fn host_seen(&self) -> bool {
        self.host_seen.load(Ordering::Acquire)
    }
    /// Free slots last reported to the host for motor `i` of a queue `Q`
    /// deep (0 for a motor past the table).
    pub(crate) fn reported_free<const Q: usize>(&self, i: usize) -> u16 {
        self.ack_short.get(i).map_or(0, |a| {
            queue_depth::<Q>().wrapping_sub(a.load(Ordering::Relaxed))
        })
    }
    pub(crate) fn lost(&self) -> u32 {
        self.lost.load(Ordering::Acquire)
    }
    pub(crate) fn credit_lost(&self, i: usize) -> u32 {
        self.credit_lost
            .get(i)
            .map_or(0, |a| a.load(Ordering::Acquire))
    }
    pub(crate) fn lose_credit(&self, _: LW<'_>, i: usize) {
        if let Some(c) = self.credit_lost.get(i) {
            let n = c.load(Ordering::Relaxed);
            c.store(n.wrapping_add(1), Ordering::Release);
            let n = self.lost.load(Ordering::Relaxed);
            self.lost.store(n.wrapping_add(1), Ordering::Release);
            self.credit_done_bump(i);
            bump_news(&self.news_h);
        }
    }
    fn credit_done_bump(&self, i: usize) {
        if let Some(d) = self.credit_done.get(i) {
            let n = d.load(Ordering::Relaxed);
            d.store(n.wrapping_add(1), Ordering::Release);
        }
    }
    /// L sent the Credit for motor `i` built after it read M's kick count
    /// `kick`: reported free count, covered kicks, then done (Release).
    /// No news bump: H reads these only while it owes a Credit.
    pub(crate) fn credit_sent<const Q: usize>(&self, t: LW<'_>, i: usize, free: u16, kick: u32) {
        self.publish_ack::<Q>(t, i, free);
        if let Some(c) = self.covered_kick.get(i) {
            c.store(kick, Ordering::Relaxed);
        }
        self.credit_done_bump(i);
    }
    /// Handed Credits for motor `i` L is done with (Acquire: the covered
    /// kick count read after it is at least as new).
    pub(crate) fn credit_done(&self, i: usize) -> u32 {
        self.credit_done
            .get(i)
            .map_or(0, |a| a.load(Ordering::Acquire))
    }
    pub(crate) fn covered_kick(&self, i: usize) -> u32 {
        self.covered_kick
            .get(i)
            .map_or(0, |a| a.load(Ordering::Relaxed))
    }
    pub(crate) fn pushes(&self) -> u32 {
        self.pushes.load(Ordering::Acquire)
    }
    pub(crate) fn inputs_configured(&self) -> u32 {
        self.inputs_configured.load(Ordering::Acquire)
    }
    pub(crate) fn gated(&self) -> u8 {
        self.gated.load(Ordering::Acquire)
    }
    /// EddyProbe `p` as last written, `None` on a collision with the writer.
    pub(crate) fn eddy_probe(&self, p: usize) -> Option<EddyProbeSnap> {
        self.eddy_probes.get(p)?.read().map(EddyProbeSnap::decode)
    }
    /// Load cell `c` as last written, `None` on a collision with the writer.
    pub(crate) fn load_cell(&self, c: usize) -> Option<LoadCellSnap> {
        self.load_cells.get(c)?.read().map(LoadCellSnap::decode)
    }
    pub(crate) fn set_latched(&self, _: LW<'_>, v: bool) {
        self.latched.store(v, Ordering::Release);
    }
    pub(crate) fn heard_now(&self, _: LW<'_>, tick: Tick) {
        self.heard_tick.store(tick, Ordering::Relaxed);
        let c = self.heard.load(Ordering::Relaxed);
        self.heard.store(c.wrapping_add(1), Ordering::Release);
        if !self.host_seen.load(Ordering::Relaxed) {
            self.host_seen.store(true, Ordering::Release);
        }
        bump_news(&self.news_h);
    }
    pub(crate) fn publish_ack<const Q: usize>(&self, _: LW<'_>, i: usize, free: u16) {
        if let Some(f) = self.ack_short.get(i) {
            // Wrapping both ways: `reported_free` gives back `free` exactly.
            f.store(queue_depth::<Q>().wrapping_sub(free), Ordering::Relaxed);
        }
    }
    fn pushed(&self, _: LW<'_>) {
        let c = self.pushes.load(Ordering::Relaxed);
        self.pushes.store(c.wrapping_add(1), Ordering::Release);
        bump_news(&self.news_m);
    }
    pub(crate) fn set_inputs_configured(&self, _: LW<'_>, v: u32) {
        self.inputs_configured.store(v, Ordering::Release);
    }
    pub(crate) fn set_gated(&self, _: LW<'_>, v: u8) {
        self.gated.store(v, Ordering::Release);
    }
    pub(crate) fn set_eddy_probe(&self, _: LW<'_>, p: usize, s: &EddyProbeSnap) {
        if let Some(c) = self.eddy_probes.get(p) {
            c.write(s.encode());
        }
    }
    pub(crate) fn set_load_cell(&self, _: LW<'_>, i: usize, s: &LoadCellSnap) {
        if let Some(c) = self.load_cells.get(i) {
            c.write(s.encode());
        }
    }
    pub(crate) fn stop_req(&self, _: LW<'_>, actions: &[u32]) {
        self.stop.bump(actions);
        bump_news(&self.news_m);
        bump_news(&self.news_h);
    }
    /// L pushed a motion command (after the push).
    fn notify_m(&self, _: LW<'_>) {
        bump_news(&self.news_m);
    }
    /// L pushed a house command (after the push).
    fn notify_h(&self, _: LW<'_>) {
        bump_news(&self.news_h);
    }
    /// M's "anything new from L" word.
    #[inline]
    pub(crate) fn news_m(&self) -> u32 {
        self.news_m.load(Ordering::Relaxed)
    }
    /// H's "anything new from L" word.
    #[inline]
    pub(crate) fn news_h(&self) -> u32 {
        self.news_h.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------- the whole

/// Every cross-context mechanism of one device. On a chip it lives in a
/// `static` (split once at boot); the test-only step-2 wrapper used to
/// split it on every entry.
pub struct Shared<const M: usize, const Q: usize> {
    segs: RingSet<Queued, Q, M>,
    topic: TopicSeq,
    mcmd: spsc::Ring<MotionCmd, MOTION_CMDS>,
    hcmd: spsc::Ring<HouseCmd, HOUSE_CMDS>,
    mfault: spsc::Ring<Fault, FAULT_RING>,
    hfault: spsc::Ring<Fault, FAULT_RING>,
    hmsg: spsc::Ring<HouseMsg, HOUSE_MSGS>,
    mw: MotionWords<M>,
    hw: HouseWords<M>,
    lw: LinkWords<M>,
    tx: spsc::Ring<TxMsg, TX_RING>,
    /// Replies (not topics) the interrupt side put into `tx`, wrapping;
    /// written by the producer only, before each push (L compares it with
    /// its own count of replies taken out: `LinkCtx::ready`).
    tx_replies: AtomicU32,
}

impl<const M: usize, const Q: usize> Default for Shared<M, Q> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const M: usize, const Q: usize> core::fmt::Debug for Shared<M, Q> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Shared")
    }
}

impl<const M: usize, const Q: usize> Shared<M, Q> {
    /// Everything empty, every word zero (reported free counts: `Q`).
    /// Every byte of the value is zero, so a chip keeps it in a static
    /// built at compile time in `.bss` (no stack copy at boot).
    pub const fn new() -> Self {
        Self {
            segs: RingSet::new(),
            topic: TopicSeq::new(),
            mcmd: spsc::Ring::new(),
            hcmd: spsc::Ring::new(),
            mfault: spsc::Ring::new(),
            hfault: spsc::Ring::new(),
            hmsg: spsc::Ring::new(),
            mw: MotionWords::new(),
            hw: HouseWords::new(),
            lw: LinkWords::new(),
            tx: spsc::Ring::new(),
            tx_replies: AtomicU32::new(0),
        }
    }

    /// Test only: leave motor `i` mid-stop (odd epoch) or end it.
    #[cfg(test)]
    pub(crate) fn test_set_epoch(&self, i: usize, e: u32) {
        self.mw.test_set_epoch(i, e);
    }
    /// Test only: motor `i`'s published epoch.
    #[cfg(test)]
    pub(crate) fn epoch_for_test(&self, i: usize) -> u32 {
        self.mw.epoch(i)
    }

    /// The step-3 shape of obtaining ring ends (test only so far): one
    /// `&mut` borrow splits the segment rings once into M's consumer
    /// and L's producer, each with the words it reads, and the borrow
    /// checker forbids a second split while they live. Step 3 does this
    /// once at start-up on the `'static` `Shared` and moves each end into
    /// its context (`docs/proposals/firmware-contexts-proposal.md` section 12).
    #[cfg(test)]
    pub(crate) fn split_ends(&mut self) -> (StopEnd<'_, M, Q>, PushEnd<'_, M, Q>) {
        let (prod, cons) = self.segs.split();
        (
            StopEnd {
                segs: cons,
                mw: &self.mw,
            },
            PushEnd {
                segs: prod,
                mw: &self.mw,
            },
        )
    }

    /// Tests: eddy probe `p`'s cell.
    #[cfg(test)]
    pub(crate) fn eddy_probe_cell_for_test(&self, p: usize) -> &SeqCell<6> {
        &self.lw.eddy_probes[p]
    }

    /// Segments in motor `i`'s ring.
    pub fn seg_len(&self, i: usize) -> usize {
        self.segs.len(i)
    }
    /// Motor `i`'s published status ([`ACTIVE`], [`ENABLED`]).
    pub fn motor_status(&self, i: usize) -> u8 {
        self.mw.status(i)
    }
    /// H's host-loss watch expired (published by H).
    pub fn host_expired(&self) -> bool {
        self.hw.host_expired()
    }
    /// Messages M and H could not send (their counters).
    pub fn dropped(&self) -> (u32, u32) {
        (self.mw.tx_dropped(), self.hw.tx_dropped())
    }

    /// Every port, each ring split once for the borrow's lifetime. With
    /// `numbered`, M numbers its own topics (the step-2 wrapper, one
    /// context at a time); without, L numbers them as they leave the
    /// transmit ring (split contexts).
    #[inline(always)]
    pub fn split(&mut self, numbered: bool) -> Ports<'_, M, Q> {
        let (sp, sc, so) = self.segs.split_observed();
        let (mcp, mcc) = self.mcmd.split();
        let (hcp, hcc) = self.hcmd.split();
        let (mfp, mfc) = self.mfault.split();
        let (hfp, hfc) = self.hfault.split();
        let (hmp, hmc) = self.hmsg.split();
        let (txp, txc) = self.tx.split();
        let (mw, hw, lw, topic) = (&self.mw, &self.hw, &self.lw, &self.topic);
        Ports {
            motion: MotionPort {
                segs: sc,
                cmds: mcc,
                mfault: mfp,
                mw,
                hw,
                lw,
                topic: numbered.then_some(topic),
            },
            house: HousePort {
                segs: so,
                cmds: hcc,
                hfault: hfp,
                hmsg: hmp,
                mw,
                hw,
                lw,
            },
            link: LinkPort {
                segs: sp,
                mcmd: mcp,
                hcmd: hcp,
                mfault: mfc,
                hfault: hfc,
                hmsg: hmc,
                mw,
                hw,
                lw,
                topic,
            },
            tx: TxProducer(txp, &self.tx_replies),
            tx_rx: TxConsumer(txc, &self.tx_replies),
        }
    }

    /// M's port (the test-only step-2 wrapper: one port at a time).
    #[cfg(test)]
    #[inline(always)]
    pub fn motion(&mut self) -> MotionPort<'_, M, Q> {
        self.split(true).motion
    }

    /// H's port (the test-only step-2 wrapper).
    #[cfg(test)]
    #[inline(always)]
    pub fn house(&mut self) -> HousePort<'_, M, Q> {
        self.split(true).house
    }

    /// L's port (the test-only step-2 wrapper).
    #[cfg(test)]
    #[inline(always)]
    pub fn link(&mut self) -> LinkPort<'_, M, Q> {
        self.split(true).link
    }

    /// The published words (reads only), for the cores' nothing-new
    /// checks before a port is built (the step-2 test wrapper's settle).
    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn words(&self) -> (&MotionWords<M>, &HouseWords<M>, &LinkWords<M>) {
        (&self.mw, &self.hw, &self.lw)
    }

    /// The topic sequence counter (the step-2 test wrapper and `schedule.rs`).
    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn topic_seq(&self) -> &TopicSeq {
        &self.topic
    }

    /// M or H pushed a fault record L has not taken yet.
    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn faults_pending(&self) -> bool {
        !self.mfault.is_empty_hint() || !self.hfault.is_empty_hint()
    }

    /// H handed L something it has not sent yet.
    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn house_msgs_pending(&self) -> bool {
        !self.hmsg.is_empty_hint()
    }
}

// A port is one context's view: the ends of the rings that context uses
// (built once by `Shared::split`, so every ring has exactly one producer
// and one consumer for as long as the ports live) and shared references to
// the published words. Step 2's wrapper (`Device`) splits per entry
// through its exclusive borrow of `Shared`; the split contexts
// (`crate::ctx`, step 3) split once for the lifetime of a `'static`
// `Shared` and move each port into its context.

/// The motion core's port.
pub struct MotionPort<'a, const M: usize, const Q: usize> {
    segs: Consumers<'a, Queued, Q, M>,
    cmds: spsc::Consumer<'a, MotionCmd, MOTION_CMDS>,
    mfault: spsc::Producer<'a, Fault, FAULT_RING>,
    mw: &'a MotionWords<M>,
    hw: &'a HouseWords<M>,
    lw: &'a LinkWords<M>,
    /// `Some`: M numbers its topics itself (step-2 wrapper: one context at
    /// a time). `None` (split contexts): M queues them with a placeholder
    /// and L's transmit path numbers them (`crate::ctx`).
    topic: Option<&'a TopicSeq>,
}

impl<'a, const M: usize, const Q: usize> MotionPort<'a, M, Q> {
    /// This context's writer token.
    #[inline(always)]
    pub(crate) fn tok(&self) -> MW<'_> {
        MW(PhantomData)
    }
    #[inline(always)]
    pub(crate) fn segs(&mut self) -> &mut Consumers<'a, Queued, Q, M> {
        &mut self.segs
    }
    /// Segments in motor `i`'s ring (read-only).
    #[inline(always)]
    pub(crate) fn seg_len(&self, i: usize) -> usize {
        self.segs.len(i)
    }
    #[inline(always)]
    pub(crate) fn cmds(&mut self) -> &mut spsc::Consumer<'a, MotionCmd, MOTION_CMDS> {
        &mut self.cmds
    }
    /// Queue a fault record for L and announce it (one place: a push
    /// can never miss its news bump). A full ring is counted.
    #[inline(always)]
    pub(crate) fn push_fault(&mut self, f: Fault) {
        if self.mfault.push(f).is_err() {
            self.mw.unmark_failed_push(MW(PhantomData));
            self.mw.count_dropped(MW(PhantomData));
        } else {
            self.mw.count_fault_push(MW(PhantomData));
        }
        self.mw.fault_pushed(MW(PhantomData));
    }
    /// Fault records queued for L (hint).
    #[inline(always)]
    pub(crate) fn faults_queued(&self) -> bool {
        !self.mfault.is_empty()
    }
    #[inline(always)]
    pub(crate) fn mw(&self) -> &MotionWords<M> {
        self.mw
    }
    /// The topic counter M numbers with, `None` when L numbers M's topics.
    #[inline(always)]
    pub(crate) fn topic(&self) -> Option<&TopicSeq> {
        self.topic
    }
    #[inline(always)]
    pub(crate) fn hw(&self) -> &HouseWords<M> {
        self.hw
    }
    #[inline(always)]
    pub(crate) fn lw(&self) -> &LinkWords<M> {
        self.lw
    }
}

/// The housekeeping core's port.
pub struct HousePort<'a, const M: usize, const Q: usize> {
    segs: Observers<'a, Queued, Q, M>,
    cmds: spsc::Consumer<'a, HouseCmd, HOUSE_CMDS>,
    hfault: spsc::Producer<'a, Fault, FAULT_RING>,
    hmsg: spsc::Producer<'a, HouseMsg, HOUSE_MSGS>,
    mw: &'a MotionWords<M>,
    hw: &'a HouseWords<M>,
    lw: &'a LinkWords<M>,
}

impl<'a, const M: usize, const Q: usize> HousePort<'a, M, Q> {
    /// This context's writer token.
    #[inline(always)]
    pub(crate) fn tok(&self) -> HW<'_> {
        HW(PhantomData)
    }
    #[inline(always)]
    pub(crate) fn segs(&self) -> Observers<'a, Queued, Q, M> {
        self.segs
    }
    #[inline(always)]
    pub(crate) fn cmds(&mut self) -> &mut spsc::Consumer<'a, HouseCmd, HOUSE_CMDS> {
        &mut self.cmds
    }
    /// Queue a fault record for L and announce it (a full ring is
    /// counted).
    #[inline(always)]
    pub(crate) fn push_fault(&mut self, f: Fault) {
        if self.hfault.push(f).is_err() {
            self.hw.count_dropped(HW(PhantomData));
        }
        self.hw.published(HW(PhantomData));
    }
    /// Hand a message to L and announce it; `false` (and counted) when
    /// the ring is full.
    #[inline(always)]
    pub(crate) fn hand(&mut self, m: HouseMsg) -> bool {
        let ok = self.hmsg.push(m).is_ok();
        if ok {
            self.hw.published(HW(PhantomData));
        } else {
            self.hw.count_dropped(HW(PhantomData));
        }
        ok
    }
    /// Fault records or messages queued for L.
    #[inline(always)]
    pub(crate) fn msgs_queued(&self) -> bool {
        !self.hfault.is_empty() || !self.hmsg.is_empty()
    }
    #[inline(always)]
    pub(crate) fn mw(&self) -> &MotionWords<M> {
        self.mw
    }

    #[inline(always)]
    pub(crate) fn hw(&self) -> &HouseWords<M> {
        self.hw
    }
    #[inline(always)]
    pub(crate) fn lw(&self) -> &LinkWords<M> {
        self.lw
    }
}

/// The link core's port.
pub struct LinkPort<'a, const M: usize, const Q: usize> {
    segs: spsc::Producers<'a, Queued, Q, M>,
    mcmd: spsc::Producer<'a, MotionCmd, MOTION_CMDS>,
    hcmd: spsc::Producer<'a, HouseCmd, HOUSE_CMDS>,
    mfault: spsc::Consumer<'a, Fault, FAULT_RING>,
    hfault: spsc::Consumer<'a, Fault, FAULT_RING>,
    hmsg: spsc::Consumer<'a, HouseMsg, HOUSE_MSGS>,
    mw: &'a MotionWords<M>,
    hw: &'a HouseWords<M>,
    lw: &'a LinkWords<M>,
    topic: &'a TopicSeq,
}

impl<'a, const M: usize, const Q: usize> LinkPort<'a, M, Q> {
    /// This context's writer token.
    #[inline(always)]
    pub(crate) fn tok(&self) -> LW<'_> {
        crate::preempt::point(crate::preempt::Point::LWrite);
        LW(PhantomData)
    }
    /// Push a segment for M and announce it; `false` when the ring is
    /// full.
    #[inline(always)]
    pub(crate) fn push_seg(&mut self, i: usize, q: Queued) -> bool {
        let ok = self.segs.push(i, q).is_ok();
        if ok {
            self.lw.pushed(LW(PhantomData));
            crate::preempt::point(crate::preempt::Point::PushSeg);
        }
        ok
    }
    /// Segments in motor `i`'s ring (read-only).
    #[inline(always)]
    pub(crate) fn seg_len(&self, i: usize) -> usize {
        self.segs.len(i)
    }
    /// Queue a command for M and announce it; `false` when full.
    #[inline(always)]
    pub(crate) fn send_m(&mut self, c: MotionCmd) -> bool {
        let ok = self.mcmd.push(c).is_ok();
        if ok {
            self.lw.notify_m(LW(PhantomData));
            crate::preempt::point(crate::preempt::Point::SendM);
        }
        ok
    }
    /// Queue a command for H and announce it; `false` when full.
    #[inline(always)]
    pub(crate) fn send_h(&mut self, c: HouseCmd) -> bool {
        let ok = self.hcmd.push(c).is_ok();
        if ok {
            self.lw.notify_h(LW(PhantomData));
            crate::preempt::point(crate::preempt::Point::SendH);
        }
        ok
    }
    /// Commands queued for M or H that they have not taken yet.
    #[inline(always)]
    pub(crate) fn cmds_queued(&self) -> bool {
        !self.mcmd.is_empty() || !self.hcmd.is_empty()
    }
    #[inline(always)]
    pub(crate) fn mfault(&mut self) -> &mut spsc::Consumer<'a, Fault, FAULT_RING> {
        &mut self.mfault
    }
    #[inline(always)]
    pub(crate) fn hfault(&mut self) -> &mut spsc::Consumer<'a, Fault, FAULT_RING> {
        &mut self.hfault
    }
    #[inline(always)]
    pub(crate) fn hmsg(&mut self) -> &mut spsc::Consumer<'a, HouseMsg, HOUSE_MSGS> {
        &mut self.hmsg
    }
    /// M or H pushed a fault record L has not taken yet, or H handed L a
    /// message.
    #[inline(always)]
    pub(crate) fn inbound_pending(&self) -> bool {
        !self.mfault.is_empty() || !self.hfault.is_empty() || !self.hmsg.is_empty()
    }
    #[inline(always)]
    pub(crate) fn mw(&self) -> &MotionWords<M> {
        self.mw
    }
    #[inline(always)]
    pub(crate) fn topic(&self) -> &TopicSeq {
        self.topic
    }
    #[inline(always)]
    pub(crate) fn hw(&self) -> &HouseWords<M> {
        self.hw
    }
    #[inline(always)]
    pub(crate) fn lw(&self) -> &LinkWords<M> {
        self.lw
    }
}

/// Every port of one [`Shared`], from [`Shared::split`].
pub struct Ports<'a, const M: usize, const Q: usize> {
    /// M's.
    pub motion: MotionPort<'a, M, Q>,
    /// H's.
    pub house: HousePort<'a, M, Q>,
    /// L's.
    pub link: LinkPort<'a, M, Q>,
    /// The interrupt side's transmit ring (M's and H's datagrams).
    pub tx: TxProducer<'a>,
    /// L's end of it.
    pub tx_rx: TxConsumer<'a>,
}

// ---------------------------------------------------------------- tx ring

/// Datagrams the interrupt side (M, and H while it runs in the motion
/// interrupt) queues for L's transmit path (split contexts, `crate::ctx`).
pub const TX_RING: usize = 8;

/// One queued datagram of the interrupt side.
#[derive(Clone, Copy)]
pub struct TxMsg {
    pub(crate) len: u8,
    /// A topic: L stamps the topic sequence number into it.
    pub(crate) topic: bool,
    pub(crate) buf: [u8; kiseki_proto::MIN_LINK_MESSAGE],
}

impl TxMsg {
    pub(crate) const EMPTY: Self = Self {
        len: 0,
        topic: false,
        buf: [0; kiseki_proto::MIN_LINK_MESSAGE],
    };
}

/// The producing end of the transmit ring, with the count of replies
/// pushed (its only writer).
pub struct TxProducer<'a>(
    pub(crate) spsc::Producer<'a, TxMsg, TX_RING>,
    pub(crate) &'a AtomicU32,
);
/// The consuming end of the transmit ring, with the producer's count of
/// replies pushed (read only).
pub struct TxConsumer<'a>(
    pub(crate) spsc::Consumer<'a, TxMsg, TX_RING>,
    pub(crate) &'a AtomicU32,
);

/// M's end of the segment rings (test only: [`Shared::split_ends`]).
#[cfg(test)]
pub(crate) struct StopEnd<'a, const M: usize, const Q: usize> {
    segs: Consumers<'a, Queued, Q, M>,
    mw: &'a MotionWords<M>,
}

#[cfg(test)]
impl<const M: usize, const Q: usize> StopEnd<'_, M, Q> {
    /// `MotionCore::stop_motor`'s order: publish, fence, discard.
    pub(crate) fn stop(&mut self, i: usize) -> u32 {
        self.mw.publish_stop(MW(PhantomData), i, 0);
        let e = self.mw.epoch(i);
        fence(Ordering::SeqCst);
        self.segs.discard(i);
        e
    }
    pub(crate) fn pop(&mut self, i: usize) -> Option<Queued> {
        self.segs.pop(i)
    }
}

/// L's end of the segment rings (test only: [`Shared::split_ends`]).
#[cfg(test)]
pub(crate) struct PushEnd<'a, const M: usize, const Q: usize> {
    segs: spsc::Producers<'a, Queued, Q, M>,
    mw: &'a MotionWords<M>,
}

#[cfg(test)]
impl<const M: usize, const Q: usize> PushEnd<'_, M, Q> {
    /// `LinkCore::enqueue`'s order: sync the epoch (`None`: mid-stop),
    /// push, fence, recheck. `Some(true)`: acknowledged.
    pub(crate) fn enqueue(&mut self, i: usize, mut q: Queued) -> Option<bool> {
        let e = self.mw.epoch(i);
        self.mw.stop_position(i, e)?;
        q.epoch = e;
        if self.segs.push(i, q).is_err() {
            return Some(false);
        }
        fence(Ordering::SeqCst);
        Some(self.mw.epoch(i) == e)
    }
}

/// The constants are the derived `Default`s (K-615: the constructors use
/// them so that the cores are built in place).
#[cfg(test)]
#[test]
fn stop_seen_zero_and_eddy_probe_snap_empty_are_the_defaults() {
    extern crate std;
    assert_eq!(
        std::format!("{:?}", StopSeen::ZERO),
        std::format!("{:?}", StopSeen::default())
    );
    assert_eq!(EddyProbeSnap::EMPTY, EddyProbeSnap::default());
}
