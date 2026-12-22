// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Per-motor wire segments from the planned trajectory (pure; no I/O).
//!
//! The planner describes the toolhead in print time (host seconds since the
//! run's start) as [`Piece`]s of constant acceleration along straight
//! lines. A device samples its motors once per motion tick; sample `k` of
//! a run happens at print time `t(k)` ([`SampleGrid`], from the device's
//! clock model). For linear kinematics a motor's ideal position at the
//! samples of one piece is **exactly a quadratic in `k`**, so each piece
//! becomes one order-2 segment per motor:
//!
//! ```text
//! u(k) = h + g (s0 + v τ + a τ²/2),  τ = t(k) - t0 = τ_a + (k - k_a) T
//!      = A + B i + C i²,             i = k - k_a,
//! A = h + g (s0 + v τ_a + a τ_a²/2), B = g (v T + a τ_a T), C = g a T²/2
//! ```
//!
//! with `g` the motor's microsteps per mm of path and `h` its position at
//! the move's origin. Samples are assigned to the piece whose time interval
//! contains them, so phase boundaries need not fall on ticks.
//!
//! **Anchoring.** A segment's `d2` is the ideal second difference `2C`
//! rounded to the wire grid; its `d1` is then chosen from the exact
//! (integer, mirrored) position `P` before the segment so that the segment
//! ends exactly on the ideal position of its last sample (up to the d1
//! grid: `n 2^-(f1+1)`, below 2^-12 µstep). Errors therefore never
//! accumulate across segments; inside a segment the deviation from the
//! ideal is `(P - A_0)(1 - j/n)` (the position carried in versus the
//! polynomial's value one sample earlier, at most the previous segment's
//! end error plus the curvature jump at a phase boundary inside a tick,
//! `|ΔC|/4`, about 1e-4 µstep for printer accelerations) plus the d2
//! rounding `C(j,2) 2^-(f2+1)`.
//!
//! **Corners.** At a junction the toolhead's speed is continuous but its
//! direction is not, so a motor's velocity steps there. When the step
//! falls between two samples, the position carried into the next segment
//! is not on the next piece's polynomial one sample back (the difference
//! is the velocity step times the time from that sample to the corner, at
//! most one tick). Such a difference above the corner tolerance
//! ([`MotorGen::kink_tolerance`]: `max(merge tolerance, KINK_TOLERANCE)`
//! with [`FitOptions::tie_kinks`], user decision 2026-11-30; the fixed
//! [`KINK_TOLERANCE`] before) gets its own 1-sample segment, after which
//! the piece is exact; below it, it is spread over the segment as above.
//!
//! **Merging** (per motor, `tolerance` µsteps): the open segment takes the
//! next piece when one quadratic — through the ideal one sample before the
//! segment, the ideal at its middle sample and at its new last sample —
//! stays within the limit of every piece it would cover (each check is
//! exact: the difference of two polynomials over a sample range). So a
//! motor whose motion depends only on the path distance (the extruder at
//! a constant extrusion ratio, Z in vase mode, a standing motor) gets one
//! segment per constant-acceleration stretch across move boundaries, with
//! no error beyond rounding at tolerance 0 when the ratio is exactly constant; a ratio
//! that varies by slicer rounding merges within the tolerance.
//!
//! **Cubic fit** ([`FitOptions::cubic`], user decision 2026-11-30, the
//! "hybrid" of 2026-11-27): where no quadratic covers the open segment and
//! the next piece, one cubic through the ideal one sample before, at a
//! third, at two thirds and at the new last sample is tried under the same
//! check. A stretch is "dense" exactly when this happens: the pieces are
//! too short or turn too much for one quadratic (fine-chord arcs, the
//! corners of a polyline, a shaped corner's impulse steps). The cubic
//! spans at most `FIT_CUBIC_MAX` (2^15) samples (and `max_chunk`,
//! `MAX_PARTS` pieces, and the queue's half horizon like every open
//! segment); the evaluator's cubic range bound (`CUBIC_D1_BOUND`) and the
//! step cap are checked on the candidate. Nothing else changes: the last
//! piece of a run is never merged (stops end at rest as before), and
//! homing and probing moves do not use this generator.
//!
//! **Error bound.** With [`FitOptions::tie_kinks`] the merge check is on
//! what is emitted: the candidate plus the anchoring line `(P - A_0)(1 -
//! j/n)` against `tolerance + min(|P - A_0|, KINK_TOLERANCE)`; a segment
//! of one piece carries at most the corner tolerance. So every sample is
//! within `tolerance + KINK_TOLERANCE` of the ideal plus the rounding terms
//! (about 1e-3 µstep), the same bound as before the change (where the
//! merge check was `tolerance` and the carried-in difference at most
//! `KINK_TOLERANCE`). At the default 0.1 µstep (USB) that is 0.11 µstep,
//! 1.4 µm at 80 steps/mm; at 0.25 (CAN) 0.26 µstep, 3.3 µm. Errors never
//! accumulate: every segment ends on the ideal.
//!
//! **End.** The last piece of a run is never merged; it becomes a linear
//! decel-to-rest segment onto the motor's whole-microstep target (aimed at
//! the middle of the microstep), built like `decel_to_rest`, so the device
//! accepts it as the end of the stream (`END_D1_TOLERANCE`).

use crate::lookahead::Piece;
use kiseki_motion_eval::{
    D1_LIMIT, MAX_CUBIC_DURATION, MAX_DURATION, ONE, RawPosition, Segment, d1_frac_bits,
    d2_frac_bits, d3_frac_bits, end_state, validate,
};
use kiseki_proto::WireSegment;
use std::collections::VecDeque;

/// Largest position step (µsteps) left inside a segment where a piece
/// starts with a velocity step between two samples; above it a 1-sample
/// segment takes the step (see "Corners" in the module docs).
pub const KINK_TOLERANCE: f64 = 0.01;

/// How the generator fits segments (see "Fitting" in the module docs).
/// The print-time queue uses [`FitOptions::DEFAULT`]; [`FitOptions::LEGACY`]
/// is the generator before the cubic fit (kept for comparisons and tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FitOptions {
    /// A corner's position step starts a 1-sample segment only above
    /// `max(tolerance, KINK_TOLERANCE)` (else above `KINK_TOLERANCE`),
    /// and merging accounts for the carried-in position exactly.
    pub tie_kinks: bool,
    /// Where no quadratic covers the open segment and the next piece
    /// within the tolerance, try one cubic (order 3).
    pub cubic: bool,
}

impl FitOptions {
    /// Corner tolerance tied to the merge tolerance, cubic fit on (user
    /// decision 2026-11-30).
    pub const DEFAULT: Self = Self {
        tie_kinks: true,
        cubic: true,
    };
    /// Fixed `KINK_TOLERANCE`, quadratics only (the generator before).
    pub const LEGACY: Self = Self {
        tie_kinks: false,
        cubic: false,
    };
}

impl Default for FitOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Print time of a device's samples: `t(k) = t_ref + (k - k_ref) period`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleGrid {
    /// Print time of sample `k_ref`, s.
    pub t_ref: f64,
    /// Reference sample index.
    pub k_ref: u64,
    /// Seconds per motion tick (host seconds, from the fitted clock rate).
    pub period: f64,
}

impl SampleGrid {
    /// Print time of sample `k`.
    pub fn t(&self, k: u64) -> f64 {
        self.t_ref + (k as f64 - self.k_ref as f64) * self.period
    }

    /// First sample at or after print time `t` (at least `min`).
    pub fn first_at_or_after(&self, t: f64, min: u64) -> u64 {
        let x = ((t - self.t_ref) / self.period).ceil();
        let k = self.k_ref as f64 + x;
        if k.is_finite() && k > min as f64 {
            k as u64
        } else {
            min
        }
    }
}

/// A motor's position as an affine function of the pose:
/// `µsteps = c · pose + base` (device units: whole microstep `n` is
/// `[n, n+1)`, its middle `n + 1/2`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotorMap {
    /// Microsteps per mm of x, y, z, e.
    pub c: [f64; 4],
    /// Microsteps at pose 0.
    pub base: f64,
}

impl MotorMap {
    /// Ideal position (µsteps, device units) at `pose`.
    pub fn at(&self, pose: [f64; 4]) -> f64 {
        self.c[0] * pose[0]
            + self.c[1] * pose[1]
            + self.c[2] * pose[2]
            + self.c[3] * pose[3]
            + self.base
    }

    /// The device position aimed at for `pose` at rest: the middle of the
    /// microstep the ideal position rounds to (`n + 1/2`).
    pub fn target(&self, pose: [f64; 4]) -> RawPosition {
        let n = (self.at(pose) - 0.5).round() as i64;
        i128::from(n) * i128::from(ONE) + i128::from(ONE / 2)
    }
}

/// `a0 + a1 (k - k0) + a2 (k - k0)² + a3 (k - k0)³`, µsteps (`a3` is 0
/// for every ideal piece; only a cubic fit sets it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quad {
    pub(crate) k0: u64,
    pub(crate) a0: f64,
    pub(crate) a1: f64,
    pub(crate) a2: f64,
    pub(crate) a3: f64,
}

