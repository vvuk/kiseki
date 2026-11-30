// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The event interrupt of the timed step output, without the hardware
//! (`docs/step-timing-proposal.md` section 3(a); bean ksk-3kkc round B).
//!
//! [`Events::service`] is the whole body of the G0's TIM2 compare
//! interrupt (`fw/kiseki-fw-stm32/src/step_events.rs`): it plays the
//! sealed frames of a [`step_time::Table`] through a [`Player`], one
//! compare per step event, and returns with the compare armed for the
//! next event (or the next frame start), or waiting for a frame that is
//! not sealed yet. The hardware is the small [`EventIo`] trait (TIM2 CNT,
//! CCR1, the BSRR words), so the same code runs in host tests against a
//! simulated counter.
//!
//! Per event: wait (spin) until the event is due when it is near
//! ([`PlayTiming::near`]), else arm the compare and return; at the event
//! write the set word (every due STEP bit of the port in one BSRR write),
//! hold it at least [`PlayTiming::high`] device ticks timed from a counter
//! read after the store (the rule of `step::emit`), write the reset word
//! (the halves swapped). Before any write that follows a falling edge
//! (the next pulse, a DIR write) at least [`PlayTiming::low`] ticks have
//! passed since that edge (STEP low time, DIR hold).
//!
//! Frames: as soon as a frame is done (its events, then its burst tail
//! back to back, then [`Player::end`]) the next sealed one is begun:
//! [`Player::begin`] takes the write time of its DIR words, written right
//! then, so every event of the frame is due at least one slot later (DIR
//! setup) and the DIR hold after the last falling edge is kept by the low
//! time. Its first event is then armed directly: no entry at the frame
//! start. A sealed frame with nothing to play (no event, tail round or
//! DIR word) is passed at once, so an idle stream costs no entries but
//! the motion interrupt's kicks. A frame not sealed yet leaves the
//! handler waiting ([`Outcome::Waiting`], nothing armed); the motion
//! interrupt kicks (pends) it when it seals a frame with something to
//! play, or when the backlog of sealed frames reaches half the ring. The
//! tail never plays before its frame's start. (Analyser builds,
//! [`EventIo::MARKS_FRAMES`]: every frame is begun at its start instead,
//! so the marker shows the frame grid.)
//!
//! **One run is bounded** ([`PlayTiming::max_pulses`]): at most that many
//! pulses (slot events and tail rounds) and one frame begun per entry,
//! then the handler returns with the next instant armed no earlier than
//! [`PlayTiming::resume`] later, so the motion interrupt and thread mode
//! run in between (a pended TIM2 would tail-chain before them: it is the
//! highest priority). A run is at most one entry, `max_pulses` pulses
//! with a spin of up to `near` before each, the DIR words of one frame and
//! up to `R` idle frames passed. What a frame may hold so that the handler
//! keeps within its share of the core is [`TimedLimits`].
//!
//! **Late.** An event whose `due` has passed fires at once; so does a
//! frame whose start has passed. A handler late by one or more frames
//! therefore plays the frames in order, in runs of `max_pulses`, as fast
//! as the pulse and DIR rules and the resume gaps allow, never skipping
//! or replaying a bit. Nothing is ever dropped here except by
//! [`Events::drop_pending`] (lock-outs, with the interrupt masked).
//!
//! **Busy time.** Every build adds each run (entry to the last store, plus
//! [`PlayTiming::overhead`] for the exception entry and exit it cannot
//! time) to [`PlayStats::busy`]: the motion interrupt's overrun guard
//! takes the preemptions out of its own cost. Cost: one counter read and
//! a load, add and store per entry.
//!
//! **Compare race.** CC1IF is set when CNT matches CCR1 (RM0444 Rev 6,
//! 22.4.5 TIMx_SR, p. 671; 22.3.8 output compare mode, p. 639), and CCR1
//! is taken immediately when written with OC1PE = 0, the reset value
//! (22.4.8 TIMx_CCMR1, p. 676). [`Events`] arms only an instant more than `near` ticks away,
//! then reads the counter again: if it has already reached the instant
//! (a preemption between the decision and the write: none above this
//! interrupt except faults, but kept exact), it spins instead, so no
//! event waits for a counter wrap.
//!
//! Statistics ([`PlayStats`], kept when `STATS`): events, frames, frames
//! begun a whole frame or more late, frames begun after their start, most
//! events in one frame, entry lateness of compare entries (counter at
//! entry minus the armed instant: interrupt entry latency plus whatever
//! held the interrupt off) as a maximum and a histogram
//! ([`LATE_EDGES_US`]), the longest handler run and what it did
//! ([`RunPath`]).
//!
//! **Stale compare.** Waiting leaves CCR1 at its last instant with the
//! flag cleared; the counter reaches it again after a wrap (2^32 ticks,
//! 536 s at 8 MHz): a spurious entry that finds the state as it is and
//! returns. Instants are compared as `i32` differences: an instant more
//! than 2^31 ticks ahead would read as past; frames are one tick apart,
//! so none is.

