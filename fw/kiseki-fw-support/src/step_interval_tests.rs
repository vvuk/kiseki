// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `step_interval`: the arithmetic pinned against exact values
//! and the evaluator, then seeded runs of filler + player on a virtual
//! counter (lateness, coincident motors, full queues, lock-out).
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use super::*;
extern crate std;
use core::cell::Cell;
use kiseki_motion_eval::{Evaluator, FRAC_BITS, ONE as Q55, Prepared};
use std::vec::Vec;

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}
fn unit(s: &mut u64) -> f64 {
    (rng(s) >> 11) as f64 / (1u64 << 53) as f64
}

/// Motion tick of the generic harness, device ticks (800: the mechanism
/// tests are period independent and several tolerances are tuned to it;
/// the advertised limits are checked at `G0_TIMED_PERIOD`).
const T: u32 = 800;

#[test]
fn chord_from_evaluator_terms() {
    let c = Chord::from_q55(Q55 / 4, 3 * Q55 / 2);
    assert_eq!(c.frac, ONE / 4);
    assert_eq!(c.d1, 3 * ONE as i32 / 2);
    let c = Chord::from_q55(0, -(Q55 / 2));
    assert_eq!(c.d1, -(ONE as i32 / 2));
    let c = Chord::from_q55(Q55 - 1, kiseki_motion_eval::D1_LIMIT);
    assert_eq!(c.d1, 127 << 24);
    assert_eq!(c.frac, ONE - 1);
}

/// Exact crossing u_i of step `i` (1-based) of a sample from Q.55 `frac`
/// with Q.55 `d1`, by the evaluator's floor.
fn exact_u(frac: i64, d1: i64, i: i64) -> f64 {
    let f = frac as f64 / Q55 as f64;
    let d = (d1 as f64 / Q55 as f64).abs();
    if d1 > 0 {
        (i as f64 - f) / d
    } else {
        (i as f64 - 1.0 + f) / d
    }
}

/// The nominal step times of an entry (Q.16 device ticks from `at`).
fn nominal(e: &Entry, at: u32) -> Vec<f64> {
    let mut v = Vec::new();
    let mut t = f64::from(e.first.wrapping_sub(at)) + f64::from(e.frac) / 65536.0;
    for _ in 0..e.steps.unsigned_abs() {
        v.push(t);
        t += f64::from(e.interval) / 65536.0;
    }
    v
}

/// The crossing convention against `Evaluator`: the entry's nominal step
/// times are the exact crossings times T, within the reciprocal's error
/// (2^-12 relative, plus the Q.24 chord) and one Q.16 unit, in both
/// directions and from integer positions.
#[test]
fn crossing_convention_matches_the_evaluator_floor() {
    let mut s = 7u64;
    let mut f: Filler<1> = Filler::new(T, TIMING).unwrap();
    let mut worst = 0f64;
    for case in 0..20_000 {
        // Terms on the Q.24 grid (low 31 bits zero): exact in the chord.
        let frac = if case % 7 == 0 {
            0
        } else {
            (rng(&mut s) as i64 & ((1 << 24) - 1)) << 31
        };
        let mag = (rng(&mut s) % (40 << 24)) as i64 + 1;
        let d1 = if case % 2 == 0 {
            mag << 31
        } else {
            -(mag << 31)
        };
        let mut e = Evaluator::new(i128::from(frac) + (i128::from(case) << FRAC_BITS));
        e.load_prepared(&Prepared {
            d1,
            d2: 0,
            d3: 0,
            duration: 1,
        })
        .unwrap();
        let n = e.advance();
        let (fr, d) = e.chord_before_last();
        assert_eq!((fr, d), (frac, d1));
        if n == 0 {
            continue;
        }
        let at = 1000u32.wrapping_mul(case);
        let en = f.entry(0, n, Chord::from_q55(fr, d), at).unwrap();
        assert_eq!(i32::from(en.steps), n);
        assert_eq!(en.end, at.wrapping_add(T));
        for (i, t) in nominal(&en, at).into_iter().enumerate() {
            let u = exact_u(frac, d1, i as i64 + 1);
            assert!((0.0..=1.0 + 1e-12).contains(&u), "u {u} outside the tick");
            let want = u * f64::from(T);
            let err = (t - want).abs();
            let tol = want * (2f64.powi(-12) + 2f64.powi(-15)) + 0.05;
            assert!(err <= tol, "case {case} step {i}: {t} want {want}");
            worst = worst.max(err);
        }
    }
    assert!(worst < 0.25, "worst {worst} device ticks");
}

/// From an integer position the first backward step is at u = 0 and the
/// first forward step at u = 1 / d1; the last at exactly u = 1 stays in
/// the window.
#[test]
fn integer_start_convention() {
    let mut f: Filler<1> = Filler::new(T, TIMING).unwrap();
    let e = f
        .entry(
            0,
            -2,
            Chord {
                frac: 0,
                d1: -(ONE as i32) * 2,
            },
            0,
        )
        .unwrap();
    assert_eq!((e.first, e.frac), (0, 0));
    assert_eq!((e.interval + 0x8000) >> 16, T / 2);
    let e = f
        .entry(
            0,
            2,
            Chord {
                frac: 0,
                d1: ONE as i32 * 2,
            },
            0,
        )
        .unwrap();
    assert_eq!(e.first, T / 2);
    let n = nominal(&e, 0);
    assert!((n[1] - f64::from(T)).abs() < 0.1, "{n:?}");
}