impl Quad {
    /// The motor stands over it: no velocity or acceleration (a move that
    /// does not turn the motor gives exact zeros; 1e-9 µstep per sample
    /// is far below any real speed).
    fn flat(&self) -> bool {
        self.a1.abs() + self.a2.abs() + self.a3.abs() < 1e-9
    }

    fn at(&self, k: u64) -> f64 {
        self.at_f(k as f64)
    }

    fn at_f(&self, k: f64) -> f64 {
        let i = k - self.k0 as f64;
        self.a0 + i * (self.a1 + i * (self.a2 + i * self.a3))
    }

    /// Coefficients `[c0, c1, c2, c3]` of the same polynomial in
    /// `x = k - ka`.
    fn shifted(&self, ka: u64) -> [f64; 4] {
        let s = ka as f64 - self.k0 as f64;
        [
            self.at(ka),
            self.a1 + s * (2.0 * self.a2 + 3.0 * self.a3 * s),
            self.a2 + 3.0 * self.a3 * s,
            self.a3,
        ]
    }

    /// Max |self - other| over samples `ka..=kb` (over the real interval,
    /// so an upper bound of the samples' maximum).
    fn max_diff(&self, o: &Quad, ka: u64, kb: u64) -> f64 {
        let (p, q) = (self.shifted(ka), o.shifted(ka));
        let c = [p[0] - q[0], p[1] - q[1], p[2] - q[2], p[3] - q[3]];
        let d = |x: f64| c[0] + x * (c[1] + x * (c[2] + x * c[3]));
        let len = (kb - ka) as f64;
        let mut m = d(0.0).abs().max(d(len).abs());
        // Extremes inside: roots of 3 c3 x² + 2 c2 x + c1.
        for x in stationary(3.0 * c[3], 2.0 * c[2], c[1])
            .into_iter()
            .flatten()
        {
            if x > 0.0 && x < len {
                m = m.max(d(x).abs());
            }
        }
        m
    }

    /// Largest |position step per sample| over the samples `k0+1 ..= k0+n`
    /// (step `j` goes from sample `k0+j-1` to `k0+j`).
    fn peak_step(&self, n: u64) -> f64 {
        // v(x) = p(x+1) - p(x) for x = 0..n-1 (x from k0), a quadratic.
        let (a1, a2, a3) = (self.a1, self.a2, self.a3);
        let v = |x: f64| a1 + a2 * (2.0 * x + 1.0) + a3 * (3.0 * x * x + 3.0 * x + 1.0);
        let last = (n.max(1) - 1) as f64;
        let mut m = v(0.0).abs().max(v(last).abs());
        if a3 != 0.0 {
            let x = -(2.0 * a2 + 3.0 * a3) / (6.0 * a3);
            if x > 0.0 && x < last {
                m = m.max(v(x).abs());
            }
        }
        m
    }
}

/// Real roots of `a x² + b x + c` (a linear or constant one when `a` is 0).
fn stationary(a: f64, b: f64, c: f64) -> [Option<f64>; 2] {
    if a == 0.0 {
        return [(b != 0.0).then(|| -c / b), None];
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return [None, None];
    }
    let r = disc.sqrt();
    [Some((-b - r) / (2.0 * a)), Some((-b + r) / (2.0 * a))]
}

/// The ideal positions of motor `map` at the samples of `p` (`k` from
/// `ka`), on `grid`.
fn piece_quad(map: &MotorMap, p: &Piece, grid: &SampleGrid, ka: u64) -> Quad {
    let g = map.c[0] * p.dir[0] + map.c[1] * p.dir[1] + map.c[2] * p.dir[2] + map.c[3] * p.dir[3];
    let h = map.at(p.origin);
    let ta = grid.t(ka) - p.t0;
    let t = grid.period;
    Quad {
        k0: ka,
        a0: h + g * (p.s0 + p.v * ta + p.a * ta * ta / 2.0),
        a1: g * (p.v * t + p.a * ta * t),
        a2: g * p.a * t * t / 2.0,
        a3: 0.0,
    }
}

#[derive(Debug, Clone)]
struct Open {
    /// First sample of the segment.
    k_first: u64,
    /// Samples.
    n: u64,
    /// The polynomial being extended.
    quad: Quad,
    /// Ideal position at its last sample.
    end_ideal: f64,
    /// The ideal pieces it covers: (quadratic, first sample, last sample).
    parts: Vec<(Quad, u64, u64)>,
    /// The exact position the segment starts from (the previous segment's
    /// end), µsteps.
    start: f64,
}

/// Longest cubic the fit emits, samples (the device accepts up to
/// `MAX_CUBIC_DURATION` = 2^18). The merge check is on the unrounded
/// candidate; the d3 rounding term grows as `n^3` (about 3e-5 µstep at 2^15,
/// 0.016 at 2^18, where the 55-bit clamp of `d3_frac_bits` bites), so the
/// cap keeps it negligible against the 1e-3 the bound allows for. Ordinary
/// segments end far sooner (`max_chunk`, the half horizon).
const FIT_CUBIC_MAX: u64 = 1 << 15;

/// Most pieces one merged segment may cover.
const MAX_PARTS: usize = 256;

/// Largest |per-tick delta| bound (triangle bound of the evaluator's
/// `validate` for cubic segments) a cubic fit may have, µsteps per tick:
/// below `D1_LIMIT` (127) with margin for the anchoring and rounding.
const CUBIC_D1_BOUND: f64 = 100.0;

/// Margin kept below the step cap by a fitted segment, µsteps per tick
/// (anchoring and wire rounding move the emitted terms by far less).
const CAP_MARGIN: f64 = 0.01;

impl Open {
    /// The polynomial through the ideal one sample before the segment, the
    /// ideal at its middle and at its last sample if it took `q` over
    /// `ka..=kb` (a quadratic; with `fit.cubic`, where no quadratic does,
    /// a cubic through the ideal at a third and two thirds instead of the
    /// middle); `None` when that stays further than the tolerance from any
    /// covered piece.
    ///
    /// With `fit.tie_kinks` the check is on what is emitted: the
    /// polynomial plus the anchoring line that takes the exact start
    /// position onto it (`(P - a0)(1 - j/n)`), against `tol + min(|P -
    /// a0|, KINK_TOLERANCE)`; the cap is checked on the same polynomial.
    fn fit_with(
        &self,
        q: &Quad,
        ka: u64,
        kb: u64,
        tol: f64,
        fit: FitOptions,
        cap: f64,
    ) -> Option<Quad> {
        let (first, f0, _) = self.parts.first()?;
        let k0 = f0 - 1;
        let a0 = first.at(k0);
        let n = (kb - k0) as f64;
        let ideal = |k: u64| -> f64 {
            if k >= ka {
                return q.at(k);
            }
            self.parts
                .iter()
                .find(|(_, a, b)| k >= *a && k <= *b)
                .map_or(q.at(k), |(p, _, _)| p.at(k))
        };
        let carry = self.start - a0;
        let (limit, shift) = if fit.tie_kinks {
            (tol + carry.abs().min(KINK_TOLERANCE), carry)
        } else {
            (tol, 0.0)
        };
        let check = |cand: Quad| -> Option<Quad> {
            // What is emitted (before rounding): the candidate plus the
            // anchoring line.
            let emitted = Quad {
                a0: cand.a0 + shift,
                a1: cand.a1 - shift / n,
                ..cand
            };
            let ok = self
                .parts
                .iter()
                .map(|(p, a, b)| emitted.max_diff(p, *a, *b))
                .chain(std::iter::once(emitted.max_diff(q, ka, kb)))
                .all(|d| d <= limit);
            if !ok {
                return None;
            }
            if fit.tie_kinks && emitted.peak_step(kb - k0) > cap - CAP_MARGIN {
                return None;
            }
            Some(cand)
        };
        // Quadratic: B m + C m² = ym, B n + C n² = ye.
        let m_k = k0 + (kb - k0) / 2;
        let (m, ym, ye) = ((m_k - k0) as f64, ideal(m_k) - a0, q.at(kb) - a0);
        if m >= 1.0 && m < n {
            let c = (ye / n - ym / m) / (n - m);
            let b = ym / m - c * m;
            let quad = check(Quad {
                k0,
                a0,
                a1: b,
                a2: c,
                a3: 0.0,
            });
            if quad.is_some() || !fit.cubic {
                return quad;
            }
        } else {
            return None;
        }
        // Cubic: b i + c i² + e i³ = y at i = i1, i2, n; with z = y / i,
        // b + c i + e i² = z is a quadratic through three points.
        if kb - k0 < 3 || kb - k0 > FIT_CUBIC_MAX {
            return None;
        }
        let (i1, i2) = ((kb - k0) / 3, 2 * (kb - k0) / 3);
        if i1 < 1 || i2 <= i1 {
            return None;
        }
        let (x1, x2, x3) = (i1 as f64, i2 as f64, n);
        let (z1, z2, z3) = (
            (ideal(k0 + i1) - a0) / x1,
            (ideal(k0 + i2) - a0) / x2,
            ye / x3,
        );
        let z12 = (z2 - z1) / (x2 - x1);
        let z23 = (z3 - z2) / (x3 - x2);
        let e = (z23 - z12) / (x3 - x1);
        let c = z12 - e * (x1 + x2);
        let b = z1 - c * x1 - e * x1 * x1;
        if !(b.is_finite() && c.is_finite() && e.is_finite()) {
            return None;
        }
        // The evaluator's bound for cubic segments: |d1| + n |d2| +
        // C(n,2) |d3| (forward differences at the start).
        let (d1, d2, d3) = (b + c + e, 2.0 * c + 6.0 * e, 6.0 * e);
        if d1.abs() + n * d2.abs() + n * (n - 1.0) / 2.0 * d3.abs() > CUBIC_D1_BOUND {
            return None;
        }
        check(Quad {
            k0,
            a0,
            a1: b,
            a2: c,
            a3: e,
        })
    }
}

