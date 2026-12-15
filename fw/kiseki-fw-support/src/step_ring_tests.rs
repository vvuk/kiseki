// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `step_ring`: the renderer against the interval
//! mechanism's entries from real evaluator samples, played slot by slot
//! through the [`Decoder`] (the pins as the DMA leaves them), with the
//! Sovol Zero's and the Octopus's pin maps.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    clippy::needless_range_loop
)]

use super::*;
use crate::step_interval::{Chord, Filler, PlayTiming};
extern crate std;
use kiseki_motion_eval::{Evaluator, ONE as Q55, Prepared};
use std::boxed::Box;
use std::vec::Vec;

/// H7: 8 device ticks per slot, 50 slots per motion tick.
const ST: u32 = H7_SLOT_TICKS;
const TS: u32 = H7_TICK_SLOTS;
const T: u32 = ST * TS;

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

/// The Sovol Zero main board: rings E (0), D (1), A (2). X STEP PE1, DIR
/// PD7; Y STEP PD3, DIR PD2; Z STEP PA5, DIR PA4.
fn zero_pins() -> [MotorPins; 3] {
    [
        MotorPins::new(0, 1, false, 1, 7, false),
        MotorPins::new(1, 3, false, 1, 2, false),
        MotorPins::new(2, 5, false, 2, 4, false),
    ]
}

/// An Octopus-like map: eight motors over five ports, DIRs and STEPs mixed
/// across ports, one inverted DIR and one active-low STEP.
fn octopus_pins() -> [MotorPins; 8] {
    [
        MotorPins::new(0, 13, false, 1, 12, false),
        MotorPins::new(1, 0, false, 2, 1, true),
        MotorPins::new(2, 11, false, 3, 10, false),
        MotorPins::new(3, 3, true, 3, 4, false),
        MotorPins::new(4, 7, false, 4, 6, false),
        MotorPins::new(2, 2, false, 0, 4, false),
        MotorPins::new(0, 8, false, 0, 9, false),
        MotorPins::new(4, 15, false, 1, 14, false),
    ]
}

fn rings<const P: usize>() -> Box<[Ring; P]> {
    Box::new([const { EMPTY_RING }; P])
}

/// Renderer, rings and the playing DMA, on a device tick line from `t_s`.
struct Bench<const M: usize, const P: usize> {
    rings: Box<[Ring; P]>,
    r: Renderer<M, P, ST>,
    dec: Decoder<M, P>,
    filler: Filler<M>,
    t_s: u32,
    /// Every slot before this one has played.
    played: u32,
    /// (slot, motor, direction) per step on the pins.
    log: Vec<(u32, usize, i8)>,
    /// Signed steps rendered per motor.
    placed: [i64; M],
    /// The device tick of the next render (the last tick's start unless a
    /// test moves it: the fill taking time).
    now: u32,
}

impl<const M: usize, const P: usize> Bench<M, P> {
    fn new(pins: [MotorPins; M], t_s: u32) -> Self {
        let rings = rings::<P>();
        let mut r = Renderer::new(pins, TS).unwrap();
        r.arm(&rings, t_s);
        Self {
            rings,
            r,
            dec: Decoder::new(pins),
            filler: Filler::new(T, PlayTiming::for_tick(8_000_000)).unwrap(),
            t_s,
            played: 0,
            log: Vec::new(),
            placed: [0; M],
            now: t_s,
        }
    }

    /// The DMA plays every slot before `end`.
    fn play_to(&mut self, end: u32) {
        while (end.wrapping_sub(self.played) as i32) > 0 {
            let s = self.played;
            let w: [Option<u32>; P] = core::array::from_fn(|k| {
                Some(self.rings[k][(s as usize) % RING].load(Ordering::Relaxed))
            });
            let log = &mut self.log;
            self.dec.play(s, &w, |m, d| log.push((s, m, d)));
            self.played = s.wrapping_add(1);
        }
    }

    /// A motion tick at device tick `now`: the DMA has played the slot
    /// holding `now`; the renderer moves there and clears.
    fn tick(&mut self, now: u32) {
        let s = self.r.slot_of(now);
        self.play_to(s.wrapping_add(1));
        self.r.advance(now);
        self.r.clear(&self.rings);
        self.now = now;
    }

    /// A motion tick at device tick `now` with the playback not decoded:
    /// the renderer moves to the DMA's slot and clears, and the DMA is
    /// taken to have played every slot up to the present (nothing is
    /// decoded, so the pin log skips the idle). For idles too long to
    /// play slot by slot.
    fn idle_tick(&mut self, now: u32) {
        self.r.advance(now);
        self.r.clear(&self.rings);
        self.played = self.r.now_slot();
        self.now = now;
    }

    fn render(&mut self, m: usize, e: &Entry) -> u32 {
        let n = self.r.render(&self.rings, m, e, self.now);
        self.placed[m] += i64::from(e.steps.signum()) * i64::from(n);
        n
    }

    fn sample(&mut self, m: usize, ev: &mut Evaluator, at: u32) -> i32 {
        let steps = ev.advance();
        if steps != 0 {
            let (f, d) = ev.chord_before_last();
            let e = self
                .filler
                .entry(m, steps, Chord::from_q55(f, d), at)
                .unwrap();
            let n = self.render(m, &e);
            assert_eq!(n, steps.unsigned_abs(), "{e:?}");
        }
        steps
    }

    fn pins_net(&self, m: usize) -> i64 {
        self.log
            .iter()
            .filter(|x| x.1 == m)
            .map(|x| i64::from(x.2))
            .sum()
    }
}

fn eval(d1: i64, d2: i64, duration: u32) -> Evaluator {
    let mut e = Evaluator::new(0);
    e.load_prepared(&Prepared {
        d1,
        d2,
        d3: 0,
        duration,
    })
    .unwrap();
    e
}

/// Every step once, in its direction, within one slot of the entry's
/// nominal time at constant speed, intervals uniform to one slot.
#[test]
fn constant_speed_every_step_once_within_a_slot() {
    let t_s = 0x1234_5678;
    let mut b: Bench<3, 3> = Bench::new(zero_pins(), t_s);
    // 4.8 steps per tick (300 mm/s along X on the Zero), Y backwards at
    // 1.6, Z at 0.2.
    let mut ev = [
        eval(Q55 * 48 / 10, 0, 400),
        eval(-(Q55 * 16 / 10), 0, 400),
        eval(Q55 / 5, 0, 400),
    ];
    let mut want = [0i64; 3];
    let mut nominal: Vec<(usize, f64)> = Vec::new();
    for k in 0..420u32 {
        let now = t_s.wrapping_add(k * T);
        b.tick(now);
        if k < 400 {
            let at = now.wrapping_add(2 * T);
            for m in 0..3 {
                let steps = ev[m].advance();
                want[m] += i64::from(steps);
                if steps == 0 {
                    continue;
                }
                let (f, d) = ev[m].chord_before_last();
                let e = b.filler.entry(m, steps, Chord::from_q55(f, d), at).unwrap();
                for i in 0..u32::from(e.steps.unsigned_abs()) {
                    let q = f64::from(e.first.wrapping_sub(t_s))
                        + (f64::from(e.frac) + f64::from(i) * f64::from(e.interval)) / 65536.0;
                    nominal.push((m, q / f64::from(ST)));
                }
                assert_eq!(b.render(m, &e), steps.unsigned_abs());
            }
        }
    }
    assert_eq!(b.dec.violations, 0);
    for m in 0..3 {
        assert_eq!(b.pins_net(m), want[m], "motor {m}");
        let slots: Vec<u32> = b.log.iter().filter(|x| x.1 == m).map(|x| x.0).collect();
        let ideal: Vec<f64> = nominal.iter().filter(|x| x.0 == m).map(|x| x.1).collect();
        assert_eq!(slots.len(), ideal.len());
        // The first step of each motor waits for its DIR (one slot).
        for (s, i) in slots.iter().zip(&ideal).skip(1) {
            let err = f64::from(*s) - i;
            assert!((-1.0..1.0).contains(&err), "motor {m}: slot {s} ideal {i}");
        }
        if slots.len() > 3 {
            let iv: Vec<u32> = slots.windows(2).skip(1).map(|w| w[1] - w[0]).collect();
            let (lo, hi) = (iv.iter().min().unwrap(), iv.iter().max().unwrap());
            assert!(hi - lo <= 1, "motor {m}: intervals {lo}..{hi}");
        }
    }
    assert_eq!(b.r.stats.lost, 0);
    assert_eq!(b.r.stats.late, 0);
    // A step the clamp moved is only a first step after its DIR.
    assert!(b.r.stats.moved <= 3, "{:?}", b.r.stats);
}