/// The 32-bit reciprocal along accelerating speeds: kept, Newton or
/// reseeded, the interval is never off by more than 2^-12 relative plus
/// the mantissa's 2^-15.
#[test]
fn reciprocal_accuracy_and_kinds() {
    let mut s = 99u64;
    let mut kinds = [0u32; 4];
    let mut worst_rel = 0f64;
    for _ in 0..200 {
        let mut r = Recip::default();
        let mut d = (rng(&mut s) % (100 << 24)) as f64 + f64::from(1u32 << 24);
        let acc = (unit(&mut s) - 0.5) * d * 0.02;
        for _ in 0..500 {
            d = (d + acc).clamp(f64::from(1u32 << 24), 127.0 * 16_777_216.0);
            let di = d as u32;
            let k = r.update(di);
            kinds[k as usize] += 1;
            let exact = f64::from(T) * 2f64.powi(40) / f64::from(di);
            let rel = (f64::from(r.interval(T)) - exact).abs() / exact;
            worst_rel = worst_rel.max(rel);
        }
    }
    assert!(
        worst_rel <= 2f64.powi(-12) + 2f64.powi(-15),
        "rel {worst_rel}"
    );
    assert!(kinds[RecipKind::Kept as usize] > 0);
    assert!(kinds[RecipKind::Newton as usize] > 0);
    assert!(kinds[RecipKind::Reseed as usize] >= 200);
    let mut r = Recip::default();
    assert_eq!(r.update(SLOW_D1), RecipKind::Slow);
    assert_eq!(r.update(10 << 24), RecipKind::Reseed);
    assert_eq!(r.update(10 << 24), RecipKind::Kept);
    // Below one step per tick: no interval (one step per sample).
    assert_eq!(r.update((1 << 24) - (1 << 20)), RecipKind::Reseed);
    assert_eq!(r.interval(T), u32::MAX);
}

// ------------------------------------------------------------ harness

/// A virtual counter: every read costs `cost` device ticks (the handler's
/// own time), waits jump.
struct VIo {
    t: Cell<u32>,
    cost: u32,
    armed: Option<u32>,
    pended: bool,
    /// (time, word) of every STEP write.
    steps: Vec<(u32, u32)>,
    /// (time, port, word) of every DIR write.
    dirs: Vec<(u32, usize, u32)>,
    /// Write order: `true` a DIR write (times can wrap).
    order: Vec<bool>,
}

impl VIo {
    fn new(t: u32, cost: u32) -> Self {
        Self {
            t: Cell::new(t),
            cost,
            armed: None,
            pended: false,
            steps: Vec::new(),
            dirs: Vec::new(),
            order: Vec::new(),
        }
    }
    fn set(&self, t: u32) {
        if (t.wrapping_sub(self.t.get()) as i32) > 0 {
            self.t.set(t);
        }
    }
}

impl StepIo for VIo {
    fn now(&self) -> u32 {
        let t = self.t.get();
        self.t.set(t.wrapping_add(self.cost));
        t
    }
    fn wait_until(&mut self, at: u32) {
        self.set(at);
    }
    fn arm(&mut self, at: u32) {
        self.armed = Some(at);
    }
    fn disarm(&mut self) {
        self.armed = None;
    }
    fn pend(&mut self) {
        self.pended = true;
    }
    fn step_word(&mut self, w: u32) {
        self.steps.push((self.t.get(), w));
        self.order.push(false);
    }
    fn dir_word(&mut self, port: usize, w: u32) {
        self.dirs.push((self.t.get(), port, w));
        self.order.push(true);
    }
}

fn bits(m: usize) -> MotorBits {
    MotorBits {
        step: 1 << m,
        dir_port: 0,
        dir_fwd: 1 << m,
        dir_rev: 1 << (16 + m),
    }
}

const TIMING: PlayTiming = PlayTiming::for_tick(8_000_000);

/// One motor sample as queued: window start, steps, exact chord.
#[derive(Clone, Copy, Debug)]
struct Sample {
    at: u32,
    steps: i32,
    frac: i64,
    d1: i64,
}

struct Run<const M: usize> {
    evals: [Evaluator; M],
    segs: [Vec<Prepared>; M],
    next: [u32; M],
    filler: Filler<M>,
    q: &'static Queues<M>,
    player: Player<M>,
    shared: &'static SharedPlayStats,
    io: VIo,
    /// The handler runs this many device ticks after its armed instant.
    lag: u32,
    /// The handler is held off (no entry at all) for these motion ticks.
    stall: core::ops::Range<u32>,
    samples: [Vec<Sample>; M],
    tick: u32,
    pends: u32,
}

fn leak<X>(x: X) -> &'static X {
    std::boxed::Box::leak(std::boxed::Box::new(x))
}

impl<const M: usize> Run<M> {
    fn new(t0: u32, segs: [Vec<Prepared>; M]) -> Self {
        let mut b = [MotorBits::default(); M];
        for (i, x) in b.iter_mut().enumerate() {
            *x = bits(i);
        }
        Self {
            evals: [const { Evaluator::new(0) }; M],
            segs,
            next: [t0; M],
            filler: Filler::new(T, TIMING).unwrap(),
            q: leak(Queues::new()),
            player: Player::new(b, TIMING),
            shared: leak(SharedPlayStats::new()),
            io: VIo::new(t0, 1),
            lag: 0,
            stall: 0..0,
            samples: [const { Vec::new() }; M],
            tick: 0,
            pends: 0,
        }
    }

    /// One motion tick at `now`: evaluate `LEAD_TICKS` ahead, fill, then
    /// let the handler run up to the next tick (`jitter`: this tick's
    /// entry lateness).
    fn tick(&mut self, now: u32) {
        // The handler outranks the motion tick: what was due before this
        // (possibly late) entry has been played.
        if !self.stall.contains(&self.tick) {
            self.play_until(now);
        }
        self.io.set(now);
        let due = now.wrapping_add(LEAD_TICKS * T);
        let mut pend = false;
        for i in 0..M {
            while (due.wrapping_sub(self.next[i]) as i32) >= 0 {
                if self.evals[i].is_idle() {
                    if self.segs[i].is_empty() {
                        break;
                    }
                    let p = self.segs[i].remove(0);
                    self.evals[i].load_prepared(&p).unwrap();
                }
                let n = self.evals[i].advance();
                if n != 0 {
                    let (f, d) = self.evals[i].chord_before_last();
                    self.samples[i].push(Sample {
                        at: self.next[i],
                        steps: n,
                        frac: f,
                        d1: d,
                    });
                    pend |= self
                        .filler
                        .push(self.q, i, n, Chord::from_q55(f, d), self.next[i]);
                }
                self.next[i] = self.next[i].wrapping_add(T);
            }
        }
        let arm = self.filler.tick_end(self.q, now);
        let stalled = self.stall.contains(&self.tick);
        self.tick += 1;
        if !stalled {
            // Events during the fill (the handler preempts it).
            self.play_until(now.wrapping_add(50));
            self.io.set(now.wrapping_add(50));
        }
        // The arm owed, with the handler held off (it cannot run inside).
        if let Some(a) = arm {
            self.q.arm_idle(&mut self.io, a);
            if self.io.pended {
                self.pends += 1;
            }
        }
        let _ = pend;
    }