use crate::step_time::{Event, Player, Sealed, Table};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The hardware the handler drives.
pub trait EventIo {
    /// The device tick counter (TIM2 CNT).
    fn now(&self) -> u32;
    /// Program the compare at device tick `at` (CCR1) and clear its flag.
    fn arm(&mut self, at: u32);
    /// The compare is not needed (flag cleared; CCR1 may stay).
    fn disarm(&mut self);
    /// One BSRR write on the STEP port.
    fn step_word(&mut self, w: u32);
    /// One BSRR write on DIR port `port`.
    fn dir_word(&mut self, port: usize, w: u32);
    /// Pend the interrupt (an instant armed a moment too late: it runs
    /// again at once). Never happens on the G0 (nothing preempts the
    /// handler but faults); kept exact.
    fn pend(&mut self);
    /// A frame begins (the bench's analyser marker; default nothing).
    #[inline(always)]
    fn frame_marker(&mut self) {}
    /// The marker must toggle at each frame's start (analyser builds):
    /// every frame, idle ones included, is begun at its start instead of
    /// as soon as the previous one is done.
    const MARKS_FRAMES: bool = false;
}

/// Cost model of the event interrupt in device ticks, for
/// [`TimedLimits::derive`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayCost {
    /// One entry: exception entry and exit, the handler's prologue, one
    /// pulse (high and low times included), the next instant armed.
    pub entry: u32,
    /// One more pulse in the same entry (the next slot event or tail
    /// round, back to back).
    pub pulse: u32,
}

/// What a timed build can carry per output frame without the event
/// interrupt taking more than its share of the core.
///
/// Per frame the player plays at most `events` slot events (the fill's
/// event budget, [`crate::step_time::Grid::budget`]) and a burst tail;
/// every step past the budget goes to the tail, whose rounds all motors
/// share, so the tail of a frame has as many rounds as its busiest motor
/// has steps there. A motor at `L` whole steps per sample has at most
/// `L + 2` steps in one frame while its speed changes smoothly (a frame
/// overlaps two sample windows, each window's steps are evenly spread:
/// at most one extra step at each end), so `L = rounds - 2`. Worst case
/// every slot event is its own entry (`entry` each) and the tail plays in
/// runs of `chunk` rounds (`entry + (chunk - 1) pulse` each): the sum is
/// at most `share` device ticks. A frame above that (a reversal at speed,
/// a late fill: up to `2L + 2` steps of one motor) costs more once; the
/// ring's spare frames absorb it. The bound does not depend on the motor
/// count: coincident steps of several motors are one pulse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimedLimits {
    /// Slot events per frame (the fill's event budget).
    pub events: u32,
    /// Tail rounds per frame within the share.
    pub rounds: u32,
    /// Most whole steps per motor per motion tick (the advertised
    /// `max_steps_per_tick`).
    pub steps_per_tick: u32,
    /// Most pulses per handler entry ([`PlayTiming::max_pulses`]).
    pub chunk: u32,
    /// Device ticks per frame the event interrupt may take.
    pub share: u32,
    /// Worst-case handler time of a frame at the limit (device ticks).
    pub frame_cost: u32,
    /// Motors the tick-cost bound assumes moving at once (0: the bound
    /// was not applied, [`TimedLimits::derive`] alone).
    pub motors: u32,
    /// Whole motion tick (wall: own work, placement and the handler's
    /// preemptions) with every one of `motors` at `steps_per_tick`
    /// (device ticks; [`TimedLimits::with_tick`]).
    pub tick_cost: u32,
}

impl TimedLimits {
    /// The limits for a frame of `frame_ticks` device ticks of which the
    /// handler may take `share_eighths` / 8, with `events` slot events and
    /// runs of `chunk` pulses per entry.
    pub const fn derive(
        cost: PlayCost,
        frame_ticks: u32,
        share_eighths: u32,
        events: u32,
        chunk: u32,
    ) -> Self {
        let share = (frame_ticks / 8).saturating_mul(share_eighths);
        let ev = events.saturating_mul(cost.entry);
        let chunk = if chunk == 0 { 1 } else { chunk };
        let run = cost
            .entry
            .saturating_add(chunk.saturating_sub(1).saturating_mul(cost.pulse));
        let chunks = match share.saturating_sub(ev).checked_div(run) {
            Some(c) => c,
            None => 0,
        };
        let rounds = chunks.saturating_mul(chunk);
        Self {
            events,
            rounds,
            steps_per_tick: rounds.saturating_sub(2),
            chunk,
            share,
            frame_cost: ev.saturating_add(chunks.saturating_mul(run)),
            motors: 0,
            tick_cost: 0,
        }
    }