/// At the limit (25 steps per tick, a period of exactly two slots) every
/// step is placed, none moved beyond the period, none late.
#[test]
fn twenty_five_per_tick_fit_the_least_period() {
    let mut b: Bench<3, 3> = Bench::new(zero_pins(), 7);
    let mut ev = [
        eval(Q55 * 25, 0, 200),
        eval(-Q55 * 25, 0, 200),
        eval(Q55 * 25, 0, 200),
    ];
    let mut want = [0i64; 3];
    for k in 0..220u32 {
        let now = 7u32.wrapping_add(k * T);
        b.tick(now);
        if k < 200 {
            for m in 0..3 {
                want[m] += i64::from(b.sample(m, &mut ev[m], now.wrapping_add(2 * T)));
            }
        }
    }
    assert_eq!(b.dec.violations, 0);
    for m in 0..3 {
        assert_eq!(b.pins_net(m), want[m]);
        assert_eq!(want[m].abs(), 5000);
    }
    assert_eq!(b.r.stats.lost, 0);
    assert_eq!(b.r.stats.late, 0, "{:?}", b.r.stats);
}

/// X reverses: its DIR (port D) and its steps (port E) keep the hold and
/// setup across the two rings, read back from the ring words.
#[test]
fn dir_on_another_port_keeps_hold_and_setup() {
    let mut b: Bench<3, 3> = Bench::new(zero_pins(), 0);
    // From +3 steps per tick through zero to -3 over 60 ticks (a
    // reversal near zero speed), then a fast reversal: +5 then -5.
    let mut ev = eval(Q55 * 3, -(Q55 / 10), 60);
    let mut want = 0i64;
    for k in 0..70u32 {
        let now = k * T;
        b.tick(now);
        if k < 60 {
            want += i64::from(b.sample(0, &mut ev, now + 2 * T));
        }
    }
    // Abrupt: a sample of +5 then one of -5 in consecutive ticks.
    let base = 70 * T;
    b.tick(base);
    let e1 = b
        .filler
        .entry(
            0,
            5,
            Chord {
                frac: 0,
                d1: 5 << 24,
            },
            base + 2 * T,
        )
        .unwrap();
    b.render(0, &e1);
    b.tick(base + T);
    let e2 = b
        .filler
        .entry(
            0,
            -5,
            Chord {
                frac: 0,
                d1: -(5 << 24),
            },
            base + 3 * T,
        )
        .unwrap();
    b.render(0, &e2);
    for k in 2..8 {
        b.tick(base + k * T);
    }
    assert_eq!(b.dec.violations, 0);
    assert_eq!(b.pins_net(0), want);
    assert!(b.r.stats.dir_changes >= 3, "{:?}", b.r.stats);
    // Every DIR change slot: the X STEP before it fell at least one slot
    // earlier, the next X STEP rises at least one slot later.
    let mut d_slots = Vec::new();
    let mut dir = 0i8;
    for (s, m, d) in &b.log {
        if *m == 0 && *d != dir {
            d_slots.push(*s);
            dir = *d;
        }
    }
    let x: Vec<u32> = b.log.iter().filter(|e| e.1 == 0).map(|e| e.0).collect();
    for w in x.windows(2) {
        assert!(w[1] - w[0] >= MIN_PERIOD);
    }
    assert!(d_slots.len() >= 3);
}

/// Steps rendered with the fill late: those whose slot has passed go at
/// the earliest slot (count exact, moved), those past their window's end
/// count late; none lost.
#[test]
fn late_fill_relocates_and_counts() {
    let mut b: Bench<1, 2> = Bench::new([MotorPins::new(0, 1, false, 1, 7, false)], 100);
    b.tick(100);
    // A sample whose window [at, at + T) began a whole tick ago (the fill
    // two ticks late for a lead of two): 20 steps.
    b.tick(100 + 3 * T);
    let at = 100 + 2 * T;
    let e = b
        .filler
        .entry(
            0,
            20,
            Chord {
                frac: 0,
                d1: 20 << 24,
            },
            at,
        )
        .unwrap();
    assert_eq!(b.render(0, &e), 20);
    for k in 4..8 {
        b.tick(100 + k * T);
    }
    assert_eq!(b.pins_net(0), 20);
    assert_eq!(b.dec.violations, 0);
    let s = b.r.stats;
    assert_eq!(s.moved, 20, "{s:?}");
    assert_eq!(s.late, 20, "{s:?}");
    assert_eq!(s.lost, 0);
    // Packed at the least period from the earliest slot after the DIR.
    let now = b.r.slot_of(100 + 3 * T);
    let slots: Vec<u32> = b.log.iter().map(|e| e.0).collect();
    // X's DIR is on another ring: the setup is SKEW slots longer.
    assert_eq!(slots[0], now + AHEAD + 1 + SKEW);
    assert!(slots.windows(2).all(|w| w[1] - w[0] == MIN_PERIOD));
}

/// The fill takes time: by the time a late sample is stored the DMA has
/// played on past the tick's start. Its steps (clamped to the earliest
/// slot) go `AHEAD` after the DMA's slot at the store, not at the tick's
/// start, so none lands in a word already played (review finding 1: on the
/// old rule they were counted placed and never reached the pins).
#[test]
fn late_store_is_ahead_of_the_dma_at_the_store() {
    let mut b: Bench<1, 2> = Bench::new([MotorPins::new(0, 1, false, 1, 7, false)], 100);
    b.tick(100);
    // Two ticks late for a lead of two: the window began a tick ago.
    b.tick(100 + 3 * T);
    let start = b.r.now_slot();
    // The tick spends 5 slots before this sample's store (entry, the
    // earlier motors): the DMA has played them.
    let store = 100 + 3 * T + 5 * ST;
    b.play_to(b.r.slot_of(store) + 1);
    b.now = store;
    let e = b
        .filler
        .entry(
            0,
            20,
            Chord {
                frac: 0,
                d1: 20 << 24,
            },
            100 + 2 * T,
        )
        .unwrap();
    assert_eq!(b.render(0, &e), 20);
    for k in 4..8 {
        b.tick(100 + k * T);
    }
    // Every step on the pins, the first one after its DIR, both after the
    // store's slot + AHEAD.
    assert_eq!(b.pins_net(0), 20);
    assert_eq!(b.dec.violations, 0);
    let s = b.r.stats;
    assert_eq!((s.moved, s.late, s.lost), (20, 20, 0), "{s:?}");
    let slots: Vec<u32> = b.log.iter().map(|e| e.0).collect();
    assert_eq!(slots[0], start + 5 + AHEAD + 1 + SKEW);
}