/// What a fitted segment must keep ([`Fitter`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct FitLimits {
    tolerance: f64,
    max_n: u64,
    cap: f64,
}

impl FitLimits {
    pub(crate) fn new(tolerance: f64, max_chunk: u32, cap: f64) -> Self {
        Self {
            tolerance: tolerance.max(1e-6),
            max_n: u64::from(max_chunk).clamp(1, FIT_CUBIC_MAX),
            // Half of what the planner keeps free (`STEP_MARGIN`): a motion
            // at its limit must not be cut into single samples.
            cap: cap * (1.0 + crate::machine::STEP_MARGIN) / 2.0,
        }
    }
}

/// A segment found by [`Fitter::next_segment`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fitted {
    /// First sample and samples.
    pub k_first: u64,
    pub n: u64,
    /// The emitted polynomial's `[a1, a2, a3]` in samples from the one
    /// before `k_first` (`a0` is the exact position carried in).
    c: [f64; 3],
    /// The ideal at its last sample.
    pub end: f64,
}

/// Greedy fit of a trajectory given sample by sample (a motor with a
/// `motor-offset` stage, `crate::offset`): from the exact position carried
/// in, the longest polynomial that stays within the tolerance of every
/// sample. Knows nothing of the pieces the samples came from, so a segment
/// may span them, and a corner is where one ends. The samples of the last,
/// still growing segment are kept until more arrive.
#[derive(Debug, Clone, Default)]
pub(crate) struct Fitter {
    /// Ideal positions: `y[at]` is the sample before the open segment.
    y: Vec<f64>,
    at: usize,
    /// The sample `y[at]` belongs to.
    k0: u64,
    /// Samples the open segment covers so far (0: none), its polynomial.
    n: u64,
    c: [f64; 3],
    /// Length of the last segment (the search starts near it).
    last_n: u64,
}

impl Fitter {
    /// Start at sample `k0`, whose ideal is `y0`.
    pub(crate) fn start(&mut self, k0: u64, y0: f64) {
        self.y.clear();
        self.y.push(y0);
        (self.at, self.k0, self.n) = (0, k0, 0);
    }

    /// Samples given and not in a finished segment.
    pub(crate) fn waiting(&self) -> u64 {
        (self.y.len() - self.at).saturating_sub(1) as u64
    }

    /// Give the next samples.
    pub(crate) fn extend(&mut self, y: impl Iterator<Item = f64>) {
        self.room().extend(y);
    }

    /// Where the next samples are appended.
    pub(crate) fn room(&mut self) -> &mut Vec<f64> {
        self.y.drain(..self.at);
        self.at = 0;
        &mut self.y
    }

    /// The next finished segment, from the exact position `p`: the longest
    /// that fits, once samples beyond it are known. `None`: every sample is
    /// in the open segment.
    pub(crate) fn next_segment(&mut self, p: f64, lim: &FitLimits) -> Option<Fitted> {
        let avail = self.waiting();
        let top = avail.min(lim.max_n);
        if self.n < top {
            let y = &self.y[self.at..];
            // Doubling from the last length, then bisection.
            let (mut lo, mut hi) = (self.n, top + 1);
            let mut guess = (2 * lo).max(self.last_n).clamp(lo + 1, top);
            loop {
                match fit_samples(y, p, guess, lim) {
                    Some(c) => {
                        (lo, self.c) = (guess, c);
                        if guess == top {
                            break;
                        }
                        guess = (2 * guess).min(top);
                    }
                    None => {
                        hi = guess;
                        break;
                    }
                }
            }
            while hi - lo > 1 && lo < top {
                let mid = lo + (hi - lo) / 2;
                match fit_samples(y, p, mid, lim) {
                    Some(c) => (lo, self.c) = (mid, c),
                    None => hi = mid,
                }
            }
            self.n = lo;
        }
        (self.n < avail).then(|| self.take())
    }

    /// The open segment as it is (`None`: no samples wait). Call after
    /// [`Self::next_segment`] gave `None`.
    pub(crate) fn flush(&mut self) -> Option<Fitted> {
        (self.n > 0).then(|| self.take())
    }

    fn take(&mut self) -> Fitted {
        let n = self.n;
        self.at += n as usize;
        let f = Fitted {
            k_first: self.k0 + 1,
            n,
            c: self.c,
            end: self.y[self.at],
        };
        self.k0 += n;
        self.last_n = n;
        self.n = 0;
        f
    }
}

/// The polynomial over `n` samples through `y[0]` (the ideal at the sample
/// before), `y[n]` and, for more than two samples, `y` at a third and two
/// thirds, plus the anchoring line from the exact position `p`:
/// `[a1, a2, a3]`, when it stays within `tolerance + min(|p - y[0]|,
/// KINK_TOLERANCE)` of `y[1..=n]`, within the evaluator's cubic bound and
/// below the cap. One sample always fits (its step is checked when it is
/// emitted).
fn fit_samples(y: &[f64], p: f64, n: u64, lim: &FitLimits) -> Option<[f64; 3]> {
    let nu = n as usize;
    if n == 1 {
        return Some([y[1] - p, 0.0, 0.0]);
    }
    let f0 = y[0];
    let nf = n as f64;
    let (b, c, e) = if n == 2 {
        let c = ((y[2] - f0) - 2.0 * (y[1] - f0)) / 2.0;
        (y[1] - f0 - c, c, 0.0)
    } else {
        // b i + c i² + e i³ = y - f0 at i = i1, i2, n (as `fit_with`).
        let (i1, i2) = (nu / 3, 2 * nu / 3);
        let (x1, x2) = (i1 as f64, i2 as f64);
        let (z1, z2, z3) = ((y[i1] - f0) / x1, (y[i2] - f0) / x2, (y[nu] - f0) / nf);
        let z12 = (z2 - z1) / (x2 - x1);
        let z23 = (z3 - z2) / (nf - x2);
        let e = (z23 - z12) / (nf - x1);
        let c = z12 - e * (x1 + x2);
        (z1 - c * x1 - e * x1 * x1, c, e)
    };
    let carry = p - f0;
    let a1 = b - carry / nf;
    let (d1, d2, d3) = (a1 + c + e, 2.0 * c + 6.0 * e, 6.0 * e);
    let bound = d1.abs() + nf * d2.abs() + nf * (nf - 1.0) / 2.0 * d3.abs();
    // Also refuses what is not finite.
    if !bound.is_finite() || bound > CUBIC_D1_BOUND {
        return None;
    }
    let q = Quad {
        k0: 0,
        a0: p,
        a1,
        a2: c,
        a3: e,
    };
    if q.peak_step(n) > lim.cap {
        return None;
    }
    let limit = lim.tolerance + carry.abs().min(KINK_TOLERANCE);
    (1..=nu)
        .all(|i| (q.at_f(i as f64) - y[i]).abs() <= limit)
        .then_some([a1, c, e])
}

/// Samples of a motor with a stage that wait for it: one quadratic, and the
/// control values of the move they belong to.
#[derive(Debug, Clone)]
struct Interval {
    ka: u64,
    kb: u64,
    grid: SampleGrid,
    q: Quad,
    controls: std::sync::Arc<[f64]>,
    /// The run ends with it.
    last: bool,
}

/// A motor's `motor-offset` stage in a run ([`MotorGen::add_interval`]).
///
/// The stage runs once per sample, so a slow move of a minute costs it as
/// much as a hundred short ones. Moves are committed whole all the same:
/// their samples wait in `todo` and are evaluated as print time comes near
/// ([`DeviceGen::advance`]).
#[derive(Debug, Clone)]
pub(crate) struct Staged {
    pub og: crate::offset::OffsetGen,
    /// The generator as it would run without the stage: only its segment
    /// counts are used (what the motion alone costs). Fed at commit.
    pub base: MotorGen,
    /// The control values of the moves committed from now on.
    pub controls: std::sync::Arc<[f64]>,
    todo: VecDeque<Interval>,
    fit: Fitter,
    /// The run's end needs standing samples for the offset to reach zero.
    unsettled: bool,
    /// The run's last interval is evaluated: the samples the motor has to
    /// stand after it.
    ended: Option<u64>,
    /// Moving segments accounted so far.
    seen: u64,
}

impl Staged {
    /// Account for the segments since the last call (`sent`: the motor's
    /// count now), over `dt` s.
    fn account(&mut self, sent: u64, dt: f64) {
        self.og.spend(dt, sent - self.seen);
        self.seen = sent;
    }
}

/// Samples of the final segment of a run with a stage: the whole-microstep
/// target is at most half a microstep from the commanded end.
const CLOSE_SAMPLES: u64 = 16;

/// Why a segment could not be built (a planning error: the caller faults).
#[derive(Debug, Clone, PartialEq)]
pub struct GenError(pub String);

