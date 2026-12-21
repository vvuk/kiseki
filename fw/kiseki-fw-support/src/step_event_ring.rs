// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise-ring step output (K-736):
//! the step events of every motor merged in the motion tick into one
//! time-ordered ring of ready-to-write BSRR words, played by a minimal
//! compare interrupt.
//!
//! The evaluator's sample stays the truth, as for [`crate::step_interval`]:
//! the count of steps of a sample is its whole-step delta; this module only
//! decides when each step goes. Each sample with steps becomes one
//! [`Entry`] ([`Filler::entry`]: the chord, the incremental reciprocal),
//! staged per motor ([`Merger::stage`], at most [`STAGE`] per motor and
//! tick: fw-core's catch-up hands over up to two samples per motor, each
//! with its own window). At the end of the motion tick
//! ([`Merger::tick_end`]) the staged entries of every motor are merged in
//! time order into [`RingEvent`]s pushed into the [`EventRing`]:
//!
//! * a **STEP event** is one write of each STEP port's BSRR: every motor
//!   whose next step is due within the tick's group window of the event
//!   and whose own earliest allowed time (least period, DIR setup) has
//!   come; one motor's steps are always separate events. The event holds
//!   one set word per STEP port (`W` ports,
//!   `docs/proposals/h7-precise-ring-proposal.md` section 3: the G0 is
//!   `W = 1`, the Sovol Zero's H750 `W = 3`); a motor contributes its STEP bit (and any analyser mirror
//!   bits) to its ports' words ([`Merger::with_ports`]), and the player
//!   writes every non-zero set word in port order, the high time, every
//!   reset word ([`RingPlayer`]);
//! * a **DIR event** is one write of a DIR port's BSRR, its own action:
//!   due `dir_setup` before the motor's first step of the new direction,
//!   and not before its last step's falling edge plus `dir_hold`.
//!
//! **Ring order is an invariant**: the player arms its compare from the
//! ring's head only, so `due` never decreases along the ring, across
//! ticks too. The merger keeps the last pushed `due` and clamps every
//! event to it ([`MergeStats::clamped`]); a step spilling past its window
//! end, a DIR action before a window start, a motor lagging behind (a
//! catch-up sample) are all ordered that way.
//!
//! The player ([`RingPlayer::service`], the compare interrupt's body
//! against [`StepIo`]) pops events in order and writes them: no per-motor
//! state, no scheduling. Every write waits for its `due` (the compare is
//! armed [`RingTiming::lead`] before it, so the wait covers the entry
//! latency and every step is written at its time plus the same few
//! cycles, whether reached by a compare entry or inside a run). A player
//! held off (a PRIMASK section) catches up without compressing any gap
//! below the least period: an event goes no earlier than the previous
//! write plus `min(planned gap, min_period)`. Since `high + low`,
//! `high + dir_hold` and `dir_setup` are at most `min_period`
//! ([`RingTiming::valid`]), every per-motor rule the merger planned still
//! holds on the pins (the sum of compressed gaps between two actions of
//! one motor is at least the smaller of their planned distance and
//! `min_period`).
//!
//! **Coarsening.** The tick's group window is chosen once per tick from
//! the staged step total: the base window ([`RingTiming::group`]) when the
//! total is within the event budget (per window: a catch-up tick stages
//! two windows' samples), else `T / budget`. Different motors'
//! steps then share events, so events per tick stay about the budget
//! whatever the motor count. One motor's steps are never merged, so the
//! per-motor limit ([`RingLimits::steps_per_tick`], at most the budget)
//! is still a hard limit: above it a sample still plays in full and the
//! board raises `Late`, as with the other outputs. A one-motor board gains
//! nothing from coarsening. As built, with the ESTIMATED costs of
//! [`G0_RING_COST`] the tick budget, not the event budget, sets the
//! advertised limit for every motor count ([`g0_ring`]: `m L` stays below
//! the event budget), so coarsening acts only in a tick already above
//! the limit (the one that raises `Late`). Whether it earns its keep is
//! decided from the costs hwtests 390 and 391 measure (K-739, K-740).
//!
//! **Arming.** The player stores the ring's armed word at the end of every
//! run (0, idle: it found the ring empty and left the compare disarmed). After a
//! tick's pushes the board calls [`EventRing::arm_idle`] with the player
//! held off (G0: a short PRIMASK section): when idle, it arms the compare
//! for the head event. A player armed for a later event never misses an
//! earlier one: by the order invariant, new events are due no earlier
//! than the head it armed for.
//!
//! **Sharing.** The ring's slots are load/store atomics (2 + `W` words
//! per event), the head written only by the consumer (the player, or
//! [`RingPlayer::drop_all`] with the player held off), the tail only by
//! the producer (the merger): no `unsafe`, correct on the Cortex-M0+
//! (Release on the publishing index store, Acquire on the other side's).

use core::sync::atomic::{AtomicU32, Ordering};

use crate::step_interval::{
    Chord, Entry, Filler, LATE_EDGES_NS, MAX_MOTORS, MotorBits, Outcome, PlayStats, PlayTiming,
    STATS_FULL, STATS_LEAN, SharedPlayStats, StepIo, later, note_late,
};

/// Ring capacity of the G0 build (events, a power of two): 3 KiB. Two
/// to three motion ticks of events are in the ring at the evaluation lead
/// ([`crate::step_interval::LEAD_TICKS`]), so the event budget
/// ([`RingLimits::event_budget`]) leaves it at most about a third full.
pub const RING_EVENTS: usize = 256;
/// Entries staged per motor and motion tick: fw-core hands over up to its
/// catch-up count (two) samples per motor per tick. A further one counts
/// as lost ([`MergeStats::lost`]; the board latches `InternalError`).
pub const STAGE: usize = 2;
/// [`RingEvent::port`] of a STEP event.
pub const STEP_EVENT: u8 = 0xFF;
/// Most STEP ports a precise-ring image writes (the Manta M8P V2.0's
/// five; `docs/proposals/h7-precise-ring-proposal.md` section 3).
pub const MAX_STEP_PORTS: usize = 5;

/// One ring entry: BSRR writes due at a device tick. `W`: the STEP ports
/// of the build (1 on the G0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingEvent<const W: usize = 1> {
    /// Device tick of the write.
    pub due: u32,
    /// BSRR words. A STEP event: the set word of each STEP port (0: no
    /// motor of that port steps; the reset word is its halves swapped).
    /// A DIR event: `words[0]` is the DIR word for port `port`, the rest
    /// unused.
    pub words: [u32; W],
    /// [`STEP_EVENT`], or the DIR port index.
    pub port: u8,
    /// Motor steps in a STEP event (0 for DIR).
    pub steps: u8,
}

impl<const W: usize> Default for RingEvent<W> {
    fn default() -> Self {
        Self {
            due: 0,
            words: [0; W],
            port: 0,
            steps: 0,
        }
    }
}

impl<const W: usize> RingEvent<W> {
    /// A STEP event.
    pub const fn is_step(&self) -> bool {
        self.port == STEP_EVENT
    }
    const fn meta(&self) -> u32 {
        self.port as u32 | (self.steps as u32) << 8
    }
}

// ------------------------------------------------------------ ring

/// The ring span [`RingPlayer::drop_all`] dropped (free-running
/// indices), for [`EventRing::steps_in`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub struct Dropped {
    from: u32,
    to: u32,
}

/// One event's words: due, the `W` BSRR words, meta (bits 0..7 the port
/// field, 8..15 the steps). `W = 1` is the G0's three-word slot.
#[repr(C)]
struct Slot<const W: usize> {
    due: AtomicU32,
    words: [AtomicU32; W],
    meta: AtomicU32,
}

impl<const W: usize> Slot<W> {
    const fn new() -> Self {
        Self {
            due: AtomicU32::new(0),
            words: [const { AtomicU32::new(0) }; W],
            meta: AtomicU32::new(0),
        }
    }
}

/// The single-producer single-consumer event ring: `N` events (a power of
/// two, at most 2^16), free-running indices, 2 + `W` atomic words per
/// event (`W` STEP ports, 1..=[`MAX_STEP_PORTS`]; no `unsafe`).
#[repr(C)]
pub struct EventRing<const N: usize, const W: usize = 1> {
    /// Events taken (consumer only), free running.
    head: AtomicU32,
    /// Events pushed (producer only), free running.
    tail: AtomicU32,
    /// 0 (idle): the player found the ring empty and armed nothing; 1:
    /// armed or running (written by the player at the end of each run,
    /// and by [`EventRing::arm_idle`] and [`RingPlayer::drop_all`] with the
    /// player held off). Idle is 0 so that a `static` ring is all zero
    /// (`.bss`, no 3 KiB load image in flash).
    armed: AtomicU32,
    slots: [Slot<W>; N],
}

impl<const N: usize, const W: usize> Default for EventRing<N, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, const W: usize> EventRing<N, W> {
    const MASK: u32 = (N as u32).wrapping_sub(1);

    /// Empty, the player idle (const: a `static`).
    pub const fn new() -> Self {
        const { assert!(N.is_power_of_two() && N <= 1 << 16) };
        const { assert!(W >= 1 && W <= MAX_STEP_PORTS) };
        Self {
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            armed: AtomicU32::new(0),
            slots: [const { Slot::new() }; N],
        }
    }

    /// Events in the ring, as seen now.
    pub fn len(&self) -> u32 {
        let h = self.head.load(Ordering::Acquire);
        self.tail.load(Ordering::Acquire).wrapping_sub(h)
    }

    /// No events.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The player is idle (nothing armed).
    pub fn is_idle(&self) -> bool {
        self.armed.load(Ordering::Relaxed) == 0
    }

    #[inline(always)]
    fn slot(&self, i: u32) -> Option<&Slot<W>> {
        self.slots.get((i & Self::MASK) as usize)
    }

    #[inline(always)]
    fn read(&self, i: u32) -> RingEvent<W> {
        let Some(s) = self.slot(i) else {
            return RingEvent::default();
        };
        let m = s.meta.load(Ordering::Relaxed);
        let mut words = [0u32; W];
        for (w, a) in words.iter_mut().zip(&s.words) {
            *w = a.load(Ordering::Relaxed);
        }
        RingEvent {
            due: s.due.load(Ordering::Relaxed),
            words,
            port: m as u8,
            steps: (m >> 8) as u8,
        }
    }