    /// The handler's limit (`self`, from [`TimedLimits::derive`]) lowered
    /// until a whole motion tick with `motors` motors at the limit fits in
    /// `tick_ticks` device ticks (the period: above it the tick overruns,
    /// three in a row are `System/Late` StopMotion, and the catch-up of a
    /// late tick costs more than the tick, so overruns feed themselves):
    ///
    /// `other + fill.base + motors * fill.sample + slots * fill.step +
    /// tail * fill.tail_step + handler`, with `motors * L` steps of which
    /// at most `events` in slot events and the rest in the tail, and the
    /// handler's worst frame for those steps (`L + 2` per motor and frame,
    /// every slot event its own entry, the tail in runs of `chunk`).
    /// `steps_per_tick` 0: not even one step per motor fits.
    pub const fn with_tick(
        self,
        play: PlayCost,
        fill: FillCost,
        motors: u32,
        tick_ticks: u32,
    ) -> Self {
        let mut l = self.steps_per_tick;
        loop {
            let c = tick_cost(play, fill, motors, l, self.events, self.chunk);
            if c <= tick_ticks || l == 0 {
                return Self {
                    steps_per_tick: l,
                    motors,
                    tick_cost: c,
                    ..self
                };
            }
            l = l.saturating_sub(1);
        }
    }

    /// A sample of `steps` whole steps is within the limit (the board's
    /// per-sample check raises `Late` StopMotion otherwise).
    pub const fn admits(&self, steps: i32) -> bool {
        steps.unsigned_abs() <= self.steps_per_tick
    }

    /// Steps per second per motor at `motion_hz`.
    pub const fn steps_per_s(&self, motion_hz: u32) -> u32 {
        self.steps_per_tick.saturating_mul(motion_hz)
    }
}

/// Cost model of the motion tick's work besides the event interrupt, in
/// device ticks, for [`TimedLimits::with_tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FillCost {
    /// The tick's own work without placement (fast path evaluation,
    /// chore, statistics, guard).
    pub other: u32,
    /// Fill and seal of a tick (no steps).
    pub base: u32,
    /// One motor sample with steps (the job, the reciprocal, the first
    /// crossing, the frame lookup), its first step included.
    pub sample: u32,
    /// One more step into a slot event.
    pub step: u32,
    /// One step sent to the burst tail by the event budget.
    pub tail_step: u32,
}

/// Whole motion tick with `motors` motors at `l` steps per tick (see
/// [`TimedLimits::with_tick`]).
pub const fn tick_cost(
    play: PlayCost,
    fill: FillCost,
    motors: u32,
    l: u32,
    events: u32,
    chunk: u32,
) -> u32 {
    let steps = motors.saturating_mul(l);
    let slots = if steps < events { steps } else { events };
    let tail = steps.saturating_sub(slots);
    let samples = if l == 0 { 0 } else { motors };
    // Each sample's first step is in `fill.sample`.
    let firsts = if samples < slots { samples } else { slots };
    let place = fill
        .base
        .saturating_add(samples.saturating_mul(fill.sample))
        .saturating_add(slots.saturating_sub(firsts).saturating_mul(fill.step))
        .saturating_add(tail.saturating_mul(fill.tail_step));
    // The handler's frame: `l + 2` steps per motor (two sample windows
    // overlap a frame), `events` of them slot events, the rest in tail
    // rounds shared by the motors.
    let per_frame = if l == 0 {
        0
    } else {
        motors.saturating_mul(l.saturating_add(2))
    };
    let ev = if per_frame < events {
        per_frame
    } else {
        events
    };
    let rounds = match motors {
        0 => 0,
        m => per_frame.saturating_sub(ev).div_ceil(m),
    };
    let chunk = if chunk == 0 { 1 } else { chunk };
    let runs = rounds.div_ceil(chunk);
    let handler = ev.saturating_mul(play.entry).saturating_add(
        runs.saturating_mul(
            play.entry
                .saturating_add(chunk.saturating_sub(1).saturating_mul(play.pulse)),
        ),
    );
    fill.other.saturating_add(place).saturating_add(handler)
}

/// The G0B1's event interrupt cost, ESTIMATED (PROPOSED until hardware
/// test #169 measures it): QEMU instruction counts of
/// `fw/step-time-bench` (ids 30-33: about 110 instructions per entry and
/// about 70 per further pulse besides the pulse-width spins) at 2 cycles
/// per instruction (code and data in SRAM on the M0+'s single bus), plus
/// 48 cycles of pulse high and low time and about 30 cycles of exception
/// entry and exit, at 8 cycles per device tick.
pub const G0_COST: PlayCost = PlayCost {
    entry: 36,
    pulse: 24,
};