/// Segment generation for one motor.
#[derive(Debug, Clone)]
pub struct MotorGen {
    /// Pose to position.
    pub map: MotorMap,
    /// Exact device position after the last emitted segment.
    pub tail: RawPosition,
    /// Emitted segments not taken by the caller yet.
    pub out: VecDeque<WireSegment>,
    /// Merge tolerance, µsteps.
    pub tolerance: f64,
    /// Longest segment, samples.
    pub max_chunk: u32,
    /// Step limit, µsteps per motion tick.
    pub cap: f64,
    /// Segments emitted so far.
    pub emitted: u64,
    /// Of those, segments in which the motor moves: every segment but the
    /// ones covering only samples where it stands (the queue learns its
    /// segment densities from these; a standing motor's segments belong to
    /// no move).
    pub moving: u64,
    /// Largest |position - ideal| at a segment end so far (µsteps).
    pub worst_end_error: f64,
    /// 1-sample segments emitted for velocity steps.
    pub kinks: u64,
    /// Pieces absorbed into an open segment (merged instead of starting
    /// a segment of their own); `merged / (merged + emitted)` is the share
    /// of pieces merging saved.
    pub merged: u64,
    /// Cubic (order 3) segments emitted.
    pub cubics: u64,
    /// How segments are fitted.
    pub fit: FitOptions,
    open: Option<Open>,
    /// `open` is the run's last interval, to end at rest
    /// ([`DeviceGen::close_rest`]).
    final_open: bool,
    /// The motor's `motor-offset` stage in this run (`crate::offset`);
    /// `None`: the generator is exactly the one without stages.
    pub(crate) stage: Option<Box<Staged>>,
}

impl MotorGen {
    /// New generator for a motor standing at `tail`.
    pub fn new(map: MotorMap, tail: RawPosition, tolerance: f64, max_chunk: u32, cap: f64) -> Self {
        Self {
            map,
            tail,
            out: VecDeque::new(),
            // 1e-6 µstep: exact continuations despite float noise.
            tolerance: tolerance.max(1e-6),
            max_chunk: max_chunk.clamp(1, MAX_DURATION),
            cap,
            emitted: 0,
            moving: 0,
            worst_end_error: 0.0,
            kinks: 0,
            merged: 0,
            cubics: 0,
            fit: FitOptions::DEFAULT,
            open: None,
            final_open: false,
            stage: None,
        }
    }

    /// Run this motor through `og` (before any sample is given).
    pub(crate) fn set_stage(&mut self, og: crate::offset::OffsetGen) {
        let base = self.clone();
        self.stage = Some(Box::new(Staged {
            og,
            base,
            controls: std::sync::Arc::new([]),
            todo: VecDeque::new(),
            fit: Fitter::default(),
            unsettled: false,
            ended: None,
            seen: 0,
        }));
    }

    /// Moving segments ([`Self::moving`]) of the motion alone, without
    /// what a stage adds.
    pub(crate) fn base_moving(&self) -> u64 {
        self.stage.as_ref().map_or(self.moving, |s| s.base.moving)
    }

    /// Add the samples `ka..kb` of an ideal trajectory that is one
    /// quadratic over them (`quad` as for [`Self::add_with`]) on `grid`.
    /// With a stage they wait for [`DeviceGen::advance`].
    pub(crate) fn add_interval(
        &mut self,
        ka: u64,
        kb: u64,
        grid: &SampleGrid,
        quad: impl Fn(u64) -> Quad,
    ) -> Result<(), GenError> {
        let Some(st) = &mut self.stage else {
            return self.add_with(ka, kb, quad);
        };
        if kb > ka {
            st.todo.push_back(Interval {
                ka,
                kb,
                grid: *grid,
                q: quad(ka),
                controls: st.controls.clone(),
                last: false,
            });
            let _ = st.base.add_with(ka, kb, quad);
            st.base.out.clear();
        }
        Ok(())
    }

    /// The last interval of a run ([`DeviceGen::close_rest`] comes next).
    pub(crate) fn add_closing(
        &mut self,
        ka: u64,
        kb: u64,
        grid: &SampleGrid,
        quad: impl Fn(u64) -> Quad,
    ) -> Result<(), GenError> {
        match &mut self.stage {
            None => self.close()?,
            Some(st) => {
                let _ = st.base.close();
            }
        }
        self.add_interval(ka, kb, grid, quad)
    }

    /// Evaluate the stage for the waiting samples that are `due`, in
    /// windows of [`crate::offset::WINDOW`]; the last interval of a run as a
    /// whole. What the stage has no part in goes on at once.
    fn advance(
        &mut self,
        due: &impl Fn(u64) -> bool,
        time: &mut crate::offset::EvalTime,
    ) -> Result<(), GenError> {
        let Some(mut st) = self.stage.take() else {
            return Ok(());
        };
        let r = self.advance_staged(&mut st, due, time);
        self.stage = Some(st);
        r
    }

    fn advance_staged(
        &mut self,
        st: &mut Staged,
        due: &impl Fn(u64) -> bool,
        time: &mut crate::offset::EvalTime,
    ) -> Result<(), GenError> {
        while let Some(iv) = st.todo.front_mut() {
            // No stage any more, or the motor stands with no offset: a
            // stage's offset is zero then, and standing intervals merge as
            // they do without one.
            let free = !st.og.engaged() || (iv.q.flat() && st.og.off == 0.0);
            if !free && !due(iv.ka) {
                break;
            }
            let mut now = iv.clone();
            if !free && !iv.last {
                now.kb = iv.kb.min(iv.ka + crate::offset::WINDOW);
            }
            if now.kb == iv.kb {
                st.todo.pop_front();
            } else {
                iv.ka = now.kb;
            }
            if now.last {
                st.ended = Some(self.staged_closing(st, &now, free, time)?);
            } else if free {
                self.uncorrected(st, &now)?;
            } else {
                // The host leads the offset to zero where the motor
                // stands: nothing depends on the stage doing so.
                let zero_at = now.q.flat().then_some(now.ka);
                self.correct(st, &now, zero_at, time)?;
            }
        }
        Ok(())
    }

    /// The samples of `iv` without an offset.
    fn uncorrected(&mut self, st: &mut Staged, iv: &Interval) -> Result<(), GenError> {
        self.flush_fit(st)?;
        self.add_with(iv.ka, iv.kb, |_| iv.q)?;
        st.account(self.moving, (iv.kb - iv.ka) as f64 * iv.grid.period);
        Ok(())
    }

    /// The last interval of a run: the samples each motor of the device
    /// must stand afterwards, 0 as a rule.
    ///
    /// A stage's offset has to be zero at the end, and may move at
    /// `max_rate` only (the planner left room for no more). It is led to
    /// zero ahead of the last [`CLOSE_SAMPLES`]; where the interval is too
    /// short for what is carried in, the motor stands a few samples more
    /// while it goes to zero.
    fn staged_closing(
        &mut self,
        st: &mut Staged,
        iv: &Interval,
        free: bool,
        time: &mut crate::offset::EvalTime,
    ) -> Result<u64, GenError> {
        let kc = iv.kb.saturating_sub(CLOSE_SAMPLES).max(iv.ka);
        let mut rest = iv.clone();
        if !free && kc > iv.ka {
            rest.ka = kc;
            let zero_at = if iv.q.flat() { iv.ka } else { kc - 1 };
            let mut a = iv.clone();
            while a.ka < kc {
                a.kb = kc.min(a.ka + crate::offset::WINDOW);
                self.correct(st, &a, Some(zero_at), time)?;
                a.ka = a.kb;
            }
        }
        if st.og.off == 0.0 {
            // What is left is the motion alone: one open segment, which
            // `close_at_rest` replaces.
            self.flush_fit(st)?;
            self.close_open()?;
            self.uncorrected(st, &rest)?;
            self.final_open = true;
            return Ok(0);
        }
        self.correct(st, &rest, Some(rest.ka), time)?;
        st.unsettled = true;
        Ok(st.og.settle_samples(iv.grid.period) + CLOSE_SAMPLES)
    }

    /// End the stream on `target` after the last interval (up to sample
    /// `kb`), standing `settle` samples more (the most any motor of the
    /// device needs).
    fn close_rest(
        &mut self,
        kb: u64,
        settle: u64,
        grid: &SampleGrid,
        target: RawPosition,
        time: &mut crate::offset::EvalTime,
    ) -> Result<(), GenError> {
        if let Some(mut st) = self.stage.take() {
            let r = if st.unsettled {
                self.settle(&mut st, kb, settle, grid, time)
            } else {
                Ok(())
            };
            let unsettled = st.unsettled;
            self.stage = Some(st);
            r?;
            if unsettled {
                self.close_at_rest(target)?;
                return self.account_end();
            }
        }
        if std::mem::take(&mut self.final_open) {
            self.close_at_rest(target)?;
        }
        if settle > 0 {
            self.stand(kb, settle);
            self.close_at_rest(target)?;
        }
        self.account_end()
    }

    fn account_end(&mut self) -> Result<(), GenError> {
        if let Some(st) = &mut self.stage {
            st.account(self.moving, 0.0);
        }
        Ok(())
    }

