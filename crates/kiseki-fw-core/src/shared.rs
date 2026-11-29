// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cross-context mechanisms between the three cores
//! (`docs/firmware-contexts-proposal.md` section 3): single-writer atomic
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
use crate::probe::MAX_PROBES;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering, fence};
use kiseki_fw_support::spsc::{self, Consumers, Observers, RingSet};
use kiseki_proto::{Fault, ProbeReading, ProbeSample, Tick};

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

/// Writer token of the motion context. Carries [`Shared`]'s step-2
/// "something was announced" flag, which every news bump sets.
#[derive(Clone, Copy)]
pub(crate) struct MW<'a>(&'a AtomicBool);
/// Writer token of the housekeeping context.
#[derive(Clone, Copy)]
pub(crate) struct HW<'a>(&'a AtomicBool);
/// Writer token of the link context.
#[derive(Clone, Copy)]
pub(crate) struct LW<'a>(&'a AtomicBool);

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
///
/// Also sets `announced` ([`Shared::unsettled`]): the step-2 wrapper's
/// one-load "nothing new anywhere" check.
#[inline]
fn bump_news(a: &AtomicU32, announced: &AtomicBool) {
    announced.store(true, Ordering::Relaxed);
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

/// What the motion core needs of a probe (written by L).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ProbeSnap {
    /// Configured (`ProbeConfig::stale_ticks`), `None` = not sampling.
    pub stale_ticks: Option<u32>,
    /// Latest sample (tick already offset).
    pub latest: Option<ProbeSample>,
    /// Samples since configuration (wrapping).
    pub seq: u32,
}

