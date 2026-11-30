// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `step_time`: arithmetic pinned against exact values and
//! the evaluator, then seeded randomised runs of filler + player.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use super::*;
extern crate std;
use kiseki_motion_eval::{Evaluator, FRAC_BITS, ONE as Q55, Prepared, State};
use std::vec::Vec;

std::thread_local! {
    static FORCE_SLOW: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// `place` takes the general path only (the fast-path equivalence test).
pub(super) fn force_slow() -> bool {
    FORCE_SLOW.with(core::cell::Cell::get)
}

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}
fn unit(s: &mut u64) -> f64 {
    (rng(s) >> 11) as f64 / (1u64 << 53) as f64
}

#[test]
fn wide_mul_is_exact() {
    let mut s = 0x1234_5678_9abc_def1;
    for _ in 0..100_000 {
        let (a, b) = (rng(&mut s) as u32, rng(&mut s) as u32);
        assert_eq!(wide_mul(a, b), u64::from(a) * u64::from(b));
    }
    assert_eq!(wide_mul(u32::MAX, u32::MAX), u64::from(u32::MAX).pow(2));
}

#[test]
fn lowest_bit_without_ctz() {
    for b in 0..32 {
        assert_eq!(lowest_bit_index(1 << b), b);
        assert_eq!(lowest_bit_index((1 << b) | 0x8000_0000), b);
        assert_eq!(lowest_bit_index(!0u32 << b), b);
    }
}

#[test]
fn chord_from_evaluator_terms() {
    let c = Chord::from_q55(Q55 / 4, 3 * Q55 / 2);
    assert_eq!(c.frac, ONE / 4);
    assert_eq!(c.d1, 3 * ONE as i32 / 2);
    let c = Chord::from_q55(0, -(Q55 / 2));
    assert_eq!(c.d1, -(ONE as i32 / 2));
    // D1_LIMIT fits.
    let c = Chord::from_q55(Q55 - 1, kiseki_motion_eval::D1_LIMIT);
    assert_eq!(c.d1, 127 << 24);
    assert_eq!(c.frac, ONE - 1);
}

/// Exact crossing position u_i (as a rational) of step `i` of a sample
/// from Q.55 `frac` with Q.55 `d1`, by the evaluator's floor.
fn exact_u(frac: i64, d1: i64, i: i64) -> f64 {
    let f = frac as f64 / Q55 as f64;
    let d = (d1 as f64 / Q55 as f64).abs();
    if d1 > 0 {
        (i as f64 - f) / d
    } else {
        (i as f64 - 1.0 + f) / d
    }
}

/// The crossing convention against `Evaluator`: on Q.24-representable
/// terms the slots of `crossings` are exactly floor(u_i * S) of the exact
/// crossings, and every crossing the evaluator counts lies in the tick.
#[test]
fn crossing_convention_matches_the_evaluator_floor() {
    let mut s = 7u64;
    let slots = 100u16;
    for case in 0..20_000 {
        // Terms on the Q.24 grid (low 31 bits zero): exact in the chord.
        let frac = (rng(&mut s) as i64 & ((1 << 24) - 1)) << 31;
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
        let (f, d) = e.chord_before_last();
        assert_eq!((f, d), (frac, d1));
        let mut r = Recip::default();
        let (cr, _) = crossings(Chord::from_q55(f, d), n, slots, &mut r);
        assert_eq!(cr.left(), n.unsigned_abs());
        for (i, p) in cr.enumerate() {
            let u = exact_u(frac, d1, i as i64 + 1);
            assert!((0.0..=1.0 + 1e-12).contains(&u), "u {u} outside the tick");
            let want = ((u * f64::from(slots)).floor() as u32).min(u32::from(slots));
            let got = p >> SLOT_BITS;
            // 32-bit reciprocal (relative 2^-15 at worst) and Q.16
            // accumulation: at most one slot, and only where u * S is
            // within S 2^-14 (0.006 slot) of a slot edge.
            if got != want {
                let edge = (u * f64::from(slots)).fract();
                let tol = f64::from(slots) * 2f64.powi(-14);
                assert!(
                    got.abs_diff(want) == 1 && (edge < tol || edge > 1.0 - tol),
                    "case {case} step {i}: slot {got} want {want} (u {u})"
                );
            }
        }
    }
}

/// From an integer position the first backward step is at u = 0 (slot 0)
/// and the first forward step at u = 1 / d1.
#[test]
fn integer_start_convention() {
    let mut r = Recip::default();
    let (mut c, _) = crossings(
        Chord {
            frac: 0,
            d1: -(ONE as i32) * 2,
        },
        -2,
        100,
        &mut r,
    );
    assert_eq!(c.next(), Some(0));
    assert_eq!(c.next().map(|p| p >> 16), Some(50));
    let (mut c, _) = crossings(
        Chord {
            frac: 0,
            d1: ONE as i32 * 2,
        },
        2,
        100,
        &mut r,
    );
    assert_eq!(c.next().map(|p| p >> 16), Some(50));
    // The last step at exactly u = 1 stays in the window (slot S - 1 after
    // the filler's clamp; S here before it).
    assert_eq!(c.next().map(|p| p >> 16), Some(100));
}

