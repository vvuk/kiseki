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
//! # Fixed point
//!
//! **Internal** state uses one scale, [`FRAC_BITS`] = 55 fractional bits, for
//! all four terms (a common scale is what keeps the sample loop a plain sum
//! with an exact closed form). `d1`, `d2`, `d3` are `i64` (|d1| <= 127
//! microsteps needs 8 integer bits, leaving 55). Position needs
//! 31 + 55 = 86 bits; the sample loop keeps it split as an `i64` whole-step
//! count plus a 55-bit fraction, so the per-tick update is three 64-bit adds,
//! one 64-bit add of the carry, a shift and a mask (no 128-bit arithmetic).
//! The carry out of the fraction *is* the number of steps to emit. The API
//! exposes position as an `i128` in the same Q.55 scale ([`RawPosition`]).
//!
//! **Wire** terms ([`Segment`]) carry only the fractional bits their
//! duration needs: term `k` has `f_k(n)` fractional bits ([`d1_frac_bits`],
//! [`d2_frac_bits`], [`d3_frac_bits`]), with `b = bitlen(n)`:
//!
//! ```text
//! f1 = clamp(b + 12, 16, 32)   f2 = clamp(2b + 12, 16, 55)   f3 = clamp(3b + 12, 16, 55)
//! ```
//!
//! so each term's rounding moves the position by at most ~2^-13 µstep over
//! the segment until a cap is hit. Short segments thus send few bits (a
//! 40-tick d1 has 18 fractional bits instead of 32). This is purely a wire
//! scaling: [`Segment::internal`] shifts the terms up to the internal scale
//! exactly, and everything after that is the same integer arithmetic on
//! host and device. [`Segment::from_internal`] rounds internal values to the
//! grid.
//!
//! ## Error analysis
//!
//! The evaluator itself is exact integer arithmetic: nothing accumulates per
//! tick. The only error is the host rounding the ideal coefficients to the
//! wire grid (half a quantum per term). After `n` samples the worst-case
//! position error is
//! `n·2^-(f1+1) + C(n,2)·2^-(f2+1) + C(n,3)·2^-(f3+1)` microsteps.
//!
//! Worst case over all durations up to `N` (the error peaks just below each
//! power of two, where the extra bits have not stepped up yet):
//!
//! | durations <= N | old: Q.32 for all terms | v1 (Q.32 d1, scaled d2/d3) | this format |
//! |---------------:|------------------------:|---------------------------:|------------:|
//! | 2^8            | 3.3e-4                  | 3.3e-4                     | 2.0e-4      |
//! | 2^12           | 1.3                     | 0.011                      | 2.0e-4      |
//! | 2^16           | 5 500                   | 0.026                      | 8.3e-4      |
//! | 2^18 (cubic max) | 350 000               | 0.057                      | 0.042       |
//! | 2^24 (order <= 2) | 16 000               | 0.018                      | 0.0039      |
//!
//! The old format was fine only for cubic segments under ~2 900 ticks
//! (0.5 µstep error). Beyond 2^18 ticks a cubic term cannot be made accurate
//! with `i64` terms at all (d3 is capped at the internal scale, 2^-55), so
//! cubic segments are limited to [`MAX_CUBIC_DURATION`]; order <= 2 keeps
//! [`MAX_DURATION`] = 2^24, where d1's 2^-32 cap dominates. Fully 128-bit
//! accumulators were rejected: they would make every per-tick add 128-bit
//! on a Cortex-M0.
//!
//! # Ending at rest
//!
//! The last segment of a stream must end with a next per-tick delta of at
//! most [`END_D1_TOLERANCE`] (2^-12 µstep/tick); [`ends_at_rest`] is the
//! shared check. Exactly zero is often not reachable on the wire grid
//! (`n·d2` need not land on d1's grid). Naive host rounding of all three
//! terms leaves an end-delta residual of at most
//! `2^-(f1+1) + n·2^-(f2+1) + C(n,2)·2^-(f3+1)`, which peaks at 2^-14.75
//! µstep/tick for the shortest segments (the 16-bit floor), so 2^-12 has a
//! 6.7x margin; the `decel_to_rest` host helper, which picks d1 against the
//! rounded d2, leaves at most 2^-17. Physically it is nothing: 2^-12
//! µstep/tick would take 4 096 ticks to move one microstep. At stream end
//! the device drops that residual ([`Evaluator::stop`]); position is
//! untouched, so the host mirror, which only tracks positions, stays
//! bit-exact.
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