/// Steps the horizon cannot take are lost (counted), the rest placed.
#[test]
fn horizon_refusal_counts_lost() {
    let mut b: Bench<1, 1> = Bench::new([MotorPins::new(0, 1, false, 0, 2, false)], 0);
    b.tick(0);
    // Window 6 ticks ahead (300 slots) with 25 steps two slots apart:
    // the horizon is 512 - 200 - 2 = 310 slots.
    let e = b
        .filler
        .entry(
            0,
            25,
            Chord {
                frac: 0,
                d1: 25 << 24,
            },
            6 * T,
        )
        .unwrap();
    let n = b.render(0, &e);
    assert!(n > 0 && n < 25, "{n}");
    assert_eq!(b.r.stats.lost, 25 - n);
    assert_eq!(b.r.horizon(), RING as u32 - 200 - AHEAD);
    assert!(b.r.stats.ahead_max < b.r.horizon());
    // Beyond the horizon altogether: all lost, nothing written.
    let before: Vec<u32> = b.rings[0]
        .iter()
        .map(|w| w.load(Ordering::Relaxed))
        .collect();
    let e = b
        .filler
        .entry(
            0,
            3,
            Chord {
                frac: 0,
                d1: 3 << 24,
            },
            9 * T,
        )
        .unwrap();
    assert_eq!(b.render(0, &e), 0);
    let after: Vec<u32> = b.rings[0]
        .iter()
        .map(|w| w.load(Ordering::Relaxed))
        .collect();
    assert_eq!(before, after);
    assert_eq!(b.r.stats.lost, 25 - n + 3);
}

/// Clearing zeroes exactly the played span: nothing at or after
/// `now - AHEAD` changes.
#[test]
fn clearing_never_touches_an_unplayed_word() {
    let mut b: Bench<3, 3> = Bench::new(zero_pins(), 0);
    let mut ev = [
        eval(Q55 * 7, 0, 100),
        eval(-Q55 * 3, 0, 100),
        eval(Q55 * 11, 0, 100),
    ];
    for k in 0..90u32 {
        let now = k * T;
        let s = b.r.slot_of(now);
        b.play_to(s + 1);
        let snap: Vec<Vec<u32>> = b
            .rings
            .iter()
            .map(|r| r.iter().map(|w| w.load(Ordering::Relaxed)).collect())
            .collect();
        b.r.advance(now);
        b.r.clear(&b.rings);
        let lo = s.wrapping_sub(AHEAD);
        let rings_checked = if s >= AHEAD { b.rings.len() } else { 0 };
        for (ri, r) in b.rings.iter().enumerate().take(rings_checked) {
            // Every slot from `lo` on that a write can reach (the span
            // cleared this tick is one tick's worth before `lo`, its
            // indices are those of slots `RING` later).
            for slot in lo..lo + RING as u32 - 2 * TS {
                let x = (slot as usize) % RING;
                let v = r[x].load(Ordering::Relaxed);
                assert_eq!(v, snap[ri][x], "ring {ri} slot {slot} changed");
            }
            // Played words before `lo` are zero: every index of the
            // previous tick's span.
            if s >= TS + AHEAD {
                for slot in (s - TS - AHEAD)..lo {
                    assert_eq!(r[(slot as usize) % RING].load(Ordering::Relaxed), 0);
                }
            }
        }
        for m in 0..3 {
            b.sample(m, &mut ev[m], now + 2 * T);
        }
    }
    assert_eq!(b.dec.violations, 0);
    assert!(b.r.stats.cleared > 0);
}

/// Many ring lengths and the device tick wrapping: counts exact, no rule
/// broken, every word played once (the ring is clean behind the DMA).
#[test]
fn ring_wrap_and_tick_wrap() {
    let t_s = u32::MAX - 37 * T;
    let mut b: Bench<3, 3> = Bench::new(zero_pins(), t_s);
    let mut ev = [
        eval(Q55 * 9, 0, 300),
        eval(Q55 * 13, 0, 300),
        eval(-Q55 * 2, 0, 300),
    ];
    let mut want = [0i64; 3];
    for k in 0..310u32 {
        let now = t_s.wrapping_add(k * T);
        b.tick(now);
        if k < 300 {
            for m in 0..3 {
                want[m] += i64::from(b.sample(m, &mut ev[m], now.wrapping_add(2 * T)));
            }
        }
    }
    for m in 0..3 {
        assert_eq!(b.pins_net(m), want[m]);
    }
    assert_eq!(b.dec.violations, 0);
    // 300 ticks = 15 000 slots, about 29 ring lengths.
    assert!(b.played > 29 * RING as u32);
    let idle = b
        .rings
        .iter()
        .all(|r| r.iter().all(|w| w.load(Ordering::Relaxed) == 0));
    assert!(idle, "every word cleared once played");
}

/// Idles longer than the slot line (K-808 audit of the precise-dma
/// renderer). Every remembered slot it keeps (each motor's last STEP set,
/// each ring's cleared span and frontier, the present itself) is
/// re-anchored at every motion tick by `advance` and `clear`, which the
/// board calls on idle ticks too (`DmaOut::begin`); `clear` forgets a
/// motor's last step once it is a ring's length behind the present. So
/// after an idle of any length no remembered slot can look ahead when the
/// slot line wraps (2^32 slots, 2^35 device ticks at 8 ticks per slot).
///
/// The idle strides 2^20 device ticks per tick end: correctness depends
/// on `now` only (the renderer counts nothing). It ends 2^17 slots short
/// of a whole wrap, where a kept stale slot would look that far ahead:
/// the next move's steps would be clamped past the horizon and lost.
/// Both cases: the whole board idle, and motor 0 idle while motor 1
/// renders in every stride.
#[test]
fn a_long_idle_leaves_no_stale_slot() {
    const STRIDE: u32 = 1 << 20;
    // 2^35 / 2^20 ticks, less one stride.
    const STRIDES: u32 = (1 << 15) - 1;
    for keep_moving in [false, true] {
        let t_s = 0x1234_5678u32;
        let mut b: Bench<3, 3> = Bench::new(zero_pins(), t_s);
        let chord = Chord {
            frac: 0,
            d1: 2 << 24,
        };
        let mut now = t_s;
        // A first move of both motors, played and decoded as usual.
        for _ in 0..6 {
            b.tick(now);
            for m in 0..2 {
                let e = b
                    .filler
                    .entry(m, 2, chord, now.wrapping_add(2 * T))
                    .unwrap();
                assert_eq!(b.render(m, &e), 2);
            }
            now = now.wrapping_add(T);
        }
        for _ in 0..4 {
            b.tick(now);
            now = now.wrapping_add(T);
        }
        assert_eq!(b.pins_net(0), 12, "the first move played");
        assert_eq!(b.r.stats.lost, 0);
        // The idle.
        for i in 1..STRIDES {
            let at = t_s.wrapping_add(i.wrapping_mul(STRIDE));
            b.idle_tick(at);
            if keep_moving {
                let e = b.filler.entry(1, 2, chord, at.wrapping_add(2 * T)).unwrap();
                assert_eq!(b.render(1, &e), 2, "the moving motor, stride {i}");
            }
        }
        let idle_end = t_s.wrapping_add(STRIDES.wrapping_mul(STRIDE));
        b.idle_tick(idle_end);
        let (moved, late, lost) = (b.r.stats.moved, b.r.stats.late, b.r.stats.lost);
        assert_eq!(lost, 0, "steps lost over the idle (moving {keep_moving})");
        // The move after the idle: every step placed, none clamped, and
        // the ring's frontier next to the present.
        let e = b
            .filler
            .entry(0, 2, chord, idle_end.wrapping_add(2 * T))
            .unwrap();
        assert_eq!(b.render(0, &e), 2, "placed (moving {keep_moving})");
        assert_eq!(b.r.stats.lost, lost, "lost (moving {keep_moving})");
        assert_eq!(b.r.stats.moved, moved, "clamped (moving {keep_moving})");
        assert_eq!(b.r.stats.late, late, "late (moving {keep_moving})");
        let ahead = b.r.frontier().wrapping_sub(b.r.now_slot());
        assert!(
            ahead < 4 * TS,
            "placed {ahead} slots ahead (moving {keep_moving})"
        );
    }
}