/// The 32-bit reciprocal along accelerating trajectories: kept, Newton or
/// reseeded, its increment (Q.16 slots per step) and first crossing are
/// never off by more than 2^-12 relative (plus the mantissa's 2^-15 and a
/// Q.16 unit), so the last step's slot is never off by more than a few
/// hundredths of a slot.
#[test]
fn reciprocal_accuracy_and_kinds() {
    let mut s = 99u64;
    let mut kinds = [0u32; 4];
    let mut worst_rel = 0f64;
    let mut worst_slot = 0f64;
    let slots = 100u32;
    for _ in 0..200 {
        let mut r = Recip::default();
        let mut d = (rng(&mut s) % (100 << 24)) as f64 + 65537.0;
        let acc = (unit(&mut s) - 0.5) * d * 0.02;
        for _ in 0..500 {
            d = (d + acc).clamp(65537.0, 127.0 * 16_777_216.0);
            let di = d as u32;
            let k = r.update(di);
            kinds[k as usize] += 1;
            let exact = f64::from(slots) * 2f64.powi(40) / f64::from(di);
            let rel = (f64::from(r.inc(slots)) - exact).abs() / exact;
            worst_rel = worst_rel.max(rel);
            // First crossing at x1 = 2^24 (one whole step): u ~ 1 / d.
            let x1 = 1u32 << 24;
            let fe = f64::from(x1) * exact / 2f64.powi(24);
            if fe < f64::from(slots) * 65536.0 {
                let err = (f64::from(r.first(x1, slots)) - fe).abs() / 65536.0;
                worst_slot = worst_slot.max(err);
            }
            // Last step of a full tick: u ~ 1, error in slots ~ S * rel.
            worst_slot = worst_slot.max(rel * f64::from(slots));
        }
    }
    assert!(
        worst_rel <= 2f64.powi(-12) + 2f64.powi(-15),
        "rel {worst_rel}"
    );
    assert!(worst_slot < 0.05, "slot {worst_slot}");
    assert!(kinds[RecipKind::Kept as usize] > 0);
    assert!(kinds[RecipKind::Newton as usize] > 0);
    assert!(kinds[RecipKind::Reseed as usize] >= 200);
    let mut r = Recip::default();
    assert_eq!(r.update(SLOW_D1), RecipKind::Slow);
    // A large jump reseeds; a constant d keeps; an octave keeps.
    assert_eq!(r.update(10 << 24), RecipKind::Reseed);
    assert_eq!(r.update(10 << 24), RecipKind::Kept);
    assert_eq!(r.update(15 << 24), RecipKind::Reseed);
    assert_eq!(r.update((15 << 24) + (15 << 17)), RecipKind::Newton);
    // A small change across an octave shifts r: no division.
    assert_eq!(r.update((1 << 28) - (1 << 14)), RecipKind::Reseed);
    assert_ne!(r.update((1 << 28) + (1 << 14)), RecipKind::Reseed);
}

// ------------------------------------------------------------ harness

const R: usize = 8;
const S: usize = 128;
const TL: usize = 128;
type Tab = Table<R, S, TL, 1>;

fn bits(m: usize) -> MotorBits {
    MotorBits {
        step: 1 << m,
        dir_port: 0,
        dir_fwd: 1 << (16 + 8 + m),
        dir_rev: 1 << (8 + m),
    }
}

/// One step on the pins.
#[derive(Clone, Copy, Debug)]
struct Played {
    tick: u32,
    dir: i8,
    /// Slot inside its frame.
    slot: u16,
    /// DIR was written at this frame's start.
    dir_frame: bool,
    /// When the pulse actually happened (a late player catches up; DIR
    /// writes at the actual frame start).
    actual: u32,
    /// Actual time of this frame's DIR write.
    dir_at: u32,
}

/// One step as the evaluator counted it, with its sample.
#[derive(Clone, Copy, Debug)]
struct Ideal {
    at: u32,
    dir: i8,
    state: State,
    /// 1-based index in the sample.
    i: u32,
    n: u32,
    /// First stepping sample after a direction change.
    rev: bool,
}

struct Motor {
    eval: Evaluator,
    next: u32,
    segs: Vec<Prepared>,
    ideal: Vec<Ideal>,
    played: Vec<Played>,
    pins_dir: i8,
    last_dir: i8,
}

struct Run<const M: usize> {
    grid: Grid,
    t: u32,
    filler: Filler<M>,
    table: &'static Tab,
    player: Player,
    motors: Vec<Motor>,
    /// Player lag in frames: `None` plays every frame the moment it is
    /// sealed (ahead of time); `Some(l)` finishes frame `k` only once
    /// `now >= start_k + (l + 1) T` (an on-time player is `Some(0)`: the
    /// frame being played is not consumed yet).
    lag: Option<u32>,
}

/// The player lags the test runs use: ahead (plays at seal), on time,
/// one and two frames late.
const LAGS: [Option<u32>; 4] = [None, Some(0), Some(1), Some(2)];

fn leak() -> &'static Tab {
    std::boxed::Box::leak(std::boxed::Box::new(Tab::new()))
}

impl<const M: usize> Run<M> {
    fn new(grid: Grid, t0: u32, starts: [u32; M], segs: Vec<Vec<Prepared>>) -> Self {
        let mut b = [MotorBits::default(); M];
        for (m, x) in b.iter_mut().enumerate() {
            *x = bits(m);
        }
        let t = grid.motion_ticks();
        Self {
            grid,
            t,
            filler: Filler::new(grid, b, t0).unwrap(),
            table: leak(),
            player: Player::new(0, grid.slot_ticks),
            lag: None,
            motors: segs
                .into_iter()
                .zip(starts)
                .map(|(mut segs, start)| {
                    segs.reverse();
                    Motor {
                        eval: Evaluator::new(0),
                        next: start,
                        segs,
                        ideal: Vec::new(),
                        played: Vec::new(),
                        pins_dir: 0,
                        last_dir: 0,
                    }
                })
                .collect(),
        }
    }