/// Fractional bits of every internal fixed-point quantity.
pub const FRAC_BITS: u32 = 55;

/// Smallest number of fractional bits any wire term has.
pub const MIN_WIRE_FRAC_BITS: u32 = 16;

/// One whole microstep in raw internal units.
pub const ONE: i64 = 1 << FRAC_BITS;

/// Internal position: microsteps in Q.55 (`i128`, only used off the
/// per-tick path).
pub type RawPosition = i128;

/// Largest permitted |position| at any sample, raw units (±2^30 microsteps).
pub const POSITION_LIMIT: i128 = 1 << (30 + FRAC_BITS);

/// Largest permitted |d1| at any sample, raw internal units (127 microsteps
/// per motion tick). This also bounds the steps emitted per sample to 128.
pub const D1_LIMIT: i64 = 127 << FRAC_BITS;

/// Largest permitted |d2| at any sample, raw internal units.
pub const D2_LIMIT: i64 = 1 << 62;

/// Largest |next per-tick delta| an end-of-stream segment may leave, raw
/// internal units (2^-12 microstep per motion tick). See "Ending at rest".
pub const END_D1_TOLERANCE: i64 = ONE >> 12;

/// True if `end` (a segment's end state) is close enough to rest to close a
/// stream.
pub const fn ends_at_rest(end: &State) -> bool {
    end.d1.unsigned_abs() <= END_D1_TOLERANCE as u64
}

/// Largest permitted segment duration in motion ticks.
pub const MAX_DURATION: u32 = 1 << 24;

/// Largest permitted duration of a segment with nonzero `d3`.
pub const MAX_CUBIC_DURATION: u32 = 1 << 18;

const FRAC_MASK: i64 = ONE - 1;

const fn bit_len(n: u32) -> u32 {
    u32::BITS.saturating_sub(n.leading_zeros())
}

/// `clamp(k·bitlen(duration) + 12, 16, max)`.
const fn frac_bits(duration: u32, k: u32, max: u32) -> u32 {
    let v = bit_len(duration).saturating_mul(k).saturating_add(12);
    if v < MIN_WIRE_FRAC_BITS {
        MIN_WIRE_FRAC_BITS
    } else if v > max {
        max
    } else {
        v
    }
}

/// Wire fractional bits of `d1`: `clamp(bitlen(duration) + 12, 16, 32)`.
pub const fn d1_frac_bits(duration: u32) -> u32 {
    frac_bits(duration, 1, 32)
}

/// Wire fractional bits of `d2`: `clamp(2·bitlen(duration) + 12, 16, 55)`.
pub const fn d2_frac_bits(duration: u32) -> u32 {
    frac_bits(duration, 2, FRAC_BITS)
}

/// Wire fractional bits of `d3`: `clamp(3·bitlen(duration) + 12, 16, 55)`.
pub const fn d3_frac_bits(duration: u32) -> u32 {
    frac_bits(duration, 3, FRAC_BITS)
}

/// One trajectory segment in forward-difference form, as on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Segment {
    /// Number of samples (motion ticks) in the segment. Must be >= 1.
    pub duration: u32,
    /// First forward difference (applied at the first sample),
    /// Q.[`d1_frac_bits`]`(duration)`.
    pub d1: i64,
    /// Second forward difference, Q.[`d2_frac_bits`]`(duration)`.
    pub d2: i64,
    /// Third forward difference (constant), Q.[`d3_frac_bits`]`(duration)`.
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

    /// The difference terms at the internal Q.55 scale.
    pub fn internal(&self) -> Result<(i64, i64, i64), EvalError> {
        let up = |v: i64, frac: u32| {
            let s = FRAC_BITS.saturating_sub(frac);
            v.checked_mul(1i64 << s).ok_or(EvalError::TermRange)
        };
        Ok((
            up(self.d1, d1_frac_bits(self.duration))?,
            up(self.d2, d2_frac_bits(self.duration))?,
            up(self.d3, d3_frac_bits(self.duration))?,
        ))
    }

    /// Round internal Q.55 terms to the wire grid for `duration`
    /// (round half up). The inverse of [`Segment::internal`] for values on
    /// the grid.
    pub const fn from_internal(duration: u32, d1: i64, d2: i64, d3: i64) -> Self {
        const fn down(v: i64, frac: u32) -> i64 {
            let s = FRAC_BITS.saturating_sub(frac);
            if s == 0 {
                v
            } else {
                v.saturating_add(1i64 << s.saturating_sub(1)) >> s
            }
        }
        Self {
            duration,
            d1: down(d1, d1_frac_bits(duration)),
            d2: down(d2, d2_frac_bits(duration)),
            d3: down(d3, d3_frac_bits(duration)),
        }
    }
}