/// Seeded runs, both pin maps: random accelerations through zero (DIR
/// changes), random late ticks within the lead; at a random stop position
/// the scan equals the steps rendered minus the steps on the pins, per
/// motor and sign; after `drop_all` and re-arm the run continues.
fn property<const M: usize, const P: usize>(pins: [MotorPins; M], seed: u64) {
    let mut s = seed;
    let t_s = rng(&mut s) as u32;
    let mut b: Bench<M, P> = Bench::new(pins, t_s);
    let mut ev: Vec<Evaluator> = Vec::new();
    let mut seg_end = [0u32; M];
    let mut checked = 0;
    let mut stop_at = 50 + (rng(&mut s) % 200) as u32;
    let mut now = t_s;
    for k in 0..1200u32 {
        // A tick late by up to 0.75 of a tick (within the lead).
        let late = (rng(&mut s) % u64::from(3 * T / 4)) as u32;
        let t = now.wrapping_add(late);
        b.tick(t);
        if k == stop_at {
            let pos = [b.played; P];
            let pend = b.r.pending(&b.rings, &pos);
            for m in 0..M {
                assert_eq!(
                    i64::from(pend[m]),
                    b.placed[m] - b.pins_net(m),
                    "seed {seed} tick {k} motor {m}"
                );
            }
            // A lock-out: drop, count, re-arm; the pins stop where they are.
            let n = b.r.drop_all(&b.rings, &pos);
            assert_eq!(
                i64::from(n),
                pend.iter()
                    .map(|x| i64::from(x.unsigned_abs()))
                    .sum::<i64>()
            );
            b.dec.write(&step_off_words(&pins));
            for m in 0..M {
                b.placed[m] = b.pins_net(m);
            }
            let rearm = t.wrapping_add(T);
            b.r.arm(&b.rings, rearm);
            b.t_s = rearm;
            b.played = 0;
            b.dec = Decoder::new(pins);
            b.log.clear();
            b.placed = [0; M];
            now = rearm;
            stop_at = k + 50 + (rng(&mut s) % 200) as u32;
            checked += 1;
            continue;
        }
        if ev.len() < M {
            ev = (0..M).map(|_| Evaluator::new(0)).collect();
        }
        for m in 0..M {
            if ev[m].is_idle() || k >= seg_end[m] {
                let d1 = (rng(&mut s) % (40 * Q55 as u64)) as i64 - 20 * Q55;
                let dur = 5 + (rng(&mut s) % 60) as u32;
                // Through zero within the segment about half the time.
                let d2 = if rng(&mut s).is_multiple_of(2) {
                    -2 * d1 / i64::from(dur)
                } else {
                    0
                };
                let mut e = Evaluator::new(0);
                e.load_prepared(&Prepared {
                    d1,
                    d2,
                    d3: 0,
                    duration: dur,
                })
                .ok();
                ev[m] = e;
                seg_end[m] = k + dur;
            }
            let steps = ev[m].advance();
            if steps != 0 {
                // Within the advertised limit.
                let steps = steps.clamp(-25, 25);
                let (f, d) = ev[m].chord_before_last();
                let at = now.wrapping_add(2 * T);
                let e = b.filler.entry(m, steps, Chord::from_q55(f, d), at).unwrap();
                assert_eq!(b.render(m, &e), steps.unsigned_abs());
            }
        }
        now = now.wrapping_add(T);
    }
    assert!(checked >= 3);
    assert_eq!(b.dec.violations, 0, "seed {seed}");
    assert_eq!(b.r.stats.lost, 0);
}

#[test]
fn accounting_scan_equals_unplayed_zero_map() {
    for seed in 1..=6u64 {
        property::<3, 3>(zero_pins(), seed * 0x9E37_79B9);
    }
}

#[test]
fn accounting_scan_equals_unplayed_octopus_map() {
    for seed in 1..=3u64 {
        property::<8, 5>(octopus_pins(), seed * 0x51_7CC1);
    }
}

/// A stream stopped early: per-ring positions, the X steps on ring E not
/// played while ring D (its DIR) went on.
#[test]
fn pending_with_rings_at_different_positions() {
    let mut b: Bench<3, 3> = Bench::new(zero_pins(), 0);
    let mut ev = [
        eval(Q55 * 4, 0, 20),
        eval(Q55 * 4, 0, 20),
        eval(Q55 * 4, 0, 20),
    ];
    let mut want = [0i64; 3];
    for k in 0..6u32 {
        b.tick(k * T);
        for m in 0..3 {
            want[m] += i64::from(b.sample(m, &mut ev[m], (k + 2) * T));
        }
    }
    // The next tick finds a stream stopped: its check comes before the
    // clearing, so the stopped ring's words after its position (later
    // than the last clear) are intact.
    let cleared_to = b.r.now_slot() - AHEAD;
    let s = b.r.slot_of(6 * T);
    b.play_to(s + 1);
    let now = b.r.advance(6 * T);
    // Ring E stopped 40 slots ago; D and A are at the present.
    let stop = now - 40;
    assert!(stop > cleared_to);
    let pos = [stop, now + 1, now + 1];
    let p = b.r.pending(&b.rings, &pos);
    // X: everything rendered minus what played before the stop.
    let played_x = b.log.iter().filter(|e| e.1 == 0 && e.0 < stop).count() as i64;
    assert_eq!(i64::from(p[0]), want[0] - played_x);
    // Y and Z: as at the present.
    let at_now = b.r.pending_at(&b.rings, now + 1);
    assert_eq!(p[1], at_now[1]);
    assert_eq!(p[2], at_now[2]);
}