    fn lagged(mut self, lag: Option<u32>) -> Self {
        self.lag = lag;
        self
    }

    /// One motion-context run at `now`: evaluate every sample up to the
    /// lead, fill, seal.
    fn tick(&mut self, now: u32) {
        let lead = LEAD_TICKS * self.t;
        let mut jobs = Vec::new();
        for (mi, m) in self.motors.iter_mut().enumerate() {
            loop {
                if (now.wrapping_add(lead).wrapping_sub(m.next) as i32) < 0 {
                    break;
                }
                if m.eval.is_idle() {
                    let Some(p) = m.segs.pop() else { break };
                    m.eval.load_prepared(&p).unwrap();
                }
                let n = m.eval.advance();
                let st = m.eval.state_before_last();
                let (f, d) = m.eval.chord_before_last();
                if n != 0 {
                    let rev = m.last_dir != 0 && m.last_dir != n.signum() as i8;
                    m.last_dir = n.signum() as i8;
                    for i in 1..=n.unsigned_abs() {
                        m.ideal.push(Ideal {
                            at: m.next,
                            dir: n.signum() as i8,
                            state: st,
                            i,
                            n: n.unsigned_abs(),
                            rev,
                        });
                    }
                    jobs.push(Job {
                        motor: mi as u8,
                        steps: n,
                        chord: Chord::from_q55(f, d),
                        at: m.next,
                    });
                }
                m.next = m.next.wrapping_add(self.t);
            }
        }
        self.filler.fill(self.table, &jobs, now);
        self.filler.seal(self.table, now.wrapping_add(lead), now);
    }

    /// Play every sealed frame the player has reached by `now` (see
    /// `lag`).
    fn play(&mut self, now: u32) {
        while let Some(f) = self.table.frame_at(self.player.frame()) {
            if f.ready.load(Ordering::Acquire) == 0 {
                break;
            }
            let start = f.start.load(Ordering::Relaxed);
            let begun = match self.lag {
                None => start,
                Some(l) => {
                    if (now.wrapping_sub(start.wrapping_add((l + 1) * self.t)) as i32) < 0 {
                        break;
                    }
                    start.wrapping_add(l * self.t)
                }
            };
            let Some(fs) = self.player.begin(self.table, begun) else {
                break;
            };
            let st = self.grid.slot_ticks;
            let mut dir_set = [false; 8];
            for (m, mo) in self.motors.iter_mut().enumerate() {
                let b = bits(m);
                if fs.dir[0] & b.dir_fwd != 0 {
                    mo.pins_dir = 1;
                    dir_set[m] = true;
                }
                if fs.dir[0] & b.dir_rev != 0 {
                    mo.pins_dir = -1;
                    dir_set[m] = true;
                }
            }
            // A late player fires every past event at once, one pulse
            // (here one slot) after the other.
            let mut cursor = begun;
            let mut last_slot = 0;
            let mut emit = |motors: &mut Vec<Motor>, word: u32, slot: u16, sched: u32, due: u32| {
                let actual = if (due.wrapping_sub(cursor) as i32) > 0 {
                    due
                } else {
                    cursor
                };
                cursor = actual.wrapping_add(st);
                for (m, mo) in motors.iter_mut().enumerate() {
                    if word & (1 << m) != 0 {
                        mo.played.push(Played {
                            tick: sched,
                            dir: mo.pins_dir,
                            slot,
                            dir_frame: dir_set[m],
                            actual,
                            dir_at: begun,
                        });
                    }
                }
            };
            while let Some(ev) = self.player.next(self.table) {
                last_slot = ev.slot;
                let sched = fs.start + u32::from(ev.slot) * st;
                emit(&mut self.motors, ev.set, ev.slot, sched, ev.due);
            }
            while let Some(w) = self.player.tail(self.table) {
                // Tail rounds follow the last slot event, one slot each.
                last_slot += 1;
                let sched = fs.start + u32::from(last_slot) * st;
                emit(&mut self.motors, w, last_slot, sched, sched);
            }
            self.player.end(self.table);
        }
    }

    fn run(&mut self, t0: u32, ticks: u32, jitter: u32, seed: u64) {
        let mut s = seed | 1;
        for j in 0..ticks {
            let jit = if jitter == 0 {
                0
            } else {
                (rng(&mut s) % u64::from(jitter)) as u32
            };
            let now = t0 + j * self.t + jit;
            self.tick(now);
            self.play(now);
        }
        // Drain: the motors are at rest, the player catches up.
        for j in ticks..ticks + R as u32 + 6 {
            let now = t0 + j * self.t;
            self.tick(now);
            self.play(now);
        }
    }
}

/// Position of a sample's cubic at tick fraction u (steps, f64).
fn x_at(st: &State, u: f64) -> f64 {
    let q = Q55 as f64;
    let p = st.position as f64 / q;
    let (d1, d2, d3) = (st.d1 as f64 / q, st.d2 as f64 / q, st.d3 as f64 / q);
    p + u * d1 + u * (u - 1.0) / 2.0 * d2 + u * (u - 1.0) * (u - 2.0) / 6.0 * d3
}
fn v_at(st: &State, u: f64) -> f64 {
    let q = Q55 as f64;
    let (d1, d2, d3) = (st.d1 as f64 / q, st.d2 as f64 / q, st.d3 as f64 / q);
    d1 + (u - 0.5) * d2 + (3.0 * u * u - 6.0 * u + 2.0) / 6.0 * d3
}