/// Full evaluator state after some number of samples (internal scale).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct State {
    /// Position, Q.55 microsteps.
    pub position: RawPosition,
    /// Next first difference ("velocity" per tick), Q.55.
    pub d1: i64,
    /// Next second difference, Q.55.
    pub d2: i64,
    /// Third difference, Q.55.
    pub d3: i64,
}

impl State {
    /// A state at rest at `position`.
    pub const fn at_rest(position: RawPosition) -> Self {
        Self {
            position,
            d1: 0,
            d2: 0,
            d3: 0,
        }
    }

    /// Whole microsteps (floor) of the position.
    pub const fn whole_steps(&self) -> i64 {
        whole_steps(self.position)
    }
}

/// Whole microsteps (floor) of a Q.55 position.
pub const fn whole_steps(position: RawPosition) -> i64 {
    (position >> FRAC_BITS) as i64
}

/// Reasons a segment is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// Duration was zero, above [`MAX_DURATION`], or above
    /// [`MAX_CUBIC_DURATION`] for a cubic segment.
    BadDuration,
    /// A wire term does not fit the internal scale.
    TermRange,
    /// RawPosition could leave [`POSITION_LIMIT`] within the segment.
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
/// ranges at every sample. Uses conservative triangle-inequality bounds,
/// except for the per-tick delta of segments without d3, which is checked
/// exactly at both ends (it is linear in between).
/// Returns the internal-scale terms.
pub fn validate(position: RawPosition, seg: &Segment) -> Result<(i64, i64, i64), EvalError> {
    if seg.duration == 0
        || seg.duration > MAX_DURATION
        || (seg.d3 != 0 && seg.duration > MAX_CUBIC_DURATION)
    {
        return Err(EvalError::BadDuration);
    }
    let (i1, i2, i3) = seg.internal()?;
    let n = seg.duration as u128;
    let (d1, d2, d3) = (abs_u(i1), abs_u(i2), abs_u(i3));
    // Saturating keeps it obviously panic-free; a saturated bound is simply
    // rejected.
    let pos_bound = position
        .unsigned_abs()
        .saturating_add(n.saturating_mul(d1))
        .saturating_add(c2(n).saturating_mul(d2))
        .saturating_add(c3(n).saturating_mul(d3));
    if pos_bound > POSITION_LIMIT as u128 {
        return Err(EvalError::PositionRange);
    }
    // For d3 == 0 the per-tick delta is linear in k, so its extremes are
    // the end points k = 0 and k = n: check those exactly (a decelerating
    // segment would otherwise be limited to half of D1_LIMIT). Cubic
    // segments keep the triangle bound.
    let d1_bound = if i3 == 0 {
        let last = i128::from(i1).saturating_add(i128::from(i2).saturating_mul(n as i128));
        d1.max(last.unsigned_abs())
    } else {
        d1.saturating_add(n.saturating_mul(d2))
            .saturating_add(c2(n).saturating_mul(d3))
    };
    if d1_bound > D1_LIMIT as u128 {
        return Err(EvalError::VelocityRange);
    }
    let d2_bound = d2.saturating_add(n.saturating_mul(d3));
    if d2_bound > D2_LIMIT as u128 {
        return Err(EvalError::AccelRange);
    }
    Ok((i1, i2, i3))
}

/// A segment [`validate`]d for one start position, in the form the sample
/// loop loads: the internal-scale terms [`validate`] returned and the
/// duration. Built once (off the per-tick path) by [`prepare`]; loading it
/// with [`Evaluator::load_prepared`] is a copy, and the evaluator then
/// computes exactly what [`Evaluator::load`] of the segment would have
/// (the same terms, the same sample loop).
///
/// Valid only for the position it was prepared at: loaded anywhere else
/// the documented ranges may not hold (the sample loop still never
/// panics; it wraps).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Prepared {
    /// Internal Q.55 terms.
    pub d1: i64,
    /// Internal Q.55 second difference.
    pub d2: i64,
    /// Internal Q.55 third difference.
    pub d3: i64,
    /// Samples (>= 1 when prepared by [`prepare`]).
    pub duration: u32,
}