    /// Producer: append `e`; `false` when full (nothing written).
    #[inline(always)]
    pub fn push(&self, e: &RingEvent<W>) -> bool {
        let t = self.tail.load(Ordering::Relaxed);
        // Acquire: the consumer's reads of the slot it freed happen before
        // our writes to it.
        if t.wrapping_sub(self.head.load(Ordering::Acquire)) >= N as u32 {
            return false;
        }
        if let Some(s) = self.slot(t) {
            s.due.store(e.due, Ordering::Relaxed);
            for (a, w) in s.words.iter().zip(&e.words) {
                a.store(*w, Ordering::Relaxed);
            }
            s.meta.store(e.meta(), Ordering::Relaxed);
        }
        self.tail.store(t.wrapping_add(1), Ordering::Release);
        true
    }

    /// Consumer: the oldest event, not taken.
    #[inline(always)]
    pub fn peek(&self) -> Option<RingEvent<W>> {
        let h = self.head.load(Ordering::Relaxed);
        // Acquire: the producer's slot writes happen before our reads.
        if self.tail.load(Ordering::Acquire) == h {
            return None;
        }
        Some(self.read(h))
    }

    /// Consumer: take the oldest event (after [`EventRing::peek`] found
    /// it).
    #[inline(always)]
    pub fn pop(&self) {
        let h = self.head.load(Ordering::Relaxed);
        if self.tail.load(Ordering::Relaxed) != h {
            // Release: our slot reads happen before the producer reuses it.
            self.head.store(h.wrapping_add(1), Ordering::Release);
        }
    }

    /// The head event's due tick (the producer may read published slots:
    /// the consumer never writes them).
    pub fn head_due(&self) -> Option<u32> {
        let h = self.head.load(Ordering::Acquire);
        if self.tail.load(Ordering::Relaxed) == h {
            return None;
        }
        Some(self.read(h).due)
    }

    /// The steps of the events [`RingPlayer::drop_all`] dropped: one pass
    /// over at most `N` slots, outside any masked section. Exact only
    /// while the producer has pushed nothing since the drop (the board
    /// counts in the motion tick's own context, where the merger runs).
    pub fn steps_in(&self, d: Dropped) -> u32 {
        let mut n = 0u32;
        let mut i = d.from;
        let len = d.to.wrapping_sub(d.from).min(N as u32);
        for _ in 0..len {
            n = n.wrapping_add(u32::from(self.read(i).steps));
            i = i.wrapping_add(1);
        }
        n
    }

    #[inline(always)]
    fn set_idle(&self, idle: bool) {
        self.armed.store(u32::from(!idle), Ordering::Relaxed);
    }

    /// After a tick's pushes: when the player is idle, arm the compare
    /// `lead` before the head event (an instant already past pends the
    /// interrupt). A few loads and the compare write.
    ///
    /// **The player must not run during this call** (G0: inside a PRIMASK
    /// section): the armed word and the compare have one writer at a time.
    #[inline(always)]
    pub fn arm_idle<IO: StepIo>(&self, io: &mut IO, lead: u32) {
        if !self.is_idle() {
            return;
        }
        let Some(due) = self.head_due() else {
            return;
        };
        let at = due.wrapping_sub(lead);
        io.arm(at);
        self.set_idle(false);
        if (at.wrapping_sub(io.now()) as i32) <= 0 {
            io.pend();
        }
    }
}

// ------------------------------------------------------------ timing

/// Pulse, DIR and spacing rules and the player's arming, in device ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingTiming {
    /// STEP active, timed from a counter read after the set write.
    pub high: u32,
    /// STEP inactive after a falling edge before the next set write (the
    /// merger spaces STEP events `high + low` apart).
    pub low: u32,
    /// DIR written at least this long before the motor's next step.
    pub dir_setup: u32,
    /// DIR written at least this long after the motor's last falling edge.
    pub dir_hold: u32,
    /// Least time between two steps of one motor; also the least gap the
    /// player keeps between two writes while catching up.
    pub min_period: u32,
    /// Base group window: a motor joins an event when its step is due at
    /// most this much after it (and its own earliest time has come).
    pub group: u32,
    /// The compare is armed this long before an event's `due`; the player
    /// then waits for `due` itself (calibration constant: about the entry
    /// latency, so the wait is short).
    pub lead: u32,
    /// An event at most this far ahead is waited for in the same run
    /// instead of armed (at least `lead`).
    pub near: u32,
    /// Most STEP writes per run; then the player returns with the next event
    /// armed no earlier than `resume` later. DIR writes are not counted: a
    /// DIR event due with a STEP event needs no gap, so a run holds up to
    /// this many STEP writes plus about one DIR write per motor between
    /// them (by reading, about 25 us at priority 0 in the worst case;
    /// hwtest 390 records the bench's `run_max`).
    pub max_events: u32,
    /// Least device ticks from a capped return to the next entry.
    pub resume: u32,
    /// Device ticks of each entry the player cannot time itself
    /// (exception entry and exit): added to [`PlayStats::busy`].
    pub overhead: u32,
    /// Device ticks per microsecond.
    pub ticks_per_us: u32,
}

impl RingTiming {
    /// At a device tick of `tick_hz`: the widths and DIR times of
    /// [`PlayTiming::for_tick`] (G0 at 8 MHz: high and low 3 ticks, DIR
    /// setup and hold 1 us, least period 2 us, group 0.5 us), the compare
    /// lead about 0.6 us (5 ticks at 8 MHz: exception entry and the code
    /// before the wait, an ESTIMATE to calibrate on the bench), spin below
    /// 2 us, runs of 4 writes, resume after 3 us.
    ///
    /// The `lead` of 5 ticks (40 cycles) is likely shorter than the path
    /// to the wait (exception entry about 16 cycles from SRAM, then
    /// `service`, `peek` with its barrier and `target`: 50-70 cycles by
    /// reading). The steps then go a near-constant 1-4 ticks late instead
    /// of at `due`: harmless (the latency stays constant), and hwtest 390
    /// (K-739) calibrates it.
    pub const fn for_tick(tick_hz: u32) -> Self {
        let p = PlayTiming::for_tick(tick_hz);
        let lead = tick_hz / 1_600_000;
        Self {
            high: p.high,
            low: p.low,
            dir_setup: p.dir_setup,
            dir_hold: p.dir_hold,
            min_period: p.min_period,
            group: p.group,
            lead: if lead == 0 { 1 } else { lead },
            near: p.near,
            max_events: p.max_pulses,
            resume: p.resume,
            overhead: p.overhead,
            ticks_per_us: p.ticks_per_us,
        }
    }

    /// The STM32H7 at a device tick of `tick_hz` (8 MHz, 50 cycles per
    /// tick at 400 MHz): [`RingTiming::for_tick`]'s rules and arming,
    /// with the H7's run cap and entry overhead instead of the M0+'s
    /// (K-765 review findings 2 and 4; refitted by hwtest 394, K-766):
    ///
    /// * `lead` stays the M0+'s 5 ticks (0.6 us), the lead hwtest 394 was
    ///   measured at: isolated steps (cold entry) were more than 0.25 us
    ///   late 0.6 % of the time, at most 1.12 us. A larger lead (1 us, 8
    ///   ticks, is the candidate) adds its difference to every isolated
    ///   entry's spin, i.e. to [`H7_RING_COST`]'s `event`, which was
    ///   fitted at 5: the two move together, only after the hwtest 394
    ///   re-run re-measures `event` at the new lead (K-766).
    /// * `max_events` [`H7_RING_MAX_EVENTS`] (8): at the measured event of
    ///   16 + 2 per port (the Zero's 22 ticks, 2.75 us) a capped run is
    ///   about 22 us at priority 0 plus its DIR writes (computed from the
    ///   measured event: no run was capped in any bench profile, run
    ///   maximum 10.1 us). The M0+'s 4 loses steps at the Zero's event
    ///   budget when the player is 25 us late at every entry (4.67 steps
    ///   per motor, `h7_late_player_keeps_up_at_the_event_budget`); 8 keeps
    ///   up to 40 us late.
    /// * `overhead` 1, kept (not measurable without a probe): exception
    ///   entry and exit, about 30 M7 cycles; a larger value would make
    ///   the overrun monitor see the tick cheaper than it is.
    pub const fn for_h7(tick_hz: u32) -> Self {
        H7_RING.timing(tick_hz)
    }

    /// The rules hold together: every rule the player's catch-up keeps is
    /// within the least period, the group below it, the arming ordered.
    pub const fn valid(&self) -> bool {
        self.high >= 1
            && self.low >= 1
            && self.high.saturating_add(self.low) <= self.min_period
            && self.high.saturating_add(self.dir_hold) <= self.min_period
            && self.dir_setup <= self.min_period
            && self.group < self.min_period
            && self.near >= self.lead
            && self.resume > self.near
            && self.max_events >= 1
    }
}

// ------------------------------------------------------------ merger

/// The merger's statistics (counters wrap; maxima since boot).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeStats {
    /// Entries staged (motor samples with steps).
    pub entries: u32,
    /// Steps pushed.
    pub steps: u32,
    /// STEP events pushed.
    pub events: u32,
    /// DIR events pushed.
    pub dirs: u32,
    /// Events moved later to keep the ring's order (after the last pushed
    /// event).
    pub clamped: u32,
    /// Motion ticks merged with a widened group window (coarsened).
    pub coarse: u32,
    /// Steps placed after their sample's window end.
    pub late_steps: u32,
    /// Events placed already due when pushed (the motion tick late).
    pub late_events: u32,
    /// Steps that could not be placed (ring full, more than [`STAGE`]
    /// samples of a motor in a tick, a sample above `i16::MAX`): the
    /// count on the pins would be wrong, the board latches
    /// `InternalError`.
    pub lost: u32,
    /// Most events (STEP and DIR) pushed in one motion tick.
    pub events_max: u32,
    /// Most events in the ring after a tick's pushes.
    pub ring_max: u32,
}

/// One motor's entry being merged: the next step's time (integer and
/// Q.16 fraction), the interval, steps left, the window end, direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Cursor {
    at: u32,
    frac: u32,
    interval: u32,
    left: u32,
    end: u32,
    dir: i8,
}

#[derive(Clone, Copy, Debug)]
struct Track {
    staged: [Entry; STAGE],
    /// Entries staged this tick, and the next to load.
    n: u8,
    next: u8,
    cur: Cursor,
    /// DIR level on the pin as planned: 0 unknown (the first entry writes
    /// it), 1 forward, -1 backward.
    pin: i8,
    /// The motor's last step (set write, planned), and its earliest next
    /// step (least period, DIR setup); valid with the flags.
    last: u32,
    has_last: bool,
    allowed: u32,
    has_allowed: bool,
    bits: MotorBits,
}