#[test]
fn motor_pins_polarity() {
    let p = MotorPins::new(0, 1, false, 1, 7, false);
    assert_eq!((p.step_on, p.step_off), (1 << 1, 1 << 17));
    assert_eq!((p.dir_fwd, p.dir_rev), (1 << 7, 1 << 23));
    let p = MotorPins::new(3, 3, true, 3, 4, true);
    assert_eq!((p.step_on, p.step_off), (1 << 19, 1 << 3));
    assert_eq!((p.dir_fwd, p.dir_rev), (1 << 20, 1 << 4));
    // Active-low STEP and inverted DIR through the decoder.
    let mut d: Decoder<1, 4> = Decoder::new([p]);
    // Idle level for an active-low STEP is high; the stop paths' word
    // keeps it there.
    d.write(&step_off_words(&[p]));
    assert!(!d.step_active(0));
    let mut got = Vec::new();
    d.play(10, &[None, None, None, Some(p.dir_fwd)], |m, s| {
        got.push((m, s))
    });
    d.play(11, &[None, None, None, Some(p.step_on)], |m, s| {
        got.push((m, s))
    });
    d.play(12, &[None, None, None, Some(p.step_off)], |m, s| {
        got.push((m, s))
    });
    assert_eq!(got, [(0, 1)]);
    assert_eq!(d.violations, 0);
    // A DIR change while STEP is active is a violation.
    d.play(13, &[None, None, None, Some(p.step_on)], |_, _| {});
    d.play(14, &[None, None, None, Some(p.dir_rev)], |_, _| {});
    assert_eq!(d.violations, 1);
}

#[test]
fn renderer_refuses_bad_maps() {
    assert!(Renderer::<1, 2, ST>::new([MotorPins::new(2, 0, false, 0, 1, false)], TS).is_none());
    assert!(Renderer::<1, 2, 0>::new([MotorPins::new(0, 0, false, 1, 1, false)], TS).is_none());
    // A slot of more than i32::MAX device ticks: the signed slot
    // arithmetic would divide by -1 (review finding 5).
    assert!(
        Renderer::<1, 2, { u32::MAX }>::new([MotorPins::new(0, 0, false, 1, 1, false)], 1)
            .is_none()
    );
    let r =
        Renderer::<1, 2, { i32::MAX as u32 }>::new([MotorPins::new(0, 0, false, 1, 1, false)], 1)
            .unwrap();
    let _ = r.slot_of(0x8000_0000);
    // A motion tick too long for the ring: (4 + 3) * 73 + 4 > 512.
    assert!(Renderer::<1, 2, ST>::new([MotorPins::new(0, 0, false, 1, 1, false)], 73).is_none());
    assert!(Renderer::<1, 2, ST>::new([MotorPins::new(0, 0, false, 1, 1, false)], 72).is_some());
}

#[test]
fn advertised_limits() {
    // The cost model alone (hardware test 380): the pulse rule's 25 up to
    // seven motors, 21 for eight. The Zero's three motors at 25: 1000 +
    // 3 * (300 + 500) + 3 * 25 * 45 cycles, a third of the period.
    let model: Vec<u32> = (1..=8).map(|m| h7_dma_model(m).steps_per_tick).collect();
    assert_eq!(model, [25, 25, 25, 25, 25, 25, 25, 21]);
    assert_eq!(h7_dma_model(3).tick_cost, 6_775);
    assert_eq!(h7_dma_model(3).pulse_limit, 25);
    // The reversal rule from the renderer's constants: a reversal costs
    // the hold and the setup (each with the skew across rings) against
    // MIN_PERIOD in one direction.
    assert_eq!((DIR_HOLD, DIR_SETUP, SKEW, MIN_PERIOD), (2, 1, 3, 2));
    assert_eq!(reversal_gap(false), 3);
    assert_eq!(reversal_gap(true), 9);
    assert_eq!(reversal_limit(TS, true), 21);
    assert_eq!(reversal_limit(TS, false), 24);
    // The Sovol Zero (X cross-port): 21; the model's tick at 21 is 3 * 4
    // * 45 below its tick at 25.
    let z = h7_dma(3, true);
    assert_eq!(z.steps_per_tick, 21);
    assert_eq!(z.pulse_limit, 25);
    assert_eq!(z.tick_cost, 6_775 - 540);
    for cross in [false, true] {
        let want = if cross { 21 } else { 24 };
        for m in 1..=8 {
            let l = h7_dma(m, cross);
            let u = h7_dma_model(m);
            assert_eq!(l.steps_per_tick, want.min(u.steps_per_tick), "{m} {cross}");
            assert!(l.tick_cost <= l.budget && l.tick_cost <= u.tick_cost);
            assert_eq!(l.budget, H7_TICK_CYCLES * 3 / 4);
            // The lowered tick is the model's at the lowered limit.
            let at = RingLimit::derive(
                H7_DMA_COST,
                m,
                l.steps_per_tick * MIN_PERIOD,
                H7_TICK_CYCLES,
                3,
            );
            assert_eq!(at.tick_cost, l.tick_cost, "{m} motors");
        }
    }
    // Lowering to at or above the limit changes nothing.
    assert_eq!(h7_dma_model(8).capped(H7_DMA_COST, 21), h7_dma_model(8));
}

/// [`reversal_gap`] is what the renderer does: one step, then one step
/// the other way wanted at the same instant, lands exactly the gap later
/// (the hold and the setup, each with [`SKEW`] across rings), and the
/// DIR change sits between, the hold after the STEP set and the setup
/// before the next.
#[test]
fn reversal_gap_is_the_renderers() {
    for cross in [false, true] {
        let dir_ring = if cross { 1 } else { 0 };
        let mut b: Bench<1, 2> = Bench::new([MotorPins::new(0, 1, false, dir_ring, 7, false)], 0);
        b.tick(0);
        let mut e = one_step(0);
        assert_eq!(b.render(0, &e), 1);
        e.steps = -1;
        assert_eq!(b.render(0, &e), 1);
        for k in 1..6 {
            b.tick(k * T);
        }
        assert_eq!(b.dec.violations, 0);
        let rises: Vec<u32> = b.log.iter().map(|x| x.0).collect();
        assert_eq!(rises.len(), 2);
        assert_eq!(rises[1] - rises[0], reversal_gap(cross), "cross {cross}");
    }
}

/// A zigzag of `l` steps per tick on every motor of `pins`, reversing
/// every `period` ticks (motor `m` phase-shifted by `m` ticks), the
/// window start fraction `frac` (Q.24) kept by the zigzag, the arm at
/// device tick `t0`, for `ticks` motion ticks, then played out. Returns
/// the statistics, whether the pins carry exactly what was placed, and
/// the slot rules' violations.
fn zigzag<const M: usize, const P: usize>(
    pins: [MotorPins; M],
    l: u32,
    period: u32,
    frac: u32,
    t0: u32,
    ticks: u32,
) -> (RingStats, bool, u32) {
    let mut b: Bench<M, P> = Bench::new(pins, t0);
    for k in 0..ticks + 10 {
        let now = t0.wrapping_add(k * T);
        b.tick(now);
        if k >= ticks {
            continue;
        }
        for m in 0..M {
            let fwd = ((k + m as u32) / period) % 2 == 0;
            let n = if fwd { l as i32 } else { -(l as i32) };
            let chord = Chord { frac, d1: n << 24 };
            let e = b
                .filler
                .entry(m, n, chord, now.wrapping_add(2 * T))
                .unwrap();
            b.render(m, &e);
        }
    }
    let exact = (0..M).all(|m| b.pins_net(m) == b.placed[m]);
    (b.r.stats, exact, b.dec.violations)
}

