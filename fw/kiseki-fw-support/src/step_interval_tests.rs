// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `step_interval`: the arithmetic pinned against exact values
//! and the evaluator, and the event interrupt's boot order. The players
//! that consume the entries have their own tests (`step_event_ring_tests`,
//! `step_ring_tests`, `pio_run_tests`).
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

/// Motion tick of the tests, device ticks (800: the arithmetic is period
/// independent and the tolerances are tuned to it).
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
    let mut f: Filler<1> = Filler::new(T).unwrap();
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
    let mut f: Filler<1> = Filler::new(T).unwrap();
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

#[test]
fn division_free_seed_is_the_exact_ceiling() {
    for md in (1u32 << 15)..(1 << 16) {
        assert_eq!(super::seed(md), u32::MAX / md + 1, "md {md}");
    }
}

/// The event interrupt's life of the precise-ring output (K-736 review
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