impl Track {
    #[inline(always)]
    fn load_next(&mut self) {
        while self.cur.left == 0 && self.next < self.n {
            let Some(e) = self.staged.get(usize::from(self.next)).copied() else {
                return;
            };
            self.next = self.next.wrapping_add(1);
            self.cur = Cursor {
                at: e.first,
                frac: u32::from(e.frac),
                interval: e.interval,
                left: u32::from(e.steps.unsigned_abs()),
                end: e.end,
                dir: if e.steps > 0 { 1 } else { -1 },
            };
        }
    }

    #[inline(always)]
    fn advance(&mut self) {
        let c = &mut self.cur;
        c.left = c.left.wrapping_sub(1);
        if c.left != 0 {
            let f = c.frac.wrapping_add(c.interval & 0xFFFF);
            c.at = c.at.wrapping_add(c.interval >> 16).wrapping_add(f >> 16);
            c.frac = f & 0xFFFF;
        } else {
            self.load_next();
        }
    }

    /// Steps staged or loaded and not yet pushed.
    fn pending(&self) -> u32 {
        let mut n = self.cur.left;
        let mut i = self.next;
        while i < self.n {
            if let Some(e) = self.staged.get(usize::from(i)) {
                n = n.wrapping_add(u32::from(e.steps.unsigned_abs()));
            }
            i = i.wrapping_add(1);
        }
        n
    }
}

/// The motion tick's side: stages one [`Entry`] per motor sample and, at
/// the tick's end, merges them into the [`EventRing`] of the same `W`
/// STEP ports.
#[derive(Clone, Copy, Debug)]
pub struct Merger<const M: usize, const W: usize = 1> {
    filler: Filler<M>,
    /// Per motor, its STEP set word in each STEP port's BSRR (its STEP
    /// bit in its port's word, analyser mirror bits in theirs).
    step_words: [[u32; W]; M],
    t: RingTiming,
    /// Device ticks per motion tick.
    period: u32,
    /// Event budget per tick and the widened group window above it.
    budget: u32,
    coarse_group: u32,
    tracks: [Track; M],
    /// Steps staged this tick.
    staged: u32,
    /// Last pushed event, last STEP event (valid with the flags).
    last_due: u32,
    has_due: bool,
    last_step: u32,
    has_step: bool,
    /// Statistics.
    pub stats: MergeStats,
}

/// Device ticks within which a remembered instant still counts (either
/// side of the motion tick's `now`): 2^30, 134 s at 8 MHz. Older ones are
/// forgotten at every motion tick ([`Merger::tick_end`]), so a wrapped
/// counter never makes them look ahead.
const FRESH: u32 = 1 << 30;

#[inline(always)]
const fn fresh(x: u32, now: u32) -> bool {
    (x.wrapping_sub(now) as i32).unsigned_abs() < FRESH
}

impl<const M: usize> Merger<M, 1> {
    /// One STEP port (the G0): [`Merger::with_ports`] with each motor's
    /// [`MotorBits::step`] as its word of that port.
    pub const fn new(
        bits: [MotorBits; M],
        period: u32,
        t: RingTiming,
        budget: u32,
    ) -> Option<Self> {
        let mut words = [[0u32; 1]; M];
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < M {
            words[i][0] = bits[i].step;
            i = i.wrapping_add(1);
        }
        Self::with_ports(bits, words, period, t, budget)
    }
}

impl<const M: usize, const W: usize> Merger<M, W> {
    /// For a motion tick of `period` device ticks (`1..=2^14`), the
    /// motors' DIR words (`bits`; its `step` is not read), each motor's
    /// STEP set word per STEP port (`step_words[motor][port]`, 0 where
    /// the motor has no bit), the rules, and the event budget per tick
    /// (`1..=period`; [`RingLimits::event_budget`]). `None` outside, or
    /// with `W` outside `1..=`[`MAX_STEP_PORTS`].
    pub const fn with_ports(
        bits: [MotorBits; M],
        step_words: [[u32; W]; M],
        period: u32,
        t: RingTiming,
        budget: u32,
    ) -> Option<Self> {
        if M > MAX_MOTORS || W == 0 || W > MAX_STEP_PORTS || budget == 0 || budget > period {
            return None;
        }
        let Some(filler) = Filler::new(period) else {
            return None;
        };
        let wide = match period.checked_div(budget) {
            Some(w) => w,
            None => 0,
        };
        let e0 = Entry {
            first: 0,
            interval: 0,
            end: 0,
            steps: 0,
            frac: 0,
        };
        let tr = Track {
            staged: [e0; STAGE],
            n: 0,
            next: 0,
            cur: Cursor {
                at: 0,
                frac: 0,
                interval: 0,
                left: 0,
                end: 0,
                dir: 0,
            },
            pin: 0,
            last: 0,
            has_last: false,
            allowed: 0,
            has_allowed: false,
            bits: MotorBits {
                step: 0,
                dir_port: 0,
                dir_fwd: 0,
                dir_rev: 0,
            },
        };
        let mut tracks = [tr; M];
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < M {
            tracks[i].bits = bits[i];
            i = i.wrapping_add(1);
        }
        Some(Self {
            filler,
            step_words,
            t,
            period,
            budget,
            coarse_group: if wide > t.group { wide } else { t.group },
            tracks,
            staged: 0,
            last_due: 0,
            has_due: false,
            last_step: 0,
            has_step: false,
            stats: MergeStats {
                entries: 0,
                steps: 0,
                events: 0,
                dirs: 0,
                clamped: 0,
                coarse: 0,
                late_steps: 0,
                late_events: 0,
                lost: 0,
                events_max: 0,
                ring_max: 0,
            },
        })
    }

    /// Device ticks per motion tick.
    pub const fn period(&self) -> u32 {
        self.period
    }