/// The G0B1's placement and tick cost, from measurements in hand
/// (ksk-3kkc fix round B2): QEMU instruction counts of
/// `fw/step-time-bench` (fill + seal: 117 idle; 447 for one motor x one
/// step; +52 per further slot step; 250 per further motor sample; about
/// 86 per step the budget sends to the tail, from the 4 x 4 and 4 x 10
/// scenarios at budget 3) at 1.86 cycles per instruction (hardware
/// #169/#170 run 9: one motor x one step measured 104 device ticks median
/// against 447 instructions), 8 cycles per device tick; `other`: the
/// four-motor print mix's whole tick (typical 290) minus its placement
/// (median 104), rounded up. PROPOSED until a bench run at the limit
/// measures it.
pub const G0_FILL: FillCost = FillCost {
    other: 190,
    base: 27,
    sample: 46,
    step: 12,
    tail_step: 20,
};

/// The G0B1 at 10 kHz (800 device ticks per frame): the handler takes at
/// most 3/8 of the core (the motion interrupt and thread mode keep the
/// rest), 3 slot events per frame, runs of 2 pulses: the handler's own
/// limit, before the tick bound ([`g0_timed`]). PROPOSED.
pub const G0_TIMED: TimedLimits = TimedLimits::derive(G0_COST, 800, 3, 3, 2);

/// What a G0B1 timed build with `motors` motors advertises: [`G0_TIMED`]
/// lowered until a tick with every motor at the limit stays within the
/// 800-tick period ([`TimedLimits::with_tick`]). PROPOSED.
pub const fn g0_timed(motors: u32) -> TimedLimits {
    G0_TIMED.with_tick(G0_COST, G0_FILL, motors, 800)
}

/// Pulse rules and the spin threshold, in device ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayTiming {
    /// STEP active, timed from a counter read after the set store.
    pub high: u32,
    /// STEP inactive after a falling edge before the next write (pulse
    /// or DIR).
    pub low: u32,
    /// An event (or frame start) at most this far away is waited for in
    /// the handler (spin) instead of armed: below the cost of an exit and
    /// a re-entry.
    pub near: u32,
    /// Device ticks per microsecond (the lateness histogram).
    pub ticks_per_us: u32,
    /// Most pulses (slot events and tail rounds) per entry; then the
    /// handler returns with the next instant armed no earlier than
    /// `resume` ticks later, so one run is bounded and the motion
    /// interrupt runs in between.
    pub max_pulses: u32,
    /// Least device ticks from a capped return to the next entry (more
    /// than `near`).
    pub resume: u32,
    /// Device ticks of each entry the handler cannot time itself
    /// (exception entry and exit, prologue): added to [`PlayStats::busy`].
    pub overhead: u32,
}

impl PlayTiming {
    /// The G0 at an 8 MHz device tick: high and low as `step::emit`
    /// (`step::StepTiming::for_tick`: 3 ticks, at least 250 ns), spin
    /// below 2 us (16 ticks), [`G0_TIMED`]'s runs, resume after 3 us.
    pub const fn for_tick(tick_hz: u32) -> Self {
        let t = crate::step::StepTiming::for_tick(tick_hz);
        let us = tick_hz / 1_000_000;
        let near = us.saturating_mul(2);
        Self {
            high: t.high_ticks,
            low: t.low_ticks,
            near,
            ticks_per_us: if us == 0 { 1 } else { us },
            max_pulses: G0_TIMED.chunk,
            resume: near.saturating_add(us),
            // About 30 + 20 cycles at 8 per tick.
            overhead: 6,
        }
    }
}

/// Upper edges of the entry-lateness histogram bins in microseconds; the
/// last bin is everything above the last edge.
pub const LATE_EDGES_US: [u32; 5] = [1, 2, 4, 8, 16];
/// Bins of the lateness histogram.
pub const LATE_BINS: usize = LATE_EDGES_US.len() + 1;

