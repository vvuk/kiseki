// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Frozen copy of the canonical evaluator as it was before segments were
//! prepared at enqueue (`validate`, `state_after`, `end_state` and
//! `Evaluator::load`/`tick` from `main` at the time of ksk-t9n3, item
//! definitions verbatim). Test-only: the equivalence tests compare the
//! current `prepare`/`prepared_end_state`/`load_prepared`/`advance` path
//! against it. Never edit it to follow the live code.
#![allow(dead_code, clippy::all)]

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

/// Closed-form state after `k` samples of `seg` starting at `position`
/// (`0 <= k <= duration`). Bit-identical to running [`Evaluator::tick`] `k`
/// times, provided [`validate`] accepted the segment.
pub fn state_after(position: RawPosition, seg: &Segment, k: u32) -> Result<State, EvalError> {
    let (d1, d2, d3) = validate(position, seg)?;
    if k > seg.duration {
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
        let (d1, d2, d3) = validate(self.position(), seg)?;
        self.d1 = d1;
        self.d2 = d2;
        self.d3 = d3;
        self.remaining = seg.duration;
        Ok(())
    }

    /// Evaluate one sample. Returns `None` when idle.
    pub fn tick(&mut self) -> Option<Sample> {
        if self.remaining == 0 {
            return None;
        }
        // frac < 2^55 and |d1| <= 2^62 within ranges: no i64 overflow.
        let t = self.frac.wrapping_add(self.d1);
        let carry = t >> FRAC_BITS;
        self.whole = self.whole.wrapping_add(carry);
        self.frac = t & FRAC_MASK;
        self.d1 = self.d1.wrapping_add(self.d2);
        self.d2 = self.d2.wrapping_add(self.d3);
        self.remaining = self.remaining.saturating_sub(1);
        Some(Sample {
            // |carry| <= 128 within documented ranges.
            steps: carry as i32,
            segment_done: self.remaining == 0,
        })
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

// ---------------------------------------------------------------------------
// Equivalence of the current (prepared) path with the frozen reference above.
// Everything above this line is the frozen copy; everything below is the test.

mod compare {
    use super as old;
    use crate as new;

    fn oseg(s: &new::Segment) -> old::Segment {
        old::Segment {
            duration: s.duration,
            d1: s.d1,
            d2: s.d2,
            d3: s.d3,
        }
    }

    fn oerr(e: old::EvalError) -> new::EvalError {
        match e {
            old::EvalError::BadDuration => new::EvalError::BadDuration,
            old::EvalError::TermRange => new::EvalError::TermRange,
            old::EvalError::PositionRange => new::EvalError::PositionRange,
            old::EvalError::VelocityRange => new::EvalError::VelocityRange,
            old::EvalError::AccelRange => new::EvalError::AccelRange,
            old::EvalError::Busy => new::EvalError::Busy,
            old::EvalError::OutOfSegment => new::EvalError::OutOfSegment,
        }
    }

    fn ostate(s: old::State) -> new::State {
        new::State {
            position: s.position,
            d1: s.d1,
            d2: s.d2,
            d3: s.d3,
        }
    }

    /// Rejection classes seen, indexed as `class`.
    #[derive(Default)]
    struct Seen([u32; 6]);

    fn class(r: &Result<(), new::EvalError>) -> usize {
        match r {
            Ok(()) => 0,
            Err(new::EvalError::BadDuration) => 1,
            Err(new::EvalError::TermRange) => 2,
            Err(new::EvalError::PositionRange) => 3,
            Err(new::EvalError::VelocityRange) => 4,
            Err(new::EvalError::AccelRange) => 5,
            Err(e) => panic!("unexpected {e:?}"),
        }
    }

    /// Longest segment run sample by sample (longer ones compare the
    /// closed-form end state only).
    const TICK_LIMIT: u32 = 6000;

    /// Compare one (position, segment) on both paths; returns the outcome.
    fn check(
        pos: new::RawPosition,
        seg: &new::Segment,
        seen: &mut Seen,
    ) -> Result<(), new::EvalError> {
        let os = oseg(seg);
        // Accept/reject with the same error: the old load against prepare.
        let mut a = old::Evaluator::new(pos);
        let la = a.load(&os).map_err(oerr);
        let prep = new::prepare(pos, seg);
        assert_eq!(la, prep.map(|_| ()), "pos {pos} seg {seg:?}");
        // validate and the closed forms, accepted or not.
        assert_eq!(
            old::validate(pos, &os).map_err(oerr),
            new::validate(pos, seg),
            "validate pos {pos} seg {seg:?}"
        );
        assert_eq!(
            old::end_state(pos, &os).map(ostate).map_err(oerr),
            new::end_state(pos, seg),
            "end_state pos {pos} seg {seg:?}"
        );
        seen.0[class(&la)] += 1;
        let Ok(prep) = prep else { return la };
        let old_end = old::end_state(pos, &os).map(ostate).map_err(oerr);
        assert_eq!(old_end, new::prepared_end_state(pos, &prep));
        let mut b = new::Evaluator::new(pos);
        b.load_prepared(&prep).unwrap();
        assert_eq!(ostate(a.state()), b.state());
        assert_eq!(a.remaining(), b.remaining());
        if seg.duration > TICK_LIMIT {
            // Spot-check the closed form part way.
            for k in [1, seg.duration / 2, seg.duration - 1] {
                assert_eq!(
                    old::state_after(pos, &os, k).map(ostate).map_err(oerr),
                    new::prepared_state_after(pos, &prep, k)
                );
            }
            return la;
        }
        let mut k = 0;
        while let Some(s) = a.tick() {
            k += 1;
            let steps = b.advance();
            assert_eq!(s.steps, steps, "sample {k} pos {pos} seg {seg:?}");
            assert_eq!(s.segment_done, b.is_idle());
            assert_eq!(ostate(a.state()), b.state(), "sample {k}");
            assert_eq!(a.whole_steps(), b.whole_steps());
            assert_eq!(a.remaining(), b.remaining());
        }
        assert_eq!(k, seg.duration);
        assert!(b.is_idle());
        assert_eq!(b.advance(), 0);
        assert_eq!(a.tick(), None);
        assert_eq!(ostate(a.state()), b.state());
        assert_eq!(Ok(b.state()), old_end);
        la
    }

    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// Wire value whose internal (Q.55) value is `internal`, for the term
    /// with `frac` wire fractional bits.
    fn wire(internal: i64, frac: u32) -> i64 {
        internal >> (new::FRAC_BITS - frac)
    }

    /// Explicit limit and limit+1 cases for every rejection class, both
    /// signs; each must land on the expected side and agree with the
    /// reference.
    #[test]
    fn limits_match_reference() {
        use new::EvalError::*;
        let mut seen = Seen::default();
        let seg = |duration, d1, d2, d3| new::Segment {
            duration,
            d1,
            d2,
            d3,
        };
        let mut expect = |pos, s: new::Segment, want: Result<(), new::EvalError>| {
            assert_eq!(check(pos, &s, &mut seen), want, "pos {pos} seg {s:?}");
        };
        // BadDuration.
        expect(0, seg(0, 0, 0, 0), Err(BadDuration));
        expect(0, seg(new::MAX_DURATION, 0, 0, 0), Ok(()));
        expect(0, seg(new::MAX_DURATION + 1, 0, 0, 0), Err(BadDuration));
        expect(0, seg(new::MAX_CUBIC_DURATION, 0, 0, 1), Ok(()));
        expect(0, seg(new::MAX_CUBIC_DURATION, 0, 0, -1), Ok(()));
        expect(
            0,
            seg(new::MAX_CUBIC_DURATION + 1, 0, 0, 1),
            Err(BadDuration),
        );
        expect(0, seg(new::MAX_CUBIC_DURATION + 1, 0, 0, 0), Ok(()));
        expect(0, seg(u32::MAX, 0, 0, 0), Err(BadDuration));
        // TermRange: duration 1, d2 has 16 wire bits (shift 39). The
        // largest term that scales passes internal() (and fails later).
        let s = new::FRAC_BITS - new::d2_frac_bits(1);
        let top = i64::MAX >> s;
        let bot = i64::MIN >> s;
        expect(0, seg(1, 0, top, 0), Err(VelocityRange));
        expect(0, seg(1, 0, top + 1, 0), Err(TermRange));
        expect(0, seg(1, 0, bot, 0), Err(VelocityRange));
        expect(0, seg(1, 0, bot - 1, 0), Err(TermRange));
        expect(0, seg(1, i64::MAX, 0, 0), Err(TermRange));
        expect(0, seg(1, i64::MIN, 0, 0), Err(TermRange));
        expect(0, seg(1, 0, 0, i64::MAX), Err(TermRange));
        expect(0, seg(1, 0, 0, i64::MIN), Err(TermRange));
        // Duration 2^24: d2/d3 at 55 bits (shift 0), any value scales.
        expect(
            0,
            seg(new::MAX_DURATION, 0, i64::MAX, 0),
            Err(PositionRange),
        );
        // PositionRange: at rest, exactly at the limit, both signs.
        let pl = new::POSITION_LIMIT;
        expect(pl, seg(1, 0, 0, 0), Ok(()));
        expect(pl + 1, seg(1, 0, 0, 0), Err(PositionRange));
        expect(-pl, seg(1, 0, 0, 0), Ok(()));
        expect(-pl - 1, seg(1, 0, 0, 0), Err(PositionRange));
        // Moving: pos + n·|d1| exactly at the limit (d1 = 1 step/tick).
        let f1 = new::d1_frac_bits(100);
        let one = wire(new::ONE, f1);
        let reach = 100 * i128::from(new::ONE);
        expect(pl - reach, seg(100, one, 0, 0), Ok(()));
        expect(pl - reach + 1, seg(100, one, 0, 0), Err(PositionRange));
        expect(-pl + reach, seg(100, -one, 0, 0), Ok(()));
        expect(-pl + reach - 1, seg(100, -one, 0, 0), Err(PositionRange));
        // The bound uses |d1|: moving away from the limit is refused too.
        expect(pl - reach + 1, seg(100, -one, 0, 0), Err(PositionRange));
        // VelocityRange, linear, at k = 0: d1 = D1_LIMIT.
        let f = new::d1_frac_bits(1);
        let lim = wire(new::D1_LIMIT, f);
        expect(0, seg(1, lim, 0, 0), Ok(()));
        expect(0, seg(1, lim + 1, 0, 0), Err(VelocityRange));
        expect(0, seg(1, -lim, 0, 0), Ok(()));
        expect(0, seg(1, -lim - 1, 0, 0), Err(VelocityRange));
        // Linear, at k = n: d1 + n·d2 = D1_LIMIT with d1 = 0, n = 128.
        let f2 = new::d2_frac_bits(128);
        let a2 = wire(new::D1_LIMIT / 128, f2);
        assert_eq!(a2 << (new::FRAC_BITS - f2), new::D1_LIMIT / 128);
        expect(0, seg(128, 0, a2, 0), Ok(()));
        expect(0, seg(128, 0, a2 + 1, 0), Err(VelocityRange));
        expect(0, seg(128, 0, -a2, 0), Ok(()));
        expect(0, seg(128, 0, -a2 - 1, 0), Err(VelocityRange));
        // Decelerating from the limit to zero (exact end check): accepted.
        let w1 = wire(new::D1_LIMIT, new::d1_frac_bits(128));
        expect(0, seg(128, w1, -a2, 0), Ok(()));
        expect(0, seg(128, -w1, a2, 0), Ok(()));
        expect(0, seg(128, w1, -a2 - 1, 0), Ok(()));
        // Cubic (triangle bound), n = 2: |d1| + 2|d2| + c2(2)·|d3| with
        // c2(2) = 1: d1 one wire unit (2^39) below D1_LIMIT, d3 = 2^39.
        let f1 = new::d1_frac_bits(2);
        let f3 = new::d3_frac_bits(2);
        let w1 = wire(new::D1_LIMIT, f1) - 1;
        let c = wire(1 << (new::FRAC_BITS - f1), f3);
        expect(0, seg(2, w1, 0, c), Ok(()));
        expect(0, seg(2, w1, 0, c + 1), Err(VelocityRange));
        expect(0, seg(2, -w1, 0, -c), Ok(()));
        expect(0, seg(2, -w1, 0, -c - 1), Err(VelocityRange));
        expect(0, seg(2, w1, 0, -c), Ok(()));
        // AccelRange, n = 1 (c2 = c3 = 0): |d2| + |d3| = D2_LIMIT.
        let f3 = new::d3_frac_bits(1);
        let c = wire(new::D2_LIMIT, f3);
        expect(0, seg(1, 0, 0, c), Ok(()));
        expect(0, seg(1, 0, 0, c + 1), Err(AccelRange));
        expect(0, seg(1, 0, 0, -c), Ok(()));
        expect(0, seg(1, 0, 0, -c - 1), Err(AccelRange));
        for (i, n) in seen.0.iter().enumerate() {
            assert!(*n > 0, "class {i} never hit");
        }
    }

    /// Every combination of extreme coefficient signs and magnitudes at
    /// boundary durations and positions.
    #[test]
    fn extremes_match_reference() {
        let mut seen = Seen::default();
        let terms = [
            0i64,
            1,
            -1,
            i64::MAX,
            i64::MIN,
            1 << 40,
            -(1 << 40),
            1 << 23,
            -(1 << 23),
        ];
        let durations = [
            1,
            2,
            3,
            128,
            new::MAX_CUBIC_DURATION,
            new::MAX_CUBIC_DURATION + 1,
            new::MAX_DURATION,
        ];
        let pl = new::POSITION_LIMIT;
        let positions = [0, 1, -1, pl, -pl, pl - 1, -pl + 1, (1 << 90) - 3];
        for &d in &durations {
            for &d1 in &terms {
                for &d2 in &terms {
                    for &d3 in &terms {
                        for &p in &positions {
                            let s = new::Segment {
                                duration: d,
                                d1,
                                d2,
                                d3,
                            };
                            let _ = check(p, &s, &mut seen);
                        }
                    }
                }
            }
        }
        assert!(seen.0[0] > 0);
    }

    /// Large randomised set: terms near each wire grid's scale and limits,
    /// positions over the whole range.
    #[test]
    fn random_matches_reference() {
        let mut seen = Seen::default();
        let mut r = 0x2545_f491_4f6c_dd1du64;
        for case in 0..200_000u32 {
            let duration = match case % 6 {
                0 => (rng(&mut r) % 64) as u32 + 1,
                1 => (rng(&mut r) % 4000) as u32 + 1,
                2 => 1,
                3 => (rng(&mut r) % (u64::from(new::MAX_DURATION) + 2)) as u32,
                4 => new::MAX_CUBIC_DURATION - 1 + (rng(&mut r) % 3) as u32,
                _ => (rng(&mut r) % 300) as u32,
            };
            // A term of random magnitude (any bit length) and sign.
            let term = |r: &mut u64| {
                let v = rng(r) as i64;
                match rng(r) % 8 {
                    0 => 0,
                    1 => v,
                    _ => v >> (rng(r) % 64),
                }
            };
            let seg = new::Segment {
                duration,
                d1: term(&mut r),
                d2: term(&mut r),
                d3: if case % 3 == 0 { 0 } else { term(&mut r) },
            };
            let hi = i128::from(rng(&mut r) as i64);
            let lo = i128::from(rng(&mut r));
            let pos = match rng(&mut r) % 4 {
                0 => 0,
                1 => ((hi << 64) | lo) >> (rng(&mut r) % 128),
                2 => new::POSITION_LIMIT - (lo >> (rng(&mut r) % 64)),
                _ => -new::POSITION_LIMIT + (lo >> (rng(&mut r) % 64)),
            };
            let _ = check(pos, &seg, &mut seen);
        }
        assert!(seen.0[0] > 10_000, "classes {:?}", seen.0);
        for (i, n) in seen.0.iter().enumerate() {
            assert!(*n > 20, "class {i} hit only {n} times");
        }
    }
}