    /// Stage one sample's steps (`steps` non-zero, sign = direction) of
    /// `motor` on `chord`, window starting at device tick `at`: O(1), the
    /// entry only ([`Filler::entry`]).
    #[inline(always)]
    pub fn stage(&mut self, motor: usize, steps: i32, chord: Chord, at: u32) {
        if steps == 0 {
            return;
        }
        let n = steps.unsigned_abs();
        let Some(e) = self.filler.entry(motor, steps, chord, at) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return;
        };
        let Some(tr) = self.tracks.get_mut(motor) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return;
        };
        let Some(slot) = tr.staged.get_mut(usize::from(tr.n)) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return;
        };
        *slot = e;
        tr.n = tr.n.wrapping_add(1);
        let kept = u32::from(e.steps.unsigned_abs());
        // A sample beyond i16 (far above any limit) loses its excess.
        self.stats.lost = self.stats.lost.wrapping_add(n.wrapping_sub(kept));
        self.staged = self.staged.wrapping_add(kept);
        self.stats.entries = self.stats.entries.wrapping_add(1);
    }

    /// End of the motion tick at device tick `now`: merge every staged
    /// entry into `ring`. Returns `true` when it pushed an event (the
    /// board then calls [`EventRing::arm_idle`] with the player held off).
    /// Work: per event a pass over the motors; per step a few compares.
    /// Out of line: one function for the board's `tick-in-ram` list and
    /// its code bound (`fw/check-tick-code.sh`), not inlined into the tick.
    ///
    /// The board calls it on every motion tick, idle ones too: its expiry
    /// is the only thing that ages the remembered instants. Skipping idle
    /// ticks for 2^32 - 2^30 to 2^32 device ticks wraps a stale instant
    /// into the fresh window, up to 2^30 ahead, and silently delays the
    /// next move by up to that much (K-802).
    #[inline(never)]
    pub fn tick_end<const N: usize>(&mut self, ring: &EventRing<N, W>, now: u32) -> bool {
        self.expire(now);
        if self.staged == 0 {
            return false;
        }
        // The budget is per motion tick of windows: a catch-up tick stages
        // two windows' samples, which play over two ticks.
        let windows = self
            .tracks
            .iter()
            .fold(1u32, |a, tr| a.max(u32::from(tr.n)));
        // `windows` <= STAGE and `budget` <= `period` (2^14): no overflow;
        // `wrapping_mul` is one `muls` on the M0+ (`saturating_mul` calls a
        // 64-bit multiply helper).
        let group = if self.staged > self.budget.wrapping_mul(windows) {
            self.stats.coarse = self.stats.coarse.wrapping_add(1);
            self.coarse_group
        } else {
            self.t.group
        };
        for tr in &mut self.tracks {
            tr.load_next();
        }
        let mut pushed = 0u32;
        while let Some((i, key)) = self.earliest(now) {
            let ok = match self.tracks.get(i) {
                Some(tr) if tr.cur.dir != tr.pin => self.push_dir(ring, i, key, now),
                Some(_) => self.push_step(ring, key, group, now),
                None => false,
            };
            if !ok {
                // Ring full: nothing more fits this tick; every step not
                // placed is lost (the board latches InternalError).
                let mut n = 0u32;
                for tr in &mut self.tracks {
                    n = n.wrapping_add(tr.pending());
                    tr.cur.left = 0;
                    tr.next = tr.n;
                }
                self.stats.lost = self.stats.lost.wrapping_add(n);
                break;
            }
            pushed = pushed.wrapping_add(1);
        }
        for tr in &mut self.tracks {
            tr.n = 0;
            tr.next = 0;
        }
        self.staged = 0;
        self.stats.events_max = self.stats.events_max.max(pushed);
        self.stats.ring_max = self.stats.ring_max.max(ring.len());
        pushed != 0
    }

    /// Forget remembered instants too old to compare (a long idle).
    fn expire(&mut self, now: u32) {
        for tr in &mut self.tracks {
            tr.has_last &= fresh(tr.last, now);
            tr.has_allowed &= fresh(tr.allowed, now);
        }
        self.has_due &= fresh(self.last_due, now);
        self.has_step &= fresh(self.last_step, now);
    }

    /// The motor whose next action comes first, and that action's
    /// earliest time: a DIR write (setup before the step, hold after the
    /// last one) or a step (its time, not before its allowed time).
    #[inline(always)]
    fn earliest(&self, now: u32) -> Option<(usize, u32)> {
        let mut best: Option<(usize, u32)> = None;
        let mut best_d = i32::MAX;
        for (i, tr) in self.tracks.iter().enumerate() {
            if tr.cur.left == 0 {
                continue;
            }
            let key = if tr.cur.dir != tr.pin {
                let k = tr.cur.at.wrapping_sub(self.t.dir_setup);
                if tr.has_last {
                    later(
                        k,
                        tr.last
                            .wrapping_add(self.t.high)
                            .wrapping_add(self.t.dir_hold),
                    )
                } else {
                    k
                }
            } else if tr.has_allowed {
                later(tr.cur.at, tr.allowed)
            } else {
                tr.cur.at
            };
            let d = key.wrapping_sub(now) as i32;
            if d < best_d {
                best_d = d;
                best = Some((i, key));
            }
        }
        best
    }

    /// The order clamp: not before the last pushed event (counted).
    #[inline(always)]
    fn ordered(&mut self, t: u32) -> u32 {
        if self.has_due && (self.last_due.wrapping_sub(t) as i32) > 0 {
            self.stats.clamped = self.stats.clamped.wrapping_add(1);
            return self.last_due;
        }
        t
    }

    fn note_pushed(&mut self, due: u32, now: u32) {
        self.last_due = due;
        self.has_due = true;
        if (due.wrapping_sub(now) as i32) < 0 {
            self.stats.late_events = self.stats.late_events.wrapping_add(1);
        }
    }

    fn push_dir<const N: usize>(
        &mut self,
        ring: &EventRing<N, W>,
        i: usize,
        key: u32,
        now: u32,
    ) -> bool {
        let due = self.ordered(key);
        let setup = self.t.dir_setup;
        let Some(tr) = self.tracks.get_mut(i) else {
            return false;
        };
        let b = tr.bits;
        let mut words = [0u32; W];
        if let Some(w) = words.first_mut() {
            *w = if tr.cur.dir > 0 { b.dir_fwd } else { b.dir_rev };
        }
        let e = RingEvent {
            due,
            words,
            port: b.dir_port,
            steps: 0,
        };
        if !ring.push(&e) {
            return false;
        }
        tr.pin = tr.cur.dir;
        let a = due.wrapping_add(setup);
        tr.allowed = if tr.has_allowed {
            later(tr.allowed, a)
        } else {
            a
        };
        tr.has_allowed = true;
        self.stats.dirs = self.stats.dirs.wrapping_add(1);
        self.note_pushed(due, now);
        true
    }

    fn push_step<const N: usize>(
        &mut self,
        ring: &EventRing<N, W>,
        key: u32,
        group: u32,
        now: u32,
    ) -> bool {
        let mut due = self.ordered(key);
        if self.has_step {
            due = later(
                due,
                self.last_step
                    .wrapping_add(self.t.high)
                    .wrapping_add(self.t.low),
            );
        }
        // Every motor whose step is due within the group window and whose
        // own earliest time has come (it never fires before that).
        // Each joined motor's bits go into its STEP ports' words.
        let (mut words, mut n, mut mask) = ([0u32; W], 0u8, 0u32);
        for (j, (tr, sw)) in self.tracks.iter().zip(&self.step_words).enumerate() {
            if tr.cur.left == 0 || tr.cur.dir != tr.pin {
                continue;
            }
            if tr.has_allowed && (tr.allowed.wrapping_sub(due) as i32) > 0 {
                continue;
            }
            if (tr.cur.at.wrapping_sub(due) as i32) > group as i32 {
                continue;
            }
            for (w, s) in words.iter_mut().zip(sw) {
                *w |= *s;
            }
            n = n.wrapping_add(1);
            mask |= 1 << j;
        }
        if n == 0 {
            // Unreachable: the earliest motor is due by `due`.
            return false;
        }
        if !ring.push(&RingEvent {
            due,
            words,
            port: STEP_EVENT,
            steps: n,
        }) {
            return false;
        }
        let mp = self.t.min_period;
        for (j, tr) in self.tracks.iter_mut().enumerate() {
            if mask & (1 << j) == 0 {
                continue;
            }
            tr.last = due;
            tr.has_last = true;
            tr.allowed = due.wrapping_add(mp);
            tr.has_allowed = true;
            if (due.wrapping_sub(tr.cur.end) as i32) > 0 {
                self.stats.late_steps = self.stats.late_steps.wrapping_add(1);
            }
            tr.advance();
        }
        self.last_step = due;
        self.has_step = true;
        self.stats.events = self.stats.events.wrapping_add(1);
        self.stats.steps = self.stats.steps.wrapping_add(u32::from(n));
        self.note_pushed(due, now);
        true
    }

    /// Lock-out: forget the staged entries (the ring's events are dropped
    /// by [`RingPlayer::drop_all`]). Returns the steps forgotten. The DIR
    /// pins are unknown afterwards (dropped DIR events): the next entry of
    /// every motor writes DIR first.
    pub fn clear(&mut self) -> u32 {
        let mut n = 0u32;
        for tr in &mut self.tracks {
            n = n.wrapping_add(tr.pending());
            tr.cur.left = 0;
            tr.n = 0;
            tr.next = 0;
            tr.pin = 0;
        }
        self.staged = 0;
        n
    }
}

// ------------------------------------------------------------ player

/// The compare interrupt's state (owned by it): what the catch-up rule
/// and the pulse need.
///
/// Two known, harmless offsets (review notes, K-744): `last_write` of a
/// STEP event is the counter read after the set write, so a DIR write
/// the catch-up spaces from it may come `dir_hold - 1` ticks after the
/// real falling edge (7 instead of 8 ticks; TMC2209 needs 20 ns); and the
/// remembered instants never expire, so after an idle of an exact multiple
/// of 2^32 ticks (536 s) the first event may be held up by at most
/// `min_period` (2 us).
///
/// `W`: the STEP ports of the ring it plays (1 on the G0).
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct RingPlayer<const W: usize = 1> {
    /// The previous event's `due` and the counter at its write.
    prev_due: u32,
    last_write: u32,
    /// Counter after the last STEP falling edge.
    last_low: u32,
    t: RingTiming,
    /// Statistics (the level's fields, [`RingPlayer::service`]).
    pub stats: PlayStats,
    reset_seen: u32,
    late_edges: [u32; LATE_EDGES_NS.len()],
}

impl<const W: usize> RingPlayer<W> {
    /// Nothing played yet.
    pub const fn new(t: RingTiming) -> Self {
        let mut late_edges = [0u32; LATE_EDGES_NS.len()];
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < late_edges.len() {
            late_edges[i] = LATE_EDGES_NS[i].saturating_mul(t.ticks_per_us) / 1000;
            i = i.wrapping_add(1);
        }
        Self {
            prev_due: 0,
            last_write: 0,
            last_low: 0,
            t,
            stats: PlayStats {
                entries: 0,
                pulses: 0,
                steps: 0,
                late_steps: 0,
                dirs: 0,
                capped: 0,
                busy: 0,
                run_max: 0,
                late_max: 0,
                late_hist: [0; crate::step_interval::LATE_BINS],
                dropped: 0,
            },
            reset_seen: 0,
            late_edges,
        }
    }

    /// Lock-out (the caller holds the player off; it runs no further
    /// entry before this returns): drop every event not yet written, in
    /// O(1) (the head moved to the tail, the player idle: a few loads and
    /// stores, the G0's whole interrupt-masked part). The dropped events'
    /// steps are counted afterwards, outside the masked section, by
    /// [`EventRing::steps_in`] (valid until the merger pushes again).
    /// [`PlayStats::dropped`] is not kept by this player (it would be
    /// published only by a later entry, and after a lock-out none comes).
    pub fn drop_all<const N: usize>(&mut self, ring: &EventRing<N, W>) -> Dropped {
        let from = ring.head.load(Ordering::Relaxed);
        // Acquire: the producer's slot writes up to `to` happen before
        // the count's reads.
        let to = ring.tail.load(Ordering::Acquire);
        // Release: as `pop`, our reads of the freed slots happen before
        // the producer reuses them.
        ring.head.store(to, Ordering::Release);
        ring.set_idle(true);
        Dropped { from, to }
    }

    /// The handler body: write the events that are due, return with the
    /// compare armed for the next one or idle. `S`: the statistics level
    /// ([`crate::step_interval::STATS_BUSY`], [`STATS_LEAN`],
    /// [`STATS_FULL`]); the busy total is kept at every level and stored
    /// last.
    #[inline(always)]
    pub fn service<const S: u8, const N: usize, IO: StepIo>(
        &mut self,
        ring: &EventRing<N, W>,
        io: &mut IO,
        shared: &SharedPlayStats,
    ) -> Outcome {
        // An I/O of fewer STEP ports than the ring's events carry would
        // put the other ports' words on its own (K-765 review finding 1).
        const {
            assert!(
                W <= IO::STEP_PORTS,
                "the StepIo has fewer STEP ports than the ring"
            )
        };
        let entry = io.now();
        let out = self.run::<S, N, IO>(ring, io, entry);
        ring.set_idle(out == Outcome::Idle);
        if S >= STATS_LEAN {
            self.stats.entries = self.stats.entries.wrapping_add(1);
            if S >= STATS_FULL {
                let req = shared.reset_req();
                if req != self.reset_seen {
                    self.reset_seen = req;
                    self.stats.run_max = 0;
                    self.stats.late_max = 0;
                }
                shared.publish(&self.stats);
            } else {
                shared.publish_lean(&self.stats);
            }
        }
        // A short counter: extended from the entry read (a run is far
        // shorter than the short counter's period, `family_valid`).
        let run = now_in_run(io, entry)
            .wrapping_sub(entry)
            .wrapping_add(self.t.overhead);
        self.stats.busy = self.stats.busy.wrapping_add(run);
        if S >= STATS_FULL && run > self.stats.run_max {
            self.stats.run_max = run;
        }
        shared.publish_busy(self.stats.busy);
        out
    }

    /// When event `e` may be written: its `due`, not before the previous
    /// write plus the smaller of the planned gap and the least period
    /// (catch-up), a STEP not before the low time after the last falling
    /// edge. Ages are unsigned (a write long ago is old, not ahead).
    #[inline(always)]
    fn target(&self, e: &RingEvent<W>, now: u32) -> u32 {
        let mut at = e.due;
        let gap = e.due.wrapping_sub(self.prev_due).min(self.t.min_period);
        if now.wrapping_sub(self.last_write) < gap {
            at = later(at, self.last_write.wrapping_add(gap));
        }
        if e.is_step() && now.wrapping_sub(self.last_low) < self.t.low {
            at = later(at, self.last_low.wrapping_add(self.t.low));
        }
        at
    }