/// [`validate`] `seg` for a start at `position`, keeping the result for
/// [`Evaluator::load_prepared`] and [`prepared_end_state`].
pub fn prepare(position: RawPosition, seg: &Segment) -> Result<Prepared, EvalError> {
    let (d1, d2, d3) = validate(position, seg)?;
    Ok(Prepared {
        d1,
        d2,
        d3,
        duration: seg.duration,
    })
}

/// Closed-form state after `k` samples of `seg` starting at `position`
/// (`0 <= k <= duration`). Bit-identical to running [`Evaluator::tick`] `k`
/// times, provided [`validate`] accepted the segment.
pub fn state_after(position: RawPosition, seg: &Segment, k: u32) -> Result<State, EvalError> {
    prepared_state_after(position, &prepare(position, seg)?, k)
}

/// [`end_state`] of a segment already [`prepare`]d at `position` (no second
/// validation; the same result).
pub fn prepared_end_state(position: RawPosition, prep: &Prepared) -> Result<State, EvalError> {
    prepared_state_after(position, prep, prep.duration)
}

/// [`state_after`] for a segment already [`prepare`]d at `position`.
pub fn prepared_state_after(
    position: RawPosition,
    prep: &Prepared,
    k: u32,
) -> Result<State, EvalError> {
    let (d1, d2, d3) = (prep.d1, prep.d2, prep.d3);
    if k > prep.duration {
        return Err(EvalError::OutOfSegment);
    }
    let ku = u128::from(k);
    // k <= 2^24, so binomials fit i128 exactly.
    let (k, c2k, c3k) = (i128::from(k), c2(ku) as i128, c3(ku) as i128);
    let (p, d1, d2, d3) = (position, i128::from(d1), i128::from(d2), i128::from(d3));
    // validate() guarantees every term and sum fits (position within
    // POSITION_LIMIT, d-terms in i64); checked ops make that explicit and
    // panic-free (an overflow would be a validate() bug).
    let mac = |acc: i128, a: i128, b: i128| a.checked_mul(b).and_then(|x| acc.checked_add(x));
    let pos = mac(p, k, d1)
        .and_then(|v| mac(v, c2k, d2))
        .and_then(|v| mac(v, c3k, d3))
        .filter(|v| v.unsigned_abs() <= POSITION_LIMIT as u128)
        .ok_or(EvalError::PositionRange)?;
    let nd1 = mac(d1, k, d2).and_then(|v| mac(v, c2k, d3));
    let nd2 = mac(d2, k, d3);
    let fit = |v: Option<i128>, e| v.and_then(|x| i64::try_from(x).ok()).ok_or(e);
    Ok(State {
        position: pos,
        d1: fit(nd1, EvalError::VelocityRange)?,
        d2: fit(nd2, EvalError::AccelRange)?,
        d3: fit(Some(d3), EvalError::TermRange)?,
    })
}

/// Closed-form end-of-segment state.
pub fn end_state(position: RawPosition, seg: &Segment) -> Result<State, EvalError> {
    state_after(position, seg, seg.duration)
}

/// Result of one evaluated sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Signed number of whole microsteps crossed in this sample (the step
    /// pulses to emit; sign = direction). |steps| <= 128 within ranges.
    pub steps: i32,
    /// True when this sample completed the current segment.
    pub segment_done: bool,
}

/// Sample-by-sample forward-difference evaluator (the device-side engine).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Evaluator {
    whole: i64,
    /// Fraction of a microstep, always in `0..ONE`.
    frac: i64,
    d1: i64,
    d2: i64,
    d3: i64,
    remaining: u32,
}

impl Evaluator {
    /// New idle evaluator at `position` (must be within [`POSITION_LIMIT`]
    /// for later segments to validate).
    pub const fn new(position: RawPosition) -> Self {
        Self {
            whole: whole_steps(position),
            frac: (position as i64) & FRAC_MASK,
            d1: 0,
            d2: 0,
            d3: 0,
            remaining: 0,
        }
    }

    /// Current state.
    pub fn state(&self) -> State {
        State {
            position: self.position(),
            d1: self.d1,
            d2: self.d2,
            d3: self.d3,
        }
    }