/// The handler's statistics (counters since boot, wrapping; maxima since
/// the last [`PlayStats::reset_maxima`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayStats {
    /// Step events played (one BSRR set write each; tail rounds count).
    pub events: u32,
    /// Frames played.
    pub frames: u32,
    /// Frames begun a whole frame or more after their start.
    pub late_frames: u32,
    /// Most events in one frame.
    pub frame_events_max: u32,
    /// Largest compare-entry lateness (device ticks).
    pub late_max: u32,
    /// Compare entries by lateness ([`LATE_EDGES_US`]).
    pub late_hist: [u32; LATE_BINS],
    /// Longest handler run, entry to return (device ticks).
    pub run_max: u32,
    /// Handler entries.
    pub runs: u32,
    /// Events dropped by [`Events::drop_pending`].
    pub dropped: u32,
    /// Device ticks spent in the handler (wrapping): lets the motion
    /// interrupt take the handler's preemptions out of its own costs.
    pub busy: u32,
    /// Frames begun after their start (sealed too late, or the handler
    /// held off): the real "not sealed in time". A frame is normally begun
    /// as soon as the previous one is done, before its start.
    pub waits: u32,
    /// What the longest run did ([`RunPath`], packed).
    pub run_path: u32,
    /// Longest run that played no pulse (device ticks): the idle path
    /// (idle frames passed, a frame begun, the next instant armed).
    pub idle_run_max: u32,
}

/// What one handler run did (the bench attributes the longest run).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunPath {
    /// Pulses played (slot events and tail rounds).
    pub pulses: u8,
    /// Frames begun.
    pub begun: u8,
    /// Idle frames passed without playing.
    pub skipped: u8,
    /// DIR words written.
    pub dirs: u8,
    /// Returned at the pulse cap (resume armed).
    pub capped: bool,
    /// The entry's instant was a frame or more in the past (catch-up).
    pub late: bool,
    /// Returned waiting for a seal.
    pub waiting: bool,
}

impl RunPath {
    /// One word: pulses, begun, skipped, dirs in bytes 0-3 (begun, skipped
    /// and dirs 5 bits each), flags in bits 29-31.
    pub const fn pack(&self) -> u32 {
        (self.pulses as u32)
            | ((self.begun as u32 & 31) << 8)
            | ((self.skipped as u32 & 31) << 13)
            | ((self.dirs as u32 & 31) << 18)
            | ((self.capped as u32) << 29)
            | ((self.late as u32) << 30)
            | ((self.waiting as u32) << 31)
    }

    /// [`RunPath::pack`] back.
    pub const fn unpack(w: u32) -> Self {
        Self {
            pulses: (w & 0xFF) as u8,
            begun: ((w >> 8) & 31) as u8,
            skipped: ((w >> 13) & 31) as u8,
            dirs: ((w >> 18) & 31) as u8,
            capped: (w >> 29) & 1 != 0,
            late: (w >> 30) & 1 != 0,
            waiting: (w >> 31) != 0,
        }
    }
}

impl PlayStats {
    /// Maxima to zero (a new window).
    pub fn reset_maxima(&mut self) {
        self.frame_events_max = 0;
        self.late_max = 0;
        self.run_max = 0;
        self.idle_run_max = 0;
    }
}

/// [`PlayStats`] for other contexts: written (plain stores) by the
/// handler only, read anywhere; the maxima restart when a reader asks
/// ([`SharedPlayStats::request_reset`], seen at the handler's next run).
#[derive(Debug, Default)]
pub struct SharedPlayStats {
    words: [AtomicU32; SHARED_WORDS],
    reset_req: AtomicU32,
    /// The handler waits for a frame to be sealed (it armed nothing).
    pub waiting: AtomicBool,
}

const SHARED_WORDS: usize = 12 + LATE_BINS;
const HIST0: usize = 10;
const BUSY: usize = 8;
const RUN_PATH: usize = HIST0 + LATE_BINS;
const IDLE_RUN: usize = RUN_PATH + 1;

impl SharedPlayStats {
    /// Zeroed (const: a `static`).
    pub const fn new() -> Self {
        Self {
            words: [const { AtomicU32::new(0) }; SHARED_WORDS],
            reset_req: AtomicU32::new(0),
            waiting: AtomicBool::new(false),
        }
    }

    /// Ask the handler to restart its maxima (one reader).
    pub fn request_reset(&self) {
        let r = self.reset_req.load(Ordering::Relaxed);
        self.reset_req.store(r.wrapping_add(1), Ordering::Relaxed);
    }

    /// The last published statistics.
    pub fn snapshot(&self) -> PlayStats {
        let g = |i: usize| self.words.get(i).map_or(0, |w| w.load(Ordering::Relaxed));
        let mut late_hist = [0u32; LATE_BINS];
        for (i, h) in late_hist.iter_mut().enumerate() {
            *h = g(HIST0.wrapping_add(i));
        }
        PlayStats {
            events: g(0),
            frames: g(1),
            late_frames: g(2),
            frame_events_max: g(3),
            late_max: g(4),
            run_max: g(5),
            runs: g(6),
            dropped: g(7),
            busy: g(BUSY),
            waits: g(9),
            run_path: g(RUN_PATH),
            idle_run_max: g(IDLE_RUN),
            late_hist,
        }
    }