    /// The offset goes to zero while the motor stands from sample `kb` on;
    /// the last [`CLOSE_SAMPLES`] of `settle` are left open for the final
    /// segment.
    fn settle(
        &mut self,
        st: &mut Staged,
        kb: u64,
        settle: u64,
        grid: &SampleGrid,
        time: &mut crate::offset::EvalTime,
    ) -> Result<(), GenError> {
        // Where the motion alone ended: the last ideal less its offset.
        let at = st.fit.y.last().copied().unwrap_or(raw_f64(self.tail)) - st.og.off;
        let kc = kb + settle.saturating_sub(CLOSE_SAMPLES);
        let still = Interval {
            ka: kb,
            kb: kc,
            grid: *grid,
            q: Quad {
                k0: kb,
                a0: at,
                a1: 0.0,
                a2: 0.0,
                a3: 0.0,
            },
            controls: st.controls.clone(),
            last: true,
        };
        // The stage is not called: the offset is on its way to zero.
        self.correct(st, &still, Some(kb), time)?;
        self.flush_fit(st)?;
        self.close_open()?;
        self.stand(kc, kb + settle - kc);
        Ok(())
    }

    /// An open segment of `n` samples from `k` in which the motor stands.
    fn stand(&mut self, k: u64, n: u64) {
        let p = raw_f64(self.tail);
        let q = Quad {
            k0: k,
            a0: p,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
        };
        self.open = Some(Open {
            k_first: k,
            n,
            quad: q,
            end_ideal: p,
            parts: vec![(q, k, k + n - 1)],
            start: p,
        });
    }

    /// The samples of `iv` plus the stage's offset, fitted; `zero_at` as
    /// [`crate::offset::Span::zero_at`].
    fn correct(
        &mut self,
        st: &mut Staged,
        iv: &Interval,
        zero_at: Option<u64>,
        time: &mut crate::offset::EvalTime,
    ) -> Result<(), GenError> {
        let Some(before) = iv.ka.checked_sub(1) else {
            return Err(GenError("a stage's samples start at 1".into()));
        };
        self.close_open()?;
        if st.fit.waiting() == 0 {
            // Every segment ends on its ideal (up to rounding).
            st.fit.start(before, raw_f64(self.tail));
        }
        let (q, period) = (iv.q, iv.grid.period);
        let base = |k: u64| {
            let i = k as f64 - q.k0 as f64;
            (q.at(k), (q.a1 + i * (2.0 * q.a2 + 3.0 * i * q.a3)) / period)
        };
        let span = crate::offset::Span {
            from: iv.ka,
            to: iv.kb,
            t0: iv.grid.t(iv.ka),
            period,
            zero_at,
            cap: self.cap,
        };
        st.og.fill(span, &iv.controls, base, st.fit.room(), time);
        self.emit_fitted(st)?;
        st.account(self.moving, (iv.kb - iv.ka) as f64 * period);
        Ok(())
    }

    /// Emit every finished segment of the stage's fit.
    fn emit_fitted(&mut self, st: &mut Staged) -> Result<(), GenError> {
        let lim = FitLimits::new(self.tolerance, self.max_chunk, self.cap);
        while let Some(f) = st.fit.next_segment(raw_f64(self.tail), &lim) {
            self.emit_fit(f)?;
        }
        Ok(())
    }

    /// Emit what the stage's fit still holds.
    fn flush_fit(&mut self, st: &mut Staged) -> Result<(), GenError> {
        match st.fit.flush() {
            Some(f) => self.emit_fit(f),
            None => Ok(()),
        }
    }

    fn emit_fit(&mut self, f: Fitted) -> Result<(), GenError> {
        let start = raw_f64(self.tail);
        let quad = Quad {
            k0: f.k_first - 1,
            a0: start,
            a1: f.c[0],
            a2: f.c[1],
            a3: f.c[2],
        };
        self.open = Some(Open {
            k_first: f.k_first,
            n: f.n,
            quad,
            end_ideal: f.end,
            parts: vec![(quad, f.k_first, f.k_first + f.n - 1)],
            start,
        });
        self.close_open()
    }

    /// Emit the open segment when its first sample is before `due`
    /// (`due(k)`), so the device gets it in time.
    fn close_due(&mut self, due: impl Fn(u64) -> bool) -> Result<(), GenError> {
        if let Some(st) = &mut self.stage
            && st.base.open_first().is_some_and(&due)
        {
            let _ = st.base.close();
            st.base.out.clear();
        }
        if self.open_first().is_some_and(due) {
            self.close()?;
        }
        Ok(())
    }

    /// Add the samples `ka..kb` of piece `p` (`ka` must follow the samples
    /// given so far).
    pub fn add(&mut self, p: &Piece, grid: &SampleGrid, ka: u64, kb: u64) -> Result<(), GenError> {
        let map = self.map;
        self.add_with(ka, kb, |k| piece_quad(&map, p, grid, k))
    }

    /// Add the samples `ka..kb` of an ideal trajectory that is one
    /// quadratic over them: `quad(k)` is that quadratic referenced at
    /// sample `k` (the shaped trajectory's pieces, `crate::shaping`).
    pub(crate) fn add_with(
        &mut self,
        ka: u64,
        kb: u64,
        quad: impl Fn(u64) -> Quad,
    ) -> Result<(), GenError> {
        let mut k = ka;
        while k < kb {
            let q = quad(k);
            if let Some(o) = &mut self.open {
                let room = u64::from(self.max_chunk).saturating_sub(o.n);
                let take = (kb - k).min(room);
                if take > 0
                    && o.k_first + o.n == k
                    && o.parts.len() < MAX_PARTS
                    && let Some(cand) =
                        o.fit_with(&q, k, k + take - 1, self.tolerance, self.fit, self.cap)
                {
                    o.n += take;
                    o.end_ideal = q.at(k + take - 1);
                    o.quad = cand;
                    o.parts.push((q, k, k + take - 1));
                    self.merged += 1;
                    k += take;
                    continue;
                }
                self.close()?;
            }
            // A velocity step between two samples (a corner): the samples
            // after it follow the new piece exactly, but no polynomial
            // through the position carried in can. One 1-sample segment
            // takes the step; the rest of the piece is then exact.
            let back = q.at_f(k as f64 - 1.0); // q one sample before k
            if (raw_f64(self.tail) - back).abs() > self.kink_tolerance() && kb - k >= 2 {
                let d1 = q.at(k) - raw_f64(self.tail);
                let w = WireSegment {
                    duration: 1,
                    d1: round_grid(d1, d1_frac_bits(1)),
                    d2: 0,
                    d3: 0,
                };
                self.push(w, Some(q.at(k)), true)?;
                self.kinks += 1;
                k += 1;
                continue;
            }
            let take = (kb - k).min(u64::from(self.max_chunk));
            self.open = Some(Open {
                k_first: k,
                n: take,
                quad: q,
                end_ideal: q.at(k + take - 1),
                parts: vec![(q, k, k + take - 1)],
                start: raw_f64(self.tail),
            });
            k += take;
        }
        Ok(())
    }

    /// Add the samples `ka..kb` of an ideal trajectory that is one cubic
    /// over them, `q` referenced one sample before (`q.k0 == ka - 1`), with
    /// merging and the cubic fit off: any open segment is emitted first, then
    /// the samples become segments of at most `max_chunk` (and
    /// `MAX_CUBIC_DURATION`) samples, each anchored to end on the ideal as
    /// every segment is. The last one stays open (closed by [`Self::close`],
    /// the queue's half-horizon rule or [`Self::close_at_rest`]). The
    /// resonance excitation's path (`crate::excite`): one segment per piece.
    pub(crate) fn add_cubic(&mut self, ka: u64, kb: u64, q: Quad) -> Result<(), GenError> {
        if ka == 0 || q.k0 != ka - 1 {
            return Err(GenError(format!(
                "cubic piece referenced at sample {} for samples from {ka}",
                q.k0
            )));
        }
        self.close()?;
        let chunk = u64::from(self.max_chunk.min(MAX_CUBIC_DURATION)).max(1);
        let mut k = ka;
        while k < kb {
            let take = (kb - k).min(chunk);
            let c = q.shifted(k - 1);
            self.open = Some(Open {
                k_first: k,
                n: take,
                quad: Quad {
                    k0: k - 1,
                    a0: c[0],
                    a1: c[1],
                    a2: c[2],
                    a3: c[3],
                },
                end_ideal: q.at(k + take - 1),
                parts: vec![(q, k, k + take - 1)],
                start: raw_f64(self.tail),
            });
            k += take;
            if k < kb {
                self.close()?;
            }
        }
        Ok(())
    }

    /// Largest position step at a corner left inside a segment, µsteps
    /// ("Corners" in the module docs).
    pub fn kink_tolerance(&self) -> f64 {
        if self.fit.tie_kinks {
            self.tolerance.max(KINK_TOLERANCE)
        } else {
            KINK_TOLERANCE
        }
    }

    /// Emit the open segment (if any).
    pub fn close(&mut self) -> Result<(), GenError> {
        if let Some(mut st) = self.stage.take() {
            let r = self.flush_fit(&mut st);
            self.stage = Some(st);
            r?;
        }
        self.close_open()
    }