    /// One run: events until the next is not near, at most
    /// [`RingTiming::max_events`] writes.
    #[inline(always)]
    fn run<const S: u8, const N: usize, IO: StepIo>(
        &mut self,
        ring: &EventRing<N, W>,
        io: &mut IO,
        mut now: u32,
    ) -> Outcome {
        let mut writes = 0u32;
        loop {
            let Some(e) = ring.peek() else {
                io.disarm();
                return Outcome::Idle;
            };
            let at = self.target(&e, now);
            if (at.wrapping_sub(now) as i32) > self.t.near as i32 {
                let c = at.wrapping_sub(self.t.lead);
                io.arm(c);
                if (c.wrapping_sub(now_in_run(io, now)) as i32) > 0 {
                    return Outcome::Armed(c);
                }
                // The compare passed while arming: play on.
                io.disarm();
            }
            if e.is_step() {
                if writes >= self.t.max_events {
                    return self.yield_at::<S, IO>(io, at);
                }
                writes = writes.wrapping_add(1);
            }
            wait_in_run(io, now, at);
            now = self.write::<S, IO>(io, &e, now);
            ring.pop();
        }
    }

    /// Write `e` (the counter has reached its time); returns a counter
    /// read after it. A STEP event: every STEP port's non-zero set word
    /// in port order (one port: its word, always), the writes settled
    /// ([`StepIo::settle`]), the counter read, the high time, every reset
    /// word, settled, the counter read. `now`: the run's last counter
    /// reading (the base a short counter's reads extend, [`now_in_run`]).
    #[inline(always)]
    fn write<const S: u8, IO: StepIo>(&mut self, io: &mut IO, e: &RingEvent<W>, now: u32) -> u32 {
        self.prev_due = e.due;
        if !e.is_step() {
            io.dir_word(usize::from(e.port), e.words.first().copied().unwrap_or(0));
            let w = now_in_run(io, now);
            self.last_write = w;
            if S >= STATS_FULL {
                self.stats.dirs = self.stats.dirs.wrapping_add(1);
            }
            return w;
        }
        for (k, w) in e.words.iter().enumerate() {
            if W == 1 || *w != 0 {
                io.step_port_word(k, *w);
            }
        }
        io.settle();
        let s = now_in_run(io, now);
        self.last_write = s;
        wait_in_run(io, s, s.wrapping_add(self.t.high));
        for (k, w) in e.words.iter().enumerate() {
            if W == 1 || *w != 0 {
                io.step_port_word(k, w.rotate_left(16));
            }
        }
        io.settle();
        let n = now_in_run(io, s);
        self.last_low = n;
        if S >= STATS_LEAN {
            self.stats.steps = self.stats.steps.wrapping_add(u32::from(e.steps));
        }
        if S >= STATS_FULL {
            self.stats.pulses = self.stats.pulses.wrapping_add(1);
            self.note(s, e);
        }
        n
    }

    #[inline(never)]
    fn note(&mut self, s: u32, e: &RingEvent<W>) {
        let late = s.wrapping_sub(e.due) as i32;
        for _ in 0..e.steps {
            note_late(&mut self.stats, &self.late_edges, late);
        }
    }

    /// Return with the next entry armed `resume` from now (or `lead`
    /// before `at` when later): the cap of one run.
    #[cold]
    #[inline(never)]
    fn yield_at<const S: u8, IO: StepIo>(&mut self, io: &mut IO, at: u32) -> Outcome {
        if S >= STATS_FULL {
            self.stats.capped = self.stats.capped.wrapping_add(1);
        }
        let c = later(
            io.now().wrapping_add(self.t.resume),
            at.wrapping_sub(self.t.lead),
        );
        io.arm(c);
        if (c.wrapping_sub(io.now()) as i32) <= 0 {
            io.pend();
        }
        Outcome::Armed(c)
    }
}

// ------------------------------------------------------------ short counter

/// The whole counter value of a short reading `short` (the low bits
/// `mask`, `2^k - 1`, of the counter) taken after the whole value `last`:
/// `last` plus the short difference.
///
/// With `E` the counter units between the two readings, the result is
/// `last + (E mod 2^k)`: **never above the true value** (`E mod 2^k <=
/// E`), and **exactly it** while `E < 2^k` (on the STM32F103's 16 bits at
/// 8 MHz: 8.19 ms). The precise-ring player extends every read inside a
/// run from the run's previous reading (at most a few microseconds apart:
/// the player runs at the highest interrupt level, nothing it does waits
/// longer than [`RingTiming::near`] plus [`RingTiming::lead`]; on the
/// F103 nothing preempts it, no flash is programmed at run time, and a
/// debug halt freezes the whole counter), so every value it times from is
/// exact.
///
/// Were two readings ever more than `2^k` apart, every value after them
/// would be below the truth by a multiple of `2^k`. Inside the run that
/// only lengthens the waits ([`wait_in_run`]). But the run's stored last
/// write and last low edge would then be below the truth too, so the next
/// entry's guards on them (DIR setup, STEP low, least period:
/// `RingPlayer::target`) would take them as long past and not hold its
/// event back: that case is not covered by this argument. What still
/// keeps a write from being early is the arming: a STEP not yet due is
/// written only after a compare armed [`RingTiming::lead`] ahead of a
/// counter read taken after the arm, so the lost wrap delays an event
/// close to the last write by up to one `2^k` period rather than playing
/// it early (host-tested with stalls of up to 140 000 ticks inside a DIR
/// store: the DIR setup holds).
#[inline(always)]
pub const fn extend_short(last: u32, short: u32, mask: u32) -> u32 {
    last.wrapping_add(short.wrapping_sub(last) & mask)
}

/// A counter reading inside a player run: the whole counter
/// ([`StepIo::now`]) on an I/O without a short counter (the code as
/// without the hook), else [`StepIo::now_short`] extended from the run's
/// previous reading `last` ([`extend_short`]).
#[inline(always)]
fn now_in_run<IO: StepIo>(io: &IO, last: u32) -> u32 {
    if IO::SHORT_MASK == u32::MAX {
        io.now()
    } else {
        extend_short(last, io.now_short(), IO::SHORT_MASK)
    }
}

/// Wait inside a run until the counter has reached `at`, `last` the run's
/// previous reading: [`StepIo::wait_until`] on an I/O without a short
/// counter; else polls of [`StepIo::now_short`] alone against the short
/// difference `at - last` ([`crate::step::short_wait_over`]: never
/// shorter, whatever happens between the polls). A wait longer than the
/// short counter can time (never inside a run: the player waits at most
/// [`RingTiming::near`] or a pulse) extends each poll from the one
/// before.
#[inline(always)]
fn wait_in_run<IO: StepIo>(io: &mut IO, last: u32, at: u32) {
    if IO::SHORT_MASK == u32::MAX {
        io.wait_until(at);
        return;
    }
    let d = at.wrapping_sub(last);
    if (d as i32) <= 0 {
        return;
    }
    if d <= IO::SHORT_MASK {
        while !crate::step::short_wait_over(io.now_short(), last, d, IO::SHORT_MASK) {}
        return;
    }
    let mut now = last;
    while (at.wrapping_sub(now) as i32) > 0 {
        now = extend_short(now, io.now_short(), IO::SHORT_MASK);
    }
}

// ------------------------------------------------------------ limits

/// Cost model of the precise-ring output in device ticks
/// ([`RingLimits::derive`]). ESTIMATES until the bench measures them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingCost {
    /// One player entry with one event written: exception entry and exit,
    /// the head read, the wait, the pulse, the pop, the next compare.
    pub event: u32,
    /// The merger's work per motor step independent of the motor count
    /// (the advance, the order clamp, the bookkeeping of the push).
    pub step: u32,
    /// The merger's work per motor step and per track (the merger's
    /// `M` slots, inert ones included): each step's event takes three
    /// passes over every track (the earliest action, the group
    /// collection, the joined motors' advance).
    pub step_track: u32,
    /// The merger's push per event (three words and the tail).
    pub push: u32,
    /// The fill of one motor sample with steps ([`Merger::stage`]).
    pub fill: u32,
    /// The rest of the motion tick with every motor moving.
    pub other: u32,
}

/// What a precise-ring build advertises, from its cost model.
///
/// Worst case every step is its own event (motors out of phase) until the
/// event budget; above it coarsening keeps events about at the budget
/// (plus [`COARSE_SLACK`]). With `L` steps per motor and tick, `m`
/// motors and `k` tracks, `E = min(m L, event_budget + COARSE_SLACK)`
/// events and a merged step costs `s = step + k step_track`. Bounds: the
/// player's share, `E * event <= share`; the whole tick with the player's
/// preemptions, `other + m fill + m L s + E (push + event) <= budget`;
/// `L <= event_budget` (one motor's steps are never merged); `L *
/// min_period <= T`. The event budget is `share / event` less the slack.
///
/// **The catch-up tick** (fw-core hands over two samples per motor after
/// a held tick) stages and merges two windows: `2 other + 2 m fill + 2 m
/// L s + E2 push + E event`, with `E2 = min(2 m L, 2 (event_budget +
/// COARSE_SLACK))` pushed and one window's `E` played meanwhile. It is
/// bounded as the burst output's (`crate::step::BurstCost::
/// catch_up_budget`): at most 3/2 of the period, so the tick after it is
/// entered at most half a period late and no motion tick is lost. It is
/// over the guard's per-tick budget at the limit, which is safe: one such
/// tick follows each held tick, the guard trips only on
/// [`crate::tick_guard::TRIP_TICKS`] over-budget ticks in a row, and the
/// window rule weighs it against the wall time it took (a trip is the
/// safe direction).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingLimits {
    /// Most whole steps per motor per motion tick (the advertised
    /// `max_steps_per_tick`).
    pub steps_per_tick: u32,
    /// Motors the bound assumes moving at once.
    pub motors: u32,
    /// Events per tick above which the merger coarsens.
    pub event_budget: u32,
    /// Device ticks per motion tick the player may take.
    pub share: u32,
    /// Device ticks per motion tick the whole tick may take.
    pub budget: u32,
    /// The player's ticks per motion tick at the limit.
    pub handler: u32,
    /// The whole tick at the limit (device ticks).
    pub tick_cost: u32,
    /// Device ticks a catch-up tick may take: 3/2 of the period.
    pub catch_up_budget: u32,
    /// A catch-up tick at the limit (device ticks).
    pub catch_up_cost: u32,
}

