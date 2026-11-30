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
//! most one tick). Such a difference above [`KINK_TOLERANCE`] gets its own
//! 1-sample segment, after which the piece is exact; below it, it is
//! spread over the segment as above. So every sample is within
//! `KINK_TOLERANCE` (plus rounding) of the ideal.
//!
//! **Merging** (per motor, `tolerance` µsteps): the open segment takes the
//! next piece when one quadratic — through the ideal one sample before the
//! segment, the ideal at its middle sample and at its new last sample —
//! stays within `tolerance` of every piece it would cover (each check is
//! exact: the difference of two quadratics over a sample range). So a motor
//! whose motion depends only on the path distance (the extruder at a
//! constant extrusion ratio, Z in vase mode, a standing motor) gets one
//! segment per constant-acceleration stretch across move boundaries, with
//! zero error at tolerance 0 when the ratio is exactly constant; a ratio
//! that varies by slicer rounding merges within the tolerance. The
//! deviation from the ideal is at most `tolerance` plus the anchoring and
//! rounding bounds above (it never accumulates: every segment ends on the
//! ideal).
//!
//! **End.** The last piece of a run is never merged; it becomes a linear
//! decel-to-rest segment onto the motor's whole-microstep target (aimed at
//! the middle of the microstep), built like `decel_to_rest`, so the device
//! accepts it as the end of the stream (`END_D1_TOLERANCE`).

use crate::lookahead::Piece;
use kiseki_motion_eval::{
    D1_LIMIT, MAX_DURATION, ONE, RawPosition, Segment, d1_frac_bits, d2_frac_bits, end_state,
    validate,
};
use kiseki_proto::WireSegment;
use std::collections::VecDeque;

/// Largest position step (µsteps) left inside a segment where a piece
/// starts with a velocity step between two samples; above it a 1-sample
/// segment takes the step (see "Corners" in the module docs).
pub const KINK_TOLERANCE: f64 = 0.01;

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

/// `a0 + a1 (k - k0) + a2 (k - k0)²`, µsteps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quad {
    pub(crate) k0: u64,
    pub(crate) a0: f64,
    pub(crate) a1: f64,
    pub(crate) a2: f64,
}

impl Quad {
    fn at(&self, k: u64) -> f64 {
        let i = k as f64 - self.k0 as f64;
        self.a0 + self.a1 * i + self.a2 * i * i
    }

    /// Max |self - other| over samples `ka..=kb`.
    fn max_diff(&self, o: &Quad, ka: u64, kb: u64) -> f64 {
        let d = |k: f64| {
            let i = k - self.k0 as f64;
            let j = k - o.k0 as f64;
            (self.a0 + self.a1 * i + self.a2 * i * i) - (o.a0 + o.a1 * j + o.a2 * j * j)
        };
        let (fa, fb) = (ka as f64, kb as f64);
        let mut m = d(fa).abs().max(d(fb).abs());
        // Vertex of the difference (a quadratic in k).
        let a2 = self.a2 - o.a2;
        if a2.abs() > 0.0 {
            let a1 = (self.a1 - 2.0 * self.a2 * self.k0 as f64) - (o.a1 - 2.0 * o.a2 * o.k0 as f64);
            let kv = -a1 / (2.0 * a2);
            if kv > fa && kv < fb {
                m = m.max(d(kv).abs());
            }
        }
        m
    }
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
}

/// Most pieces one merged segment may cover.
const MAX_PARTS: usize = 256;

impl Open {
    /// The quadratic through the ideal one sample before the segment, the
    /// ideal at its middle and at its last sample if it took `q` over
    /// `ka..=kb`; `None` when that stays further than `tol` from any
    /// covered piece.
    fn fit_with(&self, q: &Quad, ka: u64, kb: u64, tol: f64) -> Option<Quad> {
        let (first, f0, _) = self.parts.first()?;
        let k0 = f0 - 1;
        let a0 = first.at(k0);
        let n = (kb - k0) as f64;
        let m_k = k0 + (kb - k0) / 2;
        let ideal = |k: u64| -> f64 {
            if k >= ka {
                return q.at(k);
            }
            self.parts
                .iter()
                .find(|(_, a, b)| k >= *a && k <= *b)
                .map_or(q.at(k), |(p, _, _)| p.at(k))
        };
        let (m, ym, ye) = ((m_k - k0) as f64, ideal(m_k) - a0, q.at(kb) - a0);
        if m < 1.0 || m >= n {
            return None;
        }
        // B m + C m² = ym, B n + C n² = ye.
        let c = (ye / n - ym / m) / (n - m);
        let b = ym / m - c * m;
        let cand = Quad {
            k0,
            a0,
            a1: b,
            a2: c,
        };
        let ok = self
            .parts
            .iter()
            .map(|(p, a, b)| cand.max_diff(p, *a, *b))
            .chain(std::iter::once(cand.max_diff(q, ka, kb)))
            .all(|d| d <= tol);
        ok.then_some(cand)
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
                    && let Some(cand) = o.fit_with(&q, k, k + take - 1, self.tolerance)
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
            let back = q.a0 - q.a1 + q.a2; // q one sample before k
            if (raw_f64(self.tail) - back).abs() > KINK_TOLERANCE && kb - k >= 2 {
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
            });
            k += take;
        }
        Ok(())
    }

    /// Emit the open segment (if any).
    pub fn close(&mut self) -> Result<(), GenError> {
        let Some(o) = self.open.take() else {
            return Ok(());
        };
        let n = o.n as u32;
        let p = raw_f64(self.tail);
        let d2 = 2.0 * o.quad.a2;
        let f2 = d2_frac_bits(n);
        let d2w = round_grid(d2, f2);
        let d2r = d2w as f64 / scale(f2);
        let nf = f64::from(n);
        let d1 = (o.end_ideal - p - nf * (nf - 1.0) / 2.0 * d2r) / nf;
        let f1 = d1_frac_bits(n);
        let w = WireSegment {
            duration: n,
            d1: round_grid(d1, f1),
            d2: d2w,
            d3: 0,
        };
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
        let v0 = d1 as f64 / ONE as f64;
        let d2 = w.d2 as f64 / scale(d2_frac_bits(w.duration));
        let v1 = v0 + (f64::from(w.duration) - 1.0) * d2;
        let peak = v0.abs().max(v1.abs());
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
