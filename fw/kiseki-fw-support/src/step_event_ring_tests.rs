// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `step_event_ring`: the ring against a model queue and on
//! two threads (the `ring_` tests, run under Miri), then seeded runs of
//! merger + player on a virtual counter with every pin write decoded:
//! counts exact per motor and direction, pulse, least period, DIR setup
//! and hold, placement against the ideal step times, ring order, a late
//! player, catch-up samples, coarsening, lock-out drops; the limit.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use super::*;
use crate::step_interval::{CHORD_BITS, EventIrqStop, LEAD_TICKS, STATS_FULL};
extern crate std;
use core::cell::Cell;
use std::boxed::Box;
use std::collections::VecDeque;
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

// ------------------------------------------------------------ ring

fn ev(due: u32) -> RingEvent {
    RingEvent {
        due,
        word: due ^ 0xA5A5_0000,
        port: if due % 3 == 0 {
            STEP_EVENT
        } else {
            (due % 4) as u8
        },
        steps: (due % 7) as u8,
    }
}

/// Every operation sequence against a model queue, across the free-running
/// indices' wrap: push refused exactly when full, peek and pop in order,
/// the length, the head's due.
#[test]
fn ring_matches_a_model_queue_across_index_wrap() {
    let depth = if cfg!(miri) { 6 } else { 10 };
    for start in [0u32, u32::MAX - 3] {
        for code in 0..(1u32 << depth) {
            let r = EventRing::<4>::new();
            r.head.store(start, Ordering::Relaxed);
            r.tail.store(start, Ordering::Relaxed);
            let mut model = VecDeque::new();
            let mut next = 1u32;
            for k in 0..depth {
                if code & (1 << k) != 0 {
                    let ok = r.push(&ev(next));
                    assert_eq!(ok, model.len() < 4);
                    if ok {
                        model.push_back(ev(next));
                    }
                    next += 1;
                } else {
                    assert_eq!(r.peek(), model.front().copied());
                    r.pop();
                    model.pop_front();
                }
                assert_eq!(r.len() as usize, model.len());
                assert_eq!(r.head_due(), model.front().map(|e| e.due));
            }
        }
    }
}

/// Two threads: every event pushed arrives once, in order, intact (three
/// words: a torn slot shows). Under Miri this checks the data-race
/// freedom and the Release/Acquire pairing.
#[test]
fn ring_two_threads_pass_events_in_order() {
    let n: u32 = if cfg!(miri) { 200 } else { 100_000 };
    let r = EventRing::<8>::new();
    std::thread::scope(|s| {
        let r = &r;
        s.spawn(move || {
            let mut v = 1u32;
            while v <= n {
                if r.push(&ev(v)) {
                    v += 1;
                } else {
                    std::thread::yield_now();
                }
            }
        });
        let mut want = 1u32;
        while want <= n {
            match r.peek() {
                Some(e) => {
                    assert_eq!(e, ev(want));
                    r.pop();
                    want += 1;
                }
                None => std::thread::yield_now(),
            }
        }
        assert!(r.is_empty());
    });
}

// ------------------------------------------------------------ rig

const T: u32 = crate::step_interval::G0_TIMED_PERIOD;
const TIMING: RingTiming = RingTiming::for_tick(8_000_000);
const LEAD: u32 = LEAD_TICKS * T;
const MM: usize = 4;