/// Events a coarsened tick may exceed the budget by: motors held back by
/// their least period after an early join fire as their own events. An
/// observation, not a bound: taken from the merger's coarsening test (four
/// motors at three sets of unequal rates), which then checks it for the
/// same sets; other rates may exceed it. Coarsening acts only above the
/// advertised limit as built (module doc).
pub const COARSE_SLACK: u32 = 4;

/// Costs a merger adds to [`RingCost`]'s terms that do not scale with the
/// steps per tick (device ticks): only the motor group merger has any
/// (`crate::motor_group::grouping_limit`); every plain image derives
/// with [`RingExtra::NONE`], i.e. exactly [`RingLimits::derive`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RingExtra {
    /// The player's ticks per window (in its share, in the tick, once in
    /// a catch-up tick: one window is played while it runs).
    pub player: u32,
    /// The merger's ticks per window (once in the tick, twice in a
    /// catch-up tick: two windows are merged).
    pub merge: u32,
    /// The merger's ticks once per motion tick (`tick_end`, a catch-up
    /// tick included).
    pub tick: u32,
}

impl RingExtra {
    /// Nothing added: the plain merger's model.
    pub const NONE: Self = Self {
        player: 0,
        merge: 0,
        tick: 0,
    };
}

impl RingLimits {
    /// The limit for `motors` moving motors of a merger with `tracks`
    /// slots, a motion tick of `period` device ticks of which the player
    /// may take `share_eighths` / 8 and the whole tick `budget_eighths` /
    /// 8 (a catch-up tick 3/2 of the period), least step period
    /// `min_period`.
    pub const fn derive(
        cost: RingCost,
        motors: u32,
        tracks: u32,
        period: u32,
        share_eighths: u32,
        budget_eighths: u32,
        min_period: u32,
    ) -> Self {
        Self::derive_with(
            cost,
            motors,
            tracks,
            period,
            share_eighths,
            budget_eighths,
            min_period,
            RingExtra::NONE,
        )
    }

    /// [`RingLimits::derive`] with `extra` added to the player, the tick
    /// and the catch-up tick at every step count.
    #[allow(clippy::too_many_arguments)]
    pub const fn derive_with(
        cost: RingCost,
        motors: u32,
        tracks: u32,
        period: u32,
        share_eighths: u32,
        budget_eighths: u32,
        min_period: u32,
        extra: RingExtra,
    ) -> Self {
        let share = (period / 8).saturating_mul(share_eighths);
        let budget = (period / 8).saturating_mul(budget_eighths);
        let catch_up_budget = period.saturating_add(period / 2);
        let raw = match share.checked_div(cost.event) {
            Some(b) => b,
            None => 0,
        };
        let event_budget = raw.saturating_sub(COARSE_SLACK);
        let cap = match period.checked_div(min_period) {
            Some(c) => c,
            None => 0,
        };
        let mut l = 0u32;
        loop {
            let n = l.saturating_add(1);
            let (h, tick, cu) = Self::cost_at(cost, motors, tracks, n, event_budget, extra);
            if n > cap
                || n > event_budget
                || h > share
                || tick > budget
                || cu > catch_up_budget
                || n > 127
            {
                break;
            }
            l = n;
        }
        let (handler, tick_cost, catch_up_cost) =
            Self::cost_at(cost, motors, tracks, l, event_budget, extra);
        Self {
            steps_per_tick: l,
            motors,
            event_budget,
            share,
            budget,
            handler,
            tick_cost,
            catch_up_budget,
            catch_up_cost,
        }
    }

    /// (player ticks, whole tick, catch-up tick) at `n` steps per motor.
    const fn cost_at(
        cost: RingCost,
        motors: u32,
        tracks: u32,
        n: u32,
        event_budget: u32,
        extra: RingExtra,
    ) -> (u32, u32, u32) {
        let steps = motors.saturating_mul(n);
        let per_step = cost
            .step
            .saturating_add(tracks.saturating_mul(cost.step_track));
        let cap = event_budget.saturating_add(COARSE_SLACK);
        let events = if steps < cap { steps } else { cap };
        let h = events
            .saturating_mul(cost.event)
            .saturating_add(extra.player);
        let tick = cost
            .other
            .saturating_add(motors.saturating_mul(cost.fill))
            .saturating_add(steps.saturating_mul(per_step))
            .saturating_add(events.saturating_mul(cost.push))
            .saturating_add(extra.merge)
            .saturating_add(extra.tick)
            .saturating_add(h);
        // Two windows staged, merged and pushed; one window played while
        // the tick runs.
        let steps2 = steps.saturating_mul(2);
        let cap2 = cap.saturating_mul(2);
        let events2 = if steps2 < cap2 { steps2 } else { cap2 };
        let cu = cost
            .other
            .saturating_mul(2)
            .saturating_add(motors.saturating_mul(cost.fill).saturating_mul(2))
            .saturating_add(steps2.saturating_mul(per_step))
            .saturating_add(events2.saturating_mul(cost.push))
            .saturating_add(extra.merge.saturating_mul(2))
            .saturating_add(extra.tick)
            .saturating_add(h);
        (h, tick, cu)
    }

    /// A sample of `steps` whole steps is within the limit.
    pub const fn admits(&self, steps: i32) -> bool {
        steps.unsigned_abs() <= self.steps_per_tick
    }
}

// ------------------------------------------------------------ families

/// The precise-ring cost terms of a chip family in device ticks, whose
/// [`RingCost`] depends on the build: an event costs `event` plus
/// `event_per_port` per STEP port, the rest of the tick `other` plus
/// `other_per_motor` per moving motor ([`RingCostTerms::at`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingCostTerms {
    /// [`RingCost::event`] = `event` + `event_per_port` x STEP ports.
    pub event: u32,
    /// Per STEP port of an event: its set and reset writes.
    pub event_per_port: u32,
    /// [`RingCost::step`].
    pub step: u32,
    /// [`RingCost::step_track`].
    pub step_track: u32,
    /// [`RingCost::push`].
    pub push: u32,
    /// [`RingCost::fill`].
    pub fill: u32,
    /// [`RingCost::other`] = `other` + `other_per_motor` x moving motors.
    pub other: u32,
    /// Per moving motor: its evaluation.
    pub other_per_motor: u32,
}

impl RingCostTerms {
    /// The [`RingCost`] of a build with `ports` STEP ports and `motors`
    /// moving motors.
    pub const fn at(&self, motors: u32, ports: u32) -> RingCost {
        RingCost {
            event: self
                .event
                .saturating_add(self.event_per_port.saturating_mul(ports)),
            step: self.step,
            step_track: self.step_track,
            push: self.push,
            fill: self.fill,
            other: self
                .other
                .saturating_add(self.other_per_motor.saturating_mul(motors)),
        }
    }
}

/// What the precise-ring output takes from a chip family: its cost terms
/// and the few constants that differ between families. Everything else
/// (the merger, the ring, the player, the limit rule) is shared. The
/// families: [`G0_RING`], [`H7_RING`], [`F4_RING`], [`F1_RING`].
///
/// Every family's limit follows one rule ([`RingFamily::limits`]): the
/// player takes at most 1/2 of the core, the whole tick at most 7/8 (the
/// overrun guard's window rule, [`crate::tick_guard::budget`]), a
/// catch-up tick at most 3/2 of the period, least step period 2 us at the
/// 8 MHz device tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingFamily {
    /// The cost terms.
    pub cost: RingCostTerms,
    /// Tracks counted at least: a smaller merger is not assumed cheaper
    /// than the board the terms were estimated or fitted on.
    pub min_tracks: u32,
    /// The motion tick in device ticks (8 MHz).
    pub period: u32,
    /// [`RingTiming::max_events`]: STEP writes per player run.
    pub max_events: u32,
    /// [`RingTiming::overhead`]: entry and exit ticks the player cannot
    /// time itself (a larger value would make the overrun monitor see the
    /// tick cheaper than it is).
    pub overhead: u32,
    /// The player's ticks for each DIR event a joined motor group pushes
    /// beyond one per schedule (`crate::motor_group::group_extra`): it
    /// shares the first one's due and pass, so no entry and no wait falls
    /// on it.
    pub group_dir: u32,
    /// The group merger resets every track each tick, not only the live
    /// ones (ARMv6-M, no divide instruction:
    /// `crate::motor_group::GroupMerger`); the limits count the
    /// difference (`crate::motor_group::group_extra`).
    pub resets_every_track: bool,
    /// The bits of the device counter the compare matches and the reads
    /// inside a run see, `2^k - 1` ([`StepIo::SHORT_MASK`]): the whole
    /// 32-bit counter on the G0, H7 and F4 (one 32-bit timer), its low 16
    /// bits on the STM32F103 (TIM2, the low half of the cascaded device
    /// tick: [`extend_short`]).
    pub counter_mask: u32,
    /// The event ring's capacity in this family's images (events, a power
    /// of two; [`EventRing`]'s `N`): [`RING_EVENTS`], or 128 on the
    /// STM32F103, whose SRAM is the smallest (the SV08 main board's six
    /// motors, six driver lines and Z group fit its 44 KiB of statics with
    /// 128, not with 256). A board image checks that the evaluation lead's
    /// ticks of events at its event budget fit ([`ring_holds`]).
    pub ring_events: usize,
}

/// Share of the period the player may take, in eighths.
const SHARE_EIGHTHS: u32 = 4;
/// Share of the period the whole tick may take, in eighths (the guard's).
const BUDGET_EIGHTHS: u32 = 7;
/// Least step period in device ticks: 2 us at 8 MHz.
const MIN_PERIOD: u32 = 16;

impl RingFamily {
    /// The limit for `motors` moving motors of a merger with `tracks`
    /// slots (at least [`RingFamily::min_tracks`] counted) on `ports`
    /// STEP ports.
    pub const fn limits(&self, motors: u32, tracks: u32, ports: u32) -> RingLimits {
        self.limits_with(motors, tracks, ports, RingExtra::NONE)
    }

    /// [`RingFamily::limits`] with `extra` added
    /// ([`RingLimits::derive_with`]).
    pub const fn limits_with(
        &self,
        motors: u32,
        tracks: u32,
        ports: u32,
        extra: RingExtra,
    ) -> RingLimits {
        RingLimits::derive_with(
            self.cost.at(motors, ports),
            motors,
            if tracks < self.min_tracks {
                self.min_tracks
            } else {
                tracks
            },
            self.period,
            SHARE_EIGHTHS,
            BUDGET_EIGHTHS,
            MIN_PERIOD,
            extra,
        )
    }