const FRACS: [u32; 6] = [0, 1, 1 << 20, 1 << 23, 3 << 22, (1 << 24) - 1];
const PHASES: [u32; 4] = [0, 3, 7, 17 * ST + 5];

/// At the advertised limit (the reversal rule: 21 with DIR on another
/// port than STEP, 24 on the same port) a stream reversing every tick
/// (and every two or three ticks), at any window fraction and slot phase,
/// places every step, none late, none lost, and stays within a few ticks
/// of the DMA: no backlog builds up.
#[test]
fn zigzag_at_the_reversal_limit_is_never_late() {
    let cross = [MotorPins::new(0, 1, false, 1, 7, false)];
    let same = [MotorPins::new(0, 1, false, 0, 7, false)];
    for (pins, is_cross) in [(cross, true), (same, false)] {
        let l = reversal_limit(TS, is_cross);
        for period in [1, 2, 3] {
            let mut moved = 0;
            for frac in FRACS {
                for t0 in PHASES {
                    let (st, exact, bad) = zigzag::<1, 2>(pins, l, period, frac, t0, 400);
                    let what = format!(
                        "cross {is_cross} l {l} period {period} frac {frac:#x} t0 {t0}: {st:?}"
                    );
                    assert!(exact && bad == 0, "{what}");
                    assert_eq!((st.late, st.lost), (0, 0), "{what}");
                    assert_eq!(st.steps, 400 * l, "{what}");
                    assert!(st.dir_changes >= 400 / period, "{what}");
                    moved += st.moved;
                    // The window ends at most three ticks ahead; a reversal
                    // adds at most its gap.
                    assert!(st.ahead_max <= 3 * TS + reversal_gap(is_cross), "{what}");
                }
            }
            // The reversals bind: over the sweep the clamps move steps.
            assert!(moved > 0, "cross {is_cross} period {period}");
        }
    }
    // The Sovol Zero's map, all three motors at 21 reversing every tick
    // out of phase with each other.
    for frac in FRACS {
        let (st, exact, bad) = zigzag::<3, 3>(zero_pins(), 21, 1, frac, 11, 400);
        assert!(exact && bad == 0, "{st:?}");
        assert_eq!((st.late, st.lost, st.steps), (0, 0, 3 * 400 * 21), "{st:?}");
    }
}

/// One step per tick above the reversal limit, a stream reversing every
/// tick falls behind every tick until its steps pass the ring's horizon:
/// steps lost, on which the board latches `StepRingOverflow`.
#[test]
fn zigzag_one_above_the_reversal_limit_overflows() {
    let cross = [MotorPins::new(0, 1, false, 1, 7, false)];
    let same = [MotorPins::new(0, 1, false, 0, 7, false)];
    for (pins, is_cross) in [(cross, true), (same, false)] {
        let l = reversal_limit(TS, is_cross) + 1;
        for frac in FRACS {
            for t0 in PHASES {
                let (st, exact, bad) = zigzag::<1, 2>(pins, l, 1, frac, t0, 600);
                let what = format!("cross {is_cross} l {l} frac {frac:#x} t0 {t0}: {st:?}");
                assert!(st.lost > 0, "{what}");
                assert!(st.late > 0, "{what}");
                // What was placed is still on the pins exactly.
                assert!(exact && bad == 0, "{what}");
            }
        }
    }
}

/// Words of `rings` at slot `s`, every ring playing.
fn words_at<const P: usize>(rings: &[Ring; P], s: u32) -> [Option<u32>; P] {
    core::array::from_fn(|k| Some(rings[k][(s as usize) % RING].load(Ordering::Relaxed)))
}

/// One step at `t_s + 100` device ticks, nothing else.
fn one_step(t_s: u32) -> Entry {
    Entry {
        first: t_s + 100,
        interval: u32::MAX,
        end: t_s + 400,
        steps: 1,
        frac: 0,
    }
}

/// Slice 2 review finding 1 (the reviewer's reproduction, ported): a stop
/// between a step's set word and its reset word, the rings zeroed by
/// `drop_all`, a re-arm, one more step. With the stop paths' CPU write of
/// [`step_off_words`] the step after the re-arm has its rising edge;
/// without it (the firmware before the fix) STEP stays active and that
/// step is lost, silently.
#[test]
fn stop_between_set_and_reset_word() {
    fn run(write_step_off: bool) -> (u32, u32) {
        let pins = zero_pins();
        let rings = rings::<3>();
        let mut r = Renderer::<3, 3, ST>::new(pins, TS).unwrap();
        let mut dec = Decoder::<3, 3>::new(pins);
        r.arm(&rings, 0);
        r.advance(0);
        r.render(&rings, 0, &one_step(0), 0);
        // Play until the set word has played (STEP active), not the reset.
        let mut before = 0u32;
        let mut s = 0u32;
        while before == 0 && s < 100 {
            dec.play(s, &words_at(&rings, s), |_, _| before += 1);
            s += 1;
        }
        assert!(dec.step_active(0));
        // The stop: streams stopped at word `s`, nothing unplayed.
        assert_eq!(r.drop_all(&rings, &[s; 3]), 0, "the step itself played");
        if write_step_off {
            dec.write(&step_off_words(&pins));
            assert!(!dec.step_active(0));
        }
        let t_s = 10_000;
        r.arm(&rings, t_s);
        r.advance(t_s);
        r.render(&rings, 0, &one_step(t_s), t_s);
        let mut after = 0u32;
        for k in 0..100 {
            dec.play(1000 + k, &words_at(&rings, k), |_, _| after += 1);
        }
        (before, after)
    }
    assert_eq!(run(true), (1, 1));
    // The hazard the write removes.
    assert_eq!(run(false), (1, 0));
}

#[test]
fn step_off_words_per_ring() {
    let w: [u32; 3] = step_off_words(&zero_pins());
    // E: X STEP PE1; D: Y STEP PD3; A: Z STEP PA5 (reset halves).
    assert_eq!(w, [1 << 17, 1 << 19, 1 << 21]);
    let o: [u32; 5] = step_off_words(&octopus_pins());
    // Ring 3: an active-low STEP on pin 3 (its set half).
    assert_eq!(o[3], 1 << 3);
    // Ring 0: STEP pins 13 and 8; ring 2: 0 (no STEP) is absent, 11 and 2.
    assert_eq!(o[0], (1 << 29) | (1 << 24));
    assert_eq!(o[2], (1 << 27) | (1 << 18));
    // Every ring's word lowers every STEP on it.
    let mut d: Decoder<8, 5> = Decoder::new(octopus_pins());
    let all_on: [Option<u32>; 5] = core::array::from_fn(|k| {
        Some(
            octopus_pins()
                .iter()
                .filter(|p| usize::from(p.step_ring) == k)
                .fold(0, |a, p| a | p.step_on),
        )
    });
    d.play(5, &all_on, |_, _| {});
    assert!((0..8).all(|m| d.step_active(m)));
    d.write(&o);
    assert!((0..8).all(|m| !d.step_active(m)));
}

#[test]
fn zero_rings_and_rebase() {
    let rings = rings::<2>();
    for r in rings.iter() {
        for w in r.iter() {
            w.store(0xDEAD, Ordering::Relaxed);
        }
    }
    zero_rings(&rings);
    assert!(
        rings
            .iter()
            .flatten()
            .all(|w| w.load(Ordering::Relaxed) == 0)
    );
    let mut r = Renderer::<1, 2, ST>::new([MotorPins::new(0, 1, false, 1, 7, false)], TS).unwrap();
    r.rebase(1234);
    assert_eq!((r.now_slot(), r.tick_of(0)), (0, 1234));
}

