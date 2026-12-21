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
        words: [due ^ 0xA5A5_0000],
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

const T: u32 = crate::step_interval::G0_RING_PERIOD;
const TIMING: RingTiming = RingTiming::for_tick(8_000_000);
/// The H7's: [`TIMING`]'s rules, its own run cap and entry overhead.
const H7_TIMING: RingTiming = RingTiming::for_h7(8_000_000);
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

/// One write the player made: a STEP port's BSRR word (port index), a
/// DIR port's, a settle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wr {
    Step(usize, u32),
    Dir(usize, u32),
    Settle,
}

struct Io {
    t: Cell<u32>,
    armed: Option<u32>,
    pended: bool,
    log: Vec<(u32, Wr)>,
    /// Device ticks each STEP port write and each settle takes (0: none;
    /// the H7's are about 0.6 to 0.9, K-765 review note 6). Charged after
    /// the write is logged.
    wcost: u32,
    /// [`Short`]: whole-counter reads so far, and the farthest ahead a
    /// compare was armed (device ticks).
    full_reads: Cell<u32>,
    max_ahead: u32,
    /// [`Short`]: a short read takes half a device tick.
    half: Cell<bool>,
    /// Device ticks arming the compare takes (0: none): a compare instant
    /// can pass while it is armed (the post-arm read's case).
    acost: u32,
}

/// The STM32F103's counter as its player sees it (`chip/f1.rs`): a whole
/// read ([`StepIo::now`]) is the cascaded TIM2/TIM3 pair, three APB1
/// loads (2 device ticks, counted in [`Io::full_reads`]); a short read is
/// TIM2's low 16 bits, one load (half a device tick: the counter moves on
/// with the polls, so the player's waits end by themselves); each read
/// returns the counter at its start; the compare is
/// 16 bits wide: armed for `at`, it matches at the first instant whose
/// low 16 bits are `at`'s, which is `at` itself only when it is less than
/// 2^16 ticks ahead (an instant further ahead matches early, an instant
/// past matches 2^16 ticks later, as CCR1 against CNT). A player that
/// waits on the whole counter fails the test.
struct Short<'a>(&'a mut Io);

impl StepIo for Short<'_> {
    const STEP_PORTS: usize = MAX_STEP_PORTS;
    const SHORT_MASK: u32 = 0xFFFF;
    fn now(&self) -> u32 {
        let io = &*self.0;
        io.full_reads.set(io.full_reads.get() + 1);
        let v = io.t.get();
        io.t.set(v.wrapping_add(2));
        v
    }
    fn now_short(&self) -> u32 {
        let io = &*self.0;
        let v = io.t.get();
        io.half.set(!io.half.get());
        if !io.half.get() {
            io.t.set(v.wrapping_add(1));
        }
        v & 0xFFFF
    }
    fn wait_until(&mut self, _: u32) {
        panic!("the short-counter player waited on the whole counter");
    }
    fn arm(&mut self, at: u32) {
        let t = self.0.t.get();
        let ahead = at.wrapping_sub(t);
        if (ahead as i32) > 0 {
            self.0.max_ahead = self.0.max_ahead.max(ahead);
        }
        let d = ahead & 0xFFFF;
        self.0.armed = Some(t.wrapping_add(if d == 0 { 0x1_0000 } else { d }));
        self.0.t.set(t.wrapping_add(self.0.acost));
    }
    fn disarm(&mut self) {
        self.0.disarm();
    }
    fn pend(&mut self) {
        self.0.pend();
    }
    fn step_word(&mut self, w: u32) {
        self.0.step_word(w);
    }
    fn dir_word(&mut self, port: usize, w: u32) {
        self.0.dir_word(port, w);
    }
    fn step_port_word(&mut self, port: usize, w: u32) {
        self.0.step_port_word(port, w);
    }
    fn settle(&mut self) {
        self.0.settle();
    }
}

impl Io {
    fn charge(&self) {
        self.t.set(self.t.get().wrapping_add(self.wcost));
    }
}

