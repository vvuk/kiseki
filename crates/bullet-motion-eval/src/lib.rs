// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Canonical integer evaluator for per-motor trajectory segments.
//!
//! This crate is the *single* definition of how a segment turns into motor
//! position. The device runs it sample by sample; the host runs exactly the
//! same integer arithmetic (or the bit-identical closed form) so that it knows
//! the device position bit-exactly without ever asking.
//!
//! # Model
//!
//! A segment is a polynomial of order at most 3, sampled once per *motion
//! tick*, and represented by its forward differences. At every sample:
//!
//! ```text
//! position += d1;  d1 += d2;  d2 += d3;
//! ```
//!
//! Only additions are needed, so a Cortex-M0 without FPU or fast multiply can
//! run it at a fixed rate. Position is carried over from the previous segment
//! (continuous by construction) and is never sent on the wire; each segment
//! supplies fresh `d1`, `d2`, `d3`.
//!
//! # Fixed point (PROVISIONAL)
//!
//! All four quantities are `i64` in Q32.32 microsteps: `position` in
//! microsteps, `d1` in microsteps/tick, `d2` in microsteps/tick², `d3` in
//! microsteps/tick³ (as forward differences, not derivatives). The integer
//! microstep position is `position >> 32` (floor).
//!
//! # Documented ranges
//!
//! [`Evaluator::load`] / [`validate`] reject any segment for which a
//! conservative bound on the intermediate values could exceed
//! [`POSITION_LIMIT`] (position) or [`D1_LIMIT`] (per-tick delta). Within
//! those ranges no intermediate value can overflow, and the sample loop and
//! the closed form agree exactly. The sample loop uses wrapping arithmetic
//! anyway, so it can never panic.
#![no_std]
#![forbid(unsafe_code)]
#![warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects
    )
)]

/// Number of fractional bits in every fixed-point quantity (PROVISIONAL).
pub const FRAC_BITS: u32 = 32;

/// One whole microstep in raw fixed-point units.
pub const ONE: i64 = 1 << FRAC_BITS;

/// Largest permitted |position| at any sample, raw units (±2^30 microsteps).
/// PROVISIONAL.
pub const POSITION_LIMIT: i64 = 1 << 62;

/// Largest permitted |d1| at any sample, raw units (127 microsteps per
/// motion tick). This also bounds the steps emitted per sample to |127|.
/// PROVISIONAL.
pub const D1_LIMIT: i64 = 127 << FRAC_BITS;

/// Largest permitted |d2| at any sample, raw units. PROVISIONAL.
pub const D2_LIMIT: i64 = 1 << 62;

/// Largest permitted segment duration in motion ticks. PROVISIONAL.
pub const MAX_DURATION: u32 = 1 << 24;

/// One trajectory segment in forward-difference form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Segment {
    /// Number of samples (motion ticks) in the segment. Must be >= 1.
    pub duration: u32,
    /// First forward difference (applied at the first sample).
    pub d1: i64,
    /// Second forward difference.
    pub d2: i64,
    /// Third forward difference (constant over the segment).
    pub d3: i64,
}

impl Segment {
    /// Polynomial order of the segment: highest nonzero difference term.
    pub const fn order(&self) -> u8 {
        if self.d3 != 0 {
            3
        } else if self.d2 != 0 {
            2
        } else if self.d1 != 0 {
            1
        } else {
            0
        }
    }
}

/// Full evaluator state after some number of samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct State {
    /// Position, Q32.32 microsteps.
    pub position: i64,
    /// Next first difference ("velocity" per tick).
    pub d1: i64,
    /// Next second difference.
    pub d2: i64,
    /// Third difference.
    pub d3: i64,
}

impl State {
    /// A state at rest at `position`.
    pub const fn at_rest(position: i64) -> Self {
        Self {
            position,
            d1: 0,
            d2: 0,
            d3: 0,
        }
    }

    /// Whole microsteps (floor) of the position.
    pub const fn whole_steps(&self) -> i64 {
        self.position >> FRAC_BITS
    }
}

/// Reasons a segment is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// Duration was zero or above [`MAX_DURATION`].
    BadDuration,
    /// Position could leave [`POSITION_LIMIT`] within the segment.
    PositionRange,
    /// The per-tick delta could leave [`D1_LIMIT`] within the segment.
    VelocityRange,
    /// The second difference could leave [`D2_LIMIT`] within the segment.
    AccelRange,
    /// A segment is still in progress.
    Busy,
    /// Requested sample index is beyond the segment.
    OutOfSegment,
}

/// n choose 2 for n up to 2^32, exact in u128.
const fn c2(n: u128) -> u128 {
    n.saturating_mul(n.saturating_sub(1)) / 2
}

/// n choose 3 for n up to 2^32, exact in u128.
const fn c3(n: u128) -> u128 {
    n.saturating_mul(n.saturating_sub(1))
        .saturating_mul(n.saturating_sub(2))
        / 6
}