/// Slice 2 review finding 7: a stream that lost pacing requests plays
/// late, for good. On the Sovol Zero X's DIR is on ring D and its STEP on
/// ring E. Up to [`SKEW`] slots behind (what the position check cannot
/// see) on either ring, every X step still goes in its commanded
/// direction and keeps the hold and setup; one slot more, and the check
/// finds it ([`ring_offset`]).
#[test]
fn a_ring_behind_by_the_skew_keeps_dir_and_step_in_order() {
    for lag_ring in [0usize, 1] {
        for lag in 0..=SKEW {
            let mut b: Bench<3, 3> = Bench::new(zero_pins(), 0);
            // X back and forth fast: a reversal every few ticks.
            let mut cmd: Vec<i8> = Vec::new();
            let mut log = Vec::new();
            let mut dec = Decoder::<3, 3>::new(zero_pins());
            let mut played = 0u32;
            for k in 0..60u32 {
                let now = k * T;
                let s = b.r.slot_of(now);
                // Play with ring `lag_ring` `lag` slots late.
                while played <= s {
                    let w: [Option<u32>; 3] = core::array::from_fn(|r| {
                        let at = if r == lag_ring {
                            played.checked_sub(lag)
                        } else {
                            Some(played)
                        };
                        at.map(|a| b.rings[r][(a as usize) % RING].load(Ordering::Relaxed))
                    });
                    dec.play(played, &w, |m, d| log.push((m, d)));
                    played += 1;
                }
                // The renderer clears up to its present - AHEAD: clear as
                // of the late ring's instant (nothing it has not played),
                // then move to the present.
                b.r.advance(now.saturating_sub(lag * ST));
                b.r.clear(&b.rings);
                b.r.advance(now);
                b.now = now;
                if k < 50 {
                    let sign = if (k / 3) % 2 == 0 { 1 } else { -1 };
                    let steps = sign * 8;
                    let e = b
                        .filler
                        .entry(
                            0,
                            steps,
                            Chord {
                                frac: 0,
                                d1: steps << 24,
                            },
                            (k + 2) * T,
                        )
                        .unwrap();
                    assert_eq!(b.render(0, &e), 8);
                    cmd.extend(core::iter::repeat_n(sign as i8, 8));
                }
            }
            let x: Vec<i8> = log.iter().filter(|e| e.0 == 0).map(|e| e.1).collect();
            assert_eq!(x, cmd, "ring {lag_ring} {lag} slots late");
            assert_eq!(dec.violations, 0, "ring {lag_ring} {lag} slots late");
        }
    }
    // The check: the expected slot `exp`; a ring in step reads from two
    // before to one after it; behind by more than SKEW it is out of step.
    let exp = 1000u32;
    for d in -2i32..=1 {
        assert!(!ring_offset((exp as i32 + d) as u32 & (RING as u32 - 1), exp).1);
    }
    for in_step in -2i32..=1 {
        let behind = (exp as i32 + in_step - SKEW as i32 - 1) as u32;
        let (pos, off) = ring_offset(behind & (RING as u32 - 1), exp);
        assert!(off, "in step at {in_step}, behind by SKEW + 1");
        assert_eq!(pos, behind);
    }
    // The position is unwrapped onto the slot line around `exp`.
    assert_eq!(ring_offset(5, 0x1_0000 + 510), (0x1_0000 + 517, true));
    assert_eq!(ring_offset(510, 0x1_0000 + 3), (0x1_0000 - 2, true));
    assert_eq!(ring_offset(1, 0x1_0000 + 511), (0x1_0000 + 513, false));
}

/// Slice 2 review finding 9: `t_s` from the device tick and the pacer's
/// count is never late: up to two device ticks early.
#[test]
fn arm_tick_is_never_late() {
    // 25 pacer clocks per device tick, ARR 199.
    let (arr, cpt) = (199u32, 25u32);
    // Slot 0 begins at device tick S + f (f in device ticks, fractional);
    // the tick read at S + f + a, the pacer read just after (back to
    // back, interrupts masked: well within half a slot).
    for f in 0..8u32 {
        for a in 0..cpt * 3 {
            for gap in 0..cpt {
                let s0 = 1_000 * cpt + f * cpt / 8; // slot 0 start, in pacer clocks
                let tick_at = s0 + a; // tick read instant (pacer clocks)
                let c5 = a + gap; // pacer count at its read
                let tick = tick_at / cpt; // device tick read (floor)
                let t_s = arm_tick(tick, c5, arr, cpt);
                let true_ts = s0 as f64 / cpt as f64;
                let err = f64::from(t_s) - true_ts;
                assert!(err <= 0.0 && err > -3.0, "f {f} a {a} gap {gap}: {err}");
            }
        }
    }
    // The pacer not yet counted (still at ARR): slot 0 begins now.
    assert_eq!(arm_tick(500, 199, arr, cpt), 499);
}