    fn close_open(&mut self) -> Result<(), GenError> {
        let Some(o) = self.open.take() else {
            return Ok(());
        };
        let n = o.n as u32;
        let p = raw_f64(self.tail);
        // Forward differences at the segment's start of the polynomial
        // (referenced one sample before it): d2 = 2 a2 + 6 a3, d3 = 6 a3.
        let (d3w, d3r) = if o.quad.a3 != 0.0 && n <= MAX_CUBIC_DURATION {
            let f3 = d3_frac_bits(n);
            let w = round_grid(6.0 * o.quad.a3, f3);
            (w, w as f64 / scale(f3))
        } else {
            (0, 0.0)
        };
        let d2 = 2.0 * o.quad.a2 + 6.0 * o.quad.a3;
        let f2 = d2_frac_bits(n);
        let d2w = round_grid(d2, f2);
        let d2r = d2w as f64 / scale(f2);
        let nf = f64::from(n);
        let c2 = nf * (nf - 1.0) / 2.0;
        let c3 = c2 * (nf - 2.0) / 3.0;
        let d1 = (o.end_ideal - p - c2 * d2r - c3 * d3r) / nf;
        let f1 = d1_frac_bits(n);
        let w = WireSegment {
            duration: n,
            d1: round_grid(d1, f1),
            d2: d2w,
            d3: d3w,
        };
        if d3w != 0 {
            self.cubics += 1;
        }
        let moving = !o.parts.iter().all(|(q, _, _)| q.flat());
        self.push(w, Some(o.end_ideal), moving)
    }

    /// Emit the open segment as the stream's end: a linear deceleration to
    /// rest onto `target` (the move's whole-microstep target).
    pub fn close_at_rest(&mut self, target: RawPosition) -> Result<(), GenError> {
        let open = self.open.take();
        let moving = target != self.tail
            || open
                .as_ref()
                .is_some_and(|o| !o.parts.iter().all(|(q, _, _)| q.flat()));
        let n = open.map_or(1, |o| o.n.max(1)) as u32;
        let nf = f64::from(n);
        let dist = (target - self.tail) as f64 / ONE as f64;
        // pos(n) = P + n d1 + C(n,2) d2 with d1 = -n d2: = P - n(n+1)/2 d2.
        let d2 = -2.0 * dist / (nf * (nf + 1.0));
        let f2 = d2_frac_bits(n);
        let d2w = round_grid(d2, f2);
        // d1 = -n d2 at the internal scale, rounded to d1's grid (as
        // `decel_to_rest`): the next delta is within half a d1 quantum of 0.
        let shift = f2 - d1_frac_bits(n);
        let nd2 = i128::from(n) * i128::from(d2w);
        let half = if shift == 0 { 0 } else { 1i128 << (shift - 1) };
        let d1 = -((nd2 + half) >> shift);
        let w = WireSegment {
            duration: n,
            d1: d1 as i64,
            d2: d2w,
            d3: 0,
        };
        self.push(w, Some(raw_f64(target)), moving)
    }

    fn push(
        &mut self,
        w: WireSegment,
        ideal_end: Option<f64>,
        moving: bool,
    ) -> Result<(), GenError> {
        let seg = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        validate(self.tail, &seg).map_err(|e| GenError(format!("segment {w:?}: {e:?}")))?;
        let (d1, _, _) = seg
            .internal()
            .map_err(|e| GenError(format!("segment {w:?}: {e:?}")))?;
        // Per-tick delta of step j (0-based): d1 + j d2 + C(j,2) d3.
        let v0 = d1 as f64 / ONE as f64;
        let d2 = w.d2 as f64 / scale(d2_frac_bits(w.duration));
        let d3 = w.d3 as f64 / scale(d3_frac_bits(w.duration));
        let v = |j: f64| v0 + j * d2 + j * (j - 1.0) / 2.0 * d3;
        let last = f64::from(w.duration) - 1.0;
        let mut peak = v0.abs().max(v(last).abs());
        if d3 != 0.0 {
            let j = 0.5 - d2 / d3;
            if j > 0.0 && j < last {
                peak = peak.max(v(j).abs());
            }
        }
        if peak > self.cap || peak >= (D1_LIMIT / ONE) as f64 {
            return Err(GenError(format!(
                "{peak:.2} microsteps per motion tick exceeds the limit {:.2}",
                self.cap
            )));
        }
        let end = end_state(self.tail, &seg).map_err(|e| GenError(format!("{e:?}")))?;
        self.tail = end.position;
        if let Some(i) = ideal_end {
            self.worst_end_error = self.worst_end_error.max((raw_f64(self.tail) - i).abs());
        }
        self.out.push_back(w);
        self.emitted += 1;
        self.moving += u64::from(moving);
        Ok(())
    }

    /// First sample of the open (not yet emitted) segment.
    pub fn open_first(&self) -> Option<u64> {
        match (&self.open, &self.stage) {
            (Some(o), _) => Some(o.k_first),
            (None, Some(s)) if s.fit.waiting() > 0 => Some(s.fit.k0 + 1),
            _ => None,
        }
    }

    /// Samples given but not emitted yet.
    pub fn open_samples(&self) -> u64 {
        let fit = self.stage.as_ref().map_or(0, |s| s.fit.waiting());
        self.open.as_ref().map_or(0, |o| o.n) + fit
    }
}

fn scale(bits: u32) -> f64 {
    f64::from(2u32).powi(bits as i32)
}

fn round_grid(x: f64, bits: u32) -> i64 {
    (x * scale(bits)).round() as i64
}

/// Raw position as microsteps (f64).
pub fn raw_f64(r: RawPosition) -> f64 {
    let whole = (r >> kiseki_motion_eval::FRAC_BITS) as f64;
    let frac = (r & (i128::from(ONE) - 1)) as f64 / ONE as f64;
    whole + frac
}

/// Generation for every motor of one device (they share the samples).
#[derive(Debug, Clone)]
pub struct DeviceGen {
    /// Next sample index not yet given to the motors (samples count from 1:
    /// sample 1 happens at the stream's start tick).
    pub next_k: u64,
    /// Motors (machine motor index, generator).
    pub motors: Vec<(usize, MotorGen)>,
    /// The run's end, while a stage has samples before it to evaluate.
    closing: Option<Closing>,
}

/// The end of a run that waits for a stage ([`DeviceGen::close_rest`]).
#[derive(Debug, Clone)]
struct Closing {
    /// The sample after the last interval, and its grid.
    kb: u64,
    grid: SampleGrid,
    targets: Vec<RawPosition>,
    /// A motor's last segment had to go out already
    /// ([`DeviceGen::close_due`]).
    early: bool,
}

impl DeviceGen {
    /// A device whose motors stand, before sample 1.
    pub fn new(motors: Vec<(usize, MotorGen)>) -> Self {
        Self {
            next_k: 1,
            motors,
            closing: None,
        }
    }

    /// Give piece `p` to every motor; the last piece of a run gets at least
    /// one sample and is closed at rest onto `rest_targets` (per motor, in
    /// order). Returns the samples given.
    pub fn add(
        &mut self,
        p: &Piece,
        grid: &SampleGrid,
        rest_targets: Option<&[RawPosition]>,
    ) -> Result<u64, GenError> {
        let ka = self.next_k;
        let mut kb = grid.first_at_or_after(p.t1(), ka);
        if rest_targets.is_some() {
            kb = kb.max(ka + 1);
        }
        for (_, m) in &mut self.motors {
            let map = m.map;
            let quad = |k| piece_quad(&map, p, grid, k);
            if rest_targets.is_some() {
                m.add_closing(ka, kb, grid, quad)?;
            } else {
                m.add_interval(ka, kb, grid, quad)?;
            }
        }
        match rest_targets {
            Some(t) => self.close_rest(kb, grid, t)?,
            None => self.next_k = kb,
        }
        Ok(self.next_k - ka)
    }

    /// End every motor on its target after the run's last interval (up to
    /// sample `kb`). With a stage on the device this waits until
    /// [`Self::advance`] has evaluated it: only then is known whether the
    /// motors, which share their samples, have to stand a little longer.
    pub(crate) fn close_rest(
        &mut self,
        kb: u64,
        grid: &SampleGrid,
        targets: &[RawPosition],
    ) -> Result<(), GenError> {
        if targets.len() != self.motors.len() {
            return Err(GenError(
                "no rest target for a motor of the device".to_string(),
            ));
        }
        let staged = self.motors.iter().any(|(_, m)| m.stage.is_some());
        for ((_, m), &t) in self.motors.iter_mut().zip(targets) {
            if let Some(st) = &mut m.stage {
                let _ = st.base.close_at_rest(t);
                st.base.out.clear();
                if let Some(iv) = st.todo.back_mut() {
                    iv.last = true;
                }
            } else if staged {
                m.final_open = true;
            } else {
                m.close_at_rest(t)?;
            }
        }
        self.next_k = kb;
        self.closing = staged.then(|| Closing {
            kb,
            grid: *grid,
            targets: targets.to_vec(),
            early: false,
        });
        Ok(())
    }

    /// Every segment up to the run's end is made (false only while a stage
    /// has a run's last samples to evaluate).
    pub(crate) fn closed(&self) -> bool {
        self.closing.is_none()
    }