/// Ideal crossing of step `i` on the cubic (bisection; the cubic is
/// monotone in the window for the samples checked).
fn ideal_u(st: &State, dir: i8, i: u32) -> f64 {
    let w = (st.position >> FRAC_BITS) as f64;
    let target = if dir > 0 {
        w + f64::from(i)
    } else {
        w - f64::from(i) + 1.0
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        let reached = if dir > 0 {
            x_at(st, mid) >= target
        } else {
            x_at(st, mid) < target
        };
        if reached { hi = mid } else { lo = mid }
    }
    hi
}

/// Random trajectory: chained segments (cubic, quadratic, constant) with
/// velocities up to `vmax` steps per tick and the given acceleration and
/// jerk scales (steps per tick^2, per tick^3).
fn trajectory(
    s: &mut u64,
    vmax: f64,
    amax: f64,
    jmax: f64,
    ticks: u32,
    reverse: bool,
) -> Vec<Prepared> {
    let q = Q55 as f64;
    let mut v = 0.0f64;
    let mut out = Vec::new();
    let mut left = ticks as i64;
    while left > 0 {
        let dur = (20 + rng(s) % 300) as i64;
        let dur = dur.min(left);
        left -= dur;
        let lo = if reverse { -vmax } else { 0.0 };
        let target = lo + unit(s) * (vmax - lo);
        let a = ((target - v) / dur as f64).clamp(-amax, amax);
        let j = if rng(s).is_multiple_of(3) {
            (unit(s) - 0.5) * 2.0 * jmax
        } else {
            0.0
        };
        // Keep |velocity| <= vmax over the segment (jerk adds j t^2 / 2).
        let mut d2 = a;
        let mut d3 = j;
        let dt = dur as f64;
        let vend = v + d2 * dt + d3 * dt * dt / 2.0;
        if vend.abs() > vmax || (!reverse && vend < 0.0) {
            d3 = 0.0;
            d2 = ((target - v) / dt).clamp(-amax, amax);
        }
        out.push(Prepared {
            d1: (v * q) as i64,
            d2: (d2 * q) as i64,
            d3: (d3 * q) as i64,
            duration: dur as u32,
        });
        // Velocity after the segment (forward differences).
        v += d2 * dt + d3 * dt * (dt - 1.0) / 2.0;
        v = v.clamp(-vmax, vmax);
    }
    // Come to rest.
    out.push(Prepared {
        d1: 0,
        d2: 0,
        d3: 0,
        duration: 4 * LEAD_TICKS,
    });
    out
}

struct Check {
    worst_err_slots: f64,
    /// Worst |error| at 1 step per tick or faster.
    worst_fast: f64,
    worst_over_bound: f64,
    checked: u64,
}

/// Every invariant of a finished run; returns the measured placement
/// error against the ideal cubic.
fn check<const M: usize>(run: &Run<M>, precise_only: bool, windows: bool) -> Check {
    let g = run.grid;
    let st = f64::from(g.slot_ticks);
    let t = f64::from(run.t);
    let mut c = Check {
        worst_err_slots: 0.0,
        worst_fast: 0.0,
        worst_over_bound: f64::MIN,
        checked: 0,
    };
    for (mi, m) in run.motors.iter().enumerate() {
        // Count exact: the pins carry every step the evaluator counted.
        assert_eq!(m.played.len(), m.ideal.len(), "motor {mi}: count");
        let mut prev: Option<Played> = None;
        for (p, id) in m.played.iter().zip(m.ideal.iter()) {
            assert_eq!(p.dir, id.dir, "motor {mi}: direction at {}", p.tick);
            // Inside its own window (slot floor: up to one slot early).
            // A reversal waits for the next frame boundary (DIR is written
            // there): up to one more tick.
            let rel = p.tick.wrapping_sub(id.at) as i32;
            let late = if id.rev { 2 * run.t } else { run.t } as i32;
            assert!(
                !windows || (rel >= -(g.slot_ticks as i32) && rel < late),
                "motor {mi}: step at {} outside window {}",
                p.tick,
                id.at
            );
            if let Some(q) = prev {
                let gap = p.tick.wrapping_sub(q.tick) as i32;
                // (Tail rounds of an over-full window may run into the
                // next frame: not checked with `windows` off.)
                assert!(
                    !windows || gap >= g.slot_ticks as i32,
                    "motor {mi}: two steps in one slot"
                );
                if q.dir != p.dir {
                    // DIR setup: at least one slot after the frame start,
                    // and at least one slot after the actual DIR write.
                    assert!(
                        p.dir_frame
                            && p.slot >= 1
                            && p.actual.wrapping_sub(p.dir_at) as i32 >= g.slot_ticks as i32,
                        "motor {mi}: DIR setup {q:?} {p:?} {id:?}"
                    );
                }
            }
            prev = Some(*p);
            // Placement error against the ideal cubic.
            let u = ideal_u(&id.state, id.dir, id.i);
            let v = v_at(&id.state, u).abs();
            let v0 = v_at(&id.state, 0.0);
            let v1 = v_at(&id.state, 1.0);
            let q = Q55 as f64;
            let (d2, d3) = (id.state.d2 as f64 / q, id.state.d3 as f64 / q);
            if v0 * v1 <= 0.0 || v < 0.02 || id.rev {
                continue; // near rest: only the window bound applies
            }
            if precise_only && f64::from(id.n) * f64::from(g.gap) * 2.0 > f64::from(g.slots) {
                continue;
            }
            let ideal_tick = f64::from(id.at) + u * t;
            let err = (f64::from(p.tick) - ideal_tick) / st;
            // Bound: chord error a T^2 / 8 + 0.064 j T^3 (in steps) over
            // the speed, plus the Q.24 truncation, plus one slot (floor).
            let pos = d2.abs() / 8.0 + 0.0642 * d3.abs() + 2f64.powi(-22);
            // Speed: its smallest magnitude over the window (the time
            // error is the position error over the speed near the step).
            let vmin = v.min(v0.abs()).min(v1.abs());
            // Position over speed is first order: 5 % for the curvature.
            // One slot (floor) plus the reciprocal tolerance (S x 2^-12).
            let bound =
                1.05 * pos / vmin * f64::from(g.slots) + 1.0 + f64::from(g.slots) * 2f64.powi(-12);
            c.worst_err_slots = c.worst_err_slots.max(err.abs());
            if vmin >= 1.0 {
                c.worst_fast = c.worst_fast.max(err.abs());
            }
            c.worst_over_bound = c.worst_over_bound.max(err.abs() - bound);
            c.checked += 1;
        }
    }
    c
}