    /// [`PlayStats::busy`] alone (one load).
    #[inline(always)]
    pub fn busy(&self) -> u32 {
        self.words
            .get(BUSY)
            .map_or(0, |w| w.load(Ordering::Relaxed))
    }

    /// A device tick (`now`, read in a context the handler preempts) and
    /// the busy total that belong together: no handler run ended between
    /// the two reads (re-read when one did; a run between them would be
    /// counted on the wrong side of the instant, and a cost computed as
    /// `t1 - t0 - (b1 - b0)` could go below zero and wrap). Bounded: after
    /// four tries the last pair is returned (a run every few instructions
    /// cannot happen: runs are `PlayTiming::resume` apart at least).
    #[inline(always)]
    pub fn busy_at(&self, now: impl Fn() -> u32) -> (u32, u32) {
        let mut b = self.busy();
        let mut t = now();
        for _ in 0..4 {
            let b2 = self.busy();
            if b2 == b {
                break;
            }
            b = b2;
            t = now();
        }
        (t, b)
    }

    #[inline(always)]
    fn store_busy(&self, v: u32) {
        if let Some(w) = self.words.get(BUSY) {
            w.store(v, Ordering::Relaxed);
        }
    }

    fn publish(&self, s: &PlayStats) {
        let v = [
            s.events,
            s.frames,
            s.late_frames,
            s.frame_events_max,
            s.late_max,
            s.run_max,
            s.runs,
            s.dropped,
            s.busy,
            s.waits,
        ];
        let path = [s.run_path, s.idle_run_max];
        for (w, x) in self
            .words
            .iter()
            .zip(v.iter().chain(s.late_hist.iter()).chain(path.iter()))
        {
            w.store(*x, Ordering::Relaxed);
        }
    }
}

/// The motion interrupt sealed frames (`sealed`, with `backlog` sealed
/// frames not finished by the player, ring of `ring`): pend the handler
/// when it waits and something is to be played, or when idle frames fill
/// half the ring (the handler passes them in one run). An idle stream thus
/// costs one entry per `ring / 2` frames.
#[inline(always)]
pub fn kick_needed(waiting: bool, sealed: Sealed, backlog: u32, ring: usize) -> bool {
    waiting && (sealed.work || backlog >= (ring / 2) as u32)
}

/// What the handler left behind when it returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The compare is armed (an event or a frame start).
    Armed(u32),
    /// The next frame is not sealed: nothing armed; kick after a seal.
    Waiting,
}

/// The event interrupt's state (owned by it).
#[derive(Clone, Copy, Debug)]
pub struct Events {
    player: Player,
    t: PlayTiming,
    frame_ticks: u32,
    in_frame: bool,
    /// An event taken from the table and armed, not yet played.
    pending: Option<Event>,
    /// The instant armed (for the entry lateness).
    armed: Option<u32>,
    /// Counter after the last falling STEP edge.
    last_low: u32,
    frame_events: u32,
    reset_seen: u32,
    /// [`LATE_EDGES_US`] in device ticks.
    late_edges: [u32; LATE_EDGES_US.len()],
    /// This run's path (`STATS`).
    path: RunPath,
    /// Statistics (kept when `service` runs with `STATS`).
    pub stats: PlayStats,
}

impl Events {
    /// Playing from absolute frame 0 on a grid of `slot_ticks` device
    /// ticks per slot and `frame_ticks` per frame.
    pub const fn new(slot_ticks: u32, frame_ticks: u32, t: PlayTiming) -> Self {
        Self {
            player: Player::new(0, slot_ticks),
            t,
            frame_ticks,
            in_frame: false,
            pending: None,
            armed: None,
            last_low: 0,
            frame_events: 0,
            reset_seen: 0,
            late_edges: {
                let mut e = [0u32; LATE_EDGES_US.len()];
                let mut i = 0;
                while i < e.len() {
                    #[allow(clippy::indexing_slicing)]
                    {
                        e[i] = LATE_EDGES_US[i].saturating_mul(t.ticks_per_us);
                    }
                    i = i.wrapping_add(1);
                }
                e
            },
            stats: PlayStats {
                events: 0,
                frames: 0,
                late_frames: 0,
                frame_events_max: 0,
                late_max: 0,
                late_hist: [0; LATE_BINS],
                run_max: 0,
                runs: 0,
                dropped: 0,
                busy: 0,
                waits: 0,
                run_path: 0,
                idle_run_max: 0,
            },
            path: RunPath {
                pulses: 0,
                begun: 0,
                skipped: 0,
                dirs: 0,
                capped: false,
                late: false,
                waiting: false,
            },
        }
    }

    /// The player (frame number, waits).
    pub const fn player(&self) -> &Player {
        &self.player
    }