    fn play_until(&mut self, horizon: u32) {
        loop {
            let stalled = self.stall.contains(&self.tick.wrapping_sub(1)) && self.tick > 0;
            let at = if self.io.pended && !stalled {
                self.io.pended = false;
                self.io.t.get()
            } else if let Some(a) = self.io.armed {
                let a = a.wrapping_add(self.lag);
                if (a.wrapping_sub(horizon) as i32) >= 0 {
                    break;
                }
                a
            } else {
                break;
            };
            self.io.set(at);
            self.io.armed = None;
            self.player
                .service::<STATS_FULL, M, VIo>(self.q, &mut self.io, self.shared);
        }
    }

    fn run(&mut self, t0: u32, ticks: u32, jitter: u32, seed: u64) {
        let mut s = seed;
        for k in 0..ticks {
            let j = if jitter == 0 {
                0
            } else {
                (rng(&mut s) % u64::from(jitter)) as u32
            };
            self.tick(t0.wrapping_add(k * T).wrapping_add(j));
        }
        // Drain: the handler finishes what is queued.
        let end = t0.wrapping_add((ticks + 4) * T);
        self.io.pended = true;
        self.play_until(end.wrapping_add(1 << 20));
    }
}

/// Per motor: (time of the set write, direction on the DIR pin).
fn emitted<const M: usize>(r: &Run<M>) -> [Vec<(u32, i8)>; M] {
    let mut out: [Vec<(u32, i8)>; M] = [const { Vec::new() }; M];
    let mut dir = [0i8; M];
    let (mut si, mut di) = (0, 0);
    let s = &r.io.steps;
    let d = &r.io.dirs;
    // In write order.
    for &is_dir in &r.io.order {
        if is_dir {
            for (m, x) in dir.iter_mut().enumerate() {
                if d[di].2 & bits(m).dir_fwd != 0 {
                    *x = 1;
                }
                if d[di].2 & bits(m).dir_rev != 0 {
                    *x = -1;
                }
            }
            di += 1;
            continue;
        }
        let (t, w) = s[si];
        // Set writes only (the reset word has the high halves).
        if w & 0xFFFF != 0 {
            for m in 0..M {
                if w & bits(m).step != 0 {
                    out[m].push((t, dir[m]));
                }
            }
        }
        si += 1;
    }
    out
}

#[derive(Debug, Default)]
struct Check {
    steps: u32,
    worst_early: f64,
    worst_late: f64,
}

/// Every queued step emitted once in order with the right direction, the
/// pulse, spacing and DIR rules, and the placement error against the
/// exact crossings.
fn check<const M: usize>(r: &Run<M>) -> Check {
    let mut c = Check::default();
    let em = emitted(r);
    // Pulse high: each set write followed by its reset write >= high later.
    let s = &r.io.steps;
    for w in s.windows(2) {
        if w[0].1 & 0xFFFF != 0 {
            assert_eq!(
                w[1].1,
                w[0].1.rotate_left(16),
                "set not followed by its reset"
            );
            assert!(w[1].0.wrapping_sub(w[0].0) >= TIMING.high, "pulse high");
        } else if w[1].1 & 0xFFFF != 0 {
            assert!(w[1].0.wrapping_sub(w[0].0) >= TIMING.low, "pulse low");
        }
    }
    for m in 0..M {
        let want: Vec<(u32, f64, i8)> = r.samples[m]
            .iter()
            .flat_map(|x| {
                (0..x.steps.unsigned_abs()).map(move |i| {
                    let u = exact_u(x.frac, x.d1, i64::from(i) + 1);
                    (x.at, u * f64::from(T), if x.steps > 0 { 1 } else { -1 })
                })
            })
            .collect();
        assert_eq!(em[m].len(), want.len(), "motor {m}: step count");
        for (k, ((t, d), (at, w, wd))) in em[m].iter().zip(&want).enumerate() {
            assert_eq!(d, wd, "motor {m} step {k}: direction");
            let err = f64::from(t.wrapping_sub(*at) as i32) - w;
            c.worst_early = c.worst_early.max(-err);
            c.worst_late = c.worst_late.max(err);
            if k > 0 {
                assert!(
                    t.wrapping_sub(em[m][k - 1].0) >= TIMING.min_period,
                    "motor {m} step {k}: closer than the least period"
                );
            }
        }
        // DIR: every write for this motor at least hold after its last
        // step and setup before its next.
        for &(dt, _, w) in &r.io.dirs {
            if w & (bits(m).dir_fwd | bits(m).dir_rev) == 0 {
                continue;
            }
            let after = |a: u32, b: u32| (a.wrapping_sub(b) as i32) > 0;
            if let Some(p) = em[m].iter().rev().find(|x| !after(x.0, dt)) {
                assert!(
                    dt.wrapping_sub(p.0) >= TIMING.dir_hold,
                    "motor {m}: DIR hold"
                );
            }
            if let Some(n) = em[m].iter().find(|x| after(x.0, dt)) {
                assert!(
                    n.0.wrapping_sub(dt) >= TIMING.dir_setup,
                    "motor {m}: DIR setup"
                );
            }
        }
        c.steps += want.len() as u32;
    }
    let st = r.player.stats;
    assert_eq!(st.steps, c.steps);
    assert_eq!(r.filler.stats.steps, c.steps);
    assert_eq!(r.filler.stats.lost, 0);
    assert_eq!(r.player.holding(), 0);
    // Busy and the maximum from one measurement.
    assert!(
        u64::from(st.busy) <= u64::from(st.entries) * u64::from(st.run_max),
        "busy {} entries {} run max {}",
        st.busy,
        st.entries,
        st.run_max
    );
    c
}

