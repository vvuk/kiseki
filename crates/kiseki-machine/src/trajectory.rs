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
//! zero error at tolerance 0 when the ratio is exactly constant; a ratio
//! that varies by slicer rounding merges within the tolerance.
//!
//! **Cubic fit** ([`FitOptions::cubic`], user decision 2026-11-30, the
//! "hybrid" of 2026-11-27): where no quadratic covers the open segment and
//! the next piece, one cubic through the ideal one sample before, at a
//! third, at two thirds and at the new last sample is tried under the same
//! check. A stretch is "dense" exactly when this happens: the pieces are
//! too short or turn too much for one quadratic (fine-chord arcs, the
//! corners of a polyline, a shaped corner's impulse steps). The cubic
//! spans at most `MAX_CUBIC_DURATION` samples (and `max_chunk`,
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
        if kb - k0 < 3 || kb - k0 > u64::from(MAX_CUBIC_DURATION) {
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
            worst_end_error: 0.0,
            kinks: 0,
            merged: 0,
            cubics: 0,
            fit: FitOptions::DEFAULT,
            open: None,
        }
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
                self.push(w, Some(q.at(k)))?;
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
        self.push(w, Some(o.end_ideal))
    }

    /// Emit the open segment as the stream's end: a linear deceleration to
    /// rest onto `target` (the move's whole-microstep target).
    pub fn close_at_rest(&mut self, target: RawPosition) -> Result<(), GenError> {
        let n = self.open.take().map_or(1, |o| o.n.max(1)) as u32;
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
        self.push(w, Some(raw_f64(target)))
    }

    fn push(&mut self, w: WireSegment, ideal_end: Option<f64>) -> Result<(), GenError> {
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
        Ok(())
    }

    /// First sample of the open (not yet emitted) segment.
    pub fn open_first(&self) -> Option<u64> {
        self.open.as_ref().map(|o| o.k_first)
    }

    /// Samples given but not emitted yet.
    pub fn open_samples(&self) -> u64 {
        self.open.as_ref().map_or(0, |o| o.n)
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
}

impl DeviceGen {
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
            for (_, m) in &mut self.motors {
                m.close()?;
            }
        }
        for (_, m) in &mut self.motors {
            m.add(p, grid, ka, kb)?;
        }
        if let Some(t) = rest_targets {
            for ((_, m), &t) in self.motors.iter_mut().zip(t) {
                m.close_at_rest(t)?;
            }
        }
        self.next_k = kb;
        Ok(kb - ka)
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
}