    /// Evaluate the stages for the samples that are `due`. When that ends a
    /// run: the samples the motors stand after its last move, else `None`.
    pub(crate) fn advance(
        &mut self,
        due: impl Fn(u64) -> bool,
        time: &mut crate::offset::EvalTime,
    ) -> Result<Option<u64>, GenError> {
        for (_, m) in &mut self.motors {
            m.advance(&due, time)?;
        }
        let ended = self
            .motors
            .iter()
            .filter_map(|(_, m)| m.stage.as_ref())
            .try_fold(0, |a: u64, st| Some(a.max(st.ended?)));
        let (Some(mut settle), Some(c)) = (ended, self.closing.take_if(|_| ended.is_some())) else {
            return Ok(None);
        };
        if c.early {
            settle = settle.max(CLOSE_SAMPLES);
        }
        for ((_, m), &t) in self.motors.iter_mut().zip(&c.targets) {
            m.close_rest(c.kb, settle, &c.grid, t, time)?;
        }
        self.next_k = c.kb + settle;
        Ok(Some(settle))
    }

    /// Emit every open segment whose first sample is `due`, so the device
    /// gets it in time. A motor whose last segment is due while the run's
    /// end still waits for a stage gets it now, at rest on its target; the
    /// end then comes with a segment in which every motor stands.
    pub(crate) fn close_due(&mut self, due: impl Fn(u64) -> bool) -> Result<(), GenError> {
        for (j, (_, m)) in self.motors.iter_mut().enumerate() {
            if !m.final_open {
                m.close_due(&due)?;
            } else if let Some(c) = &mut self.closing
                && let Some(&t) = c.targets.get(j)
                && m.open_first().is_some_and(&due)
            {
                m.close_at_rest(t)?;
                m.final_open = false;
                c.early = true;
            }
        }
        Ok(())
    }

