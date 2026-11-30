// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `step_play`: the event handler against a simulated
//! counter and port, on time, held off by a few microseconds and late by
//! whole frames: every step exactly once, in order, pulse and DIR rules
//! kept, lateness counted.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use super::*;
use crate::step_time::{Chord, Filler, Grid, Job, LEAD_TICKS, MotorBits};
extern crate std;
use core::cell::Cell;
use std::vec::Vec;

const R: usize = 8;
const S: usize = 100;
const T: usize = 64;
type Tab = Table<R, S, T, 1>;
const M: usize = 3;
const GRID: Grid = Grid::G0_10KHZ;
const FRAME: u32 = 800;
const TIMING: PlayTiming = PlayTiming::for_tick(8_000_000);

fn bits(m: usize) -> MotorBits {
    MotorBits {
        step: 1 << m,
        dir_port: 0,
        // DIR pin 8 + m high = forward.
        dir_fwd: 1 << (8 + m),
        dir_rev: 1 << (24 + m),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum W {
    Step(u32),
    Dir(u32),
}

/// A counter that advances `cost` ticks per read (the handler's own
/// time), the compare, the writes.
struct Io {
    t: Cell<u32>,
    cost: u32,
    armed: Option<u32>,
    log: Vec<(u32, W)>,
    markers: u32,
}

impl EventIo for Io {
    fn now(&self) -> u32 {
        let v = self.t.get();
        self.t.set(v.wrapping_add(self.cost));
        v
    }
    fn arm(&mut self, at: u32) {
        self.armed = Some(at);
    }
    fn disarm(&mut self) {
        self.armed = None;
    }
    fn pend(&mut self) {
        self.armed = Some(self.t.get());
    }
    fn step_word(&mut self, w: u32) {
        let t = self.now();
        self.log.push((t, W::Step(w)));
    }
    fn dir_word(&mut self, _port: usize, w: u32) {
        let t = self.now();
        self.log.push((t, W::Dir(w)));
    }
    fn frame_marker(&mut self) {
        self.markers += 1;
    }
}

struct Sim {
    table: &'static Tab,
    filler: Filler<M>,
    ev: Events,
    io: Io,
    shared: SharedPlayStats,
    /// Steps handed over per motor (signed).
    want: [i64; M],
    /// (scheduled window start, motor, sign) per sample, for the checks.
    t0: u32,
    kicks: u32,
    /// Most pulses (set writes) in one handler run.
    run_pulses_max: u32,
}

impl Sim {
    fn new(t0: u32, cost: u32) -> Self {
        let mut b = [MotorBits::default(); M];
        for (m, x) in b.iter_mut().enumerate() {
            *x = bits(m);
        }
        let mut s = Self {
            table: std::boxed::Box::leak(std::boxed::Box::new(Tab::new())),
            filler: Filler::new(GRID, b, t0).unwrap(),
            ev: Events::new(GRID.slot_ticks, FRAME, TIMING),
            io: Io {
                t: Cell::new(t0),
                cost,
                armed: None,
                log: Vec::new(),
                markers: 0,
            },
            shared: SharedPlayStats::new(),
            want: [0; M],
            t0,
            kicks: 0,
            run_pulses_max: 0,
        };
        // The board pends the handler once when it starts it: frame 0 is
        // not sealed yet, so it waits for the first seal's kick.
        s.irq(t0);
        assert!(s.shared.waiting.load(Ordering::Relaxed));
        s
    }

    /// The handler runs at `at` (its entry), if the time has not passed
    /// already (a running handler is not re-entered).
    fn irq(&mut self, at: u32) {
        if (at.wrapping_sub(self.io.t.get()) as i32) > 0 {
            self.io.t.set(at);
        }
        self.io.armed = None;
        let e0 = self.ev.stats.events;
        let _ = self
            .ev
            .service::<true, R, S, T, 1, Io>(self.table, &mut self.io, &self.shared);
        self.run_pulses_max = self.run_pulses_max.max(self.ev.stats.events - e0);
    }

    /// Run motion ticks `k0..k1` with `steps(k, m)` per sample; the
    /// handler enters `delay(k)` ticks after each armed instant, and not
    /// at all while `blocked(t)`.
    fn run(
        &mut self,
        k0: u32,
        k1: u32,
        steps: impl Fn(u32, usize) -> i32,
        delay: impl Fn(u32) -> u32,
        blocked: impl Fn(u32) -> bool,
    ) {
        let lead = LEAD_TICKS * FRAME;
        for k in k0..k1 {
            let now = self.t0 + k * FRAME;
            // Events armed before this tick's entry.
            self.drain_until(now, &delay, &blocked);
            if (now.wrapping_sub(self.io.t.get()) as i32) > 0 {
                self.io.t.set(now);
            }
            let tick = self.io.t.get();
            // The samples evaluated this tick: instant now + lead (one per
            // motor per tick, phase 0 and a phase of a third tick).
            let mut jobs = Vec::new();
            for m in 0..M {
                let n = steps(k, m);
                if n == 0 {
                    continue;
                }
                self.want[m] += i64::from(n);
                let phase = (m as u32 * FRAME) / 3;
                jobs.push(Job {
                    motor: m as u8,
                    steps: n,
                    // Even spacing: frac 0, d1 = n steps per tick.
                    chord: Chord::from_q55(0, i64::from(n) << kiseki_motion_eval::FRAC_BITS),
                    at: tick.wrapping_add(lead).wrapping_add(phase),
                });
            }
            self.filler.fill(self.table, &jobs, tick);
            let sealed = self.filler.seal(self.table, tick.wrapping_add(lead), tick);
            let backlog = self.filler.backlog(self.table);
            let waiting = self.shared.waiting.load(Ordering::Relaxed);
            if kick_needed(waiting, sealed, backlog, R) && !blocked(tick) {
                self.kicks += 1;
                // The kick.
                let t = self.io.t.get();
                self.irq(t);
            }
        }
    }

    fn drain_until(
        &mut self,
        until: u32,
        delay: &impl Fn(u32) -> u32,
        blocked: &impl Fn(u32) -> bool,
    ) {
        while let Some(a) = self.io.armed {
            let mut at = a.wrapping_add(delay(a));
            while blocked(at) {
                at = at.wrapping_add(1);
            }
            if (until.wrapping_sub(at) as i32) <= 0 {
                break;
            }
            self.irq(at);
        }
        // A handler held off past the tick start runs when unblocked (its
        // flag stays set).
    }

    /// Every write in order: (time, motor, sign) per step; checks the
    /// pulse and DIR rules on the way.
    fn steps_played(&self) -> Vec<(u32, usize, i8)> {
        let mut out = Vec::new();
        let mut dir_level = [None::<bool>; M];
        let mut dir_at = [0u32; M];
        let mut high: Option<(u32, u32)> = None;
        let mut last_fall: Option<u32> = None;
        for &(t, w) in &self.io.log {
            match w {
                W::Dir(d) => {
                    assert!(high.is_none(), "DIR written during a pulse");
                    if let Some(f) = last_fall {
                        assert!(t.wrapping_sub(f) >= TIMING.low, "DIR hold {t} after {f}");
                    }
                    for m in 0..M {
                        if d & (1 << (8 + m)) != 0 {
                            dir_level[m] = Some(true);
                            dir_at[m] = t;
                        }
                        if d & (1 << (24 + m)) != 0 {
                            dir_level[m] = Some(false);
                            dir_at[m] = t;
                        }
                    }
                }
                W::Step(s) if s & 0xFFFF != 0 => {
                    assert!(high.is_none(), "set while high");
                    if let Some(f) = last_fall {
                        assert!(t.wrapping_sub(f) >= TIMING.low, "low time");
                    }
                    for m in 0..M {
                        if s & (1 << m) != 0 {
                            let lv = dir_level[m].expect("step before any DIR write");
                            assert!(
                                t.wrapping_sub(dir_at[m]) >= GRID.slot_ticks,
                                "DIR setup of motor {m}: {} ticks",
                                t.wrapping_sub(dir_at[m])
                            );
                            out.push((t, m, if lv { 1 } else { -1 }));
                        }
                    }
                    high = Some((t, s));
                }
                W::Step(r) => {
                    let (t1, s) = high.take().expect("reset without set");
                    assert_eq!(r, s.rotate_left(16));
                    assert!(t.wrapping_sub(t1) >= TIMING.high, "high time");
                    last_fall = Some(t);
                }
            }
        }
        assert!(high.is_none(), "left high");
        out
    }

    fn check_counts(&self) -> Vec<(u32, usize, i8)> {
        let p = self.steps_played();
        for m in 0..M {
            let got: i64 = p.iter().filter(|x| x.1 == m).map(|x| i64::from(x.2)).sum();
            assert_eq!(got, self.want[m], "motor {m}");
        }
        for w in p.windows(2) {
            assert!(w[1].0.wrapping_sub(w[0].0) as i32 >= 0, "out of order");
        }
        p
    }
}

fn profile(k: u32, m: usize) -> i32 {
    // Accelerate, cruise with a reversal of motor 2, stop.
    match (k, m) {
        (0..=1, _) => 0,
        (2..=40, 0) => 1 + (k as i32 - 2) / 4,
        (2..=40, 1) => 3,
        (2..=20, 2) => 2,
        (21..=40, 2) => -2,
        _ => 0,
    }
}

#[test]
fn on_time_plays_every_step_in_its_slot() {
    let mut s = Sim::new(1_000, 1);
    s.run(0, 60, profile, |_| 2, |_| false);
    let p = s.check_counts();
    assert!(!p.is_empty());
    let st = s.ev.stats;
    // Each begun frame marked (idle ones are passed unmarked); entries 2
    // ticks late are in the first bin.
    assert!(s.io.markers <= st.frames && s.io.markers > 0);
    assert_eq!(st.late_frames, 0);
    assert_eq!(st.late_hist[1..], [0; LATE_BINS - 1]);
    assert!(st.late_hist[0] > 0);
    assert!(st.late_max <= 2 + 1);
    // No frame begun after its start but frame 0 (the filler starts it
    // at the first tick itself): each was sealed (and kicked) in time.
    assert!(st.waits <= 1, "{}", st.waits);
    assert!(s.run_pulses_max <= TIMING.max_pulses);
    // Pulses spread inside the frames, not bursts: no two set writes of
    // one motor closer than the spacing of two slots minus the handler.
    for m in 0..M {
        let t: Vec<u32> = p.iter().filter(|x| x.1 == m).map(|x| x.0).collect();
        for w in t.windows(2) {
            assert!(w[1] - w[0] >= GRID.slot_ticks, "motor {m}: {w:?}");
        }
    }
    let shared = s.shared.snapshot();
    assert_eq!(shared.events, st.events);
    assert_eq!(shared.late_hist, st.late_hist);
}

#[test]
fn held_off_entries_are_counted_and_still_play() {
    // (Up to 12.5 us on every entry; the measured longest thread-mode
    // critical section is about 12 us, and it is not on every entry. A
    // hold-off far above that on every entry starves the capped runs: the
    // ring fills and the fill latches the lost-step fault.)
    for d in [0u32, 7, 12, 20, 40, 100] {
        let mut s = Sim::new(5_000, 1);
        // Every entry held off by `d`: at the largest delays the runs of
        // `max_pulses` fall behind during the move and catch up after it.
        s.run(0, 120, profile, move |_| d, |_| false);
        assert_eq!(s.filler.stats.lost, 0, "delay {d}");
        s.check_counts();
        let st = s.ev.stats;
        let bin = LATE_EDGES_US
            .iter()
            .position(|e| d < e * 8)
            .unwrap_or(LATE_EDGES_US.len());
        assert!(st.late_hist[bin] > 0, "delay {d}: {:?}", st.late_hist);
        assert!(st.late_max >= d, "delay {d}");
    }
}

#[test]
fn late_by_frames_plays_back_to_back_in_order() {
    // The handler is held off for 1, 2 and 4 whole frames in the middle
    // of the move (a masked section that long cannot happen; the
    // behaviour must still be exact).
    for frames in [1u32, 2, 4] {
        let mut s = Sim::new(77, 1);
        let t0 = 77 + 20 * FRAME;
        let t1 = t0 + frames * FRAME;
        s.run(
            0,
            70,
            profile,
            |_| 1,
            move |t| (t.wrapping_sub(t0) as i32) >= 0 && (t1.wrapping_sub(t) as i32) > 0,
        );
        let p = s.check_counts();
        assert!(s.ev.stats.late_frames >= frames.min(2) - 1, "{frames}");
        // Nothing played inside the blocked window.
        assert!(
            p.iter()
                .all(|x| (x.0.wrapping_sub(t0) as i32) < 0 || (x.0.wrapping_sub(t1) as i32) >= 0),
            "played while held off"
        );
        assert!(s.ev.stats.late_max >= frames * FRAME / 2);
        assert_eq!(s.filler.stats.lost, 0);
    }
}

#[test]
fn waits_for_an_unsealed_frame_then_resumes_when_kicked() {
    // The motion side stops sealing for three ticks (a stalled motion
    // interrupt): the handler waits (nothing armed) and is kicked after
    // the next seal; counts stay exact.
    let mut s = Sim::new(9, 1);
    s.run(0, 20, profile, |_| 1, |_| false);
    // Skip three motion ticks: time passes, the handler drains.
    let late = 9 + 23 * FRAME;
    s.drain_until(late, &|_| 1, &|_| false);
    assert!(s.shared.waiting.load(Ordering::Relaxed));
    assert!(s.io.armed.is_none());
    s.run(23, 70, profile, |_| 1, |_| false);
    s.check_counts();
    assert!(s.ev.player().waits >= 1);
}

#[test]
fn drop_pending_then_clear_drops_and_resumes() {
    let mut s = Sim::new(3, 1);
    s.run(0, 15, profile, |_| 1, |_| false);
    // Lock-out with the interrupt masked: the armed event and the table
    // go; the handler passes the emptied frames.
    let had = s.ev.drop_pending();
    let gone = s.filler.clear(s.table);
    assert!(had + gone > 0);
    let mark = s.io.log.len();
    // The compare stays armed for the dropped event: that entry finds the
    // frame empty and goes on to the next frame.
    s.run(15, 30, |_, _| 0, |_| 1, |_| false);
    // No step after the clear.
    assert!(
        s.io.log[mark..]
            .iter()
            .all(|x| !matches!(x.1, W::Step(w) if w & 0xFFFF != 0))
    );
    assert_eq!(s.ev.stats.dropped, had);
}

/// Idle frames cost no entries of their own: the kick comes when half the
/// ring is idle and sealed, and one run passes them all.
#[test]
fn idle_frames_need_no_entries() {
    let mut s = Sim::new(500, 1);
    s.run(0, 400, |_, _| 0, |_| 1, |_| false);
    let st = s.ev.stats;
    assert!(st.frames >= 390, "{}", st.frames);
    // One entry per R / 2 frames (plus the boot entry).
    assert!(st.runs <= 400 / (R as u32 / 2) + 2, "{} entries", st.runs);
    assert_eq!(st.events, 0);
}

/// Entries follow events, not frames: a sparse stream (one step every
/// few frames) costs at most an entry per event plus one kick per frame
/// with work; the "begun after its start" count stays at the boot frame.
#[test]
fn entries_follow_events_not_frames() {
    let mut s = Sim::new(700, 1);
    let sparse =
        |k: u32, m: usize| i32::from(m == 0 && (2..300).contains(&k) && k.is_multiple_of(5));
    s.run(0, 320, sparse, |_| 1, |_| false);
    s.check_counts();
    let st = s.ev.stats;
    assert_eq!(st.events, 59);
    assert!(
        st.runs <= 2 * st.events + 320 / (R as u32 / 2) + 2,
        "{} entries for {} events",
        st.runs,
        st.events
    );
    assert!(st.waits <= 1);
}

/// The per-run cap: a dense stream played on time and after the handler
/// was held off for two frames: no run plays more than `max_pulses`
/// pulses, the rest follow in later runs, counts exact.
#[test]
fn runs_are_capped_and_catch_up() {
    let dense = |k: u32, m: usize| {
        if (2..60).contains(&k) {
            [4, -3, 2][m]
        } else {
            0
        }
    };
    for frames in [0u32, 2] {
        let mut s = Sim::new(11, 1);
        let t0 = 11 + 20 * FRAME;
        let t1 = t0 + frames * FRAME;
        s.run(
            0,
            90,
            dense,
            |_| 1,
            move |t| (t.wrapping_sub(t0) as i32) >= 0 && (t1.wrapping_sub(t) as i32) > 0,
        );
        s.check_counts();
        assert!(
            s.run_pulses_max <= TIMING.max_pulses,
            "{}",
            s.run_pulses_max
        );
        let path = RunPath::unpack(s.ev.stats.run_path);
        assert!(
            u32::from(path.pulses) <= TIMING.max_pulses && path.begun <= 1,
            "{path:?}"
        );
        assert_eq!(s.filler.stats.lost, 0);
        assert!(s.filler.stats.merged > 0, "budget never reached");
    }
}

/// The limit derivation and the cost bound it promises.
#[test]
fn g0_limits_follow_from_the_cost_model() {
    let l = G0_TIMED;
    assert_eq!(l.share, 300);
    assert!(l.frame_cost <= l.share);
    assert_eq!(l.events, u32::from(Grid::G0_10KHZ.budget));
    assert_eq!(l.steps_per_tick, l.rounds - 2);
    assert_eq!(TIMING.max_pulses, l.chunk);
    const { assert!(TIMING.resume > TIMING.near) };
    // At 10 kHz.
    assert_eq!(l.steps_per_s(10_000), l.steps_per_tick * 10_000);
    std::println!(
        "G0 timed: {l:?}, {} steps/s per motor",
        l.steps_per_s(10_000)
    );
    let w = RunPath {
        pulses: 2,
        begun: 1,
        skipped: 4,
        dirs: 2,
        capped: true,
        late: false,
        waiting: true,
    };
    assert_eq!(RunPath::unpack(w.pack()), w);
}

#[test]
fn g0_limit_from_the_tick_cost() {
    // The numbers of the doc comments (fix round B2): the handler alone
    // carries 4 steps per tick, the tick with four motors at 4 does not
    // fit the period (the profile c failure), at 2 it does.
    assert_eq!(G0_TIMED.steps_per_tick, 4);
    let c4 = tick_cost(G0_COST, G0_FILL, 4, 4, 3, 2);
    assert!(c4 > 800, "{c4}");
    let l = g0_timed(4);
    assert_eq!(l.steps_per_tick, 2, "{l:?}");
    assert!(l.tick_cost <= 800);
    assert!(tick_cost(G0_COST, G0_FILL, 4, 3, 3, 2) > 800);
    // One motor (a toolhead board): the handler's limit stands.
    assert_eq!(g0_timed(1).steps_per_tick, 4);
    // Monotonic in the step count and the motor count.
    for m in 1..=4 {
        for s in 0..8 {
            assert!(
                tick_cost(G0_COST, G0_FILL, m, s, 3, 2)
                    <= tick_cost(G0_COST, G0_FILL, m, s + 1, 3, 2)
            );
            assert!(
                tick_cost(G0_COST, G0_FILL, m, s, 3, 2)
                    <= tick_cost(G0_COST, G0_FILL, m + 1, s, 3, 2)
            );
        }
    }
}

#[test]
fn idle_frames_are_passed_in_one_cheap_run() {
    let table: Table<8, 100, 64, 2> = Table::new();
    let grid = crate::step_time::Grid::G0_10KHZ;
    let Some(mut f) =
        crate::step_time::Filler::<2>::new(grid, [crate::step_time::MotorBits::default(); 2], 0)
    else {
        panic!("filler");
    };
    // Seal six idle frames.
    let s = f.seal(&table, 6 * 800, 0);
    assert_eq!(s.frames, 6);
    assert!(!s.work);
    let mut p = crate::step_time::Player::new(0, grid.slot_ticks);
    assert_eq!(p.pass_idle(&table, 4), 4);
    assert_eq!(p.frame(), 4);
    assert_eq!(p.pass_idle(&table, 8), 2);
    assert_eq!(p.frame(), 6);
    // Frame 6 is not sealed: nothing passed.
    assert_eq!(p.pass_idle(&table, 8), 0);
}

#[test]
fn busy_pairs_never_straddle_a_run() {
    let s = SharedPlayStats::new();
    let t = core::cell::Cell::new(100u32);
    // A "run" lands between the busy load and the counter read on the
    // first try: the pair is re-read.
    let calls = core::cell::Cell::new(0u32);
    let (tick, b) = s.busy_at(|| {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            s.store_busy(50);
            t.set(t.get() + 50);
        }
        t.get()
    });
    assert_eq!((tick, b), (150, 50));
}