fn starts<const M: usize>(s: &mut u64, t0: u32, t: u32) -> [u32; M] {
    let mut a = [0; M];
    for x in &mut a {
        *x = t0 + 3 * t + (rng(s) % u64::from(t)) as u32;
    }
    a
}

/// Property run: four motors, random phases, accelerations up to the
/// proposal's aggressive case, no budget: counts exact, every step in its
/// window, spacing and DIR rules, and the placement error within
/// a T^2/8 (+ jerk term) over the speed plus one slot.
#[test]
fn placement_within_bound_and_exact() {
    // 10 kHz G0 grid, 100 us tick. Aggressive case of the proposal:
    // a = 3.2e6 steps/s^2 -> 0.032 steps/tick^2; j = 1.6e8 steps/s^3 ->
    // 1.6e-4 steps/tick^3. Speeds up to 0.45 S/gap steps per tick.
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let mut worst = 0f64;
    let mut fast = 0f64;
    let mut over = f64::MIN;
    let mut n = 0;
    for (seed, lag) in (1..=12u64).flat_map(|s| LAGS.map(|l| (s, l))) {
        let mut s = seed * 7919;
        let t0 = (rng(&mut s) as u32) | 1;
        let t = grid.motion_ticks();
        let segs = (0..4)
            .map(|_| trajectory(&mut s, 20.0, 0.032, 1.6e-4, 1500, seed % 2 == 0))
            .collect();
        let st = starts::<4>(&mut s, t0, t);
        let mut run = Run::<4>::new(grid, t0, st, segs).lagged(lag);
        run.run(t0, 1600, t / 2, seed);
        let c = check(&run, true, true);
        worst = worst.max(c.worst_err_slots);
        fast = fast.max(c.worst_fast);
        over = over.max(c.worst_over_bound);
        n += c.checked;
        assert_eq!(run.filler.stats.tail, 0, "lag {lag:?}");
        // Eight frames: two frames of player lag never cut a window.
        assert_eq!(run.filler.stats.clamped, 0, "lag {lag:?}");
        assert!(!run.filler.fault());
    }
    std::println!(
        "placement: {n} steps, worst |error| {worst:.3} slots ({fast:.3} at >= 1 step/tick), worst error minus bound {over:.4}"
    );
    assert!(n > 400_000);
    assert!(over <= 0.0, "error above the bound by {over}");
}

/// The same on the H723 grid (S = 50 at 20 kHz): the placement is shared.
#[test]
fn placement_on_the_h7_grid() {
    let grid = Grid::H7_20KHZ;
    for lag in LAGS {
        let mut s = 4242;
        let t0 = 1000;
        let t = grid.motion_ticks();
        let segs = (0..3)
            .map(|_| trajectory(&mut s, 10.0, 0.008, 2e-5, 2000, true))
            .collect();
        let st = starts::<3>(&mut s, t0, t);
        let mut run = Run::<3>::new(grid, t0, st, segs).lagged(lag);
        run.run(t0, 2100, 0, 3);
        let c = check(&run, true, true);
        std::println!(
            "h7 placement (lag {lag:?}): {} steps, worst |error| {:.3} slots",
            c.checked,
            c.worst_err_slots
        );
        assert!(c.checked > 2_000);
        assert!(c.worst_over_bound <= 0.0, "lag {lag:?}");
    }
}