    /// A 32-bit check word of [`Evaluator::position`]: the low word of the
    /// fraction XOR the low word of the whole microsteps, i.e.
    /// `(p as u32) ^ ((p >> FRAC_BITS) as u32)` of the raw position `p`,
    /// without building the 128-bit value.
    #[inline]
    pub fn position_check(&self) -> u32 {
        (self.frac as u32) ^ (self.whole as u32)
    }

    /// Current position, Q.55 microsteps.
    pub fn position(&self) -> RawPosition {
        // frac is in 0..2^55, so OR-ing it into the shifted whole part is
        // exact addition.
        i128::from(self.whole).wrapping_shl(FRAC_BITS) | i128::from(self.frac)
    }

    /// Whole microsteps (floor) of the current position.
    pub const fn whole_steps(&self) -> i64 {
        self.whole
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
        self.d1 != 0
    }

    /// Start a new segment from the current position.
    pub fn load(&mut self, seg: &Segment) -> Result<(), EvalError> {
        if self.remaining != 0 {
            return Err(EvalError::Busy);
        }
        let prep = prepare(self.position(), seg)?;
        self.load_prepared(&prep)
    }

    /// Start a segment [`prepare`]d at the current position: a copy, no
    /// validation (the per-tick path's segment start). The caller
    /// guarantees the position is the one it was prepared at; `Busy` as
    /// [`Evaluator::load`].
    #[inline(always)]
    pub fn load_prepared(&mut self, prep: &Prepared) -> Result<(), EvalError> {
        if self.remaining != 0 {
            return Err(EvalError::Busy);
        }
        self.d1 = prep.d1;
        self.d2 = prep.d2;
        self.d3 = prep.d3;
        self.remaining = prep.duration;
        Ok(())
    }

    /// Evaluate one sample. Returns `None` when idle.
    #[inline]
    pub fn tick(&mut self) -> Option<Sample> {
        if self.remaining == 0 {
            return None;
        }
        let steps = self.advance();
        Some(Sample {
            steps,
            segment_done: self.remaining == 0,
        })
    }

    /// One sample of a segment in progress (`remaining() != 0`; the caller
    /// checks): the forward-difference step, returning the signed step
    /// count. [`Evaluator::tick`] is this plus the idle check. Inline, no
    /// wide-arithmetic helper calls: 64-bit adds, an arithmetic shift of
    /// the high word and a mask. On an idle evaluator it is a no-op
    /// returning 0.
    #[inline(always)]
    pub fn advance(&mut self) -> i32 {
        if self.remaining == 0 {
            return 0;
        }
        // frac < 2^55 and |d1| <= 2^62 within ranges: no i64 overflow.
        let t = self.frac.wrapping_add(self.d1);
        let carry = t >> FRAC_BITS;
        // Same value as an unconditional add; most samples carry nothing
        // (no step), and then `whole` is neither loaded nor stored.
        if carry != 0 {
            self.whole = self.whole.wrapping_add(carry);
        }
        self.frac = t & FRAC_MASK;
        self.d1 = self.d1.wrapping_add(self.d2);
        self.d2 = self.d2.wrapping_add(self.d3);
        self.remaining = self.remaining.wrapping_sub(1);
        // |carry| <= 128 within documented ranges.
        carry as i32
    }

    /// The Q.55 fraction and first difference the last
    /// [`Evaluator::advance`] started from (its sample's chord), rebuilt
    /// from the current terms (no stored copy; exact by wrapping
    /// arithmetic). Only meaningful right after an `advance` that
    /// evaluated a sample (not after [`Evaluator::stop`]). Used by timed
    /// step output to place the sample's steps inside its tick; changes
    /// nothing about the evaluation.
    #[inline(always)]
    pub fn chord_before_last(&self) -> (i64, i64) {
        let d2 = self.d2.wrapping_sub(self.d3);
        let d1 = self.d1.wrapping_sub(d2);
        (self.frac.wrapping_sub(d1) & FRAC_MASK, d1)
    }

    /// The full state the last [`Evaluator::advance`] started from (as
    /// [`Evaluator::chord_before_last`]; same conditions).
    pub fn state_before_last(&self) -> State {
        let d2 = self.d2.wrapping_sub(self.d3);
        let d1 = self.d1.wrapping_sub(d2);
        State {
            position: self.position().wrapping_sub(i128::from(d1)),
            d1,
            d2,
            d3: self.d3,
        }
    }