    /// Lock-out (the caller has the interrupt masked and clears the table
    /// right after): forget the armed event. Returns the events dropped.
    pub fn drop_pending(&mut self) -> u32 {
        let n = u32::from(self.pending.take().is_some());
        self.stats.dropped = self.stats.dropped.wrapping_add(n);
        n
    }

    /// The handler body: play what is due, return with the compare armed
    /// or waiting. `STATS`: keep [`Events::stats`] (and publish them to
    /// `shared`); without it only `shared.waiting` and the busy time
    /// ([`PlayStats::busy`], which the overrun guard takes out of the
    /// motion interrupt's cost) are written.
    #[inline(always)]
    pub fn service<
        const STATS: bool,
        const R: usize,
        const S: usize,
        const T: usize,
        const DP: usize,
        IO: EventIo,
    >(
        &mut self,
        table: &Table<R, S, T, DP>,
        io: &mut IO,
        shared: &SharedPlayStats,
    ) -> Outcome {
        let entry = io.now();
        if STATS {
            let req = shared.reset_req.load(Ordering::Relaxed);
            if req != self.reset_seen {
                self.reset_seen = req;
                self.stats.reset_maxima();
            }
            self.stats.runs = self.stats.runs.wrapping_add(1);
            self.path = RunPath::default();
            if let Some(a) = self.armed {
                let late = entry.wrapping_sub(a);
                // A kick (or a spurious entry) before the instant: not a
                // compare entry.
                if (late as i32) >= 0 {
                    self.note_late(late);
                    self.path.late = late >= self.frame_ticks;
                }
            }
        }
        self.armed = None;
        let out = self.run::<STATS, R, S, T, DP, IO>(table, io);
        shared
            .waiting
            .store(out == Outcome::Waiting, Ordering::Relaxed);
        if STATS {
            let run = io.now().wrapping_sub(entry);
            if run > self.stats.run_max {
                self.stats.run_max = run;
                self.path.waiting = out == Outcome::Waiting;
                self.stats.run_path = self.path.pack();
            }
            if self.path.pulses == 0 && run > self.stats.idle_run_max {
                self.stats.idle_run_max = run;
            }
            shared.publish(&self.stats);
        }
        // Busy time in every build, taken last (after the publish).
        let run = io.now().wrapping_sub(entry).wrapping_add(self.t.overhead);
        self.stats.busy = self.stats.busy.wrapping_add(run);
        shared.store_busy(self.stats.busy);
        out
    }

    /// Return with the next entry armed `resume` ticks from now, or at
    /// `due` when that is later (the pulse cap of one run).
    #[inline(always)]
    fn yield_at<const STATS: bool, IO: EventIo>(
        &mut self,
        io: &mut IO,
        due: Option<u32>,
    ) -> Outcome {
        let mut at = io.now().wrapping_add(self.t.resume);
        if let Some(d) = due
            && (d.wrapping_sub(at) as i32) > 0
        {
            at = d;
        }
        if STATS {
            self.path.capped = true;
        }
        io.arm(at);
        if (at.wrapping_sub(io.now()) as i32) <= 0 {
            io.pend();
        }
        self.armed = Some(at);
        Outcome::Armed(at)
    }