/// The advertised limit of a timed G0 build (`step_play::G0_TIMED`):
/// four and six motors at up to `L` steps per tick, reversing at speed,
/// under every player lag: counts exact, nothing lost or clamped, every
/// frame within the event budget, its tail within `2L + 2` rounds, and the
/// event interrupt's worst-case cost per frame (`G0_COST`) over its share
/// never piles up to more than one frame of debt (the ring's spare frames
/// absorb a transient: a reversal or a late fill).
#[test]
fn limit_stream_keeps_budget_cost_and_counts() {
    use crate::step_play::{G0_COST, G0_TIMED};
    let lim = G0_TIMED;
    let grid = Grid::G0_10KHZ;
    assert_eq!(u32::from(grid.budget), lim.events);
    let l = f64::from(lim.steps_per_tick);
    let run_cost = G0_COST.entry + (lim.chunk - 1) * G0_COST.pulse;
    let mut over = 0u32;
    let mut frames = 0u32;
    let mut debt_max = 0u32;
    let mut merged = 0u32;
    for (motors, lag) in [4usize, 6].into_iter().flat_map(|m| LAGS.map(|l| (m, l))) {
        let mut s = 31337 + motors as u64;
        let t0 = 0x8000_0000;
        let t = grid.motion_ticks();
        // `vmax` just below L: the evaluator's whole-step count per sample
        // is at most L (checked below).
        let segs: Vec<Vec<Prepared>> = (0..motors)
            .map(|_| trajectory(&mut s, l - 0.01, 0.5, 0.0, 800, true))
            .collect();
        let st: Vec<u32> = (0..motors).map(|i| t0 + 3 * t + 37 * i as u32).collect();
        macro_rules! go {
            ($m:literal) => {{
                let mut run =
                    Run::<$m>::new(grid, t0, st.clone().try_into().unwrap(), segs.clone())
                        .lagged(lag);
                let mut debt = 0u32;
                for j in 0..900 + R as u32 + 6 {
                    let now = t0 + j * t;
                    run.tick(now);
                    // The frame sealed this tick (one per tick here).
                    let f = run
                        .table
                        .frame_at(run.filler.base().wrapping_sub(1))
                        .unwrap();
                    let ev = f.events();
                    let tail = f.tail_len.load(Ordering::Relaxed);
                    assert!(ev <= lim.events, "{ev} events");
                    assert!(tail <= 2 * lim.steps_per_tick + 2, "{tail} tail rounds");
                    let cost = ev * G0_COST.entry + tail.div_ceil(lim.chunk) * run_cost;
                    debt = (debt + cost).saturating_sub(lim.share);
                    debt_max = debt_max.max(debt);
                    over += u32::from(cost > lim.share);
                    frames += 1;
                    run.play(now);
                }
                for m in &run.motors {
                    assert!(
                        m.ideal.iter().all(|i| i.n <= lim.steps_per_tick),
                        "sample above the limit"
                    );
                }
                let _ = check(&run, false, false);
                let fs = run.filler.stats;
                assert_eq!(
                    (fs.lost, fs.clamped),
                    (0, 0),
                    "{motors} motors, lag {lag:?}: {fs:?}"
                );
                assert!(!run.filler.fault());
                merged += fs.merged;
            }};
        }
        if motors == 4 {
            go!(4);
        } else {
            go!(6);
        }
    }
    std::println!(
        "limit {} steps/tick: {frames} frames, {over} over the share, debt max {debt_max} ticks, {merged} steps to the tail",
        lim.steps_per_tick
    );
    assert!(merged > 0, "the budget was never reached");
    assert!(debt_max <= 800, "debt {debt_max}");
}

/// One step past the limit is refused by the per-sample check (the board
/// raises the normal `Late` StopMotion fault), and placing it anyway
/// loses nothing (the stop plays out what is queued).
#[test]
fn above_the_limit_is_refused_and_still_exact() {
    use crate::step_play::G0_TIMED;
    let lim = G0_TIMED;
    assert!(lim.admits(lim.steps_per_tick as i32) && lim.admits(-(lim.steps_per_tick as i32)));
    assert!(!lim.admits(lim.steps_per_tick as i32 + 1));
    assert!(!lim.admits(-(lim.steps_per_tick as i32) - 1));
    let grid = Grid::G0_10KHZ;
    for lag in LAGS {
        let mut s = 99;
        let t0 = 1234;
        let t = grid.motion_ticks();
        let segs = (0..4)
            .map(|_| {
                trajectory(
                    &mut s,
                    2.0 * f64::from(lim.steps_per_tick),
                    1.0,
                    0.0,
                    60,
                    true,
                )
            })
            .collect();
        let mut run = Run::<4>::new(grid, t0, [t0 + 3 * t; 4], segs).lagged(lag);
        run.run(t0, 70, 0, 5);
        let _ = check(&run, false, false);
        assert!(
            run.motors
                .iter()
                .any(|m| m.ideal.iter().any(|i| !lim.admits(i.n as i32)))
        );
        assert_eq!(run.filler.stats.lost, 0, "lag {lag:?}");
    }
}

/// Above S / gap steps per tick a motor takes the coarse path (one slot
/// apart), above the room of its window the tail: counts exact.
#[test]
fn coarse_and_tail_paths_keep_counts() {
    for ((grid, v), lag) in [
        (
            Grid {
                budget: u16::MAX,
                ..Grid::G0_10KHZ
            },
            80.0,
        ),
        (Grid::H7_20KHZ, 120.0),
    ]
    .into_iter()
    .flat_map(|g| LAGS.map(|l| (g, l)))
    {
        let mut s = 5;
        let t0 = 77;
        let t = grid.motion_ticks();
        let segs = (0..2)
            .map(|_| trajectory(&mut s, v, 2.0, 0.0, 400, true))
            .collect();
        let st = starts::<2>(&mut s, t0, t);
        let mut run = Run::<2>::new(grid, t0, st, segs).lagged(lag);
        run.run(t0, 500, 0, 9);
        let _ = check(&run, false, run.filler.stats.tail == 0);
        assert!(run.filler.stats.coarse > 0);
        if grid.slots == 50 {
            assert!(run.filler.stats.tail > 0, "{:?}", run.filler.stats);
        }
    }
}

