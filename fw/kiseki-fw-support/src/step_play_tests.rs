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
        let _ = self
            .ev
            .service::<true, R, S, T, 1, Io>(self.table, &mut self.io, &self.shared);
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
            if sealed > 0 && self.shared.waiting.load(Ordering::Relaxed) && !blocked(tick) {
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
    // Each frame start marked; entries 2 ticks late are in the first bin.
    assert_eq!(st.frames, s.io.markers);
    assert_eq!(st.late_frames, 0);
    assert_eq!(st.late_hist[1..], [0; LATE_BINS - 1]);
    assert!(st.late_hist[0] > 0);
    assert!(st.late_max <= 2 + 1);
    // Only the wait for frame 0 at start.
    assert_eq!(s.ev.player().waits, 1);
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
    for d in [0u32, 7, 12, 20, 40, 100, 300] {
        let mut s = Sim::new(5_000, 1);
        s.run(0, 60, profile, move |_| d, |_| false);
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