    /// Abandon the current segment, keeping position, and zero the motion
    /// terms (used by halt).
    pub fn stop(&mut self) {
        self.remaining = 0;
        self.d1 = 0;
        self.d2 = 0;
        self.d3 = 0;
    }
}

#[cfg(test)]
mod reference;

#[cfg(test)]
mod tests {
    use super::*;

    const P1: i128 = ONE as i128;

    /// One microstep/tick in wire d1 units for `n` ticks.
    fn w1(n: u32) -> i64 {
        1 << d1_frac_bits(n)
    }

    #[test]
    fn from_internal_roundtrips_on_grid() {
        for n in [1, 40, 1000, 1 << 20] {
            let s = Segment::from_internal(n, ONE / 4, -(ONE >> 10), ONE >> 14);
            let (a, b, c) = s.internal().unwrap();
            assert_eq!(Segment::from_internal(n, a, b, c), s);
            assert!((a - ONE / 4).unsigned_abs() <= 1 << (FRAC_BITS - d1_frac_bits(n)));
        }
    }

    fn run(pos: RawPosition, seg: &Segment) -> (State, i64) {
        let mut e = Evaluator::new(pos);
        e.load(seg).unwrap();
        let mut steps = 0i64;
        while let Some(s) = e.tick() {
            steps += s.steps as i64;
        }
        (e.state(), steps)
    }

    #[test]
    fn frac_bits_schedule() {
        // 40 ticks: bitlen 6.
        assert_eq!(
            (d1_frac_bits(40), d2_frac_bits(40), d3_frac_bits(40)),
            (18, 24, 30)
        );
        assert_eq!(
            (d1_frac_bits(1), d2_frac_bits(1), d3_frac_bits(1)),
            (16, 16, 16)
        );
        assert_eq!(d1_frac_bits(1 << 19), 32);
        assert_eq!(d3_frac_bits(1 << 14), 55);
        assert_eq!(d2_frac_bits(MAX_DURATION), 55);
    }