    /// Close every motor's open segment (end of a commit batch).
    pub fn close_all(&mut self) -> Result<(), GenError> {
        for (_, m) in &mut self.motors {
            m.close()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use kiseki_motion_eval::state_after;

    /// The streaming fit of a sine on a line with a corner, however the
    /// samples are cut into calls: every sample in one segment, within the
    /// tolerance plus the carried rounding, each segment starting where the
    /// one before ended; and a line is one segment.
    #[test]
    fn the_streaming_fit_keeps_the_tolerance_across_calls() {
        let lim = FitLimits::new(0.1, 1 << 24, 3.0);
        let ideal = |k: u64| {
            let x = k as f64;
            let line = if k < 1500 { 0.8 * x } else { 2400.0 - 0.8 * x };
            line + 2.0 * (x / 13.0).sin()
        };
        let mut runs = Vec::new();
        for chunk in [1u64, 7, 256, 3000] {
            let mut f = Fitter::default();
            let mut p = ideal(0);
            f.start(0, p);
            let (mut next, mut segs, mut k) = (1, Vec::new(), 0);
            while next <= 3000 {
                let to = (next + chunk).min(3001);
                f.extend((next..to).map(ideal));
                next = to;
                loop {
                    let g = match f.next_segment(p, &lim) {
                        Some(g) => g,
                        None if next > 3000 => match f.flush() {
                            Some(g) => g,
                            None => break,
                        },
                        None => break,
                    };
                    assert_eq!(g.k_first, k + 1);
                    for i in 1..=g.n {
                        let t = i as f64;
                        let y = p + t * (g.c[0] + t * (g.c[1] + t * g.c[2]));
                        let e = (y - ideal(k + i)).abs();
                        // One sample goes to its ideal exactly.
                        assert!(e <= 0.1 + 1e-9, "{chunk}: {e} at {}", k + i);
                    }
                    k += g.n;
                    p = ideal(k);
                    segs.push(g.n);
                }
            }
            assert_eq!(k, 3000, "chunk {chunk}");
            assert_eq!(f.waiting(), 0);
            runs.push(segs.len());
        }
        println!("segments by chunk: {runs:?}");
        let (lo, hi) = (runs.iter().min().unwrap(), runs.iter().max().unwrap());
        assert!(hi - lo <= hi / 10, "{runs:?}");

        let mut f = Fitter::default();
        f.start(0, 0.5);
        for k in 1..=5000u64 {
            f.extend(std::iter::once(0.5 + 0.7 * k as f64));
            assert!(f.next_segment(0.5, &lim).is_none());
        }
        assert_eq!(f.flush().unwrap().n, 5000);
    }

    /// A motor along a polyline of `chords` pieces of `len` samples with
    /// alternating per-sample velocities `v[0]`, `v[1]`: the generator's
    /// segments, evaluated, against the ideal (worst |error|, peak delta).
    fn zigzag(fit: FitOptions, tol: f64, cap: f64, v: [f64; 2], len: u64) -> (usize, f64, f64) {
        let map = MotorMap {
            c: [1.0, 0.0, 0.0, 0.0],
            base: 0.5,
        };
        let start = map.target([0.0; 4]);
        let mut g = MotorGen::new(map, start, tol, 1 << 24, cap);
        g.fit = fit;
        // Ideal position at sample k (sample 0 = start, 0.5).
        let ideal = |k: f64| -> f64 {
            let mut p = 0.5;
            let mut left = k;
            let mut i = 0;
            while left > 0.0 {
                let d = left.min(len as f64);
                p += d * v[i % 2];
                left -= d;
                i += 1;
            }
            p
        };
        let chords = 40;
        for c in 0..chords {
            let ka = 1 + c * len;
            g.add_with(ka, ka + len, |k| Quad {
                k0: k,
                a0: ideal(k as f64),
                a1: v[(c % 2) as usize],
                a2: 0.0,
                a3: 0.0,
            })
            .unwrap();
        }
        g.close().unwrap();
        let (mut pos, mut k, mut worst, mut peak) = (start, 0u64, 0.0f64, 0.0f64);
        for w in &g.out {
            let s = Segment {
                duration: w.duration,
                d1: w.d1,
                d2: w.d2,
                d3: w.d3,
            };
            let mut prev = raw_f64(pos);
            for j in 1..=w.duration {
                let p = raw_f64(state_after(pos, &s, j).unwrap().position);
                worst = worst.max((p - ideal((k + u64::from(j)) as f64)).abs());
                peak = peak.max((p - prev).abs());
                prev = p;
            }
            pos = end_state(pos, &s).unwrap().position;
            k += u64::from(w.duration);
        }
        assert_eq!(k, chords * len);
        (g.out.len(), worst, peak)
    }

    /// Segments over samples where the motor stands are emitted but not
    /// counted as moving; a segment with any motion in it is.
    #[test]
    fn standing_segments_are_not_counted_as_moving() {
        let map = MotorMap {
            c: [1.0, 0.0, 0.0, 0.0],
            base: 0.5,
        };
        let mut g = MotorGen::new(map, map.target([0.0; 4]), 0.1, 1 << 20, 25.0);
        let flat = |k| Quad {
            k0: k,
            a0: 0.5,
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
        };
        // Five standing stretches, each cut (as the queue's half-horizon
        // rule cuts them).
        for s in 0..5u64 {
            g.add_with(1 + 100 * s, 101 + 100 * s, flat).unwrap();
            g.close().unwrap();
        }
        assert_eq!((g.emitted, g.moving), (5, 0));
        // A ramp from rest: moving.
        g.add_with(501, 601, |k| Quad {
            k0: k,
            a0: 0.5 + 0.001 * ((k - 500) as f64).powi(2),
            a1: 0.002 * (k - 500) as f64 + 0.001,
            a2: 0.001,
            a3: 0.0,
        })
        .unwrap();
        g.close().unwrap();
        assert!(
            g.moving >= 1 && g.emitted - g.moving == 5,
            "{} {}",
            g.emitted,
            g.moving
        );
        // Standing at the end, closed at rest where it stands: not moving.
        let mut h = MotorGen::new(map, map.target([0.0; 4]), 0.1, 1 << 20, 25.0);
        h.add_with(1, 51, flat).unwrap();
        h.close_at_rest(map.target([0.0; 4])).unwrap();
        assert_eq!((h.emitted, h.moving), (1, 0));
    }

    #[test]
    fn corners_below_the_tolerance_need_no_kink_segment() {
        // 0.01 µstep/sample velocity step every 21 samples (a gentle
        // polyline): the generator before needs a segment every few chords.
        let v = [0.76, 0.75];
        let (old, old_worst, _) = zigzag(FitOptions::LEGACY, 0.1, 25.0, v, 21);
        let (new, worst, _) = zigzag(FitOptions::DEFAULT, 0.1, 25.0, v, 21);
        assert!(old_worst <= 0.1 + KINK_TOLERANCE + 1e-3, "{old_worst}");
        assert!(worst <= 0.1 + KINK_TOLERANCE + 1e-3, "{worst}");
        assert!(new * 3 < old, "{new} vs {old} segments");
    }

    #[test]
    fn fitted_segments_stay_below_the_step_cap() {
        // Velocities just under the cap: a fit across the corners would
        // overshoot it, so the generator keeps them apart (and never fails).
        let cap = 8.0;
        let (_, worst, peak) = zigzag(FitOptions::DEFAULT, 0.25, cap, [7.995, 7.6], 30);
        assert!(peak <= cap, "{peak}");
        assert!(worst <= 0.25 + KINK_TOLERANCE + 1e-3, "{worst}");
    }

    #[test]
    fn cubic_peak_step_and_max_diff_match_sampling() {
        let q = Quad {
            k0: 10,
            a0: 1.0,
            a1: 0.3,
            a2: -0.01,
            a3: 2e-4,
        };
        let o = Quad {
            k0: 5,
            a0: 0.0,
            a1: 0.25,
            a2: 0.0,
            a3: 0.0,
        };
        let (ka, kb) = (12u64, 90u64);
        let sampled = (ka..=kb)
            .map(|k| (q.at(k) - o.at(k)).abs())
            .fold(0.0, f64::max);
        let bound = q.max_diff(&o, ka, kb);
        assert!(
            bound >= sampled - 1e-12 && bound <= sampled + 0.01,
            "{bound} {sampled}"
        );
        let n = 80;
        let steps = (0..n)
            .map(|x| (q.at(q.k0 + x + 1) - q.at(q.k0 + x)).abs())
            .fold(0.0, f64::max);
        assert!(
            (q.peak_step(n) - steps).abs() < 0.01,
            "{} {steps}",
            q.peak_step(n)
        );
        assert!(q.peak_step(n) >= steps - 1e-12);
    }

    struct Lcg(u64);
    impl Lcg {
        fn f(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Pieces `(len, v, a)` (per-sample velocity and acceleration at the
    /// piece's start, positions continuous at the piece ends, velocity
    /// jumps = corners) through a generator: the emitted segments, every
    /// one through `validate` and every tick through the evaluator, against
    /// the ideal. Returns (segments, cubics, longest cubic, worst error,
    /// peak step).
    fn run_pieces(
        fit: FitOptions,
        tol: f64,
        cap: f64,
        pieces: &[(u64, f64, f64)],
    ) -> Result<(usize, u64, u32, f64, f64), String> {
        let map = MotorMap {
            c: [1.0, 0.0, 0.0, 0.0],
            base: 0.5,
        };
        let start = map.target([0.0; 4]);
        let mut g = MotorGen::new(map, start, tol, 1 << 24, cap);
        g.fit = fit;
        let mut table = vec![]; // (first sample, position one before, v, a)
        let (mut k, mut p) = (1u64, 0.5f64);
        for &(len, v, a) in pieces {
            let p0 = p;
            table.push((k, p0, v, a));
            let ks = k;
            g.add_with(k, k + len, move |kk| {
                let i = (kk - (ks - 1)) as f64;
                Quad {
                    k0: kk,
                    a0: p0 + v * i + a * i * i,
                    a1: v + 2.0 * a * i,
                    a2: a,
                    a3: 0.0,
                }
            })
            .map_err(|e| e.0)?;
            p = p0 + v * len as f64 + a * (len * len) as f64;
            k += len;
        }
        g.close().map_err(|e| e.0)?;
        let ideal = |kk: u64| -> f64 {
            let (ks, p0, v, a) = table[table.partition_point(|t| t.0 <= kk) - 1];
            let i = (kk - (ks - 1)) as f64;
            p0 + v * i + a * i * i
        };
        let (mut pos, mut kk, mut worst, mut peak, mut longest) = (start, 0u64, 0.0f64, 0.0f64, 0);
        for w in &g.out {
            let s = Segment {
                duration: w.duration,
                d1: w.d1,
                d2: w.d2,
                d3: w.d3,
            };
            kiseki_motion_eval::validate(pos, &s).map_err(|e| format!("validate {e:?}"))?;
            if w.d3 != 0 {
                longest = longest.max(w.duration);
            }
            let mut prev = raw_f64(pos);
            for j in 1..=w.duration {
                let q = raw_f64(state_after(pos, &s, j).unwrap().position);
                worst = worst.max((q - ideal(kk + u64::from(j))).abs());
                peak = peak.max((q - prev).abs());
                prev = q;
            }
            pos = end_state(pos, &s).unwrap().position;
            kk += u64::from(w.duration);
        }
        Ok((g.out.len(), g.cubics, longest, worst, peak))
    }

    /// Random polylines of constant-acceleration pieces (1 to 400 samples,
    /// velocity jumps up to 0.5 µstep/tick, tolerances 0, 0.1 and 0.25,
    /// step caps 2.95, 7.95 and 15.95), seeded: every emitted segment is
    /// valid for the device, every tick is within `tol + KINK_TOLERANCE`
    /// plus rounding of the ideal and under the step cap. A job the
    /// generator cannot carry (an unphysical corner at a velocity near the
    /// cap) may fail only where the exact generator fails too.
    #[test]
    fn fuzzed_polylines_stay_valid_within_the_bound_and_the_cap() {
        let mut r = Lcg(12345);
        let (mut cubics, mut ran, mut fail_default, mut fail_legacy) = (0, 0, 0, 0);
        for case in 0..450 {
            let tol = [0.0, 0.1, 0.25][case % 3];
            let cap = [2.95, 7.95, 15.95][(case / 3) % 3];
            let n = 5 + (r.f() * 60.0) as usize;
            let mut pieces = vec![];
            let mut v = r.f() * cap * 0.9;
            for _ in 0..n {
                let len = 1 + (r.f().powi(3) * 400.0) as u64;
                let jump = if r.f() < 0.5 {
                    (r.f() - 0.5) * 0.05
                } else {
                    r.f() - 0.5
                };
                let vmax = 0.995 * cap;
                v = (v + jump).clamp(-vmax, vmax);
                let target = ((r.f() * 2.0 - 1.0) * vmax).clamp(-vmax, vmax);
                let a = (target - v) / (2.0 * len as f64) * r.f();
                pieces.push((len, v, a));
                v = (v + 2.0 * a * len as f64).clamp(-vmax, vmax);
            }
            if !pieces.iter().all(|&(len, v, a)| {
                (0..len).all(|i| (v + a * (2.0 * i as f64 + 1.0)).abs() <= 0.995 * cap)
            }) {
                continue;
            }
            ran += 1;
            let legacy = run_pieces(FitOptions::LEGACY, tol, cap, &pieces);
            fail_legacy += u32::from(legacy.is_err());
            match run_pieces(FitOptions::DEFAULT, tol, cap, &pieces) {
                Err(e) => {
                    assert!(legacy.is_err(), "case {case}: only the fit fails: {e}");
                    fail_default += 1;
                }
                Ok((_, c, longest, worst, peak)) => {
                    cubics += c;
                    assert!(longest <= FIT_CUBIC_MAX as u32, "case {case}: {longest}");
                    let bound = tol + KINK_TOLERANCE + 2e-3;
                    assert!(
                        worst <= bound,
                        "case {case} tol {tol}: {worst} > {bound} legacy {legacy:?}"
                    );
                    assert!(peak <= cap, "case {case}: step {peak} > cap {cap}");
                }
            }
        }
        println!(
            "{ran} jobs, {cubics} cubics, failures: default {fail_default}, legacy {fail_legacy}"
        );
        assert!(ran > 300 && cubics > 100, "{ran} jobs, {cubics} cubics");
        assert!(fail_default <= fail_legacy);
    }

    /// A smooth dense stretch longer than the cap (256 pieces of 200
    /// samples along a cubic): the cubics stop at `FIT_CUBIC_MAX` samples
    /// and the trajectory stays within the bound.
    #[test]
    fn a_cubic_never_exceeds_the_fit_cap() {
        let f = |t: f64| 0.5 + 1.0 * t + 1e-5 * t * t + 1e-10 * t * t * t;
        let map = MotorMap {
            c: [1.0, 0.0, 0.0, 0.0],
            base: 0.5,
        };
        let start = map.target([0.0; 4]);
        let mut g = MotorGen::new(map, start, 0.25, 1 << 24, 8.0);
        let (len, pieces) = (200u64, 600u64);
        for c in 0..pieces {
            let ka = 1 + c * len;
            g.add_with(ka, ka + len, |k| {
                let t = k as f64;
                Quad {
                    k0: k,
                    a0: f(t),
                    a1: 1.0 + 2e-5 * t + 3e-10 * t * t,
                    a2: 1e-5 + 3e-10 * t,
                    a3: 0.0,
                }
            })
            .unwrap();
        }
        g.close().unwrap();
        let (mut pos, mut k, mut worst, mut longest) = (start, 0u64, 0.0f64, 0u32);
        for w in &g.out {
            let s = Segment {
                duration: w.duration,
                d1: w.d1,
                d2: w.d2,
                d3: w.d3,
            };
            kiseki_motion_eval::validate(pos, &s).unwrap();
            if w.d3 != 0 {
                longest = longest.max(w.duration);
            }
            for j in 1..=w.duration {
                let q = raw_f64(state_after(pos, &s, j).unwrap().position);
                worst = worst.max((q - f((k + u64::from(j)) as f64)).abs());
            }
            pos = end_state(pos, &s).unwrap().position;
            k += u64::from(w.duration);
        }
        println!(
            "{} segments, {} cubic, longest {longest}, worst {worst}",
            g.out.len(),
            g.cubics
        );
        assert!(g.cubics > 0 && longest as u64 <= FIT_CUBIC_MAX, "{longest}");
        assert!(
            longest as u64 > FIT_CUBIC_MAX / 2,
            "no cubic near the cap: {longest}"
        );
        assert!(worst <= 0.25 + KINK_TOLERANCE + 2e-3, "{worst}");
    }
}