const fn abs_u(v: i64) -> u128 {
    v.unsigned_abs() as u128
}

/// Check that `seg`, started from `position`, stays inside the documented
/// ranges at every sample. Uses a conservative triangle-inequality bound.
pub fn validate(position: i64, seg: &Segment) -> Result<(), EvalError> {
    if seg.duration == 0 || seg.duration > MAX_DURATION {
        return Err(EvalError::BadDuration);
    }
    let n = seg.duration as u128;
    let d1 = abs_u(seg.d1);
    let d2 = abs_u(seg.d2);
    let d3 = abs_u(seg.d3);
    // All products below are < 2^24*3 * 2^64 < 2^128, so plain u128 ops
    // cannot overflow; saturating keeps it obviously panic-free.
    let pos_bound = abs_u(position)
        .saturating_add(n.saturating_mul(d1))
        .saturating_add(c2(n).saturating_mul(d2))
        .saturating_add(c3(n).saturating_mul(d3));
    if pos_bound > POSITION_LIMIT as u128 {
        return Err(EvalError::PositionRange);
    }
    let d1_bound = d1
        .saturating_add(n.saturating_mul(d2))
        .saturating_add(c2(n).saturating_mul(d3));
    if d1_bound > D1_LIMIT as u128 {
        return Err(EvalError::VelocityRange);
    }
    let d2_bound = d2.saturating_add(n.saturating_mul(d3));
    if d2_bound > D2_LIMIT as u128 {
        return Err(EvalError::AccelRange);
    }
    Ok(())
}

/// Closed-form state after `k` samples of `seg` starting at `position`
/// (`0 <= k <= duration`). Bit-identical to running [`Evaluator::tick`] `k`
/// times, provided [`validate`] accepted the segment.
pub fn state_after(position: i64, seg: &Segment, k: u32) -> Result<State, EvalError> {
    validate(position, seg)?;
    if k > seg.duration {
        return Err(EvalError::OutOfSegment);
    }
    let ku = u128::from(k);
    // k <= 2^24, so binomials fit i128 exactly.
    let (k, c2k, c3k) = (i128::from(k), c2(ku) as i128, c3(ku) as i128);
    let (p, d1, d2, d3) = (
        i128::from(position),
        i128::from(seg.d1),
        i128::from(seg.d2),
        i128::from(seg.d3),
    );
    // validate() guarantees every term and sum fits in i64; checked ops make
    // that explicit and panic-free (an overflow would be a validate() bug).
    let mac = |acc: i128, a: i128, b: i128| a.checked_mul(b).and_then(|x| acc.checked_add(x));
    let pos = mac(p, k, d1)
        .and_then(|v| mac(v, c2k, d2))
        .and_then(|v| mac(v, c3k, d3));
    let nd1 = mac(d1, k, d2).and_then(|v| mac(v, c2k, d3));
    let nd2 = mac(d2, k, d3);
    let fit = |v: Option<i128>, e| v.and_then(|x| i64::try_from(x).ok()).ok_or(e);
    Ok(State {
        position: fit(pos, EvalError::PositionRange)?,
        d1: fit(nd1, EvalError::VelocityRange)?,
        d2: fit(nd2, EvalError::AccelRange)?,
        d3: seg.d3,
    })
}

/// Closed-form end-of-segment state.
pub fn end_state(position: i64, seg: &Segment) -> Result<State, EvalError> {
    state_after(position, seg, seg.duration)
}

/// Result of one evaluated sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Signed number of whole microsteps crossed in this sample (the step
    /// pulses to emit; sign = direction). Bounded by [`D1_LIMIT`].
    pub steps: i32,
    /// True when this sample completed the current segment.
    pub segment_done: bool,
}

/// Sample-by-sample forward-difference evaluator (the device-side engine).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Evaluator {
    state: State,
    remaining: u32,
}

impl Evaluator {
    /// New idle evaluator at `position`.
    pub const fn new(position: i64) -> Self {
        Self {
            state: State::at_rest(position),
            remaining: 0,
        }
    }

    /// Current state.
    pub const fn state(&self) -> State {
        self.state
    }

    /// Current position, Q32.32 microsteps.
    pub const fn position(&self) -> i64 {
        self.state.position
    }

    /// Samples left in the current segment (0 = idle / segment finished).
    pub const fn remaining(&self) -> u32 {
        self.remaining
    }

    /// True if the evaluator has no segment in progress.
    pub const fn is_idle(&self) -> bool {
        self.remaining == 0
    }

    /// True if the motor would still be moving after the current state
    /// (nonzero next per-tick delta).
    pub const fn is_moving(&self) -> bool {
        self.state.d1 != 0
    }