    /// The player's rules at a device tick of `tick_hz`:
    /// [`RingTiming::for_tick`]'s with this family's run cap and entry
    /// overhead.
    pub const fn timing(&self, tick_hz: u32) -> RingTiming {
        let t = RingTiming::for_tick(tick_hz);
        RingTiming {
            max_events: self.max_events,
            overhead: self.overhead,
            ..t
        }
    }
}

/// The G0B1's costs at 64 MHz, 8 cycles per device tick: **ESTIMATES**,
/// deliberately conservative, the one block to update from a hardware run
/// (hwtest 390, the bench's fill and handler costs):
///
/// * `event` 23 + 2 per STEP port (25, 200 cycles, at one port):
///   exception entry and exit (28), pushes and pops, the head read (an
///   acquire: a barrier), the target and the wait, the set write and
///   counter read, the 3-tick high time (24 cycles, part overlapped), the
///   reset write, the pop (a barrier), the next event's read, the compare
///   written and checked, the armed word, the busy total. A count of the
///   instructions gives about 150-180 cycles. Each further STEP port adds
///   a set and a reset store on the single-cycle IOPORT and their word
///   loads: well under the 16 cycles counted (estimate).
/// * `step` 5 and `step_track` 2 (per merged step 5 + 2 per track: 13,
///   about 100 cycles, with four tracks, the upper end of the builder's
///   60-100 cycle estimate for four motors; the split is an estimate too):
///   the advance and the push's bookkeeping, and per track the three
///   passes (the earliest action, the group collection, the advance of
///   the joined motors). At least four tracks are counted
///   ([`G0_RING`]'s `min_tracks`): a smaller merger is not assumed cheaper
///   until hwtest 390 measures one.
/// * `push` 6 (48 cycles): three slot stores and the tail (a barrier).
/// * `fill` 40, `other` 190: measured on the SKR for the same filler
///   (`step_interval::Filler::entry`) and the four-motor tick, in the
///   removed precise-interrupt output.
pub const G0_RING_COST: RingCostTerms = RingCostTerms {
    event: 23,
    event_per_port: 2,
    step: 5,
    step_track: 2,
    push: 6,
    fill: 40,
    other: 190,
    other_per_motor: 0,
};

/// The STM32G0B1 at 5 kHz ([`crate::step_interval::G0_RING_PERIOD`]):
/// [`G0_RING_COST`], at least four tracks, the M0+'s run cap of 4 and
/// entry overhead of 5 ([`RingTiming::for_tick`]); a joined group's extra
/// DIR event charged a whole one-port event (25, conservative); the
/// group merger resets every track (ARMv6-M). With these: four motors 5
/// steps per tick (25 000 steps/s per motor), one motor 26.
pub const G0_RING: RingFamily = RingFamily {
    cost: G0_RING_COST,
    min_tracks: 4,
    period: crate::step_interval::G0_RING_PERIOD,
    max_events: 4,
    overhead: 5,
    group_dir: 25,
    resets_every_track: true,
    counter_mask: u32::MAX,
    ring_events: RING_EVENTS,
};

/// The H7 precise-ring motion tick: 800 device ticks of 8 MHz, 10 kHz
/// (user decision 2026-12-14, `docs/proposals/h7-precise-ring-proposal.md`
/// decision 2).
pub const H7_RING_PERIOD: u32 = 800;

/// The STM32H7's costs at 400 MHz, 50 cycles per device tick. `event` and
/// `fill` are fitted to hwtest 394 (K-766, H750 on the Sovol Zero,
/// 2026-12-14, `docs/proposals/h7-precise-ring-proposal.md` "hwtest 394 refit");
/// `step` and `step_track` keep the estimate's split under the measured
/// total; `push`, `other` and `other_per_motor` are still **ESTIMATES**
/// (not separable without a debug probe: the tick wall includes the
/// player's preemptions):
///
/// * `event` 16 + 2 per STEP port (the Zero's three: 22, 1100 cycles),
///   fitted: the player's busy per STEP write was 19.5 (one port written)
///   to 22.0 (three ports). The split per port is not separable on one
///   board; 2 per port is the estimate's. The busy time includes the
///   spin from the compare (`lead` before due) to due, so `event` is
///   valid at the lead it was measured at (5 ticks, [`RingTiming::for_h7`]):
///   change the lead and `event` together.
/// * `step` 1 and `step_track` 1 (the estimate's, unchanged): the measured
///   per merged step was 1.4 to 1.6 at three tracks, covered by the 4 at
///   three tracks; the split between step and track was not resolvable,
///   and a per-track term keeps boards with more slots (Octopus, Manta)
///   from getting a higher limit than the estimate gave, on a shape
///   nothing was measured on.
/// * `push` 1: 2 + W DTCM stores and a barrier (estimate).
/// * `fill` 26 (fitted: median 21.6, maximum 26.4 per motor entry; with
///   the 4 per step at three tracks the pair covers both measured
///   maxima for any entry with at least one step).
/// * `other` 20 + 6 per moving motor: `H7_DMA_COST`'s fit (the rest of
///   the tick 1000 cycles, evaluation 300 per motor; K-703); the
///   measured tick wall (maximum 432 device ticks at the old limit)
///   stays under the model's.
pub const H7_RING_COST: RingCostTerms = RingCostTerms {
    event: 16,
    event_per_port: 2,
    step: 1,
    step_track: 1,
    push: 1,
    fill: 26,
    other: 20,
    other_per_motor: 6,
};

/// [`RingTiming::max_events`] on the STM32H7 ([`RingTiming::for_h7`]):
/// STEP writes per player run, computed from the event hwtest 394
/// measured (a capped run is 22 us at level 0 on the Zero; no run was
/// capped on the bench).
pub const H7_RING_MAX_EVENTS: u32 = 8;

/// The STM32H7 at 10 kHz ([`H7_RING_PERIOD`]): [`H7_RING_COST`], at least
/// three tracks (the Sovol Zero's), run cap [`H7_RING_MAX_EVENTS`], entry
/// overhead 1 (exception entry and exit, about 30 M7 cycles, not
/// measurable without a probe); a joined group's extra DIR event charged
/// `event_per_port` (user decision 2026-12-15); the group merger resets
/// the live tracks only (hardware divide). With these: the Sovol Zero
/// (three motors, three ports) 14 steps per tick (140 000 steps/s per
/// motor), event budget 14 (hwtest 394 refit).
pub const H7_RING: RingFamily = RingFamily {
    cost: H7_RING_COST,
    min_tracks: 3,
    period: H7_RING_PERIOD,
    max_events: H7_RING_MAX_EVENTS,
    overhead: 1,
    group_dir: H7_RING_COST.event_per_port,
    resets_every_track: false,
    counter_mask: u32::MAX,
    ring_events: RING_EVENTS,
};

/// The F4 precise-ring motion tick: 800 device ticks of 8 MHz, 10 kHz
/// (user decision 2026-12-20,
/// `docs/proposals/step-output-consolidation-proposal.md` decision 4).
pub const F4_RING_PERIOD: u32 = 800;

/// The STM32F4's and GD32F425's costs at 144 MHz (both run that clock,
/// `chip/f4.rs`), 18 cycles per device tick: **ESTIMATES**, none measured
/// (hwtest 491 measures `event` and `fill` on the tick bench). Derived
/// from [`G0_RING_COST`] by the clock: the same work at 8/18 of the
/// G0's device ticks (64 MHz, 8 cycles per tick), the Cortex-M4 counted
/// as doing no more per cycle than the M0+ (it does more: 32-bit
/// Thumb-2, single-cycle multiply, hardware divide), which covers the
/// flash wait states (ST: 4 with the ART accelerator on; the GD32F425
/// has no wait-state cache but runs its code area without wait states)
/// and the AHB1 GPIO stores' settle (an ODR read and a DSB per run of
/// stores, `chip::settle_gpio`), rounded up:
///
/// * `event` 15 + 2 per STEP port (the G0's 25 at one port scaled to 11,
///   raised to 17: the two settles per STEP event, ODR reads over AHB1,
///   that the G0's IOPORT does not need).
/// * `step` 3, `step_track` 1, `push` 3, `fill` 18 (the G0's 5, 2, 6, 40
///   scaled and rounded up).
/// * `other` 26 + 15 per moving motor: the G0's four-motor tick of 190
///   scaled (85), split into a base and a per-motor evaluation (the G0's
///   burst `motor` term, 33, scaled: 15) so that the Octopus's eight
///   motors are charged eight evaluations; at four motors 86.
pub const F4_RING_COST: RingCostTerms = RingCostTerms {
    event: 15,
    event_per_port: 2,
    step: 3,
    step_track: 1,
    push: 3,
    fill: 18,
    other: 26,
    other_per_motor: 15,
};

/// The STM32F4 and GD32F425 at 10 kHz ([`F4_RING_PERIOD`]):
/// [`F4_RING_COST`] (ESTIMATES), at least four tracks (the G0's anchor,
/// whose terms these scale), the H7's run cap of 8 (a capped run at the
/// widest event, five ports, is 8 x 25 + 8 DIR writes x 6 + 1 = 249
/// ticks, 31 us, under the 40 us bound below; 4 would lose steps when
/// the player is late, as on the H7), entry overhead 1 (exception entry
/// and exit, about 24 M4 cycles: under 2 ticks; the smaller value is the
/// overrun monitor's conservative side); a joined group's extra DIR event
/// charged `event_per_port`, as on the H7 (the same player); the group
/// merger resets the live tracks only (ARMv7E-M). With these: four
/// motors on four STEP ports 4 steps per tick (40 000 steps/s per
/// motor), eight motors 1, one motor 19.
pub const F4_RING: RingFamily = RingFamily {
    cost: F4_RING_COST,
    min_tracks: 4,
    period: F4_RING_PERIOD,
    max_events: 8,
    overhead: 1,
    group_dir: F4_RING_COST.event_per_port,
    resets_every_track: false,
    counter_mask: u32::MAX,
    ring_events: RING_EVENTS,
};

