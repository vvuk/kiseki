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
//! Frames: at a frame start the DIR words of the frame are written to
//! their ports right after [`Player::begin`] (which takes the write time,
//! so every event of the frame is due at least one slot later: DIR
//! setup), then the frame's events in slot order, then its burst tail
//! back to back, then [`Player::end`]. The next frame is armed at its
//! start ([`Table::sealed_start`]); a frame not sealed at that point
//! leaves the handler waiting ([`Outcome::Waiting`]): the motion
//! interrupt kicks (pends) it after its next seal.
//!
//! **Late.** An event whose `due` has passed fires at once; so does a
//! frame whose start has passed. A handler late by one or more frames
//! therefore plays the frames in order, back to back, as fast as the
//! pulse and DIR rules allow (each frame's `due`s lie in the past; DIR
//! setup still holds through `Event::due`), never skipping or replaying
//! a bit. The loop ends when no sealed frame is left (at most the ring),
//! so a late handler runs at most the ring's worth of pulses at once.
//! Nothing is ever dropped here except by [`Events::drop_pending`]
//! (lock-outs, with the interrupt masked).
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
//! begun a whole frame or more late, most events in one frame, entry
//! lateness of compare entries (counter at entry minus the armed instant:
//! interrupt entry latency plus whatever held the interrupt off) as a
//! maximum and a histogram ([`LATE_EDGES_US`]), the longest handler run.

use crate::step_time::{Event, Player, Table};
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
    /// A frame begins (the bench's analyser marker; default nothing).
    #[inline(always)]
    fn frame_marker(&mut self) {}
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
}

impl PlayTiming {
    /// The G0 at an 8 MHz device tick: high and low as `step::emit`
    /// (`step::StepTiming::for_tick`: 3 ticks, at least 250 ns), spin
    /// below 2 us (16 ticks).
    pub const fn for_tick(tick_hz: u32) -> Self {
        let t = crate::step::StepTiming::for_tick(tick_hz);
        let us = tick_hz / 1_000_000;
        Self {
            high: t.high_ticks,
            low: t.low_ticks,
            near: us.saturating_mul(2),
            ticks_per_us: if us == 0 { 1 } else { us },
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
    /// Frames not sealed when the player reached them ([`Player::waits`]).
    pub waits: u32,
}

impl PlayStats {
    /// Maxima to zero (a new window).
    pub fn reset_maxima(&mut self) {
        self.frame_events_max = 0;
        self.late_max = 0;
        self.run_max = 0;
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

const SHARED_WORDS: usize = 10 + LATE_BINS;
const HIST0: usize = 10;
const BUSY: usize = 8;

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
        for (w, x) in self.words.iter().zip(v.iter().chain(s.late_hist.iter())) {
            w.store(*x, Ordering::Relaxed);
        }
    }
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
    /// `shared`); without it only `shared.waiting` is written.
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
            if let Some(a) = self.armed {
                let late = entry.wrapping_sub(a);
                // A kick (or a spurious entry) before the instant: not a
                // compare entry.
                if (late as i32) >= 0 {
                    self.note_late(late);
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
            self.stats.run_max = self.stats.run_max.max(run);
            self.stats.busy = self.stats.busy.wrapping_add(run);
            self.stats.waits = self.player.waits;
            shared.publish(&self.stats);
        }
        out
    }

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
        loop {
            if !self.in_frame {
                let Some(start) = table.sealed_start(self.player.frame()) else {
                    // Counts the wait (once per frame) and publishes the
                    // frame as the one being waited for.
                    let _ = self.player.begin(table, io.now());
                    io.disarm();
                    return Outcome::Waiting;
                };
                if !self.reach(io, start) {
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
                    }
                }
                io.frame_marker();
                if STATS && now.wrapping_sub(fs.start) as i32 >= self.frame_ticks as i32 {
                    self.stats.late_frames = self.stats.late_frames.wrapping_add(1);
                }
                self.in_frame = true;
                self.frame_events = 0;
            }
            let ev = match self.pending.take() {
                Some(e) => Some(e),
                None => self.player.next(table),
            };
            match ev {
                Some(ev) => {
                    if !self.reach(io, ev.due) {
                        self.pending = Some(ev);
                        return Outcome::Armed(ev.due);
                    }
                    self.pulse::<STATS, IO>(io, ev.set);
                }
                None => {
                    while let Some(w) = self.player.tail(table) {
                        if w != 0 {
                            self.pulse::<STATS, IO>(io, w);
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
        }
    }

    fn note_late(&mut self, late: u32) {
        self.stats.late_max = self.stats.late_max.max(late);
        let mut bin = LATE_EDGES_US.len();
        for (i, e) in LATE_EDGES_US.iter().enumerate() {
            if late <= e.wrapping_mul(self.t.ticks_per_us) {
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