/// Late fill: the motion context runs late (after the frame its samples
/// fall into began): steps whose slots passed move to the first future
/// slots, counted, count exact; nothing is ever placed in the past.
#[test]
fn late_fill_moves_steps_and_keeps_counts() {
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let t = grid.motion_ticks();
    for lag in LAGS {
        let t0 = 5000;
        let mut s = 8;
        let segs = (0..3)
            .map(|_| trajectory(&mut s, 10.0, 0.05, 0.0, 600, true))
            .collect();
        let st = starts::<3>(&mut s, t0, t);
        let mut run = Run::<3>::new(grid, t0, st, segs).lagged(lag);
        let mut late_seen = false;
        for j in 0..700u32 {
            // Every 50th run is 2.5 ticks late (so its samples' windows have
            // begun), the next ones catch up.
            let late = if j % 50 == 0 { 5 * t / 2 } else { 0 };
            let now = t0 + j * t + late;
            let old_base = run.filler.base();
            run.tick(now);
            // No step is ever placed before `now` (in the frames this run
            // sealed; a lagging player may still hold older ones).
            let mut k = old_base;
            while k != run.filler.base() {
                let f = run.table.frame_at(k).unwrap();
                let start = f.start.load(Ordering::Relaxed);
                for slot in 0..usize::from(grid.slots) {
                    if f.occupied(slot) {
                        let tick = start + slot as u32 * grid.slot_ticks;
                        if (tick.wrapping_sub(now) as i32) < 0 {
                            late_seen = true;
                        }
                    }
                }
                k += 1;
            }
            run.play(now);
        }
        for j in 700..700 + R as u32 + 6 {
            let now = t0 + j * t;
            run.tick(now);
            run.play(now);
        }
        // Late steps leave their windows (late, never early beyond a slot of
        // a window they were not moved out of): counts, directions, spacing.
        let _ = check(&run, false, false);
        let st = run.filler.stats;
        assert!(st.late_fills > 0 && st.late_steps > 0, "{st:?}");
        assert!(!late_seen, "a step was left in a slot before the fill");
    }
}

/// Discard with a lagging player (findings 1 and 2 of the round A review):
/// the clear happens while sealed frames still wait for the player and a
/// reversal's DIR word is among the dropped ones; the stream then resumes.
/// The player must pass through, counts (played + discarded) stay exact
/// and every later step goes in its own direction.
#[test]
fn clear_under_lag_then_resume() {
    let grid = Grid::G0_10KHZ;
    let t = grid.motion_ticks();
    for (seed, lag) in (1..=6u64).flat_map(|s| [Some(0), Some(1), Some(2)].map(|l| (s, l))) {
        let mut s = seed * 131;
        let segs = (0..2)
            .map(|_| trajectory(&mut s, 6.0, 0.2, 0.0, 1200, true))
            .collect();
        let mut run = Run::<2>::new(grid, 0, [3 * t, 3 * t + 17], segs).lagged(lag);
        let mut gone_total = 0;
        for j in 0..1300u32 {
            let now = j * t;
            run.tick(now);
            if j % 97 == 50 {
                // Steps handed over but not on the pins: the newest ones.
                let mut per = [0usize; 2];
                for k in 0..R as u32 {
                    let f = run.table.frame_at(k).unwrap();
                    for slot in 0..S {
                        let w = f.word(slot);
                        per[0] += (w & 1) as usize;
                        per[1] += (w >> 1 & 1) as usize;
                    }
                    for r in 0..f.tail_len.load(Ordering::Relaxed) as usize {
                        let w = f.tail[r].load(Ordering::Relaxed);
                        per[0] += (w & 1) as usize;
                        per[1] += (w >> 1 & 1) as usize;
                    }
                }
                let gone = run.filler.clear(run.table);
                assert_eq!(gone as usize, per[0] + per[1], "seed {seed} lag {lag:?}");
                gone_total += gone;
                for (m, n) in run.motors.iter_mut().zip(per) {
                    let keep = m.ideal.len() - n;
                    m.ideal.truncate(keep);
                }
            }
            run.play(now);
        }
        for j in 1300..1300 + R as u32 + 6 {
            run.tick(j * t);
            run.play(j * t);
        }
        assert!(gone_total > 0);
        let _ = check(&run, false, false);
    }
}

/// Two samples of one motor whose steps both overflow into the same
/// frame's burst tail (finding 3): a player two frames behind caps the
/// window, so both go to the tail of frame 3. The second sample's rounds
/// must follow the first's (nothing merges); a tail too short for them is
/// counted as lost and flags a fault, never silent.
#[test]
fn repeated_tail_in_one_frame_keeps_counts() {
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let t = grid.motion_ticks();
    for tail_rounds_enough in [true, false] {
        let mut f = Filler::<1>::new(grid, [bits(0)], 0).unwrap();
        let job = |at: u32| Job {
            motor: 0,
            steps: 105,
            chord: Chord {
                frac: 0,
                d1: 105 * ONE as i32,
            },
            at,
        };
        let jobs = [job(3 * t), job(3 * t + t / 2)];
        let mut played = 0u32;
        let mut run = |table: &dyn Fn(&mut Filler<1>, &mut u32)| table(&mut f, &mut played);
        if tail_rounds_enough {
            let table: &'static Table<4, S, 256, 1> =
                std::boxed::Box::leak(std::boxed::Box::new(Table::new()));
            run(&|f, played| {
                f.seal(table, 2 * t, 0); // frames 0 and 1 wait for the player
                f.fill(table, &jobs, 0);
                f.seal(table, 8 * t, 0);
                let mut p = Player::new(0, grid.slot_ticks);
                while p.begin(table, 0).is_some() {
                    while let Some(e) = p.next(table) {
                        *played += e.set & 1;
                    }
                    while let Some(w) = p.tail(table) {
                        *played += w & 1;
                    }
                    p.end(table);
                }
            });
        } else {
            let table: &'static Table<4, S, 16, 1> =
                std::boxed::Box::leak(std::boxed::Box::new(Table::new()));
            run(&|f, played| {
                f.seal(table, 2 * t, 0);
                f.fill(table, &jobs, 0);
                f.seal(table, 8 * t, 0);
                let mut p = Player::new(0, grid.slot_ticks);
                while p.begin(table, 0).is_some() {
                    while let Some(e) = p.next(table) {
                        *played += e.set & 1;
                    }
                    while let Some(w) = p.tail(table) {
                        *played += w & 1;
                    }
                    p.end(table);
                }
            });
        }
        assert_eq!(played + f.stats.lost, 210, "{:?}", f.stats);
        assert_eq!(f.fault(), f.stats.lost > 0);
        if !tail_rounds_enough {
            assert!(f.stats.lost > 0 && f.fault(), "{:?}", f.stats);
        }
    }
}