    #[test]
    fn constant_velocity() {
        let seg = Segment {
            duration: 1000,
            d1: w1(1000) / 4,
            d2: 0,
            d3: 0,
        };
        let (st, steps) = run(0, &seg);
        assert_eq!(st.position, 250 * P1);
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
            d1: -(w1(777) / 3),
            d2: 12345,
            d3: -7,
        };
        let (st, steps) = run(-5 * P1, &seg);
        assert_eq!(st, end_state(-5 * P1, &seg).unwrap());
        assert_eq!(steps, st.whole_steps() - (-5));
    }

    #[test]
    fn long_cubic_uses_fine_grid() {
        // 100k-tick cubic: d3 at the full internal scale on the wire.
        let n = 100_000u32;
        assert_eq!(d3_frac_bits(n), 55);
        let seg = Segment {
            duration: n,
            d1: 0,
            d2: 0,
            d3: 1 << 10,
        };
        let (st, steps) = run(0, &seg);
        assert_eq!(st, end_state(0, &seg).unwrap());
        assert_eq!(steps, st.whole_steps());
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
        let long_cubic = Segment {
            duration: MAX_CUBIC_DURATION + 1,
            d3: 1,
            ..Default::default()
        };
        assert_eq!(validate(0, &long_cubic), Err(EvalError::BadDuration));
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
            d1: 127 * w1(10),
            d2: 1,
            d3: 0,
        };
        assert_eq!(validate(0, &seg), Err(EvalError::VelocityRange));
        let seg = Segment {
            duration: 10,
            d1: i64::MAX,
            d2: 0,
            d3: 0,
        };
        assert_eq!(validate(0, &seg), Err(EvalError::TermRange));
    }

    #[test]
    fn linear_delta_bound_is_exact() {
        // Decelerating from 127 to 0 µstep/tick: the triangle bound would
        // say 254; the exact end-point check accepts it.
        let n = 1000u32;
        let seg = Segment {
            duration: n,
            d1: 127 * w1(n),
            d2: -(127 << d2_frac_bits(n)) / i64::from(n),
            d3: 0,
        };
        let end = end_state(0, &seg).unwrap();
        assert!(end.d1.unsigned_abs() < (1 << 33));
        let (st, _) = run(0, &seg);
        assert_eq!(st, end);
        // Overshooting past -127 at the end is still rejected.
        let seg = Segment {
            d2: -(255 << d2_frac_bits(n)) / i64::from(n),
            ..seg
        };
        assert_eq!(validate(0, &seg), Err(EvalError::VelocityRange));
    }

    #[test]
    fn position_limit_enforced() {
        let seg = Segment {
            duration: MAX_DURATION,
            d1: 127 * w1(MAX_DURATION),
            d2: 0,
            d3: 0,
        };
        // 2^24 * 127 > 2^30 microsteps
        assert_eq!(validate(0, &seg), Err(EvalError::PositionRange));
    }

    #[test]
    fn extreme_terms_do_not_panic() {
        for &v in &[i64::MIN, i64::MAX, -1, 1, 0] {
            for &n in &[1, 5, MAX_CUBIC_DURATION, MAX_DURATION] {
                let seg = Segment {
                    duration: n,
                    d1: v,
                    d2: v,
                    d3: v,
                };
                let _ = validate(i128::from(v), &seg);
                let _ = state_after(i128::from(v) << 64, &seg, 5);
                let mut e = Evaluator::new(i128::MIN);
                let _ = e.load(&seg);
                let _ = e.tick();
            }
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
    fn negative_position_split_roundtrips() {
        for p in [
            -1i128,
            -P1,
            -P1 - 1,
            -(3 * P1) / 2,
            12345,
            POSITION_LIMIT,
            -POSITION_LIMIT,
        ] {
            let e = Evaluator::new(p);
            assert_eq!(e.position(), p);
            assert_eq!(e.whole_steps(), whole_steps(p));
        }
    }

    /// Small deterministic generator (no dependency).
    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn prepared_path_matches_canonical() {
        // load_prepared + advance against load + tick, and the prepared
        // closed form against end_state, over random and edge segments.
        let mut r = 0x9e37_79b9_7f4a_7c15u64;
        let edges = [0i64, 1, -1, i64::MAX, i64::MIN, 1 << 40, -(1 << 40)];
        let mut accepted = 0u32;
        for case in 0..4000u32 {
            let pick = |r: &mut u64, bits: u32| {
                let v = rng(r);
                if v.is_multiple_of(8) {
                    edges[(v >> 8) as usize % edges.len()]
                } else {
                    (rng(r) as i64) >> (64 - bits)
                }
            };
            let duration = match case % 4 {
                0 => (rng(&mut r) % 64) as u32 + 1,
                1 => (rng(&mut r) % 5000) as u32 + 1,
                2 => 1,
                _ => (rng(&mut r) % 70_000) as u32,
            };
            let seg = Segment {
                duration,
                d1: pick(&mut r, 30),
                d2: pick(&mut r, 24),
                d3: if case % 3 == 0 { pick(&mut r, 18) } else { 0 },
            };
            let pos = (i128::from(pick(&mut r, 40)) << 20) | i128::from(rng(&mut r) as u16);
            let mut a = Evaluator::new(pos);
            let mut b = Evaluator::new(pos);
            let la = a.load(&seg);
            let prep = prepare(pos, &seg);
            assert_eq!(la.map(|_| ()), prep.map(|_| ()));
            let Ok(prep) = prep else { continue };
            accepted += 1;
            assert_eq!(validate(pos, &seg), Ok((prep.d1, prep.d2, prep.d3)));
            b.load_prepared(&prep).unwrap();
            assert_eq!(a, b);
            if duration > 6000 {
                assert_eq!(prepared_end_state(pos, &prep), end_state(pos, &seg));
                continue;
            }
            while let Some(s) = a.tick() {
                let steps = b.advance();
                assert_eq!(s.steps, steps);
                assert_eq!(s.segment_done, b.is_idle());
                assert_eq!(a, b);
            }
            assert!(b.is_idle());
            assert_eq!(b.advance(), 0);
            assert_eq!(Ok(b.state()), prepared_end_state(pos, &prep));
            assert_eq!(prepared_end_state(pos, &prep), end_state(pos, &seg));
        }
        // Most cases must reach the sample loop for the test to mean much.
        assert!(accepted > 1500, "only {accepted} segments accepted");
    }

    #[test]
    fn stop_keeps_position() {
        let mut e = Evaluator::new(0);
        e.load(&Segment {
            duration: 10,
            d1: w1(10),
            d2: 0,
            d3: 0,
        })
        .unwrap();
        e.tick();
        e.tick();
        e.stop();
        assert_eq!(e.position(), 2 * P1);
        assert!(e.is_idle());
        assert!(!e.is_moving());
    }
}
