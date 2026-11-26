// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Property tests for the canonical evaluator.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use bullet_motion_eval::*;
use proptest::prelude::*;

/// Segments that are "plausible" motion: d1 up to ~4 microsteps/tick,
/// small d2/d3 (wire units), durations up to 5000 ticks. Most pass validation.
fn segment() -> impl Strategy<Value = Segment> {
    (
        1u32..5000,
        -(4 * WIRE_ONE)..(4 * WIRE_ONE),
        -(1i64 << 24)..(1i64 << 24),
        -(1i64 << 12)..(1i64 << 12),
    )
        .prop_map(|(duration, d1, d2, d3)| Segment {
            duration,
            d1,
            d2,
            d3,
        })
}

/// Wire value of an internal-scale magnitude `m` (truncated toward zero, so
/// the loaded term never exceeds `m`), at least one wire unit.
fn to_wire(m: f64, frac: u32, neg: bool) -> i64 {
    let w = (m / f64::from(1u32 << (FRAC_BITS - frac))) as i64;
    let w = w.max(1);
    if neg { -w } else { w }
}

/// Segments with d1, d2 *and* d3 all nonzero, jointly close to every
/// validation limit for their duration (3..=MAX_CUBIC_DURATION ticks), plus a
/// start position and sample index. Each of the three range bounds is
/// split between the terms by random weights, and the total stays below 90%
/// of the limit.
fn near_limit() -> impl Strategy<Value = (RawPosition, Segment, u32)> {
    (
        3u32..=MAX_CUBIC_DURATION,
        (0.05f64..1.0, 0.05f64..1.0, 0.05f64..1.0),
        0.5f64..0.9,
        (any::<bool>(), any::<bool>(), any::<bool>()),
        -(1i128 << 84)..(1i128 << 84),
        any::<u32>(),
    )
        .prop_map(|(n, (w1, w2, w3), s, (n1, n2, n3), pos, k)| {
            let nn = f64::from(n);
            let c2 = nn * (nn - 1.0) / 2.0;
            let c3 = c2 * (nn - 2.0) / 3.0;
            let sum = w1 + w2 + w3;
            let (w1, w2, w3) = (s * w1 / sum, s * w2 / sum, s * w3 / sum);
            let pl = POSITION_LIMIT as f64 - (pos.unsigned_abs() as f64);
            let d1l = D1_LIMIT as f64;
            let d2l = D2_LIMIT as f64;
            let m1 = w1 * d1l.min(pl / nn);
            let m2 = w2 * (d1l / nn).min(pl / c2).min(d2l);
            let m3 = w3 * (d1l / c2).min(pl / c3).min(d2l / nn);
            (
                pos,
                Segment {
                    duration: n,
                    d1: to_wire(m1, WIRE_D1_FRAC_BITS, n1),
                    d2: to_wire(m2, d2_frac_bits(n), n2),
                    d3: to_wire(m3, d3_frac_bits(n), n3),
                },
                k % (n + 1),
            )
        })
}

/// Independent i128 reference of the sample loop (internal scale).
fn reference(pos: RawPosition, seg: &Segment, k: u32) -> (i128, i128, i128) {
    let (d1, d2, d3) = seg.internal().unwrap();
    let (mut p, mut d1, mut d2) = (pos, i128::from(d1), i128::from(d2));
    for _ in 0..k {
        p += d1;
        d1 += d2;
        d2 += i128::from(d3);
    }
    (p, d1, d2)
}