/// FNV-1a over 32-bit words.
fn fnv(h: &mut u64, x: u32) {
    for b in x.to_le_bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

fn fnv_stats(h: &mut u64, s: &RingStats) {
    for x in [
        s.entries,
        s.steps,
        s.moved,
        s.late,
        s.dir_changes,
        s.lost,
        s.ahead_max,
        s.cleared,
        s.dropped,
    ] {
        fnv(h, x);
    }
}

/// K-660: the renderer's behaviour pinned over a long pseudo-random run
/// (fixed seed), so a cost-only rework of [`Renderer::render`] keeps every
/// ring word, every statistic and every return value. Entries are built
/// directly (not from the filler) to reach every path: several motors,
/// DIR on the STEP's ring and on another, reversals, entries in the past
/// (clamped to the earliest slot), intervals under the least period,
/// windows ending early (late), steps at and beyond the horizon (lost),
/// a motor index out of range, the fill taking time within the tick, and
/// a stop (`drop_all`) and re-arm now and then. With `wild`, also idle
/// stretches of over 2^20 slots with `clear` skipped (the motor's last
/// step and the ring's frontier go stale), entries whose window ends half
/// the slot line away and fill times far after the present: the entries
/// [`Renderer::render`] hands to the general loop for those reasons (the
/// other runs draw the same numbers as before: `wild` draws more only
/// when set). The digest covers the
/// whole ring contents after every tick, the statistics, the returns, the
/// frontier and the pending scan. The digests were taken with the
/// renderer before the K-660 rework.
fn golden_run<const M: usize, const P: usize, const S: u32>(
    mut r: Renderer<M, P, S>,
    t_s0: u32,
    seed: u64,
    ticks: u32,
    big: bool,
    wild: bool,
) -> (u64, RingStats, [u32; paths::N]) {
    paths::take();
    let rings = rings::<P>();
    let st = S;
    let tick = st * TS;
    let mut s = seed;
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    let mut t_s = t_s0;
    r.arm(&rings, t_s);
    let mut now = t_s;
    for _ in 0..ticks {
        now = now
            .wrapping_add(tick)
            .wrapping_add((rng(&mut s) % 4) as u32);
        let idle = wild && rng(&mut s).is_multiple_of(5);
        if idle {
            let w = rng(&mut s);
            now = now.wrapping_add(st.wrapping_mul((1 << 20) + (w >> 8) as u32 % (1 << 20)));
        }
        r.advance(now);
        if !idle {
            fnv(&mut h, r.clear(&rings));
        }
        let mut at = now;
        let samples = rng(&mut s) % (M as u64 + 2);
        for _ in 0..samples {
            let x = rng(&mut s);
            // Mostly a valid motor, now and then one out of range.
            let m = if x.is_multiple_of(61) {
                M
            } else {
                (x as usize >> 8) % M
            };
            let kind = (x >> 16) % 128;
            let mag: i16 = match kind {
                0..=3 => 0,
                4 if big => 1000 + ((x >> 24) % 100) as i16,
                4 => 200 + ((x >> 24) % 300) as i16,
                5..=40 => 1,
                41..=100 => 1 + ((x >> 24) % 12) as i16,
                _ => 1 + ((x >> 24) % 30) as i16,
            };
            let sign = if (x >> 40).is_multiple_of(3) { -1 } else { 1 };
            let y = rng(&mut s);
            // First step from a tick in the past to three ticks ahead;
            // now and then far ahead (beyond the horizon).
            let off = if y.is_multiple_of(37) {
                tick * 10 + (y >> 8) as u32 % tick
            } else {
                ((y >> 8) as u32 % (4 * tick)).wrapping_sub(tick)
            };
            let first = now.wrapping_add(off);
            let interval = match (y >> 32) % 8 {
                0 => u32::MAX,
                1 => ((y >> 36) as u32 % (st << 16)).max(1),
                2 => (y >> 36) as u32 % (st << 18),
                _ => ((y >> 36) as u32 % (tick << 16)) / u32::from(mag.max(1) as u16),
            };
            let end = if (y >> 40).is_multiple_of(5) {
                first.wrapping_add((y >> 44) as u32 % tick)
            } else {
                first.wrapping_add(tick)
            };
            let mut end = end;
            let mut far_at = 0;
            if wild {
                match rng(&mut s) % 8 {
                    0 => end = first.wrapping_add(0x8000_0000),
                    1 => end = first.wrapping_sub(0x4000_0000),
                    2 => far_at = st.wrapping_mul(1 << 21),
                    _ => {}
                }
            }
            let e = Entry {
                first,
                interval,
                end,
                steps: sign * mag,
                frac: (y >> 48) as u16,
            };
            // The fill takes time: the device tick read before each sample
            // moves on within the tick.
            at = at.wrapping_add((rng(&mut s) % u64::from(3 * st)) as u32);
            at = at.wrapping_add(far_at);
            fnv(&mut h, r.render(&rings, m, &e, at));
        }
        for ring in rings.iter() {
            for w in ring.iter() {
                fnv(&mut h, w.load(Ordering::Relaxed));
            }
        }
        fnv_stats(&mut h, &r.stats);
        fnv(&mut h, r.frontier());
        if rng(&mut s).is_multiple_of(97) {
            let pos = r.slot_of(now).wrapping_add(1);
            for c in r.pending_at(&rings, pos) {
                fnv(&mut h, c as u32);
            }
            fnv(&mut h, r.drop_all(&rings, &[pos; P]));
            t_s = now.wrapping_add((rng(&mut s) % 100) as u32);
            r.arm(&rings, t_s);
            now = t_s;
        }
    }
    fnv_stats(&mut h, &r.stats);
    (h, r.stats, paths::take())
}

/// The Sovol Zero map with an extra bit in each STEP set word only.
fn odd_pins() -> [MotorPins; 3] {
    let mut p = zero_pins();
    for (i, m) in p.iter_mut().enumerate() {
        m.step_on |= 1 << (10 + i);
    }
    p
}

#[test]
fn render_golden_digest() {
    let d = [
        golden_run(
            Renderer::<3, 3, ST>::new(zero_pins(), TS).unwrap(),
            0,
            1,
            4000,
            false,
            false,
        ),
        golden_run(
            Renderer::<3, 3, ST>::new(zero_pins(), TS).unwrap(),
            0xFFFF_0000,
            2,
            4000,
            false,
            false,
        ),
        golden_run(
            Renderer::<8, 5, ST>::new(octopus_pins(), TS).unwrap(),
            0x7FFF_F000,
            3,
            4000,
            false,
            false,
        ),
        // The simulator's 10 device ticks per slot.
        golden_run(
            Renderer::<3, 3, 10>::new(zero_pins(), TS).unwrap(),
            0xFFFF_F000,
            4,
            4000,
            false,
            false,
        ),
        // STEP words whose reset half is not the set half rotated (no
        // real map has one): every entry through the general loop.
        golden_run(
            Renderer::<3, 3, ST>::new(odd_pins(), TS).unwrap(),
            0x1234_5678,
            5,
            4000,
            false,
            false,
        ),
        // Entries of 1000 to 1099 steps now and then.
        golden_run(
            Renderer::<3, 3, ST>::new(zero_pins(), TS).unwrap(),
            0,
            6,
            4000,
            true,
            false,
        ),
    ];
    // Idle stretches, far windows and far fill times (the general loop's
    // reasons the runs above never reach).
    let w = [
        golden_run(
            Renderer::<3, 3, ST>::new(zero_pins(), TS).unwrap(),
            0,
            7,
            4000,
            false,
            true,
        ),
        golden_run(
            Renderer::<3, 3, ST>::new(zero_pins(), TS).unwrap(),
            0xFFFF_0000,
            8,
            4000,
            true,
            true,
        ),
        golden_run(
            Renderer::<8, 5, ST>::new(octopus_pins(), TS).unwrap(),
            0x7FFF_F000,
            9,
            4000,
            false,
            true,
        ),
    ];
    // Every statistic moves in every run.
    for (_, st, _) in d.iter().chain(&w) {
        let s = st;
        assert!(
            s.moved > 0 && s.late > 0 && s.lost > 0 && s.dir_changes > 0 && s.dropped > 0,
            "{s:?}"
        );
    }
    // Both loops ran, and every reason an entry goes to the general loop
    // occurred, in the runs together.
    let mut seen = [0u32; paths::N];
    for (_, _, p) in d.iter().chain(&w) {
        for (a, b) in seen.iter_mut().zip(p) {
            *a += b;
        }
    }
    for (i, n) in seen.iter().enumerate() {
        assert!(*n > 0, "path {} never taken: {seen:?}", paths::NAMES[i]);
    }
    // The odd STEP map's run takes the fast loop never.
    assert_eq!(d[4].2[0], 0);
    let h = d.map(|x| x.0);
    assert_eq!(
        h,
        [
            0x08da_8943_d452_edac,
            0xe1b4_c0f2_b40b_196e,
            0x0ee7_32ef_9f49_5a5b,
            0x8487_b586_f231_67fe,
            0xe399_535e_9753_61bd,
            0xcf97_2bd3_9fdb_7dd1,
        ]
    );
    // Taken with the renderer before the K-660 rework (main's
    // `step_ring.rs` in a scratch copy, this test adapted to its API).
    let h = w.map(|x| x.0);
    assert_eq!(
        h,
        [
            0xc6cd_bbbe_9b35_e38e,
            0x1928_1f4e_1a2c_b683,
            0xe418_ada1_e448_c7aa,
        ]
    );
}