    /// One run: at most [`PlayTiming::max_pulses`] pulses and one frame
    /// begun. A frame is begun as soon as the previous one is done (its
    /// DIR words then, DIR setup holds through `Event::due`), so the first
    /// event of a frame is armed directly; an idle frame (nothing to play)
    /// is passed without an entry of its own; a frame not sealed yet
    /// leaves the handler waiting for the motion interrupt's kick. The
    /// tail plays no earlier than the frame start.
    #[inline(always)]
    fn run<
        const STATS: bool,
        const R: usize,
        const S: usize,
        const T: usize,
        const DP: usize,
        IO: EventIo,
    >(
        &mut self,
        table: &Table<R, S, T, DP>,
        io: &mut IO,
    ) -> Outcome {
        let mut pulses = 0u32;
        let mut begun = false;
        loop {
            if !self.in_frame {
                // Idle frames first: one load and one store each, at most
                // the ring per run (only sealed frames are passed).
                if !IO::MARKS_FRAMES && !begun {
                    let n = self.player.pass_idle(table, R as u32);
                    if STATS && n != 0 {
                        self.stats.frames = self.stats.frames.wrapping_add(n);
                        self.path.skipped = self.path.skipped.wrapping_add(n as u8);
                    }
                }
                let Some((start, idle)) = table.sealed(self.player.frame()) else {
                    // Publishes the frame as the one being waited for.
                    let _ = self.player.begin(table, io.now());
                    io.disarm();
                    return Outcome::Waiting;
                };
                // A frame begun in this run already, or the ring of idle
                // frames passed and still one more: return, the rest
                // next entry (`resume` later).
                if begun || (idle && !IO::MARKS_FRAMES) {
                    return self.yield_at::<STATS, IO>(io, None);
                }
                if IO::MARKS_FRAMES && !self.reach(io, start) {
                    return Outcome::Armed(start);
                }
                self.hold_low(io);
                let now = io.now();
                let Some(fs) = self.player.begin(table, now) else {
                    // Sealed a moment ago and not any more: cannot happen
                    // (only `end` clears it); wait for a kick.
                    io.disarm();
                    return Outcome::Waiting;
                };
                for (p, w) in fs.dir.iter().enumerate() {
                    if *w != 0 {
                        io.dir_word(p, *w);
                        if STATS {
                            self.path.dirs = self.path.dirs.wrapping_add(1);
                        }
                    }
                }
                io.frame_marker();
                if STATS {
                    let into = now.wrapping_sub(fs.start) as i32;
                    if into >= self.frame_ticks as i32 {
                        self.stats.late_frames = self.stats.late_frames.wrapping_add(1);
                    }
                    if into > 0 {
                        self.stats.waits = self.stats.waits.wrapping_add(1);
                    }
                    self.path.begun = self.path.begun.wrapping_add(1);
                }
                self.in_frame = true;
                begun = true;
                self.frame_events = 0;
            }
            let ev = match self.pending.take() {
                Some(e) => Some(e),
                None => self.player.next(table),
            };
            match ev {
                Some(ev) => {
                    if pulses >= self.t.max_pulses {
                        self.pending = Some(ev);
                        return self.yield_at::<STATS, IO>(io, Some(ev.due));
                    }
                    if !self.reach(io, ev.due) {
                        self.pending = Some(ev);
                        return Outcome::Armed(ev.due);
                    }
                    self.pulse::<STATS, IO>(io, ev.set);
                    pulses = pulses.wrapping_add(1);
                }
                None => {
                    if self.player.tail_left(table) {
                        let start = self.player.start();
                        if !self.reach(io, start) {
                            return Outcome::Armed(start);
                        }
                        while pulses < self.t.max_pulses {
                            let Some(w) = self.player.tail(table) else {
                                break;
                            };
                            if w != 0 {
                                self.pulse::<STATS, IO>(io, w);
                                pulses = pulses.wrapping_add(1);
                            }
                        }
                        if self.player.tail_left(table) {
                            return self.yield_at::<STATS, IO>(io, None);
                        }
                    }
                    self.player.end(table);
                    self.in_frame = false;
                    if STATS {
                        self.stats.frames = self.stats.frames.wrapping_add(1);
                        self.stats.frame_events_max =
                            self.stats.frame_events_max.max(self.frame_events);
                    }
                }
            }
        }
    }

    /// `true` once the counter has reached `at` (spinning when it is near
    /// or past); `false` with the compare armed at `at`.
    #[inline(always)]
    fn reach<IO: EventIo>(&mut self, io: &mut IO, at: u32) -> bool {
        if at.wrapping_sub(io.now()) as i32 > self.t.near as i32 {
            io.arm(at);
            // Still ahead after the write: the match will come.
            if at.wrapping_sub(io.now()) as i32 > 0 {
                self.armed = Some(at);
                return false;
            }
            io.disarm();
        }
        while at.wrapping_sub(io.now()) as i32 > 0 {}
        true
    }

    /// The low time since the last falling edge.
    #[inline(always)]
    fn hold_low<IO: EventIo>(&self, io: &IO) {
        while io.now().wrapping_sub(self.last_low) < self.t.low {}
    }

    #[inline(always)]
    fn pulse<const STATS: bool, IO: EventIo>(&mut self, io: &mut IO, set: u32) {
        self.hold_low(io);
        io.step_word(set);
        let s = io.now();
        while io.now().wrapping_sub(s) < self.t.high {}
        io.step_word(set.rotate_left(16));
        self.last_low = io.now();
        if STATS {
            self.stats.events = self.stats.events.wrapping_add(1);
            self.frame_events = self.frame_events.wrapping_add(1);
            self.path.pulses = self.path.pulses.saturating_add(1);
        }
    }

    fn note_late(&mut self, late: u32) {
        self.stats.late_max = self.stats.late_max.max(late);
        let mut bin = LATE_EDGES_US.len();
        for (i, e) in self.late_edges.iter().enumerate() {
            if late <= *e {
                bin = i;
                break;
            }
        }
        if let Some(h) = self.stats.late_hist.get_mut(bin) {
            *h = h.wrapping_add(1);
        }
    }
}

#[cfg(test)]
#[path = "step_play_tests.rs"]
mod tests;