/// The STM32F103's costs at 72 MHz, 9 cycles per device tick:
/// **ESTIMATES**, none measured (hwtest 490 measures `event` and `fill`
/// on the tick bench). Derived from [`G0_RING_COST`] (the G0B1 at 64 MHz
/// from SRAM, 8 cycles per tick): the Cortex-M3 is counted as doing no
/// more per cycle than the M0+ from SRAM (it does more: Thumb-2,
/// hardware divide; against it, flash at two wait states behind the
/// prefetch buffer, RM0008 Rev 21 section 3.3.3, p. 58, and APB loads),
/// so the G0's device ticks are kept where the work is the same:
///
/// * `event` 37 + 2 per STEP port (39 at one port, 351 cycles): an
///   instruction count of a one-port event in a built F103 ring image
///   (release-small) gives about 220-280 cycles: exception entry and
///   exit (24), the entry's whole-counter read (three APB1 loads and the
///   retry test, `chip/f1.rs` `TickTimer::now_raw`), the head read with
///   its barrier, the target, the set store, the settle (an ODR read
///   over APB2 and a DSB, `chip::settle_gpio`) and a counter read, the
///   3-tick high (at least 27 cycles and a poll), the reset store and its
///   settle, the pop with its barrier, the SR clear, the busy total, and
///   taken branches at two flash wait states. The term is that count's
///   upper end plus 25 %, the margin the burst model's estimated terms
///   carry (`crate::step::BurstCost`'s `est`). The reads inside a run are
///   one APB1 load each (TIM2's low half, [`extend_short`]). Each further
///   STEP port: a set and a reset store and their word loads (2). With
///   four STEP ports (the Sovol SV08 main board) 45.
/// * `step` 5, `step_track` 2, `push` 6, `fill` 40: the G0's.
/// * `other` 58 + 33 per moving motor: the G0's four-motor tick of 190
///   split into a base and a per-motor evaluation (the G0 burst's
///   `motor` term, 33, `crate::step::G0_BURST_COST`, which the F103's
///   burst takes too), so the SV08's six motors are charged six
///   evaluations (256) instead of four's 190; at four motors 190.
pub const F1_RING_COST: RingCostTerms = RingCostTerms {
    event: 37,
    event_per_port: 2,
    step: 5,
    step_track: 2,
    push: 6,
    fill: 40,
    other: 58,
    other_per_motor: 33,
};

/// The STM32F103 (both densities) at 5 kHz
/// ([`crate::step_interval::G0_RING_PERIOD`], 1600 device ticks; user
/// decision 2026-12-20,
/// `docs/proposals/step-output-consolidation-proposal.md` decision 3):
/// [`F1_RING_COST`] (ESTIMATES), at least four tracks (the G0's anchor,
/// whose terms these take), the G0's run cap of 4 (at the same tick: a
/// capped run at the widest event, five ports, is 4 x 47 + 8 DIR writes x
/// 6 + 2 = 238 ticks, 30 us), entry overhead 2 (exception entry and
/// return, 12 and 12 cycles on the Cortex-M3: 2.7 ticks, rounded down,
/// the overrun monitor's conservative side); a joined group's extra DIR
/// event charged `event_per_port`, as on the H7 and F4; the group merger
/// resets the live tracks only (ARMv7-M has a divide instruction); the
/// counter the low 16 bits of the device tick (TIM2, [`extend_short`]).
/// With these: one motor 16 steps per tick (80 000 steps/s), the SV08
/// main board's six motors on four STEP ports 2 (10 000 steps/s per
/// motor), 6 with its four Z motors joined.
pub const F1_RING: RingFamily = RingFamily {
    cost: F1_RING_COST,
    min_tracks: 4,
    period: crate::step_interval::G0_RING_PERIOD,
    max_events: 4,
    overhead: 2,
    group_dir: F1_RING_COST.event_per_port,
    resets_every_track: false,
    counter_mask: 0xFFFF,
    ring_events: 128,
};

/// [`G0_RING`]'s limit for `motors` moving motors of a merger with
/// `tracks` slots on one STEP port (every G0 ring image before the
/// family table had one).
pub const fn g0_ring(motors: u32, tracks: u32) -> RingLimits {
    G0_RING.limits(motors, tracks, 1)
}

/// [`g0_ring`] with `extra` added ([`RingLimits::derive_with`]).
pub const fn g0_ring_with(motors: u32, tracks: u32, extra: RingExtra) -> RingLimits {
    G0_RING.limits_with(motors, tracks, 1, extra)
}

/// [`H7_RING`]'s limit for `motors` moving motors of a merger with
/// `tracks` slots on `step_ports` STEP ports.
pub const fn h7_ring(motors: u32, tracks: u32, step_ports: u32) -> RingLimits {
    H7_RING.limits(motors, tracks, step_ports)
}

/// [`h7_ring`] with `extra` added ([`RingLimits::derive_with`]).
pub const fn h7_ring_with(
    motors: u32,
    tracks: u32,
    step_ports: u32,
    extra: RingExtra,
) -> RingLimits {
    H7_RING.limits_with(motors, tracks, step_ports, extra)
}

/// [`F4_RING`]'s limit for `motors` moving motors of a merger with
/// `tracks` slots on `step_ports` STEP ports (ESTIMATES).
pub const fn f4_ring(motors: u32, tracks: u32, step_ports: u32) -> RingLimits {
    F4_RING.limits(motors, tracks, step_ports)
}

/// [`F1_RING`]'s limit for `motors` moving motors of a merger with
/// `tracks` slots on `step_ports` STEP ports (ESTIMATES).
pub const fn f1_ring(motors: u32, tracks: u32, step_ports: u32) -> RingLimits {
    F1_RING.limits(motors, tracks, step_ports)
}

/// Device ticks of one DIR write in a player run (ESTIMATE, not
/// measured: only the capped-run bound uses it).
const RING_DIR_WRITE: u32 = 6;

/// `f`'s limits hold for every motor, track and STEP port count a board
/// can have: a limit of at least 1 within the event budget, the tick at
/// the limit within the guard's window budget, a catch-up tick within
/// 3/2 of the period, the player within its share, the least period
/// kept; and a capped run at the widest event under 40 us at priority 0
/// (320 device ticks): shorter than the shortest classic CAN frame at
/// 1 Mbit/s (about 47 us), so a CAN receive FIFO never waits on it for a
/// whole frame, and USB endpoints NAK until serviced. The run: the cap in
/// STEP events at the widest event, one DIR write per motor at
/// [`RING_DIR_WRITE`] ticks (an ESTIMATE: pop, store, settle, a counter
/// read) and the entry overhead (the Zero's: 8 x 22 + 3 x 6 + 1 = 195
/// ticks, 24 us). Run in const evaluation only, where an overflow is a
/// compile error.
#[allow(clippy::arithmetic_side_effects)]
const fn family_valid(f: &RingFamily) -> bool {
    let mut m = 1;
    while m <= MAX_MOTORS as u32 {
        let mut k = m;
        while k <= MAX_MOTORS as u32 {
            let mut p = 1;
            while p <= MAX_STEP_PORTS as u32 {
                let l = f.limits(m, k, p);
                if !(l.steps_per_tick >= 1
                    && l.steps_per_tick <= l.event_budget
                    && l.budget == crate::tick_guard::budget(f.period)
                    && l.tick_cost <= l.budget
                    && l.catch_up_budget == f.period + f.period / 2
                    && l.catch_up_cost <= l.catch_up_budget
                    && l.share == f.period / 2
                    && l.handler <= l.share
                    && l.steps_per_tick * MIN_PERIOD <= f.period)
                {
                    return false;
                }
                p += 1;
            }
            k += 1;
        }
        m += 1;
    }
    f.max_events * f.cost.at(MAX_MOTORS as u32, MAX_STEP_PORTS as u32).event
        + MAX_MOTORS as u32 * RING_DIR_WRITE
        + f.overhead
        < 321
        && f.timing(8_000_000).valid()
        && short_counter_valid(f)
        && f.ring_events.is_power_of_two()
        && f.ring_events >= 64
        && f.ring_events <= RING_EVENTS
}

/// Whether a ring of `ring_events` holds what the merger can have in it
/// at once with `motors` motors at an event budget of `event_budget`
/// events per motion tick: the evaluation lead's ticks
/// ([`crate::step_interval::LEAD_TICKS`]), the tick being played and a
/// catch-up tick's second window, each at the budget plus one DIR event
/// per motor (a reversal of every motor in the tick).
pub const fn ring_holds(ring_events: usize, event_budget: u32, motors: u32) -> bool {
    (crate::step_interval::LEAD_TICKS as usize + 2) * (event_budget + motors) as usize
        <= ring_events
}

/// A family whose compare and in-run reads see only the low bits of the
/// counter ([`RingFamily::counter_mask`], the F103's 16): a mask `2^k -
/// 1` of at least 16 bits, the farthest the player arms in normal running
/// (the head event of a catch-up tick's second window: the evaluation
/// lead plus two motion ticks, plus a capped run) within half its period,
/// so the compare matches the armed instant and no earlier, and the
/// waits inside a run (at most `near`, a pulse) far below it. A compare
/// armed further ahead would match early and only enter the player, which
/// finds nothing due and arms again ([`RingPlayer::service`]).
const fn short_counter_valid(f: &RingFamily) -> bool {
    let m = f.counter_mask;
    if m == u32::MAX {
        return true;
    }
    let t = f.timing(8_000_000);
    m >= 0xFFFF
        && m.wrapping_add(1).is_power_of_two()
        && (crate::step_interval::LEAD_TICKS + 2) * f.period + 320 < m / 2
        && t.near + t.lead + t.high < m / 2
}

const _: () = {
    assert!(family_valid(&G0_RING));
    assert!(family_valid(&H7_RING));
    assert!(family_valid(&F4_RING));
    assert!(family_valid(&F1_RING));
    // The F103's ring runs the G0's 5 kHz tick and run cap; its counter is
    // TIM2's 16 bits, every other family's the whole 32-bit counter.
    assert!(F1_RING.period == G0_RING.period && F1_RING.counter_mask == 0xFFFF);
    assert!(G0_RING.counter_mask == u32::MAX && H7_RING.counter_mask == u32::MAX);
    assert!(F4_RING.counter_mask == u32::MAX);
    // The G0's timing is the M0+'s rules unchanged, the H7's the run cap
    // and overhead hwtest 394 was measured at.
    let g = G0_RING.timing(8_000_000);
    let t = RingTiming::for_tick(8_000_000);
    assert!(g.max_events == t.max_events && g.overhead == t.overhead);
    assert!(G0_RING_COST.at(4, 1).event == 25);
    assert!(H7_RING.period == 800 && G0_RING.period == 1600 && F4_RING.period == 800);
    assert!(crate::tick_guard::budget(H7_RING_PERIOD) == 700);
    assert!(RingTiming::for_tick(8_000_000).valid());
    assert!(RingTiming::for_h7(8_000_000).valid());
    assert!(RING_EVENTS.is_power_of_two());
};

#[cfg(test)]
#[path = "step_event_ring_tests.rs"]
mod tests;