/// Motor `m`: STEP bit `m` of the STEP port; DIR on port `m & 1` (two DIR
/// ports, as the SKR's cross-port DIR), bit 8 + m set = forward.
fn bits(m: usize) -> MotorBits {
    MotorBits {
        step: 1 << m,
        dir_port: (m & 1) as u8,
        dir_fwd: 1 << (8 + m),
        dir_rev: 1 << (24 + m),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum W {
    Step(u32),
    Dir(usize, u32),
}

struct Io {
    t: Cell<u32>,
    armed: Option<u32>,
    pended: bool,
    log: Vec<(u32, W)>,
}

impl StepIo for Io {
    fn now(&self) -> u32 {
        self.t.get()
    }
    fn wait_until(&mut self, at: u32) {
        if (at.wrapping_sub(self.t.get()) as i32) > 0 {
            self.t.set(at);
        }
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
        self.log.push((self.t.get(), W::Step(w)));
    }
    fn dir_word(&mut self, port: usize, w: u32) {
        self.log.push((self.t.get(), W::Dir(port, w)));
    }
}

/// One step the merger was given: its sample's window start, ideal time
/// (device ticks, f64, absolute from `base`), direction.
#[derive(Clone, Copy, Debug)]
struct Want {
    ideal: f64,
    dir: i8,
    end: u32,
}

struct Rig {
    merger: Merger<MM>,
    ring: Box<EventRing<RING_EVENTS>>,
    player: RingPlayer,
    shared: SharedPlayStats,
    io: Io,
    /// Every compare entry this late (device ticks).
    late: u32,
    base: u32,
    /// Ring order check: the last due seen pushed, the tail seen.
    seen_tail: u32,
    last_due: Option<u32>,
    want: [Vec<Want>; MM],
    events_per_tick: Vec<u32>,
}

impl Rig {
    fn new(base: u32, late: u32, budget: u32) -> Self {
        let b: [MotorBits; MM] = core::array::from_fn(bits);
        Self {
            merger: Merger::new(b, T, TIMING, budget).unwrap(),
            ring: Box::default(),
            player: RingPlayer::new(TIMING),
            shared: SharedPlayStats::new(),
            io: Io {
                t: Cell::new(base),
                armed: None,
                pended: false,
                log: Vec::new(),
            },
            late,
            base,
            seen_tail: 0,
            last_due: None,
            want: Default::default(),
            events_per_tick: Vec::new(),
        }
    }

    /// One sample of `motor` at window start `at` from Q.24 position `p`
    /// moving `d1` (Q.24 per tick, linear chord): stage it, record the
    /// ideal step times. Returns the new position.
    fn sample(&mut self, motor: usize, p: i64, d1: i32, at: u32) -> i64 {
        let one = 1i64 << CHORD_BITS;
        let q = p + i64::from(d1);
        let w0 = p.div_euclid(one);
        let steps = (q.div_euclid(one) - w0) as i32;
        if steps == 0 {
            return q;
        }
        let f = p.rem_euclid(one) as f64 / one as f64;
        let d = f64::from(d1.unsigned_abs()) / one as f64;
        let rel = f64::from(at.wrapping_sub(self.base));
        for i in 1..=steps.unsigned_abs() {
            let u = if steps > 0 {
                (f64::from(i) - f) / d
            } else {
                (f64::from(i) - 1.0 + f) / d
            };
            self.want[motor].push(Want {
                ideal: rel + u.min(1.0) * f64::from(T),
                dir: steps.signum() as i8,
                end: at.wrapping_add(T).wrapping_sub(self.base),
            });
        }
        let chord = Chord {
            frac: p.rem_euclid(one) as u32,
            d1,
        };
        self.merger.stage(motor, steps, chord, at);
        q
    }

    /// The tick's end at `now` and the player up to the next tick.
    fn end_tick(&mut self, now: u32) {
        if (now.wrapping_sub(self.io.t.get()) as i32) > 0 {
            self.io.t.set(now);
        }
        let before = self.merger.stats.events + self.merger.stats.dirs;
        if self.merger.tick_end(&*self.ring, now) {
            self.ring.arm_idle(&mut self.io, TIMING.lead);
        }
        self.events_per_tick
            .push(self.merger.stats.events + self.merger.stats.dirs - before);
        self.check_order();
        self.play(now.wrapping_add(T));
    }

    /// Every event pushed since the last check is due no earlier than the
    /// one before it (the order invariant).
    fn check_order(&mut self) {
        let tail = self.ring.tail.load(Ordering::Relaxed);
        while self.seen_tail != tail {
            let e = self.ring.read(self.seen_tail);
            if let Some(l) = self.last_due {
                assert!(
                    (e.due.wrapping_sub(l) as i32) >= 0,
                    "ring order: {} after {l}",
                    e.due
                );
            }
            self.last_due = Some(e.due);
            self.seen_tail = self.seen_tail.wrapping_add(1);
        }
    }

    fn play(&mut self, horizon: u32) {
        for _ in 0..100_000 {
            let at = if self.io.pended {
                self.io.pended = false;
                self.io.t.get()
            } else if let Some(a) = self.io.armed {
                let a = a.wrapping_add(self.late);
                if (a.wrapping_sub(horizon) as i32) >= 0 {
                    return;
                }
                a
            } else {
                return;
            };
            if (at.wrapping_sub(self.io.t.get()) as i32) > 0 {
                self.io.t.set(at);
            }
            self.io.armed = None;
            self.player.service::<STATS_FULL, RING_EVENTS, Io>(
                &self.ring,
                &mut self.io,
                &self.shared,
            );
        }
        panic!("player did not settle");
    }

    /// Ticks with no samples until the ring is empty.
    fn drain(&mut self, mut now: u32) {
        for _ in 0..8 {
            self.end_tick(now);
            now = now.wrapping_add(T);
        }
        assert!(self.ring.is_empty());
    }
}

/// The pins decoded: per motor its steps (rise, fall, DIR level), the DIR
/// changes, every rule checked. Returns per motor the steps.
#[derive(Clone, Copy, Debug)]
struct Pulse {
    rise: u32,
    dir: i8,
}

fn decode(rig: &Rig) -> [Vec<Pulse>; MM] {
    let t = TIMING;
    let mut out: [Vec<Pulse>; MM] = Default::default();
    let mut level = [false; MM];
    let mut dir = [0i8; MM];
    let mut last_rise: [Option<u32>; MM] = [None; MM];
    let mut last_fall: [Option<u32>; MM] = [None; MM];
    let mut last_dir: [Option<u32>; MM] = [None; MM];
    let mut any_fall: Option<u32> = None;
    for &(at, w) in &rig.io.log {
        match w {
            W::Step(word) => {
                for m in 0..MM {
                    let b = bits(m).step;
                    if word & b != 0 {
                        assert!(!level[m], "motor {m}: set while high");
                        if let Some(f) = any_fall {
                            assert!(
                                at.wrapping_sub(f) >= t.low,
                                "low time {} at {at}",
                                at.wrapping_sub(f)
                            );
                        }
                        if let Some(r) = last_rise[m] {
                            assert!(
                                at.wrapping_sub(r) >= t.min_period,
                                "motor {m}: period {} at {at}",
                                at.wrapping_sub(r)
                            );
                        }
                        if let Some(d) = last_dir[m] {
                            assert!(
                                at.wrapping_sub(d) >= t.dir_setup,
                                "motor {m}: DIR setup {}",
                                at.wrapping_sub(d)
                            );
                        }
                        assert_ne!(dir[m], 0, "motor {m}: step with DIR unknown");
                        level[m] = true;
                        last_rise[m] = Some(at);
                        out[m].push(Pulse {
                            rise: at,
                            dir: dir[m],
                        });
                    }
                    if word & b.rotate_left(16) != 0 {
                        assert!(level[m]);
                        let r = last_rise[m].unwrap();
                        assert!(
                            at.wrapping_sub(r) >= t.high,
                            "motor {m}: high {}",
                            at.wrapping_sub(r)
                        );
                        level[m] = false;
                        last_fall[m] = Some(at);
                        any_fall = Some(at);
                    }
                }
            }
            W::Dir(port, word) => {
                for m in 0..MM {
                    let b = bits(m);
                    if usize::from(b.dir_port) != port {
                        continue;
                    }
                    let d = if word & b.dir_fwd != 0 {
                        1
                    } else if word & b.dir_rev != 0 {
                        -1
                    } else {
                        continue;
                    };
                    assert!(!level[m], "motor {m}: DIR while STEP high");
                    if let Some(f) = last_fall[m] {
                        assert!(
                            at.wrapping_sub(f) >= t.dir_hold,
                            "motor {m}: DIR hold {}",
                            at.wrapping_sub(f)
                        );
                    }
                    dir[m] = d;
                    last_dir[m] = Some(at);
                }
            }
        }
    }
    assert!(level.iter().all(|l| !l), "a pulse left high");
    out
}

/// Counts and directions exact per motor; placement: never earlier than
/// `early` before the ideal time, at most `late` after it. Returns the
/// worst lateness and earliness (device ticks).
fn check_steps(rig: &Rig, early: f64, late: f64) -> (f64, f64) {
    let pins = decode(rig);
    let (mut worst_late, mut worst_early) = (0f64, 0f64);
    for m in 0..MM {
        assert_eq!(pins[m].len(), rig.want[m].len(), "motor {m}: count");
        for (k, (p, w)) in pins[m].iter().zip(&rig.want[m]).enumerate() {
            assert_eq!(p.dir, w.dir, "motor {m}: step {k} direction");
            let rel = f64::from(p.rise.wrapping_sub(rig.base));
            // Ideal integer tick (the entry's nominal time truncates;
            // the reciprocal's error is below a tick here).
            let d = rel - w.ideal.floor();
            assert!(
                d >= -early - 1.0,
                "motor {m}: step {k} at {rel} early against {} by {}",
                w.ideal,
                -d
            );
            assert!(
                d <= late + 1.0,
                "motor {m}: step {k} at {rel} late against {} (window end {}) by {d}",
                w.ideal,
                w.end
            );
            worst_late = worst_late.max(d);
            worst_early = worst_early.max(-d);
        }
    }
    (worst_late, worst_early)
}

/// A motor's motion: Q.24 position, velocity (steps per tick) and a
/// profile.
struct Motor {
    p: i64,
    v: f64,
    target: f64,
}

/// A seeded run: `n` motors at random speeds up to `vmax` steps per tick
/// (changing every few ticks, sign changes included), catch-up pairs
/// (`skip` chance per motor and tick of handing over nothing, then two
/// samples), the player entered `late` ticks after each instant.
fn random_run(seed: u64, n: usize, vmax: f64, skip: f64, late: u32, ticks: u32) -> Rig {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let base = (rng(&mut s) as u32) | 0xF000_0000;
    let mut rig = Rig::new(base, late, g0_ring(4, 4).event_budget);
    let one = (1i64 << CHORD_BITS) as f64;
    let mut motors: Vec<Motor> = (0..n)
        .map(|_| Motor {
            p: (rng(&mut s) % (1 << 30)) as i64,
            v: 0.0,
            target: 0.0,
        })
        .collect();
    // Next sample instant per motor (fw-core's `next_sample`).
    let mut next: Vec<u32> = (0..n).map(|_| base.wrapping_add(LEAD)).collect();
    for k in 0..ticks {
        let now = base.wrapping_add(k * T);
        // Catch-up: a motion tick that did not run (held off): every
        // motor hands over nothing, the next tick two samples each.
        // Not twice in a row: within the lead, the catch-up's two samples
        // a tick recover one held tick.
        let lagging = next
            .iter()
            .any(|n| (n.wrapping_sub(now.wrapping_add(LEAD)) as i32) < 0);
        let held = unit(&mut s) < skip && k + 1 < ticks && !lagging;
        for (i, mo) in motors.iter_mut().enumerate() {
            if k % 8 == 0 {
                mo.target = (unit(&mut s) * 2.0 - 1.0) * vmax;
            }
            let count = if held {
                0
            } else if next[i].wrapping_sub(now.wrapping_add(LEAD)) as i32 <= -(T as i32) {
                2
            } else {
                1
            };
            for _ in 0..count {
                if k + 4 >= ticks {
                    mo.target = 0.0;
                }
                // At most 1/4 step per tick of change: smooth enough that
                // a reversal passes through slow samples.
                let dv = (mo.target - mo.v).clamp(-0.6, 0.6);
                mo.v += dv;
                let d1 = (mo.v * one) as i32;
                mo.p = rig.sample(i, mo.p, d1, next[i]);
                next[i] = next[i].wrapping_add(T);
            }
        }
        rig.end_tick(now);
    }
    rig.drain(base.wrapping_add(ticks * T));
    rig
}

// ------------------------------------------------------------ merger

/// One motor at a constant 2.5 steps per tick: every step once, on its
/// ideal device tick (the counter's truncation), DIR written once first.
#[test]
fn one_motor_plays_every_step_on_time() {
    let base = 3_225_000_000u32;
    let mut rig = Rig::new(base, 0, 28);
    let mut p = 0i64;
    for k in 0..50 {
        let now = base + k * T;
        if k < 40 {
            p = rig.sample(0, p, 5 << (CHORD_BITS - 1), now + LEAD);
        }
        rig.end_tick(now);
    }
    rig.drain(base + 50 * T);
    let (late, early) = check_steps(&rig, 0.0, 0.0);
    assert!(late <= 1.0 && early <= 1.0, "{late} {early}");
    assert_eq!(rig.merger.stats.dirs, 1);
    assert_eq!(rig.merger.stats.steps, 100);
    assert_eq!(rig.player.stats.steps, 100);
    assert_eq!(rig.merger.stats.clamped, 0);
    assert_eq!(rig.merger.stats.lost, 0);
}

/// Coincident motors share one write; a motor due within the group joins
/// only when its own least period allows (it never fires before that).
#[test]
fn coincident_motors_share_writes() {
    let base = 1000u32;
    let mut rig = Rig::new(base, 0, 28);
    let mut p = [0i64; MM];
    for k in 0..20 {
        let now = base + k * T;
        if k < 10 {
            for (m, pm) in p.iter_mut().enumerate() {
                *pm = rig.sample(m, *pm, 3 << CHORD_BITS, now + LEAD);
            }
        }
        rig.end_tick(now);
    }
    rig.drain(base + 20 * T);
    check_steps(
        &rig,
        f64::from(TIMING.group),
        f64::from(TIMING.high + TIMING.low),
    );
    // 4 DIR writes, then one STEP write per step instant for all four.
    assert_eq!(rig.merger.stats.dirs, 4);
    assert_eq!(rig.merger.stats.events, 30);
    assert_eq!(rig.merger.stats.steps, 120);
}

/// A reversal: DIR its own event, `dir_setup` before the first step of
/// the new direction and `dir_hold` after the last falling edge; the
/// rules hold on the pins (decode) and the counts are exact.
#[test]
fn reversal_writes_dir_as_its_own_event() {
    let base = 77u32;
    let mut rig = Rig::new(base, 0, 28);
    let mut p = 1i64 << 30;
    for k in 0..30 {
        let now = base + k * T;
        if k < 20 {
            let v: i32 = if k < 10 {
                3 << CHORD_BITS
            } else {
                -(3 << CHORD_BITS)
            };
            p = rig.sample(0, p, v, now + LEAD);
        }
        rig.end_tick(now);
    }
    rig.drain(base + 30 * T);
    check_steps(&rig, 0.0, f64::from(TIMING.min_period + TIMING.dir_setup));
    assert_eq!(rig.merger.stats.dirs, 2);
}

/// Seeded runs, every motor count, speeds up to the advertised limit,
/// catch-up pairs, the player on time: counts exact, every rule on the
/// pins, the order invariant at every push, steps never before their
/// group window and at most a few microseconds after their ideal time.
#[test]
fn seeded_runs_keep_every_rule() {
    let mut worst = (0f64, 0f64);
    for seed in 1..=60u64 {
        let n = 1 + (seed as usize % MM);
        let vmax = f64::from(g0_ring(n as u32, MM as u32).steps_per_tick).min(5.0) - 0.3;
        let rig = random_run(seed, n, vmax, 0.05, 0, 120);
        assert_eq!(rig.merger.stats.lost, 0, "seed {seed}");
        let (l, e) = check_steps(
            &rig,
            f64::from(TIMING.group),
            2.0 * f64::from(TIMING.min_period),
        );
        worst = (worst.0.max(l), worst.1.max(e));
        assert_eq!(rig.merger.stats.coarse, 0, "seed {seed}: within the budget");
    }
    std::println!("on time: worst late {} early {} ticks", worst.0, worst.1);
}

/// The same with every compare entry 20 us late (a player held off): the
/// catch-up keeps every rule (least period, DIR setup and hold, pulse),
/// nothing lost, each step at most the lateness plus the catch-up's
/// spacing after its time.
#[test]
fn seeded_runs_with_a_late_player_keep_every_rule() {
    let mut worst = 0f64;
    for seed in 100..=140u64 {
        let n = 1 + (seed as usize % MM);
        let late = 40 + (seed as u32 % 5) * 30;
        let rig = random_run(seed, n, 4.7, 0.1, late, 100);
        assert_eq!(rig.merger.stats.lost, 0);
        let (l, _) = check_steps(
            &rig,
            f64::from(TIMING.group),
            f64::from(late) + 6.0 * f64::from(TIMING.min_period),
        );
        worst = worst.max(l - f64::from(late));
    }
    std::println!("late player: worst lateness beyond the entry's {worst} ticks");
}

/// Above the event budget: four motors at unequal rates (7 to 14 steps
/// per tick, 42 in all against a budget of 28): the tick coarsens, events
/// per tick stay within the budget plus [`COARSE_SLACK`], counts exact,
/// every rule holds; steps go early by at most the widened window.
#[test]
fn coarsening_bounds_events_per_tick() {
    let budget = g0_ring(4, 4).event_budget;
    let one = (1i64 << CHORD_BITS) as f64;
    let sets: [[f64; MM]; 3] = [
        [7.3, 9.1, 11.7, 13.9],
        [13.9, 13.7, 13.3, 12.9],
        [8.05, 8.1, 8.15, 8.2],
    ];
    for (si, rates) in sets.iter().enumerate() {
        let base = 5u32 + si as u32 * 12_345;
        let mut rig = Rig::new(base, 0, budget);
        let mut p = [0i64, 1 << 22, 3 << 21, 5 << 20];
        let ticks = 60u32;
        for k in 0..ticks + 8 {
            let now = base + k * T;
            if k < ticks {
                for m in 0..MM {
                    p[m] = rig.sample(m, p[m], (rates[m] * one) as i32, now + LEAD);
                }
            }
            rig.end_tick(now);
        }
        let wide = T / budget;
        let (l, e) = check_steps(&rig, f64::from(wide), f64::from(wide + TIMING.min_period));
        // The first tick also carries the four DIR events.
        let most = *rig.events_per_tick.iter().skip(1).max().unwrap();
        std::println!(
            "coarsened {rates:?}: {} ticks, most events per tick {most} (budget {budget}), worst late {l} early {e}",
            rig.merger.stats.coarse
        );
        assert_eq!(rig.merger.stats.coarse, ticks);
        assert!(most <= budget + COARSE_SLACK, "{most} events in a tick");
        assert_eq!(rig.merger.stats.lost, 0);
    }
}

/// Catch-up: a motor hands over two samples in one tick (each with its
/// own window) while the others hand over one: the staged pair plays in
/// order, the ring stays ordered, counts exact.
#[test]
fn catch_up_pairs_play_in_order() {
    for seed in 200..=230u64 {
        let rig = random_run(seed, MM, 3.0, 0.3, 0, 80);
        assert_eq!(rig.merger.stats.lost, 0);
        check_steps(
            &rig,
            f64::from(TIMING.group),
            3.0 * f64::from(TIMING.min_period),
        );
    }
}

/// One motor lagging a tick behind the others (its sample windows a
/// motion tick earlier than theirs, as after a stream start in a late
/// tick): the order invariant clamps its steps after the events already
/// in the ring (counted in `clamped`), late by at most the lag; counts
/// exact, every rule holds.
#[test]
fn a_lagging_motor_is_clamped_into_order() {
    let base = 999u32;
    let mut rig = Rig::new(base, 0, 28);
    let mut p = [0i64; MM];
    for k in 0..30 {
        let now = base + k * T;
        if k < 20 {
            for m in 0..MM {
                // Motor 3 one tick behind.
                let at = if m == 3 { now + LEAD - T } else { now + LEAD };
                let v = (m as i32 + 1) * (3 << (CHORD_BITS - 2));
                p[m] = rig.sample(m, p[m], v, at);
            }
        }
        rig.end_tick(now);
    }
    let (l, _) = check_steps(
        &rig,
        f64::from(TIMING.group),
        f64::from(T + TIMING.min_period),
    );
    std::println!(
        "lagging motor: worst late {l}, clamped {}",
        rig.merger.stats.clamped
    );
    assert!(rig.merger.stats.clamped > 0);
    assert_eq!(rig.merger.stats.lost, 0);
}

/// A third sample of one motor in a tick cannot be staged: its steps are
/// counted lost (the board latches InternalError), the others play.
#[test]
fn a_third_sample_in_a_tick_is_lost() {
    let b: [MotorBits; MM] = core::array::from_fn(bits);
    let mut m = Merger::new(b, T, TIMING, 28).unwrap();
    let c = Chord {
        frac: 0,
        d1: 2 << CHORD_BITS,
    };
    for k in 0..3 {
        m.stage(0, 2, c, 1000 + k * T);
    }
    assert_eq!(m.stats.lost, 2);
    let ring = EventRing::<RING_EVENTS>::new();
    assert!(m.tick_end(&ring, 0));
    assert_eq!(m.stats.steps, 4);
}

/// A full ring: what does not fit is counted lost, nothing pushed after
/// the first refusal, the ring stays ordered.
#[test]
fn a_full_ring_counts_lost_steps() {
    let b: [MotorBits; MM] = core::array::from_fn(bits);
    let mut m = Merger::new(b, T, TIMING, 1000).unwrap();
    let ring = EventRing::<16>::new();
    let c = Chord {
        frac: 0,
        d1: 10 << CHORD_BITS,
    };
    m.stage(0, 10, c, 5000);
    m.stage(1, 10, c, 5000);
    assert!(m.tick_end(&ring, 0));
    // 2 DIR events and 10 shared STEP events fit; then a tick of 20
    // separate steps (out of phase) meets 4 free slots.
    assert_eq!(ring.len(), 12);
    m.stage(0, 10, c, 5000 + T);
    m.stage(
        1,
        10,
        Chord {
            frac: 1 << 23,
            d1: 10 << CHORD_BITS,
        },
        5000 + T,
    );
    m.tick_end(&ring, T);
    assert_eq!(ring.len(), 16);
    assert_eq!(m.stats.lost, 20 - 4);
    assert_eq!(m.stats.steps, 20 + 4);
}

/// Lock-out mid-run: the player's drop and the merger's clear count every
/// step not on the pins (staged ones included): pins + dropped = all.
#[test]
fn drop_all_counts_every_step_not_played() {
    for seed in 300..=320u64 {
        let mut s = seed | 1;
        let base = rng(&mut s) as u32;
        let mut rig = Rig::new(base, 0, 28);
        let one = 1i64 << CHORD_BITS;
        let mut p = [0i64; MM];
        let stop = 10 + (rng(&mut s) % 20) as u32;
        let mut total = 0u64;
        for k in 0..stop {
            let now = base.wrapping_add(k * T);
            for m in 0..MM {
                let v = ((m as i64 + 1) * one * 3) / 4 + (rng(&mut s) % (one as u64)) as i64;
                let before = p[m].div_euclid(one);
                p[m] = rig.sample(m, p[m], v as i32, now.wrapping_add(LEAD));
                total += (p[m].div_euclid(one) - before).unsigned_abs();
            }
            rig.end_tick(now);
        }
        // A sample staged but not yet merged, then the lock-out.
        let now = base.wrapping_add(stop * T);
        let before = p[0].div_euclid(one);
        p[0] = rig.sample(0, p[0], 2 * one as i32, now.wrapping_add(LEAD));
        total += (p[0].div_euclid(one) - before).unsigned_abs();
        let d = rig.player.drop_all(&*rig.ring);
        let dropped = rig.ring.steps_in(d) + rig.merger.clear();
        assert!(rig.ring.is_idle() && rig.ring.is_empty());
        let played = decode(&rig).iter().map(Vec::len).sum::<usize>() as u64;
        assert_eq!(played + u64::from(dropped), total, "seed {seed}");
        assert!(dropped > 0);
        // After the drop the next entry writes DIR first.
        let d0 = rig.merger.stats.dirs;
        rig.sample(1, p[1], one as i32, now.wrapping_add(LEAD + T));
        rig.end_tick(now.wrapping_add(T));
        assert_eq!(rig.merger.stats.dirs, d0 + 1);
    }
}

/// Across the counter's wrap and after a long idle (instants older than
/// 2^30 ticks forgotten, not compared as ahead).
#[test]
fn wraps_and_long_idle() {
    let base = u32::MAX - 5 * T;
    let mut rig = Rig::new(base, 0, 28);
    let mut p = 0i64;
    for k in 0..20 {
        let now = base.wrapping_add(k * T);
        if k < 12 {
            p = rig.sample(2, p, 3 << CHORD_BITS, now.wrapping_add(LEAD));
        }
        rig.end_tick(now);
    }
    check_steps(&rig, f64::from(TIMING.group), f64::from(TIMING.min_period));
    // 2^31 + a bit later: everything remembered is stale.
    let later_base = base.wrapping_add(0x8000_0000 + 77);
    let mut q = p;
    for k in 0..10 {
        let now = later_base.wrapping_add(k * T);
        if k < 4 {
            q = rig.sample(2, q, 2 << CHORD_BITS, now.wrapping_add(LEAD));
        }
        rig.end_tick(now);
    }
    let pins = decode(&rig);
    assert_eq!(pins[2].len(), rig.want[2].len());
    let last = pins[2].last().unwrap().rise;
    assert!(last.wrapping_sub(later_base) < 10 * T, "played on time");
}

// ------------------------------------------------------------ limit

#[test]
fn g0_ring_limits_come_from_the_model() {
    let four = g0_ring(4, 4);
    let one = g0_ring(1, 1);
    std::println!("g0_ring(4, 4) {four:?}\ng0_ring(1, 1) {one:?}");
    assert_eq!(four.event_budget, 800 / 25 - COARSE_SLACK);
    assert_eq!(four.steps_per_tick, 5);
    assert_eq!(one.steps_per_tick, 26);
    // Fewer than four tracks cost as four (the estimate's anchor).
    assert_eq!(g0_ring(1, 1), g0_ring(1, 4));
    // The merge grows with the tracks, inert ones too.
    assert!(g0_ring(1, 8).steps_per_tick < g0_ring(1, 4).steps_per_tick);
    for m in 1..=8u32 {
        let row: Vec<u32> = (m..=8).map(|k| g0_ring(m, k).steps_per_tick).collect();
        std::println!("motors {m}, tracks {m}..=8: {row:?}");
        let l = g0_ring(m, m);
        // The catch-up tick (two windows) is within 3/2 of the period.
        assert_eq!(l.catch_up_budget, T + T / 2);
        assert!(l.catch_up_cost <= l.catch_up_budget, "{l:?}");
        // At the limit within the event budget: coarsening never acts
        // there with these costs (review finding 2).
        assert!(m * l.steps_per_tick <= l.event_budget, "{l:?}");
        for k in m..8 {
            assert!(g0_ring(m, k + 1).steps_per_tick <= g0_ring(m, k).steps_per_tick);
        }
        if m < 8 {
            assert!(g0_ring(m + 1, m + 1).steps_per_tick <= l.steps_per_tick);
        }
    }
    // Above the precise-interrupt output's limit on the SKR (2).
    assert!(four.steps_per_tick > crate::step_interval::g0_timed(4).steps_per_tick);
    assert!(four.admits(-5) && !four.admits(6));
}

#[test]
fn timing_is_valid_and_lead_is_short() {
    let t = RingTiming::for_tick(8_000_000);
    assert!(t.valid());
    assert_eq!(t.lead, 5);
    assert!(t.lead < t.near);
    let mut bad = t;
    bad.dir_setup = t.min_period + 1;
    assert!(!bad.valid());
}

/// The event budget is `1..=period` (the merger multiplies it by the
/// windows of a tick without overflow), and a new ring is idle with every
/// word zero (a `static` ring needs no load image in flash).
#[test]
fn budget_in_range_and_a_new_ring_is_idle() {
    let b: [MotorBits; MM] = core::array::from_fn(bits);
    assert!(Merger::new(b, T, TIMING, 0).is_none());
    assert!(Merger::new(b, T, TIMING, T + 1).is_none());
    assert!(Merger::new(b, T, TIMING, T).is_some());
    let ring = EventRing::<16>::new();
    assert!(ring.is_idle() && ring.is_empty());
    assert_eq!(core::mem::size_of::<EventRing<16>>(), 4 * (3 + 3 * 16));
}

// ------------------------------------------------------------ review round

fn service(rig: &mut Rig) -> Outcome {
    rig.player
        .service::<STATS_FULL, RING_EVENTS, Io>(&rig.ring, &mut rig.io, &rig.shared)
}

fn step_ev(due: u32, m: usize) -> RingEvent {
    RingEvent {
        due,
        word: bits(m).step,
        port: STEP_EVENT,
        steps: 1,
    }
}

/// The armed word follows the player: idle after an `Idle` return, armed
/// after `Armed` (a compare ahead, and a capped run's `yield_at`), and
/// `arm_idle` leaves an armed player's compare alone (a capped run's
/// `resume` spacing is the only bound on its priority-0 occupancy). A
/// player that always looked idle passed every other test (review
/// finding 3).
#[test]
fn the_armed_word_follows_the_player() {
    let lead = TIMING.lead;
    let mut rig = Rig::new(1000, 0, 28);
    assert!(matches!(service(&mut rig), Outcome::Idle));
    assert!(rig.ring.is_idle());
    // An event far ahead: armed for it.
    assert!(rig.ring.push(&step_ev(1800, 0)));
    assert!(matches!(service(&mut rig), Outcome::Armed(c) if c == 1800 - lead));
    assert!(!rig.ring.is_idle());
    // A tick's pushes: the armed compare stays.
    assert!(rig.ring.push(&step_ev(2000, 1)));
    rig.ring.arm_idle(&mut rig.io, lead);
    assert_eq!(rig.io.armed, Some(1800 - lead));
    assert!(!rig.io.pended);
    // Entered at the compare: one write, armed for the next.
    rig.io.t.set(1800 - lead);
    rig.io.armed = None;
    assert!(matches!(service(&mut rig), Outcome::Armed(c) if c == 2000 - lead));
    assert!(!rig.ring.is_idle());
    rig.io.t.set(2000 - lead);
    rig.io.armed = None;
    assert!(matches!(service(&mut rig), Outcome::Idle));
    assert!(rig.ring.is_idle());
    assert_eq!(rig.io.armed, None);
    // Idle: `arm_idle` arms the head.
    let t0 = 3000u32;
    let mp = TIMING.min_period;
    for k in 0..6u32 {
        assert!(rig.ring.push(&step_ev(t0 + k * mp, k as usize % MM)));
    }
    rig.ring.arm_idle(&mut rig.io, lead);
    assert_eq!(rig.io.armed, Some(t0 - lead));
    assert!(!rig.ring.is_idle());
    // A capped run: `max_events` writes, then the next entry `resume`
    // later.
    rig.io.t.set(t0 - lead);
    rig.io.armed = None;
    let out = service(&mut rig);
    let Outcome::Armed(c) = out else {
        panic!("a capped run returns armed: {out:?}")
    };
    assert_eq!(rig.player.stats.capped, 1);
    assert_eq!(rig.ring.len(), 6 - TIMING.max_events);
    assert!(!rig.ring.is_idle());
    // The next tick's pushes do not bring the yielded entry in earlier.
    assert!(rig.ring.push(&step_ev(t0 + 10 * mp, 0)));
    rig.ring.arm_idle(&mut rig.io, lead);
    assert_eq!(rig.io.armed, Some(c));
    assert!(!rig.io.pended);
}

/// Once the event interrupt is stopped for good (the stall supervisor's
/// `stop()`, then `ClearFault`), nothing plays again: the board's tick
/// end ([`EventIrqStop::unplayable`]) refuses the first tick with steps
/// handed over, or with events waiting, at once (not when the ring
/// fills), and the drop counts every step not on the pins (review
/// finding 1). Firmware side: `precise_ring.rs` and `step_events.rs`
/// `TimedOut::tick_end`.
#[test]
fn a_stopped_player_refuses_the_next_steps_at_once() {
    let one = 1i64 << CHORD_BITS;
    for stalled_moving in [false, true] {
        let base = 50_000u32;
        let stop = EventIrqStop::new();
        // Boot: the safe levels' stop, then the start.
        stop.stop();
        assert!(stop.start());
        let mut rig = Rig::new(base, 0, 28);
        let mut p = [0i64; MM];
        let mut total = 0u64;
        let mut now = base;
        // Moving: never refused.
        for _ in 0..10 {
            for m in 0..MM {
                let before = p[m].div_euclid(one);
                p[m] = rig.sample(m, p[m], (3 * one / 2) as i32, now.wrapping_add(LEAD));
                total += (p[m].div_euclid(one) - before).unsigned_abs();
            }
            rig.end_tick(now);
            assert!(!stop.unplayable(true, || !rig.ring.is_empty()));
            now = now.wrapping_add(T);
        }
        if !stalled_moving {
            rig.drain(now);
            now = now.wrapping_add(8 * T);
        }
        // The stall: the interrupt stopped; the player never runs again.
        stop.stop();
        assert!(!stop.start(), "no restart after a stop");
        let played_at_stop = decode(&rig).iter().map(Vec::len).sum::<usize>();
        if !stalled_moving {
            // Idle and nothing handed over: nothing to refuse.
            assert!(rig.ring.is_empty());
            assert!(!rig.merger.tick_end(&*rig.ring, now));
            assert!(!stop.unplayable(false, || !rig.ring.is_empty()));
            now = now.wrapping_add(T);
        }
        // `ClearFault`, motion again: the first tick with steps is refused.
        let before = p[0].div_euclid(one);
        p[0] = rig.sample(0, p[0], 2 * one as i32, now.wrapping_add(LEAD));
        total += (p[0].div_euclid(one) - before).unsigned_abs();
        if rig.merger.tick_end(&*rig.ring, now) {
            rig.ring.arm_idle(&mut rig.io, TIMING.lead);
        }
        assert!(stop.unplayable(true, || !rig.ring.is_empty()));
        // With events waiting the refusal does not need a new sample.
        assert_eq!(
            stop.unplayable(false, || !rig.ring.is_empty()),
            !rig.ring.is_empty()
        );
        let d = rig.player.drop_all(&*rig.ring);
        let dropped = rig.ring.steps_in(d) + rig.merger.clear();
        assert!(rig.ring.is_empty() && rig.ring.is_idle());
        let played = decode(&rig).iter().map(Vec::len).sum::<usize>();
        assert_eq!(played, played_at_stop, "nothing played after the stop");
        assert_eq!(played as u64 + u64::from(dropped), total);
        assert!(dropped >= 2);
    }
}

/// The player against a jittered, preempting interrupt (from the review's
/// experiment): per-entry lateness drawn from 0 to `maxlate`, spurious
/// early entries (a stale compare match, a latched pend), and the player
/// run after a random prefix of the tick's pushes at a random instant
/// inside the tick (it preempts the merge).
fn jitter_play(rig: &mut Rig, horizon: u32, s: &mut u64, maxlate: u32, spur: f64) {
    for _ in 0..200_000 {
        let t0 = rig.io.t.get();
        let at = if rig.io.pended {
            rig.io.pended = false;
            t0.wrapping_add((rng(s) % u64::from(maxlate / 4 + 1)) as u32)
        } else if let Some(a) = rig.io.armed {
            if unit(s) < spur && (a.wrapping_sub(t0) as i32) > 1 {
                // Spurious: before the armed instant; the compare stays.
                let x = t0.wrapping_add((rng(s) % u64::from(a.wrapping_sub(t0))) as u32);
                if (x.wrapping_sub(horizon) as i32) >= 0 {
                    return;
                }
                rig.io.t.set(x);
                service(rig);
                continue;
            }
            let a = a.wrapping_add((rng(s) % u64::from(maxlate + 1)) as u32);
            if (a.wrapping_sub(horizon) as i32) >= 0 {
                return;
            }
            a
        } else {
            return;
        };
        if (at.wrapping_sub(rig.io.t.get()) as i32) > 0 {
            rig.io.t.set(at);
        }
        rig.io.armed = None;
        service(rig);
    }
    panic!("player did not settle");
}

/// The tick's end with the player preempting the merge after a random
/// number of its pushes (the tail shown to the player in two steps).
fn preempted_end_tick(rig: &mut Rig, now: u32, s: &mut u64, maxlate: u32, spur: f64) {
    if (now.wrapping_sub(rig.io.t.get()) as i32) > 0 {
        rig.io.t.set(now);
    }
    let t0 = rig.ring.tail.load(Ordering::Relaxed);
    let pushed = rig.merger.tick_end(&*rig.ring, now);
    let t1 = rig.ring.tail.load(Ordering::Relaxed);
    let k = t1.wrapping_sub(t0);
    if k > 0 {
        let j = (rng(s) % u64::from(k + 1)) as u32;
        rig.ring.tail.store(t0.wrapping_add(j), Ordering::Relaxed);
        let mid = now.wrapping_add((rng(s) % 1400) as u32);
        jitter_play(rig, mid, s, maxlate, spur);
        if (mid.wrapping_sub(rig.io.t.get()) as i32) > 0 {
            rig.io.t.set(mid);
        }
        rig.ring.tail.store(t1, Ordering::Relaxed);
    }
    if pushed {
        rig.ring.arm_idle(&mut rig.io, TIMING.lead);
    }
    rig.check_order();
    jitter_play(rig, now.wrapping_add(T), s, maxlate, spur);
}

/// Seeded runs of 1 to 4 motors just under each motor count's limit (one
/// motor at 25.7 steps per tick), catch-up pairs, a jittered player with
/// spurious entries preempting the merge: counts exact, every pin rule
/// holds, nothing lost (review finding 8).
#[test]
fn a_jittered_player_preempting_the_merge_keeps_every_rule() {
    let mut worst = 0f64;
    let mut run_max = 0u32;
    for seed in 1..=120u64 {
        let n = 1 + (seed as usize % MM);
        let vmax = f64::from(g0_ring(n as u32, MM as u32).steps_per_tick) - 0.3;
        let maxlate = [0u32, 8, 40, 160, 400][(seed % 5) as usize];
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let base = (rng(&mut s) as u32) | 0xF000_0000;
        let mut rig = Rig::new(base, 0, g0_ring(4, 4).event_budget);
        let one = (1i64 << CHORD_BITS) as f64;
        let mut motors: Vec<Motor> = (0..n)
            .map(|_| Motor {
                p: (rng(&mut s) % (1 << 30)) as i64,
                v: 0.0,
                target: 0.0,
            })
            .collect();
        let mut next: Vec<u32> = (0..n).map(|_| base.wrapping_add(LEAD)).collect();
        let ticks = 80u32;
        // Acceleration scaled to the speed: about 8 ticks from rest.
        let acc = 0.6 * vmax / vmax.min(5.0).max(1.0);
        for k in 0..ticks {
            let now = base.wrapping_add(k * T);
            let lagging = next
                .iter()
                .any(|n| (n.wrapping_sub(now.wrapping_add(LEAD)) as i32) < 0);
            let held = unit(&mut s) < 0.1 && k + 1 < ticks && !lagging;
            for (i, mo) in motors.iter_mut().enumerate() {
                if k % 8 == 0 {
                    mo.target = (unit(&mut s) * 2.0 - 1.0) * vmax;
                }
                let count = if held {
                    0
                } else if next[i].wrapping_sub(now.wrapping_add(LEAD)) as i32 <= -(T as i32) {
                    2
                } else {
                    1
                };
                for _ in 0..count {
                    if k + 4 >= ticks {
                        mo.target = 0.0;
                    }
                    mo.v += (mo.target - mo.v).clamp(-acc, acc);
                    mo.p = rig.sample(i, mo.p, (mo.v * one) as i32, next[i]);
                    next[i] = next[i].wrapping_add(T);
                }
            }
            preempted_end_tick(&mut rig, now, &mut s, maxlate, 0.3);
        }
        let mut now = base.wrapping_add(ticks * T);
        for _ in 0..12 {
            preempted_end_tick(&mut rig, now, &mut s, maxlate, 0.3);
            now = now.wrapping_add(T);
        }
        assert!(rig.ring.is_empty(), "seed {seed}: ring not drained");
        assert_eq!(rig.merger.stats.lost, 0, "seed {seed}");
        let (l, _) = check_steps(&rig, f64::from(TIMING.group), f64::from(maxlate) + 1e9);
        worst = worst.max(l);
        run_max = run_max.max(rig.player.stats.run_max);
    }
    std::println!("jittered: worst late {worst} ticks, run_max {run_max}");
}