impl ProbeSnap {
    fn encode(&self) -> [u32; 6] {
        let (kind, val, tick) = match self.latest {
            None => (0, 0, 0),
            Some(s) => {
                let (k, v) = match s.reading {
                    ProbeReading::Data(v) => (1, v),
                    ProbeReading::Status(v) => (2, u32::from(v)),
                    ProbeReading::Bus => (3, 0),
                    ProbeReading::Far(v) => (4, u32::from(v)),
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
            1 => Some(ProbeReading::Data(val)),
            2 => Some(ProbeReading::Status(val as u16)),
            3 => Some(ProbeReading::Bus),
            4 => Some(ProbeReading::Far(val as u16)),
            _ => None,
        };
        Self {
            stale_ticks: (cfg != 0).then_some(stale),
            latest: reading.map(|reading| ProbeSample { tick, reading }),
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
    /// Probes watched by an unfired probe trigger.
    armed_probes: AtomicU8,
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
}

impl<const M: usize> MotionWords<M> {
    fn new() -> Self {
        Self {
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
            armed_probes: AtomicU8::new(0),
            latched: AtomicBool::new(false),
            locked_out: AtomicBool::new(false),
            kicks: AtomicU32::new(0),
            news: AtomicU32::new(0),
            fault_pushes: AtomicU32::new(0),
            lockout_at: AtomicU32::new(0),
            stop: StopWord::new(),
            tx_dropped: AtomicU32::new(0),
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
    pub(crate) fn armed_probes(&self) -> u8 {
        self.armed_probes.load(Ordering::Acquire)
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
    // ---- setters (M only)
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
    pub(crate) fn kick_credit(&self, t: MW<'_>, i: usize) {
        if let Some(m) = self.m(i) {
            let k = m.credit_kick.load(Ordering::Relaxed);
            m.credit_kick.store(k.wrapping_add(1), Ordering::Release);
            let n = self.kicks.load(Ordering::Relaxed);
            self.kicks.store(n.wrapping_add(1), Ordering::Release);
            bump_news(&self.news, t.0);
        }
    }
    /// M's "anything new" word (see `news`).
    #[inline]
    pub(crate) fn news(&self) -> u32 {
        self.news.load(Ordering::Relaxed)
    }
    /// M pushed a fault record (after the push).
    fn fault_pushed(&self, t: MW<'_>) {
        bump_news(&self.news, t.0);
    }
    pub(crate) fn set_groups(&self, _: MW<'_>, groups: u32, inputs: u32, probes: u8) {
        self.groups.store(groups, Ordering::Release);
        self.armed_inputs.store(inputs, Ordering::Release);
        self.armed_probes.store(probes, Ordering::Release);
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
    pub(crate) fn stop_req(&self, t: MW<'_>, actions: &[u32]) {
        self.stop.bump(actions);
        bump_news(&self.news, t.0);
    }
    pub(crate) fn count_dropped(&self, _: MW<'_>) {
        let v = self.tx_dropped.load(Ordering::Relaxed);
        self.tx_dropped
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
    fn new() -> Self {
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
    pub(crate) fn stop_req(&self, t: HW<'_>, actions: &[u32]) {
        self.stop.bump(actions);
        bump_news(&self.news, t.0);
    }
    /// H pushed a fault record or a message for L (after the push).
    fn published(&self, t: HW<'_>) {
        bump_news(&self.news, t.0);
    }
    pub(crate) fn count_dropped(&self, _: HW<'_>) {
        let v = self.tx_dropped.load(Ordering::Relaxed);
        self.tx_dropped
            .store(v.saturating_add(1), Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- L words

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
    /// Credit for a whole segment: `tests_schedule`).
    ack_free: [AtomicU16; M],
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
    /// A socket-line driver job is taken (tick-timed work is refused).
    socket_taken: AtomicBool,
    /// Per motor bit (< 8): a register bus and not configured.
    gated: AtomicU8,
    probes: [SeqCell<6>; MAX_PROBES],
    /// Wrapping counts bumped after every L write M's (`news_m`: stop
    /// requests, segment pushes, motion commands) and H's (`news_h`: stop
    /// requests, host heard, acknowledgements, lost Credits, house
    /// commands) intake reads: each core's nothing-new check is one load.
    news_m: AtomicU32,
    news_h: AtomicU32,
    pub(crate) stop: StopWord,
}

impl<const M: usize> LinkWords<M> {
    fn new(q: u16) -> Self {
        Self {
            latched: AtomicBool::new(false),
            heard: AtomicU32::new(0),
            heard_tick: AtomicU32::new(0),
            host_seen: AtomicBool::new(false),
            ack_free: core::array::from_fn(|_| AtomicU16::new(q)),
            credit_lost: [const { AtomicU32::new(0) }; M],
            lost: AtomicU32::new(0),
            credit_done: [const { AtomicU32::new(0) }; M],
            covered_kick: [const { AtomicU32::new(0) }; M],
            pushes: AtomicU32::new(0),
            inputs_configured: AtomicU32::new(0),
            socket_taken: AtomicBool::new(false),
            gated: AtomicU8::new(0),
            probes: [const { SeqCell::new() }; MAX_PROBES],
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
    /// Free slots last reported to the host for motor `i`.
    pub(crate) fn reported_free(&self, i: usize) -> u16 {
        self.ack_free
            .get(i)
            .map_or(0, |a| a.load(Ordering::Relaxed))
    }
    pub(crate) fn lost(&self) -> u32 {
        self.lost.load(Ordering::Acquire)
    }
    pub(crate) fn credit_lost(&self, i: usize) -> u32 {
        self.credit_lost
            .get(i)
            .map_or(0, |a| a.load(Ordering::Acquire))
    }
    pub(crate) fn lose_credit(&self, t: LW<'_>, i: usize) {
        if let Some(c) = self.credit_lost.get(i) {
            let n = c.load(Ordering::Relaxed);
            c.store(n.wrapping_add(1), Ordering::Release);
            let n = self.lost.load(Ordering::Relaxed);
            self.lost.store(n.wrapping_add(1), Ordering::Release);
            self.credit_done_bump(i);
            bump_news(&self.news_h, t.0);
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
    pub(crate) fn credit_sent(&self, t: LW<'_>, i: usize, free: u16, kick: u32) {
        self.publish_ack(t, i, free);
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
    pub(crate) fn socket_taken(&self) -> bool {
        self.socket_taken.load(Ordering::Acquire)
    }
    pub(crate) fn gated(&self) -> u8 {
        self.gated.load(Ordering::Acquire)
    }
    /// Probe `p` as last written, `None` on a collision with the writer.
    pub(crate) fn probe(&self, p: usize) -> Option<ProbeSnap> {
        self.probes.get(p)?.read().map(ProbeSnap::decode)
    }
    pub(crate) fn set_latched(&self, _: LW<'_>, v: bool) {
        self.latched.store(v, Ordering::Release);
    }
    pub(crate) fn heard_now(&self, t: LW<'_>, tick: Tick) {
        self.heard_tick.store(tick, Ordering::Relaxed);
        let c = self.heard.load(Ordering::Relaxed);
        self.heard.store(c.wrapping_add(1), Ordering::Release);
        if !self.host_seen.load(Ordering::Relaxed) {
            self.host_seen.store(true, Ordering::Release);
        }
        bump_news(&self.news_h, t.0);
    }
    pub(crate) fn publish_ack(&self, _: LW<'_>, i: usize, free: u16) {
        if let Some(f) = self.ack_free.get(i) {
            f.store(free, Ordering::Relaxed);
        }
    }
    fn pushed(&self, t: LW<'_>) {
        let c = self.pushes.load(Ordering::Relaxed);
        self.pushes.store(c.wrapping_add(1), Ordering::Release);
        bump_news(&self.news_m, t.0);
    }
    pub(crate) fn set_inputs_configured(&self, _: LW<'_>, v: u32) {
        self.inputs_configured.store(v, Ordering::Release);
    }
    pub(crate) fn set_socket_taken(&self, _: LW<'_>, v: bool) {
        self.socket_taken.store(v, Ordering::Release);
    }
    pub(crate) fn set_gated(&self, _: LW<'_>, v: u8) {
        self.gated.store(v, Ordering::Release);
    }
    pub(crate) fn set_probe(&self, _: LW<'_>, p: usize, s: &ProbeSnap) {
        if let Some(c) = self.probes.get(p) {
            c.write(s.encode());
        }
    }
    pub(crate) fn stop_req(&self, t: LW<'_>, actions: &[u32]) {
        self.stop.bump(actions);
        bump_news(&self.news_m, t.0);
        bump_news(&self.news_h, t.0);
    }
    /// L pushed a motion command (after the push).
    fn notify_m(&self, t: LW<'_>) {
        bump_news(&self.news_m, t.0);
    }
    /// L pushed a house command (after the push).
    fn notify_h(&self, t: LW<'_>) {
        bump_news(&self.news_h, t.0);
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

/// Every cross-context mechanism of one device. On a chip it can live in a
/// `static` (split once at boot); in step 2 the [`crate::Device`] owns it
/// and splits it at every entry (the split is a few references).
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
    /// Step 2: some core announced news (any `bump_news`) since the last
    /// settle (`Device` clears it). Every news bump sets it through the
    /// writer token, so `Device` settles before trusting its "nothing
    /// new" shortcuts without any entry point having to remember to
    /// settle, and a port built only to read (a thread-mode poll) costs
    /// the motion interrupt nothing. Not a step-3 mechanism: there each
    /// context checks its own news words.
    announced: AtomicBool,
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
    pub fn new() -> Self {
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
            lw: LinkWords::new(Q as u16),
            announced: AtomicBool::new(false),
        }
    }

    /// Some core announced news since [`Shared::mark_settled`] (one
    /// byte load).
    #[inline(always)]
    pub(crate) fn unsettled(&self) -> bool {
        self.announced.load(Ordering::Relaxed)
    }
    /// Every core took in what the others announced.
    #[inline(always)]
    pub(crate) fn mark_settled(&mut self) {
        self.announced.store(false, Ordering::Relaxed);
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
    /// its context (`docs/firmware-contexts-proposal.md` section 12).
    #[cfg(test)]
    pub(crate) fn split_ends(&mut self) -> (StopEnd<'_, M, Q>, PushEnd<'_, M, Q>) {
        let (prod, cons) = self.segs.split();
        (
            StopEnd {
                segs: cons,
                mw: &self.mw,
                announced: &self.announced,
            },
            PushEnd {
                segs: prod,
                mw: &self.mw,
            },
        )
    }

    /// Tests: probe `p`'s cell.
    #[cfg(test)]
    pub(crate) fn probe_cell_for_test(&self, p: usize) -> &SeqCell<6> {
        &self.lw.probes[p]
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

    /// M's port.
    #[inline(always)]
    pub fn motion(&mut self) -> MotionPort<'_, M, Q> {
        MotionPort { sh: self }
    }

    /// H's port.
    #[inline(always)]
    pub fn house(&mut self) -> HousePort<'_, M, Q> {
        HousePort { sh: self }
    }

    /// L's port.
    #[inline(always)]
    pub fn link(&mut self) -> LinkPort<'_, M, Q> {
        LinkPort { sh: self }
    }

    /// The published words (reads only), for the cores' nothing-new
    /// checks before a port is built.
    #[inline(always)]
    pub(crate) fn words(&self) -> (&MotionWords<M>, &HouseWords<M>, &LinkWords<M>) {
        (&self.mw, &self.hw, &self.lw)
    }

    /// The topic sequence counter (M and L).
    #[inline(always)]
    pub(crate) fn topic_seq(&self) -> &TopicSeq {
        &self.topic
    }

    /// M or H pushed a fault record L has not taken yet.
    #[inline(always)]
    pub(crate) fn faults_pending(&self) -> bool {
        !self.mfault.is_empty_hint() || !self.hfault.is_empty_hint()
    }

    /// H handed L something it has not sent yet.
    #[inline(always)]
    pub(crate) fn house_msgs_pending(&self) -> bool {
        !self.hmsg.is_empty_hint()
    }
}

// A port is one context's view: it holds the whole `Shared` exclusively
// (step 2: one context runs at a time) and hands out only that context's
// ring ends and the published words, built on demand (a few address
// computations, nothing on the nothing-new path). With one port alive at a
// time, every ring has at most one producer and one consumer. Step 3 (true
// concurrency) cannot keep this: two contexts cannot both hold
// `&mut Shared`. It splits `Shared` once at start-up (on the `'static`
// instance) into ports that hold their ring ends and `&` words, as
// `Shared::split_ends` does for the segment rings (test
// `ctx_two_threads_never_acknowledge_a_dropped_segment`), and moves each
// port into its context.

/// The motion core's port.
pub struct MotionPort<'a, const M: usize, const Q: usize> {
    sh: &'a mut Shared<M, Q>,
}

impl<const M: usize, const Q: usize> MotionPort<'_, M, Q> {
    /// This context's writer token.
    #[inline(always)]
    pub(crate) fn tok(&self) -> MW<'_> {
        MW(&self.sh.announced)
    }
    #[inline(always)]
    pub(crate) fn segs(&mut self) -> Consumers<'_, Queued, Q, M> {
        self.sh.segs.split().1
    }
    /// Segments in motor `i`'s ring (read-only).
    #[inline(always)]
    pub(crate) fn seg_len(&self, i: usize) -> usize {
        self.sh.segs.len(i)
    }
    #[inline(always)]
    pub(crate) fn cmds(&mut self) -> spsc::Consumer<'_, MotionCmd, MOTION_CMDS> {
        self.sh.mcmd.split().1
    }
    /// Queue a fault record for L and announce it (one place: a push
    /// can never miss its news bump). A full ring is counted.
    #[inline(always)]
    pub(crate) fn push_fault(&mut self, f: Fault) {
        if self.sh.mfault.split().0.push(f).is_err() {
            self.sh.mw.unmark_failed_push(self.tok());
            self.sh.mw.count_dropped(self.tok());
        } else {
            self.sh.mw.count_fault_push(self.tok());
        }
        self.sh.mw.fault_pushed(self.tok());
    }
    #[inline(always)]
    pub(crate) fn mw(&self) -> &MotionWords<M> {
        &self.sh.mw
    }
    #[inline(always)]
    pub(crate) fn topic(&self) -> &TopicSeq {
        &self.sh.topic
    }
    #[inline(always)]
    pub(crate) fn hw(&self) -> &HouseWords<M> {
        &self.sh.hw
    }
    #[inline(always)]
    pub(crate) fn lw(&self) -> &LinkWords<M> {
        &self.sh.lw
    }
}

/// The housekeeping core's port.
pub struct HousePort<'a, const M: usize, const Q: usize> {
    sh: &'a mut Shared<M, Q>,
}

impl<const M: usize, const Q: usize> HousePort<'_, M, Q> {
    /// This context's writer token.
    #[inline(always)]
    pub(crate) fn tok(&self) -> HW<'_> {
        HW(&self.sh.announced)
    }
    #[inline(always)]
    pub(crate) fn segs(&self) -> Observers<'_, Queued, Q, M> {
        self.sh.segs.observer()
    }
    #[inline(always)]
    pub(crate) fn cmds(&mut self) -> spsc::Consumer<'_, HouseCmd, HOUSE_CMDS> {
        self.sh.hcmd.split().1
    }
    /// Queue a fault record for L and announce it (a full ring is
    /// counted).
    #[inline(always)]
    pub(crate) fn push_fault(&mut self, f: Fault) {
        if self.sh.hfault.split().0.push(f).is_err() {
            self.sh.hw.count_dropped(self.tok());
        }
        self.sh.hw.published(self.tok());
    }
    /// Hand a message to L and announce it; `false` (and counted) when
    /// the ring is full.
    #[inline(always)]
    pub(crate) fn hand(&mut self, m: HouseMsg) -> bool {
        let ok = self.sh.hmsg.split().0.push(m).is_ok();
        if ok {
            self.sh.hw.published(self.tok());
        } else {
            self.sh.hw.count_dropped(self.tok());
        }
        ok
    }
    #[inline(always)]
    pub(crate) fn mw(&self) -> &MotionWords<M> {
        &self.sh.mw
    }

    #[inline(always)]
    pub(crate) fn hw(&self) -> &HouseWords<M> {
        &self.sh.hw
    }
    #[inline(always)]
    pub(crate) fn lw(&self) -> &LinkWords<M> {
        &self.sh.lw
    }
}

/// The link core's port.
pub struct LinkPort<'a, const M: usize, const Q: usize> {
    sh: &'a mut Shared<M, Q>,
}

impl<const M: usize, const Q: usize> LinkPort<'_, M, Q> {
    /// This context's writer token.
    #[inline(always)]
    pub(crate) fn tok(&self) -> LW<'_> {
        LW(&self.sh.announced)
    }
    /// Push a segment for M and announce it; `false` when the ring is
    /// full.
    #[inline(always)]
    pub(crate) fn push_seg(&mut self, i: usize, q: Queued) -> bool {
        let ok = self.sh.segs.split().0.push(i, q).is_ok();
        if ok {
            self.sh.lw.pushed(self.tok());
        }
        ok
    }
    /// Segments in motor `i`'s ring (read-only).
    #[inline(always)]
    pub(crate) fn seg_len(&self, i: usize) -> usize {
        self.sh.segs.len(i)
    }
    /// Queue a command for M and announce it; `false` when full.
    #[inline(always)]
    pub(crate) fn send_m(&mut self, c: MotionCmd) -> bool {
        let ok = self.sh.mcmd.split().0.push(c).is_ok();
        if ok {
            self.sh.lw.notify_m(self.tok());
        }
        ok
    }
    /// Queue a command for H and announce it; `false` when full.
    #[inline(always)]
    pub(crate) fn send_h(&mut self, c: HouseCmd) -> bool {
        let ok = self.sh.hcmd.split().0.push(c).is_ok();
        if ok {
            self.sh.lw.notify_h(self.tok());
        }
        ok
    }
    #[inline(always)]
    pub(crate) fn mfault(&mut self) -> spsc::Consumer<'_, Fault, FAULT_RING> {
        self.sh.mfault.split().1
    }
    #[inline(always)]
    pub(crate) fn hfault(&mut self) -> spsc::Consumer<'_, Fault, FAULT_RING> {
        self.sh.hfault.split().1
    }
    #[inline(always)]
    pub(crate) fn hmsg(&mut self) -> spsc::Consumer<'_, HouseMsg, HOUSE_MSGS> {
        self.sh.hmsg.split().1
    }
    #[inline(always)]
    pub(crate) fn mw(&self) -> &MotionWords<M> {
        &self.sh.mw
    }
    #[inline(always)]
    pub(crate) fn topic(&self) -> &TopicSeq {
        &self.sh.topic
    }
    #[inline(always)]
    pub(crate) fn hw(&self) -> &HouseWords<M> {
        &self.sh.hw
    }
    #[inline(always)]
    pub(crate) fn lw(&self) -> &LinkWords<M> {
        &self.sh.lw
    }
}

/// M's end of the segment rings (test only: [`Shared::split_ends`]).
#[cfg(test)]
pub(crate) struct StopEnd<'a, const M: usize, const Q: usize> {
    segs: Consumers<'a, Queued, Q, M>,
    mw: &'a MotionWords<M>,
    announced: &'a AtomicBool,
}

#[cfg(test)]
impl<const M: usize, const Q: usize> StopEnd<'_, M, Q> {
    /// `MotionCore::stop_motor`'s order: publish, fence, discard.
    pub(crate) fn stop(&mut self, i: usize) -> u32 {
        self.mw.publish_stop(MW(self.announced), i, 0);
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