    /// Start a new segment from the current position.
    pub fn load(&mut self, seg: &Segment) -> Result<(), EvalError> {
        if self.remaining != 0 {
            return Err(EvalError::Busy);
        }
        validate(self.state.position, seg)?;
        self.state.d1 = seg.d1;
        self.state.d2 = seg.d2;
        self.state.d3 = seg.d3;
        self.remaining = seg.duration;
        Ok(())
    }

    /// Evaluate one sample. Returns `None` when idle.
    pub fn tick(&mut self) -> Option<Sample> {
        if self.remaining == 0 {
            return None;
        }
        let before = self.state.position >> FRAC_BITS;
        let s = &mut self.state;
        s.position = s.position.wrapping_add(s.d1);
        s.d1 = s.d1.wrapping_add(s.d2);
        s.d2 = s.d2.wrapping_add(s.d3);
        let after = s.position >> FRAC_BITS;
        self.remaining = self.remaining.saturating_sub(1);
        // |after - before| <= D1_LIMIT/ONE + 1 within documented ranges.
        let steps = after.wrapping_sub(before) as i32;
        Some(Sample {
            steps,
            segment_done: self.remaining == 0,
        })
    }

    /// Abandon the current segment, keeping position, and zero the motion
    /// terms (used by halt).
    pub fn stop(&mut self) {
        self.remaining = 0;
        self.state = State::at_rest(self.state.position);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pos: i64, seg: &Segment) -> (State, i64) {
        let mut e = Evaluator::new(pos);
        e.load(seg).unwrap();
        let mut steps = 0i64;
        while let Some(s) = e.tick() {
            steps += s.steps as i64;
        }
        (e.state(), steps)
    }

    #[test]
    fn constant_velocity() {
        let seg = Segment {
            duration: 1000,
            d1: ONE / 4,
            d2: 0,
            d3: 0,
        };
        let (st, steps) = run(0, &seg);
        assert_eq!(st.position, 250 * ONE);
        assert_eq!(steps, 250);
        assert_eq!(st.d1, ONE / 4);
    }

    #[test]
    fn quadratic_matches_closed_form() {
        let seg = Segment {
            duration: 500,
            d1: 3,
            d2: 1 << 20,
            d3: 0,
        };
        let (st, _) = run(17, &seg);
        assert_eq!(st, end_state(17, &seg).unwrap());
    }

    #[test]
    fn cubic_matches_closed_form_negative() {
        let seg = Segment {
            duration: 777,
            d1: -(ONE / 3),
            d2: 12345,
            d3: -7,
        };
        let (st, steps) = run(-5 * ONE, &seg);
        assert_eq!(st, end_state(-5 * ONE, &seg).unwrap());
        assert_eq!(steps, st.whole_steps() - (-5));
    }

    #[test]
    fn zero_duration_rejected() {
        let mut e = Evaluator::new(0);
        assert_eq!(
            e.load(&Segment {
                duration: 0,
                ..Default::default()
            }),
            Err(EvalError::BadDuration)
        );
    }

    #[test]
    fn busy_rejected() {
        let mut e = Evaluator::new(0);
        let seg = Segment {
            duration: 2,
            ..Default::default()
        };
        e.load(&seg).unwrap();
        assert_eq!(e.load(&seg), Err(EvalError::Busy));
    }

    #[test]
    fn velocity_limit_enforced() {
        let seg = Segment {
            duration: 10,
            d1: D1_LIMIT,
            d2: 1,
            d3: 0,
        };
        assert_eq!(validate(0, &seg), Err(EvalError::VelocityRange));
    }

    #[test]
    fn position_limit_enforced() {
        let seg = Segment {
            duration: MAX_DURATION,
            d1: D1_LIMIT,
            d2: 0,
            d3: 0,
        };
        // 2^24 * 127 * 2^32 > 2^62
        assert_eq!(validate(0, &seg), Err(EvalError::PositionRange));
    }

    #[test]
    fn extreme_terms_do_not_panic() {
        for &v in &[i64::MIN, i64::MAX, -1, 1, 0] {
            let seg = Segment {
                duration: MAX_DURATION,
                d1: v,
                d2: v,
                d3: v,
            };
            let _ = validate(v, &seg);
            let _ = state_after(v, &seg, 5);
        }
    }

    #[test]
    fn order() {
        assert_eq!(Segment::default().order(), 0);
        assert_eq!(
            Segment {
                d2: 1,
                ..Default::default()
            }
            .order(),
            2
        );
    }

    #[test]
    fn stop_keeps_position() {
        let mut e = Evaluator::new(0);
        e.load(&Segment {
            duration: 10,
            d1: ONE,
            d2: 0,
            d3: 0,
        })
        .unwrap();
        e.tick();
        e.tick();
        e.stop();
        assert_eq!(e.position(), 2 * ONE);
        assert!(e.is_idle());
        assert!(!e.is_moving());
    }
}