/// Segments of one motor: random speeds within `max` steps per tick,
/// accelerations within `acc` steps per tick per tick, reversals through
/// zero, ending at rest.
fn trajectory(s: &mut u64, ticks: u32, max: f64, acc: f64) -> Vec<Prepared> {
    let q = |x: f64| (x * Q55 as f64) as i64;
    let mut out = Vec::new();
    let mut v = 0f64;
    let mut left = ticks;
    while left > 0 {
        let n = (20 + rng(s) % 300).min(u64::from(left)) as u32;
        let target = (unit(s) * 2.0 - 1.0) * max;
        let a = ((target - v) / f64::from(n)).clamp(-acc, acc);
        out.push(Prepared {
            d1: q(v),
            d2: q(a),
            d3: 0,
            duration: n,
        });
        v += a * f64::from(n);
        left -= n;
    }
    // To rest.
    let n = ((v.abs() / acc).ceil() as u32).max(1);
    out.push(Prepared {
        d1: q(v),
        d2: q(-v / f64::from(n)),
        d3: 0,
        duration: n,
    });
    out
}

fn segs<const M: usize>(seed: u64, ticks: u32, max: f64, acc: f64) -> [Vec<Prepared>; M] {
    let mut s = seed;
    core::array::from_fn(|_| trajectory(&mut s, ticks, max, acc))
}

/// Within the G0's advertised limit, punctual and with tick jitter up to
/// 50 us: counts exact, rules kept, every step within the chord bound plus
/// the timer resolution and the group window early, and at most a few
/// microseconds late (the handler's own time and the tick-boundary
/// spacing).
#[test]
fn placement_within_bound_and_exact() {
    // The virtual handler costs nothing: the rules are checked at four
    // steps per tick, above the four-motor limit.
    let l = f64::from(g0_timed(4).steps_per_tick.max(4));
    // Seed 5 runs across the counter's wrap; seed 6 starts 2^31 ticks
    // after the player's initial state (stale "last" times).
    for (seed, jitter) in [(1u64, 0u32), (2, 400), (3, 0), (4, 400), (5, 400), (6, 0)] {
        let t0 = match seed {
            5 => u32::MAX - 1_000_000,
            6 => 1 << 31,
            s => 1000 * s as u32,
        };
        let mut r: Run<4> = Run::new(t0, segs(seed, 3000, l, 0.02));
        r.run(t0, 3200, jitter, seed);
        let c = check(&r);
        assert!(c.steps > 10_000, "{c:?}");
        assert!(c.worst_early <= f64::from(TIMING.group) + 1.5, "{c:?}");
        assert!(c.worst_late <= 24.0, "{c:?}");
        assert_eq!(r.player.stats.late_steps, 0, "{c:?}");
    }
}