impl StepIo for Io {
    const STEP_PORTS: usize = MAX_STEP_PORTS;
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
        self.t.set(self.t.get().wrapping_add(self.acost));
    }
    fn disarm(&mut self) {
        self.armed = None;
    }
    fn pend(&mut self) {
        self.pended = true;
    }
    fn step_word(&mut self, w: u32) {
        self.log.push((self.t.get(), Wr::Step(0, w)));
    }
    fn dir_word(&mut self, port: usize, w: u32) {
        self.log.push((self.t.get(), Wr::Dir(port, w)));
    }
    fn step_port_word(&mut self, port: usize, w: u32) {
        self.log.push((self.t.get(), Wr::Step(port, w)));
        self.charge();
    }
    fn settle(&mut self) {
        self.log.push((self.t.get(), Wr::Settle));
        self.charge();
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

/// A pin map of `M` motors on `P` STEP ports: the DIR words, each
/// motor's STEP set word per port (mirror bits included), and its own
/// STEP pin (port index, bit) the decoder follows.
#[derive(Clone, Copy, Debug)]
struct Map<const M: usize, const P: usize> {
    bits: [MotorBits; M],
    step: [[u32; P]; M],
    pins: [(usize, u32); M],
}

/// The merger, ring and player of `M` motors on `P` STEP ports.
struct Rig<const M: usize = MM, const P: usize = 1> {
    merger: Merger<M, P>,
    ring: Box<EventRing<RING_EVENTS, P>>,
    player: RingPlayer<P>,
    map: Map<M, P>,
    /// Device ticks per motion tick.
    t: u32,
    shared: SharedPlayStats,
    io: Io,
    /// Every compare entry this late (device ticks).
    late: u32,
    /// The rig's own compare lead (an idle ring is armed with it).
    lead: u32,
    base: u32,
    /// Ring order check: the last due seen pushed, the tail seen.
    seen_tail: u32,
    last_due: Option<u32>,
    want: [Vec<Want>; M],
    events_per_tick: Vec<u32>,
    /// The player and the tick's arming through [`Short`] (the F103).
    short: bool,
}

impl Rig {
    /// The G0 map ([`bits`]: one STEP port), through [`Merger::new`].
    fn new(base: u32, late: u32, budget: u32) -> Self {
        let b: [MotorBits; MM] = core::array::from_fn(bits);
        let map = Map {
            bits: b,
            step: b.map(|x| [x.step]),
            pins: b.map(|x| (0, x.step)),
        };
        Self::with(
            map,
            T,
            Merger::new(b, T, TIMING, budget),
            TIMING,
            base,
            late,
        )
    }
}

impl<const M: usize, const P: usize> Rig<M, P> {
    /// `map` through [`Merger::with_ports`], a motion tick of `t`, the
    /// H7's timing ([`H7_TIMING`]: the boards with several STEP ports).
    fn ports(map: Map<M, P>, t: u32, base: u32, late: u32, budget: u32) -> Self {
        let m = Merger::with_ports(map.bits, map.step, t, H7_TIMING, budget);
        Self::with(map, t, m, H7_TIMING, base, late)
    }

    fn with(
        map: Map<M, P>,
        t: u32,
        merger: Option<Merger<M, P>>,
        timing: RingTiming,
        base: u32,
        late: u32,
    ) -> Self {
        Self {
            t,
            merger: merger.unwrap(),
            ring: Box::default(),
            player: RingPlayer::new(timing),
            map,
            shared: SharedPlayStats::new(),
            io: Io {
                t: Cell::new(base),
                armed: None,
                pended: false,
                log: Vec::new(),
                wcost: 0,
                full_reads: Cell::new(0),
                max_ahead: 0,
                half: Cell::new(false),
                acost: 0,
            },
            late,
            lead: timing.lead,
            base,
            seen_tail: 0,
            last_due: None,
            want: core::array::from_fn(|_| Vec::new()),
            events_per_tick: Vec::new(),
            short: false,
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
                ideal: rel + u.min(1.0) * f64::from(self.t),
                dir: steps.signum() as i8,
                end: at.wrapping_add(self.t).wrapping_sub(self.base),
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
            if self.short {
                self.ring.arm_idle(&mut Short(&mut self.io), self.lead);
            } else {
                self.ring.arm_idle(&mut self.io, self.lead);
            }
        }
        self.events_per_tick
            .push(self.merger.stats.events + self.merger.stats.dirs - before);
        self.check_order();
        self.play(now.wrapping_add(self.t));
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
            if self.short {
                // One whole-counter read per entry; a capped run's return
                // takes two more (`yield_at`).
                let (reads, capped) = (self.io.full_reads.get(), self.player.stats.capped);
                self.player.service::<STATS_FULL, RING_EVENTS, Short>(
                    &*self.ring,
                    &mut Short(&mut self.io),
                    &self.shared,
                );
                let n = self.io.full_reads.get() - reads;
                let extra = 2 * (self.player.stats.capped - capped);
                assert_eq!(n, 1 + extra, "whole-counter reads in one entry");
            } else {
                self.player.service::<STATS_FULL, RING_EVENTS, Io>(
                    &*self.ring,
                    &mut self.io,
                    &self.shared,
                );
            }
        }
        panic!("player did not settle");
    }

    /// Ticks with no samples until the ring is empty.
    fn drain(&mut self, mut now: u32) {
        for _ in 0..8 {
            self.end_tick(now);
            now = now.wrapping_add(self.t);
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

fn decode<const M: usize, const P: usize>(rig: &Rig<M, P>) -> Vec<Vec<Pulse>> {
    let t = TIMING;
    let mut out: Vec<Vec<Pulse>> = (0..M).map(|_| Vec::new()).collect();
    let mut level = [false; M];
    let mut dir = [0i8; M];
    let mut last_rise: [Option<u32>; M] = [None; M];
    let mut last_fall: [Option<u32>; M] = [None; M];
    let mut last_dir: [Option<u32>; M] = [None; M];
    let mut any_fall: Option<u32> = None;
    for &(at, w) in &rig.io.log {
        match w {
            Wr::Step(port, word) => {
                for m in 0..M {
                    let (sp, b) = rig.map.pins[m];
                    if sp != port {
                        continue;
                    }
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
            Wr::Dir(port, word) => {
                for m in 0..M {
                    let b = rig.map.bits[m];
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
            Wr::Settle => {}
        }
    }
    assert!(level.iter().all(|l| !l), "a pulse left high");
    out
}

/// Counts and directions exact per motor; placement: never earlier than
/// `early` before the ideal time, at most `late` after it. Returns the
/// worst lateness and earliness (device ticks).
fn check_steps<const M: usize, const P: usize>(
    rig: &Rig<M, P>,
    early: f64,
    late: f64,
) -> (f64, f64) {
    let pins = decode(rig);
    let (mut worst_late, mut worst_early) = (0f64, 0f64);
    for m in 0..M {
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
    random_run_on(seed, n, vmax, skip, ticks, |base| {
        Rig::new(base, late, g0_ring(4, 4).event_budget)
    })
}

/// [`random_run`] on the rig `make` builds for a base tick.
fn random_run_on<const M: usize, const P: usize>(
    seed: u64,
    n: usize,
    vmax: f64,
    skip: f64,
    ticks: u32,
    make: impl FnOnce(u32) -> Rig<M, P>,
) -> Rig<M, P> {
    random_run_from(seed, None, n, vmax, skip, ticks, make)
}

/// [`random_run_on`] from base tick `base` (`None`: one from the seed).
fn random_run_from<const M: usize, const P: usize>(
    seed: u64,
    base: Option<u32>,
    n: usize,
    vmax: f64,
    skip: f64,
    ticks: u32,
    make: impl FnOnce(u32) -> Rig<M, P>,
) -> Rig<M, P> {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let drawn = (rng(&mut s) as u32) | 0xF000_0000;
    let base = base.unwrap_or(drawn);
    let mut rig = make(base);
    let (t, lead) = (rig.t, LEAD_TICKS * rig.t);
    let one = (1i64 << CHORD_BITS) as f64;
    let mut motors: Vec<Motor> = (0..n)
        .map(|_| Motor {
            p: (rng(&mut s) % (1 << 30)) as i64,
            v: 0.0,
            target: 0.0,
        })
        .collect();
    // Next sample instant per motor (fw-core's `next_sample`).
    let mut next: Vec<u32> = (0..n).map(|_| base.wrapping_add(lead)).collect();
    for k in 0..ticks {
        let now = base.wrapping_add(k * t);
        // Catch-up: a motion tick that did not run (held off): every
        // motor hands over nothing, the next tick two samples each.
        // Not twice in a row: within the lead, the catch-up's two samples
        // a tick recover one held tick.
        let lagging = next
            .iter()
            .any(|n| (n.wrapping_sub(now.wrapping_add(lead)) as i32) < 0);
        let held = unit(&mut s) < skip && k + 1 < ticks && !lagging;
        for (i, mo) in motors.iter_mut().enumerate() {
            if k % 8 == 0 {
                mo.target = (unit(&mut s) * 2.0 - 1.0) * vmax;
            }
            let count = if held {
                0
            } else if next[i].wrapping_sub(now.wrapping_add(lead)) as i32 <= -(t as i32) {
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
                next[i] = next[i].wrapping_add(t);
            }
        }
        rig.end_tick(now);
    }
    rig.drain(base.wrapping_add(ticks * t));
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

/// One motor at 0.1 step per tick for 20 000 ticks across the counter's
/// wrap: a long run of kept reciprocals in `Filler::entry` (one step per
/// ten samples). Every step on time, and every interval within 1 us (8
/// device ticks) of the ideal ten motion ticks.
#[test]
fn one_slow_motor_keeps_its_interval() {
    let base = u32::MAX - 1_000_000;
    let mut rig = Rig::new(base, 0, 28);
    let d1 = ((1i64 << CHORD_BITS) / 10) as i32;
    let ideal = f64::from(T) * f64::from(1u32 << CHORD_BITS) / f64::from(d1);
    let mut p = 0i64;
    let ticks = 20_000u32;
    for k in 0..ticks {
        let now = base.wrapping_add(k * T);
        p = rig.sample(0, p, d1, now.wrapping_add(LEAD));
        rig.end_tick(now);
    }
    rig.drain(base.wrapping_add(ticks * T));
    let (late, early) = check_steps(&rig, 0.0, 0.0);
    assert!(late <= 1.0 && early <= 1.0, "{late} {early}");
    let pins = decode(&rig);
    let d: Vec<u32> = pins[0]
        .windows(2)
        .map(|w| w[1].rise.wrapping_sub(w[0].rise))
        .collect();
    assert!(d.len() > 1900, "{}", d.len());
    for x in &d {
        assert!(
            (f64::from(*x) - ideal).abs() <= 8.0,
            "interval {x}, ideal {ideal}"
        );
    }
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

/// An idle of 2^32 - 2^29 ticks (469 s at 8 MHz), idle ticks in between:
/// the instants of the move before are forgotten while idle, not wrapped
/// into the fresh window ahead of the next move (K-802). The idle ticks
/// stride 2^22 ticks (the board ticks every `T`; expiry depends on `now`
/// only).
#[test]
fn idle_near_a_wrap_forgets_the_last_move() {
    let base = 1000;
    let mut rig = Rig::new(base, 0, 28);
    let mut p = 0i64;
    let mut now = base;
    for k in 0..12 {
        if k < 6 {
            p = rig.sample(2, p, 3 << CHORD_BITS, now.wrapping_add(LEAD));
        }
        rig.end_tick(now);
        now = now.wrapping_add(T);
    }
    // 2^32 - 2^29 = 896 strides of 2^22.
    let idle_end = base.wrapping_add(896 << 22);
    for i in 1..896u32 {
        rig.end_tick(base.wrapping_add(i << 22));
    }
    now = idle_end;
    // The rig's order check compares with the last due before the idle,
    // which after 2^32 - 2^29 ticks wraps to look later than any new due:
    // a harness artefact, so it restarts here (the merger's order across
    // the idle is what `clamped` below checks).
    rig.last_due = None;
    let clamped = rig.merger.stats.clamped;
    for k in 0..10 {
        if k < 4 {
            p = rig.sample(2, p, 2 << CHORD_BITS, now.wrapping_add(LEAD));
        }
        rig.end_tick(now);
        now = now.wrapping_add(T);
    }
    assert_eq!(rig.merger.stats.lost, 0);
    assert_eq!(rig.merger.stats.clamped, clamped, "held by a stale instant");
    let pins = decode(&rig);
    assert_eq!(pins[2].len(), rig.want[2].len());
    let last = pins[2].last().unwrap().rise;
    assert!(last.wrapping_sub(idle_end) < 10 * T, "played on time");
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
        words: [bits(m).step],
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
/// finding 1). Firmware side: `precise_ring.rs` `TimedOut::tick_end`.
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

// ------------------------------------------------------------ STEP ports

/// A W = 3 event: every word distinct, so a torn or mixed slot shows.
fn ev3(due: u32) -> RingEvent<3> {
    RingEvent {
        due,
        words: [due ^ 0xA5A5_0000, due.rotate_left(7), !due],
        port: if due % 3 == 0 {
            STEP_EVENT
        } else {
            (due % 4) as u8
        },
        steps: (due % 7) as u8,
    }
}

/// [`ring_matches_a_model_queue_across_index_wrap`] with five-word slots
/// (W = 3, the Sovol Zero's).
#[test]
fn ring_w3_matches_a_model_queue_across_index_wrap() {
    let depth = if cfg!(miri) { 6 } else { 10 };
    for start in [0u32, u32::MAX - 3] {
        for code in 0..(1u32 << depth) {
            let r = EventRing::<4, 3>::new();
            r.head.store(start, Ordering::Relaxed);
            r.tail.store(start, Ordering::Relaxed);
            let mut model = VecDeque::new();
            let mut next = 1u32;
            for k in 0..depth {
                if code & (1 << k) != 0 {
                    let ok = r.push(&ev3(next));
                    assert_eq!(ok, model.len() < 4);
                    if ok {
                        model.push_back(ev3(next));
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

/// [`ring_two_threads_pass_events_in_order`] with five-word slots.
#[test]
fn ring_w3_two_threads_pass_events_in_order() {
    let n: u32 = if cfg!(miri) { 200 } else { 100_000 };
    let r = EventRing::<8, 3>::new();
    std::thread::scope(|s| {
        let r = &r;
        s.spawn(move || {
            let mut v = 1u32;
            while v <= n {
                if r.push(&ev3(v)) {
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
                    assert_eq!(e, ev3(want));
                    r.pop();
                    want += 1;
                }
                None => std::thread::yield_now(),
            }
        }
        assert!(r.is_empty());
    });
}

/// `"PE1"` -> (port index A = 0, pin).
fn pin(name: &str) -> (u8, u32) {
    let b = name.as_bytes();
    (b[1] - b'A', name[2..].parse().unwrap())
}

/// The map of a board's motors (STEP, DIR pin names, active high), the
/// STEP and DIR port lists ascending (as `tables::step_ports` and
/// `tables::precise_ring_bits`), and STEP mirrors (motor, pin) whose pin
/// may be on any STEP port (decision 7).
fn map_of<const M: usize, const P: usize>(
    motors: [(&str, &str); M],
    mirrors: &[(usize, &str)],
) -> Map<M, P> {
    let mut sp: Vec<u8> = motors.iter().map(|m| pin(m.0).0).collect();
    sp.sort_unstable();
    sp.dedup();
    assert_eq!(sp.len(), P, "STEP ports");
    let mut dp: Vec<u8> = motors.iter().map(|m| pin(m.1).0).collect();
    dp.sort_unstable();
    dp.dedup();
    let idx = |v: &[u8], p: u8| v.iter().position(|x| *x == p).unwrap();
    let mut map = Map {
        bits: [MotorBits::default(); M],
        step: [[0u32; P]; M],
        pins: [(0, 0); M],
    };
    for (m, (s, d)) in motors.iter().enumerate() {
        let (s, d) = (pin(s), pin(d));
        let k = idx(&sp, s.0);
        map.step[m][k] |= 1 << s.1;
        map.pins[m] = (k, 1 << s.1);
        map.bits[m] = MotorBits {
            step: 1 << s.1,
            dir_port: idx(&dp, d.0) as u8,
            dir_fwd: 1 << d.1,
            dir_rev: 1 << (d.1 + 16),
        };
    }
    for (m, name) in mirrors {
        let p = pin(name);
        map.step[*m][idx(&sp, p.0)] |= 1 << p.1;
    }
    map
}

/// The Sovol Zero main board: X STEP PE1 DIR PD7 (DIR on another port),
/// Y PD3/PD2, Z PA5/PA4; STEP ports A, D, E.
const ZERO: [(&str, &str); 3] = [("PE1", "PD7"), ("PD3", "PD2"), ("PA5", "PA4")];
/// The Manta M8P V2.0's eight sockets: STEP ports B, C, D, E, G; M6 has
/// STEP on G and DIR on D.
const MANTA: [(&str, &str); 8] = [
    ("PE6", "PE5"),
    ("PE2", "PE1"),
    ("PB8", "PB7"),
    ("PB4", "PB3"),
    ("PG13", "PG12"),
    ("PG9", "PD7"),
    ("PD4", "PD3"),
    ("PC7", "PC8"),
];

const H7T: u32 = H7_RING_PERIOD;

fn zero_rig(base: u32, late: u32, mirrors: &[(usize, &str)]) -> Rig<3, 3> {
    Rig::ports(
        map_of(ZERO, mirrors),
        H7T,
        base,
        late,
        h7_ring(3, 3, 3).event_budget,
    )
}

/// The pin limits of `docs/proposals/h7-precise-ring-proposal.md` section 6 after
/// the hwtest 394 refit, pinned: the Sovol Zero 14 per 100 us tick (event
/// budget 14, player 396 of 400, tick 698 of 700, catch-up 1 000 of
/// 1 200), without X 16, one motor 18, four motors on three ports with
/// four slots 6 (was 9), on eight slots with four STEP ports 4 (was 5);
/// no shape gets a limit above its pre-refit one (the per-track step
/// term is kept: only the Zero's three tracks were measured), the
/// Octopus (8, 4) and the Manta (8, 5) with all eight motors moving 1.
#[test]
fn h7_ring_limits_per_board() {
    let zero = h7_ring(3, 3, 3);
    std::println!("h7_ring(3, 3, 3) {zero:?}");
    assert_eq!(
        (
            zero.steps_per_tick,
            zero.event_budget,
            zero.handler,
            zero.tick_cost,
            zero.catch_up_cost
        ),
        (14, 14, 396, 698, 1000)
    );
    assert_eq!(
        (zero.share, zero.budget, zero.catch_up_budget),
        (400, 700, 1200)
    );
    let row = |m, k, p| {
        let l = h7_ring(m, k, p);
        (l.event_budget, l.steps_per_tick)
    };
    assert_eq!(row(2, 3, 2), (16, 16));
    assert_eq!(row(1, 1, 1), (18, 18));
    assert_eq!(h7_ring(1, 1, 1), h7_ring(1, 3, 1), "at least three tracks");
    assert_eq!(row(4, 4, 3), (14, 6));
    assert_eq!(row(4, 8, 4), (12, 4));
    assert_eq!(row(3, 8, 3), (14, 6));
    assert_eq!(row(6, 8, 4), (12, 2));
    assert_eq!(row(8, 8, 4), (12, 1));
    assert_eq!(row(8, 8, 5), (11, 1));
    // crankyfrank's 250 mm/s diagonal: 11.3 steps per tick, within.
    assert!(zero.admits(12) && !zero.admits(15));
    assert_eq!(H7_RING_COST.at(3, 3).event, 22);
    assert_eq!(H7_RING_COST.at(3, 3).other, 38);
}

/// `with_ports` refuses more STEP ports than an image may have; the
/// slot is 2 + W words.
#[test]
fn step_ports_in_range_and_slot_size() {
    let m: Map<1, 1> = map_of([("PA1", "PA2")], &[]);
    let w6 = [[0u32; 6]; 1];
    assert!(Merger::<1, 6>::with_ports(m.bits, w6, H7T, TIMING, 10).is_none());
    assert!(Merger::<1, 1>::with_ports(m.bits, m.step, H7T, TIMING, 10).is_some());
    assert_eq!(core::mem::size_of::<EventRing<16, 3>>(), 4 * (3 + 5 * 16));
    assert_eq!(core::mem::size_of::<EventRing<16, 5>>(), 4 * (3 + 7 * 16));
}

/// The writes of every STEP event in the log: (set writes, reset
/// writes) as (time, port, word), split at the settles; DIR writes
/// skipped. Checks the shape: set words in ascending port order, a
/// settle, reset words of the same ports (halves swapped) at least the
/// high time later, a settle.
fn step_events_of(log: &[(u32, Wr)]) -> Vec<Vec<(u32, usize, u32)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < log.len() {
        let Wr::Step(..) = log[i].1 else {
            assert!(matches!(log[i].1, Wr::Dir(..)), "a settle outside an event");
            i += 1;
            continue;
        };
        let mut set = Vec::new();
        while let (t, Wr::Step(p, w)) = log[i] {
            set.push((t, p, w));
            i += 1;
        }
        assert_eq!(log[i].1, Wr::Settle, "set words then a settle");
        let t_set = log[i].0;
        i += 1;
        let mut reset = Vec::new();
        while let (t, Wr::Step(p, w)) = log[i] {
            reset.push((t, p, w));
            i += 1;
        }
        assert_eq!(log[i].1, Wr::Settle, "reset words then a settle");
        i += 1;
        assert!(
            set.windows(2).all(|w| w[0].1 < w[1].1),
            "port order {set:?}"
        );
        assert_eq!(set.len(), reset.len());
        for (s, r) in set.iter().zip(&reset) {
            assert_eq!(
                (s.1, s.2.rotate_left(16)),
                (r.1, r.2),
                "reset = set swapped"
            );
            assert_ne!(s.2, 0, "only ports with a step are written");
            assert!(
                r.0.wrapping_sub(t_set) >= TIMING.high,
                "every reset after the high time"
            );
        }
        out.push(set);
    }
    out
}

/// The Zero's three motors moving together: one event carries every
/// port's set word (each written before the high time, every reset word
/// after it), counts exact, every rule on the pins.
#[test]
fn zero_grouped_steps_of_three_ports_share_an_event() {
    let base = 4321u32;
    let mut rig = zero_rig(base, 0, &[]);
    let mut p = [0i64; 3];
    let lead = LEAD_TICKS * H7T;
    for k in 0..30 {
        let now = base + k * H7T;
        if k < 20 {
            for (m, pm) in p.iter_mut().enumerate() {
                *pm = rig.sample(m, *pm, 3 << CHORD_BITS, now + lead);
            }
        }
        rig.end_tick(now);
    }
    check_steps(
        &rig,
        f64::from(TIMING.group),
        f64::from(TIMING.high + TIMING.low),
    );
    let events = step_events_of(&rig.io.log);
    assert_eq!(events.len(), 60, "one event per step instant");
    assert!(
        events.iter().all(|e| e.len() == 3),
        "every event on three ports"
    );
    assert_eq!(rig.merger.stats.steps, 180);
    assert_eq!(rig.merger.stats.dirs, 3);
}

/// Seeded runs on the Zero map at 10 kHz up to its limit (14 per tick),
/// catch-up pairs, reversals (X's DIR on port D, its STEP on port E):
/// counts exact, every rule on the pins (pulse, least period, DIR setup
/// and hold across ports), the ring ordered, nothing lost; steps go
/// early at most by the coarse window.
#[test]
fn zero_seeded_runs_keep_every_rule() {
    let l = h7_ring(3, 3, 3);
    let wide = H7T / l.event_budget;
    let (mut worst, mut coarse, mut dirs) = ((0f64, 0f64), 0, 0);
    for seed in 1..=60u64 {
        let n = 1 + (seed as usize % 3);
        let vmax = f64::from(l.steps_per_tick) - 0.3;
        let rig = random_run_on(seed, n, vmax, 0.05, 120, |b| zero_rig(b, 0, &[]));
        assert_eq!(rig.merger.stats.lost, 0, "seed {seed}");
        let (a, e) = check_steps(
            &rig,
            f64::from(wide),
            f64::from(wide + 3 * TIMING.min_period),
        );
        step_events_of(&rig.io.log);
        worst = (worst.0.max(a), worst.1.max(e));
        coarse += rig.merger.stats.coarse;
        dirs += rig.merger.stats.dirs;
    }
    std::println!(
        "zero: worst late {} early {} ticks, coarsened ticks {coarse}, DIR writes {dirs}",
        worst.0,
        worst.1
    );
    assert!(dirs > 300, "reversals exercised");
}

/// K-765 review note 6: each STEP port write and each settle taking 1,
/// 2 or 4 device ticks (the H7's are about 0.6 to 0.9) on seeded Zero
/// runs at the limit: every rule still holds on the pins (DIR hold
/// across ports included), counts exact, nothing lost.
#[test]
fn zero_seeded_runs_with_costly_port_writes_keep_every_rule() {
    let l = h7_ring(3, 3, 3);
    let wide = H7T / l.event_budget;
    for wcost in [1, 2, 4] {
        for seed in 600..=620u64 {
            let n = 1 + (seed as usize % 3);
            let vmax = f64::from(l.steps_per_tick) - 0.3;
            let rig = random_run_on(seed, n, vmax, 0.05, 120, |b| {
                let mut r = zero_rig(b, 0, &[]);
                r.io.wcost = wcost;
                r
            });
            assert_eq!(rig.merger.stats.lost, 0, "cost {wcost}, seed {seed}");
            check_steps(
                &rig,
                f64::from(wide),
                f64::from(wide + 3 * TIMING.min_period + 8 * wcost),
            );
            step_events_of(&rig.io.log);
        }
    }
}

/// The same with every player entry 20 us late: the catch-up keeps every
/// rule across ports, nothing lost, at up to 8 steps per motor and tick
/// (coarsened above 6). A player late at *every* entry plays at most
/// [`RingTiming::max_events`] writes per entry: with the H7's 8 it keeps
/// up at the event budget; under longer sustained lateness the backlog
/// grows until the ring is full and steps are lost
/// (`h7_late_player_keeps_up_at_the_event_budget`).
#[test]
fn zero_seeded_runs_with_a_late_player_keep_every_rule() {
    let l = h7_ring(3, 3, 3);
    let wide = H7T / l.event_budget;
    for seed in 100..=130u64 {
        let n = 1 + (seed as usize % 3);
        let late = 160;
        let rig = random_run_on(seed, n, 8.0, 0.1, 100, |b| zero_rig(b, late, &[]));
        assert_eq!(rig.merger.stats.lost, 0);
        check_steps(
            &rig,
            f64::from(wide),
            f64::from(late) + 6.0 * f64::from(TIMING.min_period),
        );
        step_events_of(&rig.io.log);
    }
}

/// The Zero's three motors at a constant `rate` steps per tick each
/// (phases apart, so their steps do not share events), every player
/// entry `late` device ticks late, for `ticks` motion ticks, with the
/// player of `timing` and the event budget `budget`: (steps lost, worst
/// lateness against the ideal time in device ticks, deepest ring). Not
/// drained: under sustained lateness the backlog is what is measured.
fn sustained_late(
    timing: RingTiming,
    budget: u32,
    rate: f64,
    late: u32,
    ticks: u32,
) -> (u32, f64, u32) {
    let base = 7u32;
    let map = map_of(ZERO, &[]);
    let merger = Merger::with_ports(map.bits, map.step, H7T, timing, budget);
    let mut rig = Rig::<3, 3>::with(map, H7T, merger, timing, base, late);
    let one = (1i64 << CHORD_BITS) as f64;
    let lead = LEAD_TICKS * H7T;
    let mut p = [0i64, 1 << 22, 3 << 21];
    let mut deepest = 0;
    for k in 0..ticks {
        let now = base + k * H7T;
        for (m, pm) in p.iter_mut().enumerate() {
            *pm = rig.sample(m, *pm, (rate * one) as i32, now + lead);
        }
        rig.end_tick(now);
        deepest = deepest.max(rig.ring.len());
    }
    let pins = decode(&rig);
    let mut worst = 0f64;
    for m in 0..3 {
        for (pl, w) in pins[m].iter().zip(&rig.want[m]) {
            worst = worst.max(f64::from(pl.rise.wrapping_sub(base)) - w.ideal.floor());
        }
    }
    (rig.merger.stats.lost, worst, deepest)
}

/// [`sustained_late`] at the Zero's H7 event budget.
fn zero_sustained_late(timing: RingTiming, rate: f64, late: u32, ticks: u32) -> (u32, f64, u32) {
    sustained_late(timing, h7_ring(3, 3, 3).event_budget, rate, late, ticks)
}

/// K-765 review finding 2: a player late at *every* entry plays at most
/// [`RingTiming::max_events`] STEP writes per entry, then re-arms. With
/// the M0+'s 4 ([`RingTiming::for_tick`]) it keeps up at the Zero's event
/// budget (14: 4.67 steps per motor) only while it is under about 20 us
/// late; at 25 us late the backlog grows until the ring is full and steps
/// are lost (`InternalError` on the device). The H7's 8
/// ([`RingTiming::for_h7`]) keeps up at the budget and at the coarsened
/// ticks above it, with a lag of the lateness plus a few device ticks, up
/// to 25 us late at every entry (and still at 40 us); at 50 us late it
/// loses steps (the threshold lies between; hwtest 394 measured at most
/// 2.1 us late).
#[test]
fn h7_late_player_keeps_up_at_the_event_budget() {
    let ticks = 2000;
    // The M0+'s cap: keeps up at 13.5 events per tick and 20 us late, loses
    // at the H7 budget (14 events) 25 us late: why the H7 caps at 8.
    let (lost, worst, _) = zero_sustained_late(TIMING, 4.5, 160, ticks);
    assert_eq!(lost, 0, "M0+ cap at 13.5 events per tick (worst {worst})");
    let (lost, _, deepest) = zero_sustained_late(TIMING, 4.67, 200, ticks);
    assert!(
        lost > 0,
        "M0+ cap 25 us late at the budget: deepest {deepest}"
    );
    // The H7's: 13.5, 14 (the budget), 15, 17.7 (crankyfrank's most, 17.6)
    // and coarsened ticks, 20 and 25 us late at every entry: nothing lost,
    // the lag within the lateness plus three least periods.
    for late in [160, 200] {
        for rate in [4.5, 4.67, 5.0, 5.9, 6.0, 8.0, 12.0] {
            let (lost, worst, deepest) = zero_sustained_late(H7_TIMING, rate, late, ticks);
            std::println!("H7, {late} late, {rate} per motor: worst lag {worst}, ring {deepest}");
            assert_eq!(lost, 0, "{late} late, {rate} per motor and tick");
            assert!(
                worst <= f64::from(late + 3 * H7_TIMING.min_period),
                "{late} late, {rate} per motor and tick: lag {worst}"
            );
        }
    }
    let (lost, _, deepest) = zero_sustained_late(H7_TIMING, 4.7, 400, ticks);
    assert!(lost > 0, "H7 50 us late at the budget: deepest {deepest}");
}

/// Above the event budget on the Zero (three motors at 9 to 15 steps per
/// tick, 36 in all against 14): every tick coarsens, the events per tick
/// stay within the budget plus [`COARSE_SLACK`], counts exact, every
/// rule holds, steps early at most the widened window.
#[test]
fn zero_coarsening_bounds_events_per_tick() {
    let budget = h7_ring(3, 3, 3).event_budget;
    let one = (1i64 << CHORD_BITS) as f64;
    let lead = LEAD_TICKS * H7T;
    for (si, rates) in [[9.3, 11.1, 15.7], [12.9, 12.7, 12.3], [10.05, 10.1, 10.15]]
        .iter()
        .enumerate()
    {
        let base = 11u32 + si as u32 * 54_321;
        let mut rig = zero_rig(base, 0, &[]);
        let mut p = [0i64, 1 << 22, 3 << 21];
        let ticks = 60u32;
        for k in 0..ticks + 8 {
            let now = base + k * H7T;
            if k < ticks {
                for m in 0..3 {
                    p[m] = rig.sample(m, p[m], (rates[m] * one) as i32, now + lead);
                }
            }
            rig.end_tick(now);
        }
        let wide = H7T / budget;
        let (l, e) = check_steps(&rig, f64::from(wide), f64::from(wide + TIMING.min_period));
        let most = *rig.events_per_tick.iter().skip(1).max().unwrap();
        std::println!(
            "zero coarsened {rates:?}: most events per tick {most} (budget {budget}), worst late {l} early {e}"
        );
        assert_eq!(rig.merger.stats.coarse, ticks);
        assert!(most <= budget + COARSE_SLACK, "{most} events in a tick");
        assert_eq!(rig.merger.stats.lost, 0);
        step_events_of(&rig.io.log);
    }
}

/// Lock-out mid-run on the Zero map: pins + dropped = every step.
#[test]
fn zero_drop_all_counts_every_step_not_played() {
    let one = 1i64 << CHORD_BITS;
    let lead = LEAD_TICKS * H7T;
    for seed in 300..=320u64 {
        let mut s = seed | 1;
        let base = rng(&mut s) as u32;
        let mut rig = zero_rig(base, 0, &[]);
        let mut p = [0i64; 3];
        let stop = 10 + (rng(&mut s) % 20) as u32;
        let mut total = 0u64;
        for k in 0..=stop {
            let now = base.wrapping_add(k * H7T);
            for m in 0..3 {
                let v = ((m as i64 + 1) * one * 3) / 2 + (rng(&mut s) % (one as u64)) as i64;
                let before = p[m].div_euclid(one);
                p[m] = rig.sample(m, p[m], v as i32, now.wrapping_add(lead));
                total += (p[m].div_euclid(one) - before).unsigned_abs();
            }
            if k < stop {
                rig.end_tick(now);
            }
        }
        let d = rig.player.drop_all(&*rig.ring);
        let dropped = rig.ring.steps_in(d) + rig.merger.clear();
        assert!(rig.ring.is_idle() && rig.ring.is_empty());
        let played = decode(&rig).iter().map(Vec::len).sum::<usize>() as u64;
        assert_eq!(played + u64::from(dropped), total, "seed {seed}");
        assert!(dropped > 0);
    }
}

/// Decision 7: X's STEP mirror on PA10, in port A's word (Z's port): it
/// rises and falls in X's events, exactly once per X step, X's own pin
/// on port E unchanged.
#[test]
fn zero_x_step_mirror_in_another_ports_word() {
    let base = 999u32;
    let mut rig = zero_rig(base, 0, &[(0, "PA10")]);
    let mut p = [0i64; 3];
    let lead = LEAD_TICKS * H7T;
    for k in 0..30 {
        let now = base + k * H7T;
        if k < 20 {
            // X and Z out of phase: the mirror shares port A's word with
            // Z only when both step together.
            p[0] = rig.sample(0, p[0], 5 << (CHORD_BITS - 1), now + lead);
            p[2] = rig.sample(2, p[2], 3 << (CHORD_BITS - 1), now + lead);
        }
        rig.end_tick(now);
    }
    let pins = decode(&rig);
    let events = step_events_of(&rig.io.log);
    let mirror = 1u32 << 10;
    let mut seen = 0;
    for set in &events {
        let x = set.iter().any(|w| w.1 == 2 && w.2 & 2 != 0);
        let m = set.iter().any(|w| w.1 == 0 && w.2 & mirror != 0);
        assert_eq!(x, m, "the mirror steps with X only: {set:?}");
        seen += usize::from(m);
    }
    assert_eq!(seen, pins[0].len());
    assert_eq!(pins[0].len(), 50);
    assert_eq!(pins[2].len(), 30);
}

/// The Manta's eight motors on five STEP ports (M6's DIR on another
/// port), at its limit and above it (coarsened): counts exact, every
/// rule on the pins, the event shape, nothing lost.
#[test]
fn manta_five_ports_keep_every_rule() {
    let l = h7_ring(8, 8, 5);
    let wide = H7T / l.event_budget;
    let mut most = 0;
    for (seed, vmax) in (400..=420u64).zip([1.7, 3.5, 6.0].iter().cycle()) {
        let rig = random_run_on(seed, 8, *vmax, 0.05, 100, |b| {
            Rig::ports(map_of::<8, 5>(MANTA, &[]), H7T, b, 0, l.event_budget)
        });
        assert_eq!(rig.merger.stats.lost, 0, "seed {seed}");
        check_steps(
            &rig,
            f64::from(wide),
            f64::from(wide + 4 * TIMING.min_period),
        );
        let events = step_events_of(&rig.io.log);
        most = most.max(events.iter().map(Vec::len).max().unwrap_or(0));
    }
    assert!(most >= 4, "events grouped across ports: at most {most}");
}

/// An I/O with only `step_word` (the G0 firmware's): a one-port ring
/// writes through the default `step_port_word`, `settle` a no-op.
#[test]
fn one_port_io_writes_through_step_word() {
    struct Plain {
        t: Cell<u32>,
        log: Vec<(u32, u32)>,
    }
    impl StepIo for Plain {
        fn now(&self) -> u32 {
            self.t.get()
        }
        fn wait_until(&mut self, at: u32) {
            if (at.wrapping_sub(self.t.get()) as i32) > 0 {
                self.t.set(at);
            }
        }
        fn arm(&mut self, _: u32) {}
        fn disarm(&mut self) {}
        fn pend(&mut self) {}
        fn step_word(&mut self, w: u32) {
            self.log.push((self.t.get(), w));
        }
        fn dir_word(&mut self, _: usize, _: u32) {}
    }
    let ring = EventRing::<RING_EVENTS>::new();
    let mut player = RingPlayer::new(TIMING);
    let mut io = Plain {
        t: Cell::new(100),
        log: Vec::new(),
    };
    assert!(ring.push(&step_ev(100, 2)));
    player.service::<STATS_FULL, RING_EVENTS, Plain>(&ring, &mut io, &SharedPlayStats::new());
    assert_eq!(io.log, [(100, 1 << 2), (100 + TIMING.high, 1 << 18)]);
}

/// The F4's player rules are the H7's (`F4_RING`: the same run cap and
/// entry overhead on the same 8 MHz tick, the same 10 kHz period), so
/// every H7 property test of the player covers them; and at the F4's
/// own, smaller event budget (three motors on three STEP ports, ESTIMATED
/// costs) a player 20 and 25 us late at every entry keeps up at the
/// limit and at coarsened ticks above it: nothing lost, the lag within
/// the lateness plus three least periods.
#[test]
fn f4_player_is_the_h7_player_and_keeps_up_late() {
    let f4 = F4_RING.timing(8_000_000);
    assert_eq!(f4, H7_TIMING);
    assert_eq!(F4_RING.period, H7T);
    let l = f4_ring(3, 3, 3);
    std::println!("F4 three motors, three ports: {l:?}");
    let ticks = 2000;
    for late in [160, 200] {
        for rate in [1.0, 4.0, f64::from(l.steps_per_tick), 9.0, 12.0] {
            let (lost, worst, deepest) = sustained_late(f4, l.event_budget, rate, late, ticks);
            std::println!("F4, {late} late, {rate} per motor: worst lag {worst}, ring {deepest}");
            assert_eq!(lost, 0, "{late} late, {rate} per motor and tick");
            assert!(
                worst <= f64::from(late + 3 * f4.min_period),
                "{late} late, {rate} per motor and tick: lag {worst}"
            );
        }
    }
}

// ------------------------------------------------------------ F103

/// The F103 player's rules ([`F1_RING`]: the G0's at 8 MHz, run cap 4,
/// entry overhead 2).
const F1_TIMING: RingTiming = F1_RING.timing(8_000_000);
/// The F103 ring's motion tick: 5 kHz, the G0's.
const F1T: u32 = crate::step_interval::G0_RING_PERIOD;
/// The Sovol SV08 main board: X STEP PE2 DIR PE0, Y PB8/PB6, Z1 PD3/PD1,
/// Z2 PD7/PD5, Z3 PC0/PE5 (DIR on another port), Z4 PD11/PD9; STEP ports
/// B, C, D, E.
const SV08: [(&str, &str); 6] = [
    ("PE2", "PE0"),
    ("PB8", "PB6"),
    ("PD3", "PD1"),
    ("PD7", "PD5"),
    ("PC0", "PE5"),
    ("PD11", "PD9"),
];

/// The SV08 main board's merger, ring and player on the F103's counter
/// ([`Short`]), the player entered `late` ticks after each instant.
fn sv08_rig(base: u32, late: u32, budget: u32) -> Rig<6, 4> {
    let map = map_of(SV08, &[]);
    let m = Merger::with_ports(map.bits, map.step, F1T, F1_TIMING, budget);
    let mut rig = Rig::with(map, F1T, m, F1_TIMING, base, late);
    rig.short = true;
    rig
}

/// A base 3 to 300 ticks below a 16-bit wrap of the counter (the 32-bit
/// one at some seeds): the first runs straddle it.
fn base_near_a_wrap(s: &mut u64) -> u32 {
    let r = rng(s) as u32;
    let hi = if r & 7 == 0 {
        0xFFFF_0000
    } else {
        r & 0xFFFF_0000
    };
    hi | (0xFFFF - 3 - (r >> 4) % 300)
}

/// [`extend_short`] is never above the true counter and exact below the
/// short period: for readings around the 16- and 32-bit wraps and every
/// elapsed count up to 2^16 + 16 and around 4 x 2^16.
#[test]
fn extend_short_never_above_the_truth() {
    let mask = 0xFFFFu32;
    for last in [0u32, 1, 0xFFFE, 0xFFFF, 0x1_0000, 0x1234_FFF0, 0xFFFF_FFF8] {
        let elapsed = (0u32..0x1_0010).chain(0x3_FFF0..0x4_0010);
        for e in elapsed {
            let truth = last.wrapping_add(e);
            let x = extend_short(last, truth & mask, mask);
            let got = x.wrapping_sub(last);
            assert!(got <= e, "last {last:#x} elapsed {e}: {got}");
            assert_eq!(x & mask, truth & mask);
            if e <= mask {
                assert_eq!(x, truth, "last {last:#x} elapsed {e}");
            }
        }
    }
    // The whole counter's mask is the identity.
    assert_eq!(extend_short(5, 0xDEAD_BEEF, u32::MAX), 0xDEAD_BEEF);
}

/// The SV08 main board on the F103's counter, seeded runs started just
/// below a 16-bit wrap (runs, waits and pulses straddle wraps: about 2.4
/// per run), the player on time up to 1.5 times the limit and 20 us late
/// at every entry up to the limit: counts exact per motor and direction, every pulse, period
/// and DIR rule on the pins (never shorter for the low-half waits), one
/// whole-counter read per entry (two more after a capped run), the
/// compare never armed more than three motion ticks ahead (the 16-bit
/// compare's range is 2^16: 13.6 motion ticks), nothing lost.
#[test]
fn f1_sv08_runs_on_the_short_counter_keep_every_rule() {
    let l = f1_ring(6, 6, 4);
    let wide = F1T / l.event_budget;
    let mut farthest = 0;
    for seed in 500..=540u64 {
        let mut s = seed | 1;
        let base = base_near_a_wrap(&mut s);
        // On time: up to 1.5 times the limit (coarsened ticks); 20 us late
        // at every entry: up to the limit.
        let late = if seed % 2 == 0 { 0 } else { 160 };
        let vmax = if late == 0 {
            [1.5, 2.0, 3.0][seed as usize % 3]
        } else {
            [1.5, 2.0][seed as usize % 2]
        };
        let n = 1 + seed as usize % 6;
        let rig = random_run_from(seed, Some(base), n, vmax, 0.1, 100, |b| {
            sv08_rig(b, late, l.event_budget)
        });
        assert_eq!(rig.merger.stats.lost, 0, "seed {seed}");
        check_steps(
            &rig,
            f64::from(wide),
            f64::from(late) + 6.0 * f64::from(F1_TIMING.min_period),
        );
        step_events_of(&rig.io.log);
        assert!(rig.player.stats.entries > 0);
        farthest = farthest.max(rig.io.max_ahead);
        // The F103's ring (128 events) holds what was in it at once.
        let most = rig.merger.stats.ring_max as usize;
        assert!(
            most <= F1_RING.ring_events,
            "seed {seed}: {most} events at once"
        );
        assert!(ring_holds(F1_RING.ring_events, l.event_budget, 6));
    }
    std::println!("F103: farthest compare armed {farthest} ticks ahead");
    assert!(farthest <= 3 * F1T, "compare armed {farthest} ahead");
    assert!(farthest > F1T, "the catch-up's armed instants were seen");
}

/// The player late at every entry (20 and 25 us: a long PRIMASK section
/// each time) on the SV08 map up to the F103's limit, and 20 us late at
/// 1.5 times it: nothing lost, the lag within the lateness plus three
/// least periods (the whole-counter read at each entry judges the
/// lateness). Above that (25 us late at 1.5 times the limit, or twice the
/// limit: four STEP writes per entry, the G0's run cap) the lag grows
/// past the bound, nothing lost; a load above the limit raises `Late`.
#[test]
fn f1_late_player_keeps_up() {
    let l = f1_ring(6, 6, 4);
    let one = (1i64 << CHORD_BITS) as f64;
    let lead = LEAD_TICKS * F1T;
    for late in [160u32, 200] {
        for rate in [1.0, f64::from(l.steps_per_tick), 3.0] {
            if late == 200 && rate > f64::from(l.steps_per_tick) {
                continue;
            }
            let base = 0xFFFF_F000u32;
            let mut rig = sv08_rig(base, late, l.event_budget);
            let mut p: [i64; 6] = core::array::from_fn(|m| (m as i64) << 21);
            for k in 0..600u32 {
                let now = base.wrapping_add(k * F1T);
                for (m, pm) in p.iter_mut().enumerate() {
                    *pm = rig.sample(m, *pm, (rate * one) as i32, now.wrapping_add(lead));
                }
                rig.end_tick(now);
            }
            let pins = decode(&rig);
            let mut worst = 0f64;
            for m in 0..6 {
                for (pl, w) in pins[m].iter().zip(&rig.want[m]) {
                    worst = worst.max(f64::from(pl.rise.wrapping_sub(base)) - w.ideal.floor());
                }
            }
            std::println!(
                "F103 {late} late, {rate} per motor: worst lag {worst}, {} events at once",
                rig.merger.stats.ring_max
            );
            assert!(rig.merger.stats.ring_max as usize <= F1_RING.ring_events);
            assert_eq!(rig.merger.stats.lost, 0, "{late} late, {rate} per motor");
            assert!(
                worst <= f64::from(late + 3 * F1_TIMING.min_period),
                "{late} late, {rate} per motor: lag {worst}"
            );
        }
    }
}

/// An event armed further ahead than the 16-bit compare reaches (3 x
/// 2^16 + 777 ticks, which normal running never does): the compare
/// matches early at each wrap, the player finds nothing near and arms
/// again; the step is written at its due tick, never before, once.
#[test]
fn f1_a_compare_beyond_its_range_plays_on_time() {
    let base = 0x0123_4000u32;
    let mut rig = Rig::new(base, 0, 28);
    rig.short = true;
    rig.player = RingPlayer::new(F1_TIMING);
    let due = base.wrapping_add(3 * 0x1_0000 + 777);
    assert!(rig.ring.push(&RingEvent {
        due: due.wrapping_sub(100),
        words: [1 << 8],
        port: 0,
        steps: 0,
    }));
    assert!(rig.ring.push(&step_ev(due, 0)));
    rig.ring.arm_idle(&mut Short(&mut rig.io), F1_TIMING.lead);
    rig.play(due.wrapping_add(F1T));
    let steps: Vec<_> = rig
        .io
        .log
        .iter()
        .filter(|(_, w)| matches!(w, Wr::Step(_, x) if *x & 1 != 0))
        .collect();
    assert_eq!(steps.len(), 1, "{:?}", rig.io.log);
    let at = steps[0].0;
    assert!(
        (at.wrapping_sub(due) as i32) >= 0,
        "step at {at}, due {due}"
    );
    assert!(at.wrapping_sub(due) < 16, "step at {at}, due {due}");
    // Three early matches (one per wrap) and the entry that plays it.
    assert!(rig.player.stats.entries >= 4, "{:?}", rig.player.stats);
    assert!(rig.ring.is_empty());
}

/// The compare instant passes while the player arms it (an arm slower
/// than `near - lead`, which no rig reaches otherwise): the fresh counter
/// read after the arm sees it and the run plays the event on time in the
/// same entry, on the whole counter (G0, H7, F4) and on the F103's short
/// one. Without that read the player would return armed for an instant
/// already past, and the step would wait for the counter to come round
/// (S5 review note 8).
#[test]
fn a_compare_passed_while_arming_plays_on() {
    for short in [false, true] {
        let timing = if short { F1_TIMING } else { TIMING };
        // Just beyond `near`: the player arms rather than plays at once.
        let ahead = timing.near + 1;
        for base in [0x0123_4000u32, 0x0001_FFF0, 0xFFFF_FFF0] {
            let mut rig = Rig::new(base, 0, 28);
            rig.short = short;
            rig.player = RingPlayer::new(timing);
            let due = base.wrapping_add(ahead);
            assert!(rig.ring.push(&step_ev(due, 0)));
            // Arming takes past `due - lead`, the instant armed.
            rig.io.acost = ahead - timing.lead + 2;
            let out = if short {
                rig.player.service::<STATS_FULL, RING_EVENTS, _>(
                    &rig.ring,
                    &mut Short(&mut rig.io),
                    &rig.shared,
                )
            } else {
                service(&mut rig)
            };
            assert!(
                matches!(out, Outcome::Idle),
                "short {short}, base {base:#x}: {out:?}"
            );
            assert!(rig.ring.is_empty(), "short {short}, base {base:#x}");
            let steps: Vec<u32> = rig
                .io
                .log
                .iter()
                .filter(|(_, w)| matches!(w, Wr::Step(_, x) if *x & 1 != 0))
                .map(|(t, _)| *t)
                .collect();
            assert_eq!(steps.len(), 1, "short {short}: {:?}", rig.io.log);
            let late = steps[0].wrapping_sub(due);
            assert!(
                (late as i32) >= 0,
                "short {short}: early by {}",
                late.wrapping_neg()
            );
            assert!(late < 8, "short {short}: {late} ticks late");
        }
    }
}

/// The F103's counter with a stall injected after a DIR store, before the
/// read that follows it ([`f1_a_stall_past_the_short_counter_never_writes_early`]):
/// each read returns the counter at its start (a whole read 2 ticks, a
/// short one 1), the compare is 16 bits wide.
struct StallIo {
    t: Cell<u32>,
    stall: Cell<u32>,
    ccr: Cell<Option<u32>>,
    pended: Cell<bool>,
    /// (counter, DIR store, word).
    log: Vec<(u32, bool, u32)>,
}

impl StepIo for StallIo {
    const STEP_PORTS: usize = 1;
    const SHORT_MASK: u32 = 0xFFFF;
    fn now(&self) -> u32 {
        let v = self.t.get();
        self.t.set(v.wrapping_add(2));
        v
    }
    fn now_short(&self) -> u32 {
        let v = self.t.get();
        self.t.set(v.wrapping_add(1));
        v & 0xFFFF
    }
    fn wait_until(&mut self, _: u32) {
        panic!("the short-counter player waited on the whole counter");
    }
    fn arm(&mut self, at: u32) {
        self.ccr.set(Some(at & 0xFFFF));
    }
    fn disarm(&mut self) {}
    fn pend(&mut self) {
        self.pended.set(true);
    }
    fn step_word(&mut self, w: u32) {
        self.log.push((self.t.get(), false, w));
    }
    fn step_port_word(&mut self, _: usize, w: u32) {
        self.step_word(w);
    }
    fn dir_word(&mut self, _: usize, w: u32) {
        let t = self.t.get();
        self.log.push((t, true, w));
        self.t.set(t.wrapping_add(self.stall.replace(0)));
    }
    fn settle(&mut self) {}
}

/// A DIR event, then a STEP of the same motor due `after` ticks after the
/// DIR's true write, with a stall of `stall` ticks inside the DIR store;
/// entries at the first instant the 16-bit compare matches. The true
/// DIR-to-STEP gap, or `None` when nothing played.
fn f1_stall_case(stall: u32, after: u32) -> Option<u32> {
    let tm = F1_TIMING;
    let ring: Box<EventRing<128, 1>> = Box::new(EventRing::new());
    let mut p: RingPlayer<1> = RingPlayer::new(tm);
    let shared = SharedPlayStats::new();
    let base = 0x0001_0000u32 - 40;
    let mut io = StallIo {
        t: Cell::new(base),
        stall: Cell::new(stall),
        ccr: Cell::new(None),
        pended: Cell::new(false),
        log: Vec::new(),
    };
    let dir_due = base + 10;
    let step_due = dir_due.wrapping_add(stall).wrapping_add(after);
    assert!(ring.push(&RingEvent {
        due: dir_due,
        words: [1 << 3],
        port: 0,
        steps: 0,
    }));
    assert!(ring.push(&RingEvent {
        due: step_due,
        words: [1 << 2],
        port: STEP_EVENT,
        steps: 1,
    }));
    io.t.set(dir_due - tm.lead);
    for _ in 0..20 {
        let _ = p.service::<0, 128, StallIo>(&ring, &mut io, &shared);
        if ring.is_empty() {
            break;
        }
        let now = io.t.get();
        if io.pended.replace(false) {
            continue;
        }
        let d = io.ccr.get()?.wrapping_sub(now) & 0xFFFF;
        io.t.set(now.wrapping_add(if d == 0 { 0x1_0000 } else { d }));
    }
    let dir = io.log.iter().find(|e| e.1)?.0;
    let step = io.log.iter().find(|e| !e.1 && e.2 == 1 << 2)?.0;
    Some(step.wrapping_sub(dir))
}

/// A stall of more than 2^16 ticks inside a run (which cannot happen at
/// level 0, `extend_short`) leaves the run's last write below the truth,
/// so the next entry's DIR-setup guard does not see it. A STEP due right
/// after the DIR still never goes early: it needs a compare armed `lead`
/// ahead of a read taken after the arm, so it plays at least the DIR
/// setup after the DIR's true write, or a 16-bit period late.
#[test]
fn f1_a_stall_past_the_short_counter_never_writes_early() {
    let mut played = 0;
    let mut cases = 0;
    for stall in [0u32, 1000, 65_000, 70_000, 100_000, 140_000] {
        // The merger spaces a STEP's due at least the DIR setup after its
        // DIR's: without a stall the STEP's due is `after` past the DIR's.
        let first = if stall == 0 { F1_TIMING.dir_setup } else { 0 };
        for after in first..40u32 {
            cases += 1;
            if let Some(gap) = f1_stall_case(stall, after) {
                played += 1;
                assert!(
                    gap >= F1_TIMING.dir_setup,
                    "stall {stall}, STEP {after} ticks after DIR: {gap} < {}",
                    F1_TIMING.dir_setup
                );
            }
        }
    }
    assert_eq!(played, cases);
}

/// A lock-out mid-run on the SV08 map on the F103's counter: pins +
/// dropped = every step.
#[test]
fn f1_drop_all_counts_every_step_not_played() {
    let one = 1i64 << CHORD_BITS;
    let lead = LEAD_TICKS * F1T;
    let budget = f1_ring(6, 6, 4).event_budget;
    for seed in 600..=620u64 {
        let mut s = seed | 1;
        let base = base_near_a_wrap(&mut s);
        let mut rig = sv08_rig(base, 0, budget);
        let mut p = [0i64; 6];
        let stop = 10 + (rng(&mut s) % 20) as u32;
        let mut total = 0u64;
        for k in 0..=stop {
            let now = base.wrapping_add(k * F1T);
            for m in 0..6 {
                let v = ((m as i64 % 2 + 1) * one) + (rng(&mut s) % (one as u64)) as i64 / 2;
                let before = p[m].div_euclid(one);
                p[m] = rig.sample(m, p[m], v as i32, now.wrapping_add(lead));
                total += (p[m].div_euclid(one) - before).unsigned_abs();
            }
            if k < stop {
                rig.end_tick(now);
            }
        }
        let d = rig.player.drop_all(&*rig.ring);
        let dropped = rig.ring.steps_in(d) + rig.merger.clear();
        assert!(rig.ring.is_idle() && rig.ring.is_empty());
        let played = decode(&rig).iter().map(Vec::len).sum::<usize>() as u64;
        assert_eq!(played + u64::from(dropped), total, "seed {seed}");
        assert!(dropped > 0);
    }
}

/// One motor on one STEP port (the F103CB fixture: PB13 STEP, PB14 DIR)
/// at its limit, 16 steps a tick, reversing every 40 ticks, the player
/// on time and 20 us late at every entry: nothing lost, every rule on the
/// pins, and the most events in the ring at once within the F103's 128
/// (the bound [`ring_holds`] checks at build time: 68).
#[test]
fn f1_one_motor_at_the_limit_fits_the_ring() {
    let l = f1_ring(1, 1, 1);
    assert!(ring_holds(F1_RING.ring_events, l.event_budget, 1));
    let one = (1i64 << CHORD_BITS) as f64;
    let lead = LEAD_TICKS * F1T;
    for late in [0u32, 160] {
        let base = 0xFFFF_0000u32 - 1234;
        let map = map_of([("PB13", "PB14")], &[]);
        let m = Merger::with_ports(map.bits, map.step, F1T, F1_TIMING, l.event_budget);
        let mut rig: Rig<1, 1> = Rig::with(map, F1T, m, F1_TIMING, base, late);
        rig.short = true;
        let mut p = 0i64;
        for k in 0..400u32 {
            let now = base.wrapping_add(k * F1T);
            let sign = if (k / 40) % 2 == 0 { 1.0 } else { -1.0 };
            let v = sign * f64::from(l.steps_per_tick) * one;
            p = rig.sample(0, p, v as i32, now.wrapping_add(lead));
            rig.end_tick(now);
        }
        rig.drain(base.wrapping_add(400 * F1T));
        assert_eq!(rig.merger.stats.lost, 0, "{late} late");
        check_steps(
            &rig,
            f64::from(F1T / l.event_budget),
            f64::from(late) + 6.0 * f64::from(F1_TIMING.min_period),
        );
        let most = rig.merger.stats.ring_max;
        std::println!("F103CB {late} late: {most} events at once");
        assert!(most <= 100, "{most} events at once");
    }
}