fn run_samples(pos: RawPosition, seg: &Segment) -> (Vec<State>, i64) {
    let mut e = Evaluator::new(pos);
    e.load(seg).unwrap();
    let mut states = vec![e.state()];
    let mut steps = 0i64;
    while let Some(s) = e.tick() {
        steps += i64::from(s.steps);
        states.push(e.state());
    }
    (states, steps)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Every intermediate sample equals the closed form at that index.
    #[test]
    fn samples_match_closed_form(pos in -(1i128 << 80)..(1i128 << 80), seg in segment()) {
        prop_assume!(validate(pos, &seg).is_ok());
        let (states, _) = run_samples(pos, &seg);
        prop_assert_eq!(states.len() as u32, seg.duration + 1);
        // States[0] is "loaded" state; compare position and d-terms for all k.
        for (k, st) in states.iter().enumerate() {
            let cf = state_after(pos, &seg, k as u32).unwrap();
            prop_assert_eq!(*st, cf, "k={}", k);
        }
    }

    /// Steps emitted equal the change in floor position; per-sample steps bounded.
    #[test]
    fn steps_account_for_position(pos in -(1i128 << 80)..(1i128 << 80), seg in segment()) {
        prop_assume!(validate(pos, &seg).is_ok());
        let (states, steps) = run_samples(pos, &seg);
        let last = states.last().unwrap();
        prop_assert_eq!(steps, last.whole_steps() - whole_steps(pos));
        let mut e = Evaluator::new(pos);
        e.load(&seg).unwrap();
        while let Some(s) = e.tick() {
            prop_assert!(i64::from(s.steps).abs() <= (D1_LIMIT >> FRAC_BITS) + 1);
        }
    }

    /// A chain of segments is continuous: each starts where the previous ended,
    /// and the chained sample loop equals chaining closed forms.
    #[test]
    fn chain_is_contiguous(segs in proptest::collection::vec(segment(), 1..20)) {
        let mut e = Evaluator::new(0);
        let mut cf_pos: RawPosition = 0;
        let mut total_steps = 0i64;
        for seg in &segs {
            if validate(e.position(), seg).is_err() { continue; }
            let start = e.position();
            prop_assert_eq!(start, cf_pos);
            e.load(seg).unwrap();
            while let Some(s) = e.tick() { total_steps += i64::from(s.steps); }
            cf_pos = end_state(cf_pos, seg).unwrap().position;
            prop_assert_eq!(e.position(), cf_pos);
        }
        prop_assert_eq!(total_steps, e.state().whole_steps());
    }

    /// Same input, same output.
    #[test]
    fn deterministic(pos in any::<i32>(), seg in segment()) {
        let pos = i128::from(pos) << 40;
        prop_assume!(validate(pos, &seg).is_ok());
        prop_assert_eq!(run_samples(pos, &seg), run_samples(pos, &seg));
    }

    /// Inputs that are mostly valid (so the post-condition runs) mixed with
    /// arbitrary hostile ones: never panic; validated ones stay in range.
    #[test]
    fn no_panic_mixed(case in prop_oneof![
        3 => (-(1i128 << 80)..(1i128 << 80), segment(), any::<u32>()).prop_map(|(p, s, k)| (p, s, k)),
        3 => near_limit(),
        1 => (any::<i128>(), (0u32..=(MAX_DURATION + 2), any::<i64>(), any::<i64>(), any::<i64>()), any::<u32>())
            .prop_map(|(p, (duration, d1, d2, d3), k)| (p, Segment { duration, d1, d2, d3 }, k)),
    ]) {
        let (pos, seg, k) = case;
        let _ = state_after(pos, &seg, k);
        if validate(pos, &seg).is_ok() {
            let cf = end_state(pos, &seg).unwrap();
            prop_assert!(cf.position.unsigned_abs() <= POSITION_LIMIT as u128);
            prop_assert!(cf.d1.unsigned_abs() <= D1_LIMIT as u64);
            prop_assert!(state_after(pos, &seg, k.min(seg.duration)).is_ok());
        }
    }

    /// Near-limit d1, d2 and d3 together over long durations: sample loop,
    /// closed form and an independent i128 reference agree bit-exactly.
    #[test]
    fn near_limit_three_way(case in near_limit()) {
        let (pos, seg, k) = case;
        prop_assert!(seg.d1 != 0 && seg.d2 != 0 && seg.d3 != 0, "{:?}", seg);
        // The generator stays below 90% of every limit, so all cases validate.
        prop_assert!(validate(pos, &seg).is_ok(), "{:?}", seg);
        let mut e = Evaluator::new(pos);
        e.load(&seg).unwrap();
        for _ in 0..k { e.tick().unwrap(); }
        let cf = state_after(pos, &seg, k).unwrap();
        let (rp, r1, r2) = reference(pos, &seg, k);
        prop_assert_eq!(e.state(), cf);
        prop_assert_eq!((cf.position, i128::from(cf.d1), i128::from(cf.d2)), (rp, r1, r2));
        let end = end_state(pos, &seg).unwrap();
        prop_assert_eq!(end.position, reference(pos, &seg, seg.duration).0);
    }

    /// Validation is exact-enough: big segments at the edges evaluate identically
    /// in closed form and by sampling (sampled only for moderate durations).
    #[test]
    fn edge_of_range(pos in -(1i128<<84)..(1i128<<84), d1 in -(127 * WIRE_ONE)..(127 * WIRE_ONE), n in 1u32..2000) {
        let seg = Segment { duration: n, d1, d2: 0, d3: 0 };
        prop_assume!(validate(pos, &seg).is_ok());
        let (states, _) = run_samples(pos, &seg);
        prop_assert_eq!(*states.last().unwrap(), end_state(pos, &seg).unwrap());
    }

    /// Order <= 2 segments using the full ±127 µstep/tick range at both ends
    /// (only the exact end-point delta check accepts these): every sample
    /// stays in range and matches the closed form.
    #[test]
    fn linear_delta_full_range(n in 1u32..20_000, v0 in -127.0f64..127.0, v1 in -127.0f64..127.0) {
        let f2 = d2_frac_bits(n);
        let seg = Segment {
            duration: n,
            d1: (v0 * WIRE_ONE as f64) as i64,
            d2: ((v1 - v0) / f64::from(n) * 2f64.powi(f2 as i32)) as i64,
            d3: 0,
        };
        prop_assume!(validate(0, &seg).is_ok());
        let mut e = Evaluator::new(0);
        e.load(&seg).unwrap();
        while e.tick().is_some() {
            prop_assert!(e.state().d1.unsigned_abs() <= D1_LIMIT as u64);
        }
        prop_assert_eq!(e.state(), end_state(0, &seg).unwrap());
    }
}