/// One motor at the single-motor limit and at constant 1000 steps/s (one
/// step every 10 ticks): the interval is exact to the counter's tick.
#[test]
fn one_motor_constant_speed_intervals() {
    let q = |x: f64| (x * Q55 as f64) as i64;
    let mut r: Run<1> = Run::new(
        0,
        [std::vec![Prepared {
            d1: q(0.1),
            d2: 0,
            d3: 0,
            duration: 20_000,
        }]],
    );
    r.run(0, 20_100, 400, 9);
    check(&r);
    let em = emitted(&r);
    let d: Vec<u32> = em[0].windows(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(d.len() > 1900);
    for x in &d {
        assert!(x.abs_diff(8000) <= 8, "interval {x}");
    }
}

/// A handler late by 0, 1 and 10 us after every armed instant: every step
/// still emitted once in order; lateness counts late, never loses. (A
/// handler 100 us late on *every* entry cannot keep up with four motors at
/// four steps per tick at all: four writes per entry; that is not a
/// critical section but a broken core, see the held-off test below.)
#[test]
fn late_handler_never_loses_steps() {
    let l = f64::from(g0_timed(4).steps_per_tick.max(4));
    for lag in [0u32, 8, 80] {
        let mut r: Run<4> = Run::new(0, segs(11 + u64::from(lag), 2000, l, 0.03));
        r.lag = lag;
        r.run(0, 2200, 200, 5);
        check(&r);
        if lag >= 80 {
            assert!(r.player.stats.late_steps > 0);
        }
    }
}

/// Four motors at the same speed and phase: coincident steps share one
/// write, the handler's entries stay at one per step time.
#[test]
fn coincident_motors_share_writes() {
    let q = |x: f64| (x * Q55 as f64) as i64;
    let seg = std::vec![Prepared {
        d1: q(2.0),
        d2: 0,
        d3: 0,
        duration: 1000,
    }];
    let mut r: Run<4> = Run::new(0, [seg.clone(), seg.clone(), seg.clone(), seg]);
    r.run(0, 1100, 0, 1);
    let c = check(&r);
    let st = r.player.stats;
    assert_eq!(c.steps, 4 * 2000);
    assert_eq!(st.pulses, 2000);
    assert!(st.entries <= 2000 + 10, "{st:?}");
}

/// The handler held off for several motion ticks: the queue fills, entries
/// are held and merged, nothing is lost, every step comes out afterwards
/// (as a burst at the least period).
#[test]
fn full_queue_holds_and_merges_without_loss() {
    let q = |x: f64| (x * Q55 as f64) as i64;
    let mut r: Run<2> = Run::new(
        0,
        [
            std::vec![Prepared {
                d1: q(1.5),
                d2: 0,
                d3: 0,
                duration: 200,
            }],
            std::vec![Prepared {
                d1: q(-0.7),
                d2: 0,
                d3: 0,
                duration: 200,
            }],
        ],
    );
    r.stall = 20..30;
    r.run(0, 300, 0, 1);
    check(&r);
    let f = r.filler.stats;
    assert!(f.held > 0 && f.merged > 0, "{f:?}");
    assert_eq!(f.queue_max[0] as usize, QUEUE);
    assert!(r.player.stats.late_steps > 0);
}

/// Held entries: one slot per direction run (a reversal behind a held
/// run takes the second); only a third run while both are held (the
/// handler held off across two reversals) cannot be queued: counted lost,
/// which the board latches.
#[test]
fn two_held_runs_then_a_third_is_lost() {
    let q: &Queues<1> = leak(Queues::new());
    let mut f: Filler<1> = Filler::new(T, TIMING).unwrap();
    let fwd = Chord {
        frac: 0,
        d1: ONE as i32,
    };
    let rev = Chord {
        frac: 0,
        d1: -(ONE as i32),
    };
    for k in 0..QUEUE as u32 {
        f.push(q, 0, 1, fwd, k * T);
    }
    f.push(q, 0, 1, fwd, 9 * T);
    f.push(q, 0, 2, fwd, 10 * T);
    assert_eq!((f.stats.held, f.stats.merged, f.stats.lost), (1, 1, 0));
    f.push(q, 0, -1, rev, 11 * T);
    f.push(q, 0, -2, rev, 12 * T);
    assert_eq!((f.stats.held, f.stats.merged, f.stats.lost), (2, 2, 0));
    f.push(q, 0, 1, fwd, 13 * T);
    assert_eq!(f.stats.lost, 1);
}

/// Major 4: a legal stream reversing while the handler is held off for
/// about 300 us (three motion ticks, a long critical section) with the
/// queue full: the reversal takes the second held slot, nothing is lost,
/// every step comes out afterwards.
#[test]
fn handler_held_off_across_a_reversal_loses_nothing() {
    let q = |x: f64| (x * Q55 as f64) as i64;
    let mut held = 0;
    for stall_at in [95u32, 98, 100, 101, 103] {
        let mut r: Run<2> = Run::new(
            0,
            [
                std::vec![
                    Prepared {
                        d1: q(1.0),
                        d2: 0,
                        d3: 0,
                        duration: 100,
                    },
                    Prepared {
                        d1: q(-1.0),
                        d2: 0,
                        d3: 0,
                        duration: 100,
                    },
                ],
                std::vec![Prepared {
                    d1: q(0.5),
                    d2: 0,
                    d3: 0,
                    duration: 200,
                }],
            ],
        );
        r.stall = stall_at..stall_at + 3;
        r.run(0, 260, 0, 1);
        let c = check(&r);
        assert_eq!(c.steps, 300, "stall at {stall_at}");
        assert_eq!(r.filler.stats.lost, 0, "stall at {stall_at}");
        held += r.filler.stats.held;
    }
    assert!(held > 0, "the queue never filled");
}

/// Step time is path independent: one motor at constant speed, sparse
/// (one step per entry, each armed by the filler for an idle motor) and
/// dense (several steps per entry, armed by the handler, some reached
/// inside a run), with the handler entered 0 to 4 device ticks after its
/// compare (within the lead): every step is written at its planned
/// device tick (the virtual counter: exactly; the fraction of a tick
/// aside), and there is exactly one handler entry per step event.
#[test]
fn steps_written_at_their_time_on_every_path() {
    let q = |x: f64| (x * Q55 as f64) as i64;
    for (speed, lag) in [
        (0.1, 0u32),
        (0.1, 4),
        (0.37, 2),
        (3.3, 0),
        (3.3, 4),
        (-2.6, 3),
    ] {
        // At rest first: a backward step from an integer position is at
        // the window start, which must not be the harness's first tick.
        let rest = Prepared {
            d1: 0,
            d2: 0,
            d3: 0,
            duration: 5,
        };
        let mut r: Run<1> = Run::new(
            0,
            [std::vec![
                rest,
                Prepared {
                    d1: q(speed),
                    d2: 0,
                    d3: 0,
                    duration: 2000,
                }
            ]],
        );
        r.lag = lag;
        r.run(0, 2100, 0, 1);
        let c = check(&r);
        assert!(c.worst_late <= 1.0, "{speed} {lag}: {c:?}");
        assert!(c.worst_early < 1.0, "{speed} {lag}: {c:?}");
        let st = r.player.stats;
        assert_eq!(st.late_hist[0], c.steps, "{speed} {lag}: {st:?}");
        // One entry per step event: sparse, each step its own entry; dense,
        // steps 2 us apart or closer share a run.
        assert!(st.entries <= c.steps + 2, "{speed} {lag}: {st:?}");
        if speed < 1.0 {
            assert!(st.entries >= c.steps, "{speed} {lag}: {st:?}");
        }
    }
}

// ------------------------------------------------------ long idles

/// Filler and player on a virtual counter, driven tick by tick without
/// the evaluator: for idles too long to tick through one period at a
/// time. Every motor pushed to in a tick gets the same steps at constant
/// speed, their window `LEAD_TICKS` ahead as on the board.
struct Idle<const M: usize> {
    q: &'static Queues<M>,
    shared: &'static SharedPlayStats,
    f: Filler<M>,
    pl: Player<M>,
    io: VIo,
}

/// Two steps per motion tick (the window's start fraction 0).
const IDLE_CHORD: Chord = Chord {
    frac: 0,
    d1: 2 << CHORD_BITS,
};

impl<const M: usize> Idle<M> {
    fn new(t0: u32) -> Self {
        let mut b = [MotorBits::default(); M];
        for (i, x) in b.iter_mut().enumerate() {
            *x = bits(i);
        }
        Self {
            q: leak(Queues::new()),
            shared: leak(SharedPlayStats::new()),
            f: Filler::new(T, TIMING).unwrap(),
            pl: Player::new(b, TIMING),
            io: VIo::new(t0, 1),
        }
    }

    /// One motion tick at device tick `now`: what was due before it, the
    /// entries of `push`, the tick's end (the quiet accounting and the
    /// arm owed, the handler held off), then the handler to the tick's end.
    fn tick(&mut self, now: u32, push: &[usize], steps: i32) {
        self.io.set(now);
        self.play(now);
        for &m in push {
            self.f.push(
                self.q,
                m,
                steps,
                IDLE_CHORD,
                now.wrapping_add(LEAD_TICKS * T),
            );
        }
        let arm = self.f.tick_end(self.q, now);
        if let Some(a) = arm {
            self.q.arm_idle(&mut self.io, a);
        }
        self.play(now.wrapping_add(T));
    }

    /// The handler's runs up to `horizon` (a capped loop: a run that does
    /// not settle is a failure, not a hang).
    fn play(&mut self, horizon: u32) {
        for _ in 0..10_000 {
            let at = if self.io.pended {
                self.io.pended = false;
                self.io.t.get()
            } else if let Some(a) = self.io.armed {
                if (a.wrapping_sub(horizon) as i32) >= 0 {
                    return;
                }
                a
            } else {
                return;
            };
            self.io.set(at);
            self.io.armed = None;
            self.pl
                .service::<STATS_FULL, M, VIo>(self.q, &mut self.io, self.shared);
        }
        std::panic!("the handler did not settle");
    }

    /// The device ticks of motor `m`'s STEP set writes.
    fn rises(&self, m: usize) -> Vec<u32> {
        self.io
            .steps
            .iter()
            .filter(|(_, w)| w & (1 << m) != 0)
            .map(|(t, _)| *t)
            .collect()
    }
}

/// The idle's stride: 2^22 device ticks per tick end, 128 to a quiet
/// window. The filler counts the device ticks between tick ends (not the
/// ends themselves), so a stride stands for the board's ticks over the
/// same span.
const STRIDE: u32 = 1 << 22;
/// Strides in 2^32 - 2^29 device ticks (469 s at 8 MHz).
const IDLE_STRIDES: u32 = 896;

/// An idle of 2^32 - 2^29 device ticks between two moves of the one
/// motor: its last step before the idle is forgotten while idle, not
/// wrapped into the freshness window ahead of the next move (K-808).
/// Without the quiet epoch the first move after it is held up to 2^29
/// ticks (67 s). Both directions for the second move: the same
/// remembered instant clamps the step (`space`) and, on a reversal, the
/// DIR write and the step after it (`hold_space`, `dir_actions`).
#[test]
fn idle_near_a_wrap_forgets_the_last_step() {
    for second in [2i32, -2] {
        let base = 1_000u32;
        let mut r: Idle<1> = Idle::new(base);
        let mut now = base;
        for k in 0..12 {
            r.tick(now, if k < 6 { &[0] } else { &[] }, 2);
            now = now.wrapping_add(T);
        }
        let before = r.rises(0).len();
        assert_eq!(before, 12, "the first move played");
        // No checkpoint while it was moving: the spacing rules still hold.
        assert_eq!(r.q.epoch(0), 0);
        let idle_end = base.wrapping_add(IDLE_STRIDES.wrapping_mul(STRIDE));
        for i in 1..IDLE_STRIDES {
            r.tick(base.wrapping_add(i.wrapping_mul(STRIDE)), &[], 2);
        }
        // 895 strides of 2^22 span 6 windows of 2^29, the first of them
        // with the move before the idle in it: 5 checkpoints bump motor 0.
        // Checkpoints every 128 strides: 256 .. 768 find motor 0 quiet
        // (the first one has the first move in its window).
        assert_eq!(r.q.epoch(0), 5, "quiet checkpoints");
        now = idle_end;
        for k in 0..10 {
            r.tick(now, if k < 4 { &[0] } else { &[] }, second);
            now = now.wrapping_add(T);
        }
        assert_eq!(r.f.stats.lost, 0, "second move {second}");
        let rises = r.rises(0);
        assert_eq!(
            rises.len(),
            before + 8,
            "every step of the second move ({second})"
        );
        let last = *rises.last().unwrap();
        assert!(
            last.wrapping_sub(idle_end) < 10 * T,
            "held by a stale instant ({second}): +{}",
            last.wrapping_sub(idle_end)
        );
        // The reversal: one DIR write for the second move, before its
        // first step and after the first move's last one.
        if second < 0 {
            assert_eq!(r.io.dirs.len(), 2, "one DIR write per direction");
            let d = r.io.dirs[1].0;
            assert!(
                (d.wrapping_sub(idle_end) as i32) > 0 && d.wrapping_sub(idle_end) < 10 * T,
                "the DIR write held by a stale instant: +{}",
                d.wrapping_sub(idle_end)
            );
        }
    }
}

/// The same idle for motor 0 while motor 1 keeps stepping: the quiet
/// epoch is per motor, so motor 0's stale instant goes and motor 1's
/// (fresh at every checkpoint) stays.
#[test]
fn one_motor_idle_near_a_wrap_while_another_steps() {
    let base = 1_000u32;
    let mut r: Idle<2> = Idle::new(base);
    let mut now = base;
    for k in 0..12 {
        r.tick(now, if k < 6 { &[0, 1] } else { &[] }, 2);
        now = now.wrapping_add(T);
    }
    let before = r.rises(0).len();
    let moved_before = r.rises(1).len();
    let idle_end = base.wrapping_add(IDLE_STRIDES.wrapping_mul(STRIDE));
    for i in 1..IDLE_STRIDES {
        r.tick(base.wrapping_add(i.wrapping_mul(STRIDE)), &[1], 2);
    }
    // Motor 1 queued in every window: never quiet, so its spacing and DIR
    // rules keep their last step. Motor 0 was bumped.
    assert_eq!(r.q.epoch(1), 0, "the moving motor was aged");
    assert_eq!(r.q.epoch(0), 5, "quiet checkpoints");
    now = idle_end;
    for k in 0..10 {
        r.tick(now, if k < 4 { &[0] } else { &[] }, 2);
        now = now.wrapping_add(T);
    }
    assert_eq!(r.f.stats.lost, 0);
    let rises = r.rises(0);
    assert_eq!(rises.len(), before + 8, "every step of the second move");
    let last = *rises.last().unwrap();
    assert!(
        last.wrapping_sub(idle_end) < 10 * T,
        "held by a stale instant: +{}",
        last.wrapping_sub(idle_end)
    );
    // Every step the moving motor was given, two per strided tick (the
    // last pair plays at the tick after it, so after the idle).
    assert_eq!(
        r.rises(1).len() - moved_before,
        2 * (IDLE_STRIDES as usize - 1),
        "the moving motor's steps"
    );
}

/// The same idle at the board's real cadence: a tick end every `T`
/// device ticks over 2^32 - 2^29 ticks (4.7M motion ticks), not in
/// strides. The second move still plays on time.
#[test]
fn idle_near_a_wrap_at_the_real_cadence() {
    let base = 1_000u32;
    let mut r: Idle<1> = Idle::new(base);
    let mut now = base;
    for k in 0..12 {
        r.tick(now, if k < 6 { &[0] } else { &[] }, 2);
        now = now.wrapping_add(T);
    }
    let before = r.rises(0).len();
    let n = ((IDLE_STRIDES * STRIDE) / T) as u64;
    for _ in 12..n {
        r.tick(now, &[], 2);
        now = now.wrapping_add(T);
    }
    let idle_end = now;
    for k in 0..10 {
        r.tick(now, if k < 4 { &[0] } else { &[] }, -2);
        now = now.wrapping_add(T);
    }
    assert_eq!(r.f.stats.lost, 0);
    let rises = r.rises(0);
    assert_eq!(rises.len(), before + 8, "every step of the second move");
    assert!(rises.last().unwrap().wrapping_sub(idle_end) < 10 * T);
}

/// A motor that steps through a checkpoint is not aged at it: its epoch
/// stays, and its spacing and DIR rules keep their last step (a bump
/// needs no entry in the whole window).
#[test]
fn a_stepping_motor_is_not_aged_at_a_checkpoint() {
    let base = 1_000u32;
    let mut r: Idle<2> = Idle::new(base);
    let mut now = base;
    let ticks = 2 * QUIET / T + 2_000;
    for k in 0..ticks {
        // Motor 1 every tick; motor 0 only at the very start (the first
        // checkpoint has that in its window, the second bumps it).
        r.tick(now, if k < 3 { &[0, 1] } else { &[1] }, 2);
        now = now.wrapping_add(T);
    }
    assert_eq!(r.q.epoch(1), 0, "the stepping motor was aged");
    assert_eq!(r.q.epoch(0), 1, "the quiet motor at the checkpoint");
    assert_eq!(r.f.stats.lost, 0);
    let rises = r.rises(1);
    assert!(rises.len() as u32 >= 2 * (ticks - 4), "steps on the pins");
    for w in rises.windows(2) {
        assert!(w[1].wrapping_sub(w[0]) >= TIMING.min_period, "{w:?}");
    }
    // A reversal right after the checkpoint keeps the DIR hold.
    for k in 0..4 {
        r.tick(now, if k < 2 { &[1] } else { &[] }, -2);
        now = now.wrapping_add(T);
    }
    assert_eq!(r.f.stats.lost, 0);
    let dirs: Vec<_> = r.io.dirs.iter().collect();
    assert!(dirs.len() >= 2, "the reversal wrote DIR");
}

/// The arming interleavings between the filler (push, then the arm at
/// the tick's end with the handler held off) and the handler.
#[test]
fn arming_interleavings() {
    // First crossing half a motion tick into the window.
    let c = Chord {
        frac: 3 << 22,
        d1: ONE as i32 / 2,
    };
    let lk = TIMING.lead_kick;
    let ds = TIMING.dir_setup;
    // (a) Idle motor: the arm is the first step less the leads (DIR first).
    let mut r: Run<2> = Run::new(0, [Vec::new(), Vec::new()]);
    assert!(r.filler.push(r.q, 0, 1, c, 2 * T));
    let a = r.filler.tick_end(r.q, r.io.t.get()).unwrap();
    assert_eq!(a.motors, 1);
    let first = 2 * T + T / 2;
    assert!(a.at.abs_diff(first - lk - ds - TIMING.group) <= 1, "{a:?}");
    r.q.arm_idle(&mut r.io, a);
    assert_eq!(r.io.armed, Some(a.at));
    assert_eq!(r.q.armed(), Some(a.at));
    // (b) The same motor, still idle, queued again next tick with a later
    // first step: the earlier instant stays armed.
    assert!(r.filler.push(r.q, 0, 1, c, 3 * T));
    let b = r.filler.tick_end(r.q, r.io.t.get()).unwrap();
    r.q.arm_idle(&mut r.io, b);
    assert_eq!(r.io.armed, Some(a.at));
    // The handler at that instant takes both entries in order, writes DIR,
    // steps at the planned time, then arms the next.
    r.io.set(a.at);
    r.io.armed = None;
    r.player
        .service::<STATS_FULL, 2, VIo>(r.q, &mut r.io, r.shared);
    assert_eq!(r.io.dirs.len(), 1);
    assert_eq!(r.io.steps.first().map(|x| x.0), Some(first));
    let next = r.q.armed().unwrap();
    assert_eq!(r.io.armed, Some(next));
    assert_eq!(next, 3 * T + T / 2 - TIMING.lead);
    // (c) A second motor queued while idle with an earlier step than the
    // handler's armed instant: the arm moves earlier; that entry plays it
    // and re-arms for motor 0.
    assert!(
        r.filler
            .push(r.q, 1, 1, c, 3 * T - T / 2 - 5 * TIMING.lead_kick)
    );
    let d = r.filler.tick_end(r.q, r.io.t.get()).unwrap();
    assert_eq!(d.motors, 2);
    r.q.arm_idle(&mut r.io, d);
    assert_eq!(r.io.armed, Some(d.at));
    r.io.set(d.at);
    r.io.armed = None;
    r.player
        .service::<STATS_FULL, 2, VIo>(r.q, &mut r.io, r.shared);
    assert_eq!(r.io.armed, Some(next));
    // (d) A run between the push and the arm took the entry (the kick
    // from the push): the arm finds the motor busy and leaves the
    // handler's instant alone.
    assert!(r.filler.push(r.q, 1, 1, c, 4 * T));
    r.io.set(r.io.t.get() + 10);
    r.player
        .service::<STATS_FULL, 2, VIo>(r.q, &mut r.io, r.shared);
    let h = r.io.armed;
    let e = r.filler.tick_end(r.q, r.io.t.get()).unwrap();
    r.q.arm_idle(&mut r.io, e);
    assert_eq!(r.io.armed, h);
    // (e) An arm for an instant already past pends the interrupt.
    let mut r: Run<1> = Run::new(0, [Vec::new()]);
    assert!(r.filler.push(r.q, 0, 1, c, 0));
    let a = r.filler.tick_end(r.q, r.io.t.get()).unwrap();
    r.io.set(5 * T);
    r.q.arm_idle(&mut r.io, a);
    assert!(r.io.pended);
}

/// The arming race: a push for an idle motor reports it (the board
/// pends); for a busy one it does not.
#[test]
fn push_reports_an_idle_handler() {
    let mut r: Run<2> = Run::new(0, [Vec::new(), Vec::new()]);
    let c = Chord {
        frac: 0,
        d1: ONE as i32 * 3,
    };
    assert!(r.filler.push(r.q, 0, 3, c, 2 * T));
    // The handler takes it: motor 0 busy, motor 1 idle.
    r.io.set(10);
    r.player
        .service::<STATS_FULL, 2, VIo>(r.q, &mut r.io, r.shared);
    assert_eq!(r.q.idle(), 0b10);
    assert!(!r.filler.push(r.q, 0, 3, c, 3 * T));
    assert!(r.filler.push(r.q, 1, 3, c, 3 * T));
}

/// Lock-out: everything not emitted is dropped and counted; the handler
/// goes idle and plays what is queued afterwards.
#[test]
fn drop_all_discards_pending() {
    let l = f64::from(g0_timed(4).steps_per_tick.max(4));
    let mut r: Run<4> = Run::new(0, segs(21, 400, l, 0.03));
    for k in 0..100 {
        r.tick(k * T);
    }
    let queued = r.filler.stats.steps;
    let played = r.player.stats.steps;
    let n = r.player.drop_all(r.q) + r.filler.clear();
    assert_eq!(played + n, queued);
    assert_eq!(r.player.active(), 0);
    assert_eq!(r.q.idle(), 0b1111);
    assert_eq!(r.player.stats.dropped, n);
}

/// The advertised limits: data, monotone in the motor count, inside both
/// bounds.
#[test]
fn limits_from_the_cost_model() {
    let l4 = g0_timed(4);
    let l1 = g0_timed(1);
    assert!(l4.steps_per_tick >= 1, "{l4:?}");
    assert!(l1.steps_per_tick >= l4.steps_per_tick);
    for l in [l1, l4] {
        assert!(l.handler <= l.share && l.tick_cost <= l.budget, "{l:?}");
        assert!(l.steps_per_tick * 16 <= G0_TIMED_PERIOD);
        // One more step per tick breaks a bound.
        let more = l.motors * (l.steps_per_tick + 1) * G0_COST.entry;
        assert!(
            more > l.share
                || G0_COST.other + l.motors * G0_COST.fill + more > l.budget
                || (l.steps_per_tick + 1) * 16 > G0_TIMED_PERIOD,
            "{l:?}"
        );
        assert!(l.admits(l.steps_per_tick as i32) && !l.admits(-(l.steps_per_tick as i32) - 1));
    }
    assert!(TIMING.valid());
}

#[test]
fn division_free_seed_is_the_exact_ceiling() {
    for md in (1u32 << 15)..(1 << 16) {
        assert_eq!(super::seed(md), u32::MAX / md + 1, "md {md}");
    }
}

/// The event interrupt's life of both G0 timed outputs (K-736 review
/// finding 1, delta D1): the boot's stop before `start()` leaves it
/// startable and steps are then accepted; a stop after `start()` refuses
/// steps for good, and no later `start()` clears it; before `start()`
/// nothing is playable either; the waiting check runs only off the hot
/// path.
#[test]
fn the_event_interrupt_stop_follows_the_boot_order() {
    let asked = Cell::new(0u32);
    let waiting = |w: bool| {
        asked.set(asked.get() + 1);
        w
    };
    // Boot: safe levels first (a stop), then start: steps accepted.
    let s = EventIrqStop::new();
    assert!(
        s.unplayable(true, || waiting(false)),
        "not started: unplayable"
    );
    s.stop();
    assert!(!s.stopped());
    assert!(s.start());
    assert!(!s.unplayable(true, || waiting(true)));
    assert!(!s.unplayable(false, || waiting(true)));
    assert_eq!(asked.get(), 0, "the hot path does not ask");
    // A second start is refused and changes nothing.
    assert!(!s.start());
    assert!(!s.unplayable(true, || waiting(true)));
    // A stop after start: refused for good.
    s.stop();
    assert!(s.stopped());
    assert!(!s.unplayable(false, || waiting(false)));
    assert!(s.unplayable(true, || waiting(false)));
    assert!(s.unplayable(false, || waiting(true)));
    // A start after the stop does not clear it.
    assert!(!s.start());
    assert!(s.stopped());
    assert!(s.unplayable(true, || waiting(false)));
    s.stop();
    assert!(s.stopped());
}

/// The slow path's first crossing without a division helper: the same
/// value as the 64-bit division it replaces, `min(x1 2^16 / d, 2^16)`
/// (2^16 for `d = 0`), at the edges and over random inputs of the slow
/// range and beyond it, up to the largest `|d1|` a [`Chord`] holds
/// (`i32::MAX`).
#[test]
fn first_slow_equals_the_division() {
    let want = |x1: u32, d: u32| -> u32 {
        if d == 0 {
            1 << 16
        } else {
            ((u64::from(x1) << 16) / u64::from(d)).min(1 << 16) as u32
        }
    };
    let edges = [
        0u32,
        1,
        2,
        3,
        255,
        256,
        0xFFFF,
        1 << 16,
        (1 << 16) + 1,
        1 << 24,
        (1 << 24) - 1,
        i32::MAX as u32,
    ];
    for &x1 in &edges {
        for &d in &edges {
            assert_eq!(first_slow(x1, d), want(x1, d), "x1 {x1} d {d}");
        }
    }
    let mut s = 0xC0FF_EE00_1234_5678u64;
    for k in 0..2_000_000u32 {
        let d = match k % 3 {
            0 => (rng(&mut s) % u64::from(SLOW_D1 + 1)) as u32,
            1 => (rng(&mut s) % 300) as u32,
            _ => (rng(&mut s) as u32 >> 1) >> (rng(&mut s) % 31),
        };
        let x1 = match k % 4 {
            0 => (rng(&mut s) % (1 << 24)) as u32,
            1 => d.wrapping_sub((rng(&mut s) % 4) as u32),
            _ => (rng(&mut s) % (u64::from(d) + 1)) as u32,
        };
        assert_eq!(first_slow(x1, d), want(x1, d), "x1 {x1} d {d}");
    }
}

/// [`Chord::from_q55_in_limit`] equals [`Chord::from_q55`] for every first
/// difference within the evaluator's `D1_LIMIT` (edges and random values,
/// any fraction).
#[test]
fn chord_in_limit_equals_the_clamped_one() {
    let lim = kiseki_motion_eval::D1_LIMIT;
    let mut s = 0x0123_4567_89AB_CDEFu64;
    let mut d1s = std::vec![
        0i64,
        1,
        -1,
        lim,
        -lim,
        lim - 1,
        -lim + 1,
        1 << 31,
        -(1 << 31)
    ];
    for _ in 0..200_000 {
        d1s.push((rng(&mut s) as i64).rem_euclid(2 * lim + 1) - lim);
    }
    for d1 in d1s {
        let frac = (rng(&mut s) & (Q55 as u64 - 1)) as i64;
        assert_eq!(
            Chord::from_q55_in_limit(frac, d1),
            Chord::from_q55(frac, d1),
            "d1 {d1}"
        );
    }
}