/// Fault: clearing discards exactly the steps not yet played; the player
/// then passes through the sealed frames and finds nothing.
#[test]
fn clear_discards_pending() {
    let grid = Grid::G0_10KHZ;
    let t = grid.motion_ticks();
    let mut s = 3;
    let segs = (0..2)
        .map(|_| trajectory(&mut s, 5.0, 0.05, 0.0, 200, false))
        .collect();
    let mut run = Run::<2>::new(grid, 0, [3 * t, 3 * t + 17], segs);
    run.run(0, 100, 0, 1);
    // Fill ahead without playing.
    let now = (100 + R as u32 + 6) * t;
    run.tick(now);
    let pending = {
        let mut n = 0;
        for k in 0..R as u32 {
            let f = run.table.frame_at(k).unwrap();
            for slot in 0..S {
                n += (f.word(slot) & 0b11).count_ones();
            }
        }
        n
    };
    let gone = run.filler.clear(run.table);
    assert_eq!(gone, pending);
    assert!(gone > 0);
    let before: usize = run.motors.iter().map(|m| m.played.len()).sum();
    run.play(now);
    let played: usize = run.motors.iter().map(|m| m.played.len()).sum();
    assert_eq!(played, before, "nothing left to play after the clear");
    let counted: usize = run.motors.iter().map(|m| m.ideal.len()).sum();
    assert_eq!(played + gone as usize, counted);
}

/// The player at a frame that is not sealed yet waits (nothing skipped)
/// and plays it in full once sealed.
#[test]
fn player_waits_for_a_late_frame() {
    let grid = Grid::G0_10KHZ;
    let t = grid.motion_ticks();
    let table = leak();
    let mut f = Filler::<1>::new(grid, [bits(0)], 0).unwrap();
    let mut p = Player::new(0, grid.slot_ticks);
    assert!(p.begin(table, 0).is_none());
    assert_eq!(p.waits, 1);
    let job = Job {
        motor: 0,
        steps: 3,
        chord: Chord {
            frac: 0,
            d1: 3 * ONE as i32 + 1,
        },
        at: 0,
    };
    f.fill(table, &[job], 0);
    assert!(p.begin(table, 0).is_none());
    assert_eq!(p.waits, 1);
    f.seal(table, t, 0);
    let fs = p.begin(table, 0).unwrap();
    assert_eq!(fs.start, 0);
    // Forward from an integer: first step at DIR setup (slot >= 1) or its
    // ideal 33.
    let mut slots = Vec::new();
    while let Some(e) = p.next(table) {
        slots.push(e.slot);
    }
    assert_eq!(slots, [33, 66, 99]);
    assert!(fs.dir[0] & bits(0).dir_fwd != 0);
}

/// The clamp-free fast path of `place` gives exactly the general path's
/// output on the inputs it takes (review of round A): the same runs
/// (constant direction and reversing, all lags) with the fast path on
/// and forced off play every step at the same slot of the same frame.
#[test]
fn fast_path_equals_the_general_path() {
    let grid = Grid {
        budget: u16::MAX,
        ..Grid::G0_10KHZ
    };
    let mut fast_taken = 0u32;
    for (seed, lag) in (1..=6u64).flat_map(|s| LAGS.map(|l| (s, l))) {
        let played = |slow: bool| {
            FORCE_SLOW.with(|f| f.set(slow));
            let mut s = seed * 104_729;
            let t0 = (rng(&mut s) as u32) | 1;
            let t = grid.motion_ticks();
            let segs = (0..4)
                .map(|_| trajectory(&mut s, 20.0, 0.032, 1.6e-4, 800, seed % 2 == 0))
                .collect();
            let st = starts::<4>(&mut s, t0, t);
            let mut run = Run::<4>::new(grid, t0, st, segs).lagged(lag);
            run.run(t0, 900, t / 2, seed);
            FORCE_SLOW.with(|f| f.set(false));
            let p: Vec<Vec<(u32, u16, i8)>> = run
                .motors
                .iter()
                .map(|m| m.played.iter().map(|x| (x.tick, x.slot, x.dir)).collect())
                .collect();
            (p, run.filler.stats)
        };
        let (a, sa) = played(false);
        let (b, sb) = played(true);
        assert_eq!(a, b, "seed {seed} lag {lag:?}");
        assert_eq!((sa.steps, sa.tail, sa.lost), (sb.steps, sb.tail, sb.lost));
        fast_taken = fast_taken.wrapping_add(sa.steps);
    }
    assert!(fast_taken > 10_000);
}
