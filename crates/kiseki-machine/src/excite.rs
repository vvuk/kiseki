// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The resonance measurement's excitation: a chirped triangle wave of acceleration on one axis,
//! emitted straight into the per-motor segment generators (no lookahead, no
//! shaping).
//!
//! **Waveform.** The commanded acceleration of the axis is piecewise linear
//! between *knots*: the half-period boundaries `t_k` of a linear chirp
//! `f(t) = f_min + r t` (`r` = [`SWEEP_RATE`]), where the phase
//! `∫ f = f_min t + r t² / 2` reaches `k / 2`. At knot `k` the acceleration is
//! `(-1)^k M_k`, `M_k = env_k a(f_k)`: [`accel_law`] at the local frequency,
//! ramped from and to 0 over the first and the last [`RAMP_HALF_PERIODS`].
//! Between two knots the acceleration is linear, so the position is exactly
//! one cubic; at emission a half period longer than [`PIECE_MAX`] is cut
//! into equal pieces (the same cubic). Velocity and position are integrated
//! exactly from knot to knot ([`Knot::v`], [`Knot::p`]).
//!
//! **Closing.** After the last sweep knot the acceleration is 0 but the
//! velocity and the position carry a small residue (the amplitude changes
//! between knots move the knot velocities by `±τ ΔM / 2`, alternating). Four
//! more linear pieces of length `T` with knot values `A1, 0, A2, 0` bring
//! both to exactly 0 ([`close_pieces`]): the sweep ends at rest at its start.
//! A stop ([`Schedule::stop_after`]) instead ramps `M` to 0 over one period
//! from the first knot not yet committed and zeroes the velocity with two
//! pieces `0 -> A -> 0`: the axis ends at rest where that leaves it (position
//! known). From a knot of the ramp-up, whose velocity is not 0, the stop
//! travels further than the sweep does (up to 2.4 mm more, and 1.34x its
//! peak velocity, on the default sweep).
//!
//! **Glide** ([`Glide`], [`Schedule::gliding`]). Under the shaking the axis
//! may travel slowly back and forth, so that it is hardly ever at rest and
//! friction pulls steadily one way instead of holding it. The glide is a
//! second piecewise-linear acceleration, added to the chirp's: the sum has a
//! knot wherever either has one, so every piece is still exactly one cubic.
//! Each knot also carries the glide's own acceleration and velocity
//! ([`Knot::ga`], [`Knot::gv`]). With `q` = [`Glide::unit`], a turn is in the
//! middle of `4q` at the full acceleration, and between two turns the
//! acceleration changes sign over `2q`, at the highest speed: a third of the
//! time from turn to turn (`6q`), which takes the glide's harmonics from
//! 5 Hz on below 3 % of its acceleration. It starts at rest in the middle of
//! its travel with half a pass, makes an even number of passes and returns with
//! half a pass; without the room for that it starts and ends at one end of
//! its travel ([`Glide::centred`]). The chirp
//! starts late by what the passes take longer than it, so both end together.
//! A stop ends each of the two on its own from its own part of the state
//! ([`glide_stop`]); the tail is their sum, and the accelerations of the two
//! together stay within the cap because each stays within its share.
//!
//! **Bounds** ([`preflight`]): every one is computed before anything moves,
//! from the whole schedule and from the stop begun at every one of its
//! knots ([`Schedule::stop_bounds`]); see the proposal's section 15 for the
//! figures.

use crate::trajectory::{GenError, Quad, SampleGrid};
use kiseki_motion_eval::RawPosition;

/// Chirp rate, Hz per second (5 to 130 Hz: 62.5 s).
pub const SWEEP_RATE: f64 = 2.0;
/// Floor of the acceleration law, mm/s² (never above the cap).
pub const ACCEL_LO: f64 = 1000.0;
/// Half periods over which the amplitude ramps from and to 0 (3 periods;
/// an even count keeps the steady knots' velocities at 0).
pub const RAMP_HALF_PERIODS: usize = 6;
/// Longest piece emitted, s.
pub const PIECE_MAX: f64 = 0.020;
/// Shortest closing or stopping piece, s.
const CLOSE_MIN: f64 = 0.025;
/// Longest interval between two knots while only the glide moves, s (that of
/// the lowest frequency): a stop starts from a knot.
const LEAD_MAX: f64 = 0.1;
/// Two knots closer than this are one, s.
const SAME: f64 = 1e-9;
/// The glide's top speed is at least this many times the speed the shaking
/// alone reaches (`accel-per-hz / 8`): then the axis is slower than it
/// shakes for less than half of the time.
pub const GLIDE_SPEED_MIN: f64 = 2.0;

/// The glide's highest speed against the shake's (`accel-per-hz / 8`) from
/// which a result can be trusted. Below it the head still reverses in much of
/// each pass, friction adds damping there and moves the peak, and the fit
/// stays good. In a friction model (modes 18 to 125 Hz, damping 0.03 to 0.1,
/// friction 2500 to 12000 mm/s²) the resolved results are within 1.5 % of the
/// frequency from 8 times on and 11.5 (the default), but 5 % off at 3.8
/// times and 18 % at 2.1.
pub const GLIDE_SPEED_SURE: f64 = 8.0;

/// The acceleration law `a(f) = min(max(k f, min(a_lo, a_cap)), a_cap)`,
/// `k` the slope (`accel-per-hz`), mm/s² per Hz (review F8): defined for
/// every `a_cap > 0`.
pub fn accel_law(f: f64, a_cap: f64, slope: f64) -> f64 {
    (slope * f).max(ACCEL_LO.min(a_cap)).min(a_cap)
}

/// One knot: the acceleration's value at `t` and the state reached there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Knot {
    /// Time since the schedule's start, s.
    pub t: f64,
    /// Commanded acceleration at `t`, mm/s².
    pub a: f64,
    /// Velocity at `t`, mm/s.
    pub v: f64,
    /// Displacement from the start at `t`, mm.
    pub p: f64,
    /// Local chirp frequency of the half period starting here, Hz (0 in the
    /// closing and stopping pieces).
    pub f: f64,
    /// The glide's part of `a`.
    pub ga: f64,
    /// The glide's part of `v`.
    pub gv: f64,
    /// The shaking has a knot here (else only the glide has).
    pub own: bool,
}

impl Knot {
    /// A knot before [`Schedule::integrate`], without a glide.
    fn at(t: f64, a: f64, f: f64) -> Self {
        Self {
            t,
            a,
            v: 0.0,
            p: 0.0,
            f,
            ga: 0.0,
            gv: 0.0,
            own: true,
        }
    }
}

/// The slow travel back and forth under the shaking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glide {
    /// From one turn to the other, mm; negative: towards the axis' minimum.
    pub distance: f64,
    /// The highest acceleration, at the turns, mm/s².
    pub accel: f64,
    /// About where it starts, half of `distance` to each side (first the way
    /// of its sign); else from one end of its travel.
    pub centred: bool,
}

impl Glide {
    /// `q`, a sixth of the time from one turn to the other, s: from a turn
    /// to the next the axis travels `26/3 A q²`.
    pub fn unit(&self) -> f64 {
        (3.0 * self.distance.abs() / (26.0 * self.accel)).sqrt()
    }

    /// Whether it is fast enough for a result to be trusted when the shake
    /// has `slope` mm/s² per Hz ([`GLIDE_SPEED_SURE`]).
    pub fn sure(&self, slope: f64) -> bool {
        self.speed() >= GLIDE_SPEED_SURE * slope / 8.0 - 1e-9
    }

    /// The acceleration with which a glide of `distance` mm is [`sure`](Self::sure)
    /// for `slope`, mm/s².
    pub fn sure_accel(distance: f64, slope: f64) -> f64 {
        let v = GLIDE_SPEED_SURE * slope / 8.0;
        v * v * 26.0 / (18.75 * distance.abs())
    }

    /// The highest speed, mm/s: `5/2 A q`, 0.85 `sqrt(distance accel)`.
    pub fn speed(&self) -> f64 {
        2.5 * self.accel * self.unit()
    }

    /// The unit of the first and the last pass, which are half as long when the
    /// glide is about its start.
    fn end_unit(&self) -> f64 {
        if self.centred {
            self.unit() / std::f64::consts::SQRT_2
        } else {
            self.unit()
        }
    }

    /// The knots `(t, a)` of `passes` passes (an even number returns to the
    /// start). With `e` = [`Self::end_unit`], the first and the last ramp take
    /// `e` and the full acceleration next to them `3/2 e`, so that the passes
    /// between have the speed of the design; the start lies `A e² / 24`
    /// further from the first turn than the pass is long. A centred glide has
    /// two half passes more, the first and the last; the last is the first
    /// played backwards, so it ends exactly where it starts.
    fn knots(&self, passes: usize) -> Vec<(f64, f64)> {
        let (q, e) = (self.unit(), self.end_unit());
        let mut a = self.accel.copysign(self.distance);
        let strokes = passes + 2 * usize::from(self.centred);
        let unit = |i: usize| {
            if i == 0 || i + 1 == strokes { e } else { q }
        };
        let mut t = e;
        let mut out = vec![(0.0, 0.0), (t, a)];
        for i in 0..strokes {
            // From the turn before (2 units, 3/2 from the first ramp) to the
            // change of sign, and that.
            t += if i == 0 {
                1.5 * e
            } else {
                2.0 * unit(i - 1) + 2.0 * unit(i)
            };
            out.push((t, a));
            t += 2.0 * unit(i);
            a = -a;
            out.push((t, a));
        }
        out.push((t + 1.5 * e, a));
        out.push((t + 2.5 * e, 0.0));
        out
    }

    /// The fewest passes, an even number, that take at least `t` s; what
    /// they take ([`Self::knots`]: `6q` each, and `q`; two half passes more
    /// when centred).
    fn passes(&self, t: f64) -> (usize, f64) {
        let q = self.unit();
        let ends = if self.centred {
            13.0 * self.end_unit()
        } else {
            q
        };
        let n = ((t - ends) / (12.0 * q)).ceil().max(1.0) as usize * 2;
        (n, 6.0 * n as f64 * q + ends)
    }
}

/// The knots `(time from the stop, a)` that bring a glide with acceleration
/// `a` and velocity `v` to rest, never above `limit` (at least `|a|`): to the
/// full deceleration within [`CLOSE_MIN`], held, and back to 0. When there is
/// too little speed for that, a lower peak.
fn glide_stop(a: f64, v: f64, limit: f64) -> Vec<(f64, f64)> {
    let r = CLOSE_MIN;
    // The velocity to take away besides what `a` running out adds.
    let w = v + r * a / 2.0;
    let hold = w.abs() / limit - r;
    if hold > 0.0 {
        let b = -limit.copysign(w);
        vec![(r, b), (r + hold, b), (2.0 * r + hold, 0.0)]
    } else {
        vec![(r, -w / r), (2.0 * r, 0.0)]
    }
}

/// The value at `t` of the line through two knots.
fn line(t: f64, (t0, a0): (f64, f64), (t1, a1): (f64, f64)) -> f64 {
    if t1 > t0 {
        a0 + (a1 - a0) * ((t - t0) / (t1 - t0))
    } else {
        a1
    }
}

/// The value at `t` of the piecewise-linear `k` (its last value after it),
/// from its piece `i` on, which is moved to the one that holds `t`.
fn value(k: &[(f64, f64)], i: &mut usize, t: f64) -> f64 {
    while *i + 1 < k.len() && k[*i + 1].0 <= t {
        *i += 1;
    }
    match k.get(*i + 1) {
        Some(next) => line(t, k[*i], *next),
        None => k[*i].1,
    }
}

/// The whole excitation as knots (linear acceleration between them).
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    /// Knots in time order; the first and the last at rest.
    pub knots: Vec<Knot>,
    /// The band swept, Hz.
    pub band: (f64, f64),
    /// The shaking's acceleration cap, mm/s² (with a glide, what its
    /// acceleration leaves of the run's).
    pub a_cap: f64,
    /// The glide's highest acceleration, mm/s² (0: no glide).
    pub glide_accel: f64,
    /// When the shaking starts, s (0 without a glide; before that the axis
    /// only glides).
    pub lead: f64,
    /// Index of the last sweep knot (the closing or stopping pieces follow).
    pub sweep_end: usize,
    /// Set by [`Schedule::stop_after`]: the knot the stop started from.
    pub stopped_at: Option<usize>,
}

/// Velocity and displacement after a linear-acceleration piece of length
/// `d` from `a0` to `a1` starting at `v`, `p`.
fn advance(v: f64, p: f64, a0: f64, a1: f64, d: f64) -> (f64, f64) {
    (
        v + d * (a0 + a1) / 2.0,
        p + v * d + d * d * (2.0 * a0 + a1) / 6.0,
    )
}

/// `(A1, A2)` of the four closing pieces of length `t` (knots `A1, 0, A2,
/// 0` after a knot at acceleration 0) that end at velocity 0 and
/// displacement 0 from velocity `v`, displacement `p`:
/// `A1 + A2 = -v / t` and `3 A1 + A2 = -(p + 4 v t) / t²`.
pub fn close_pieces(v: f64, p: f64, t: f64) -> (f64, f64) {
    let a1 = -(p + 3.0 * v * t) / (2.0 * t * t);
    (a1, -v / t - a1)
}

impl Schedule {
    /// The sweep from `band.0` to `band.1` with `slope` mm/s² per Hz up to
    /// `a_cap`, closed at rest at
    /// its start. The caller checks the band and the cap first
    /// ([`preflight`]); here only what makes the arithmetic fail is refused.
    pub fn sweep(band: (f64, f64), a_cap: f64, slope: f64) -> Result<Schedule, String> {
        let (f0, f1) = band;
        let ok = f0.is_finite() && f1.is_finite() && f0 > 0.0 && f1 > f0;
        let positive = |v: f64| v.is_finite() && v > 0.0;
        if !ok || !positive(a_cap) || !positive(slope) {
            return Err(format!(
                "excitation: band {f0} to {f1} Hz or acceleration {a_cap} mm/s², {slope} mm/s² per Hz not usable"
            ));
        }
        let r = SWEEP_RATE;
        // Half periods: twice the phase at the end, rounded down to an even
        // count (the ramps are symmetric).
        let mut n = ((f1 * f1 - f0 * f0) / r).floor() as usize;
        n -= n % 2;
        if n < 2 * RAMP_HALF_PERIODS + 2 {
            return Err(format!(
                "excitation: band {f0} to {f1} Hz too narrow (fewer than {} half periods)",
                2 * RAMP_HALF_PERIODS + 2
            ));
        }
        let knot_t = |k: usize| ((f0 * f0 + r * k as f64).sqrt() - f0) / r;
        let ts: Vec<f64> = (0..=n).map(knot_t).collect();
        // Even knots carry the law's amplitude (with the ramps); each odd
        // knot the τ-weighted mean of its neighbours, so every full period
        // (even knot to even knot) changes the velocity by exactly 0: the
        // velocity at every even knot stays 0 whatever the amplitude does,
        // and the position does not drift with a DC velocity.
        let even = |k: usize| -> f64 {
            let env = if k < RAMP_HALF_PERIODS {
                k as f64 / RAMP_HALF_PERIODS as f64
            } else if n - k < RAMP_HALF_PERIODS {
                (n - k) as f64 / RAMP_HALF_PERIODS as f64
            } else {
                1.0
            };
            env * accel_law(f0 + r * ts[k], a_cap, slope)
        };
        let mut knots = Vec::with_capacity(n + 6);
        for k in 0..=n {
            let t = ts[k];
            let a = if k % 2 == 0 {
                even(k)
            } else {
                let (t0, t1) = (t - ts[k - 1], ts[k + 1] - t);
                -(t0 * even(k - 1) + t1 * even(k + 1)) / (t0 + t1)
            };
            knots.push(Knot::at(t, a, f0 + r * t));
        }
        let mut s = Schedule {
            knots,
            band,
            a_cap,
            glide_accel: 0.0,
            lead: 0.0,
            sweep_end: n,
            stopped_at: None,
        };
        s.integrate(0);
        let last = s.knots[n];
        // Closing pieces: as short as possible while their acceleration
        // stays at half the law's floor (the residue is small).
        let lim = ACCEL_LO.min(a_cap) / 2.0;
        let mut t = CLOSE_MIN.max(1.0 / (2.0 * f1));
        let (mut a1, mut a2) = close_pieces(last.v, last.p, t);
        for _ in 0..12 {
            if a1.abs() <= lim && a2.abs() <= lim {
                break;
            }
            t *= 1.5;
            (a1, a2) = close_pieces(last.v, last.p, t);
        }
        for (i, a) in [a1, 0.0, a2, 0.0].into_iter().enumerate() {
            s.knots.push(Knot::at(last.t + t * (i + 1) as f64, a, 0.0));
        }
        s.integrate(n);
        // The closing is exact in arithmetic; what float rounding leaves is
        // set to 0 (far below a nanometre).
        if let Some(k) = s.knots.last_mut() {
            debug_assert!(k.v.abs() < 1e-9 && k.p.abs() < 1e-9, "{k:?}");
            k.v = 0.0;
            k.p = 0.0;
        }
        Ok(s)
    }

    /// The sweep with the axis gliding under it: `a_cap` is for both
    /// together. It starts and ends at rest where the glide does.
    pub fn gliding(
        band: (f64, f64),
        a_cap: f64,
        slope: f64,
        glide: &Glide,
    ) -> Result<Schedule, String> {
        let ok = glide.distance.is_finite() && glide.distance != 0.0 && glide.accel.is_finite();
        if !ok || glide.accel <= 0.0 || glide.accel >= a_cap {
            return Err(format!(
                "excitation: glide of {} mm at {} mm/s² not usable within {a_cap} mm/s²",
                glide.distance, glide.accel
            ));
        }
        let shake = Self::sweep(band, a_cap - glide.accel, slope)?;
        let (passes, total) = glide.passes(shake.duration());
        let lead = (total - shake.duration()).max(0.0);
        let under = glide.knots(passes);
        // The shaking's knots, those of the lead before them.
        let steps = (lead / LEAD_MAX).ceil().max(1.0) as usize;
        let mut own: Vec<Knot> = (0..steps)
            .filter(|_| lead > 0.0)
            .map(|i| Knot::at(lead * i as f64 / steps as f64, 0.0, 0.0))
            .collect();
        let before = own.len();
        own.extend(shake.knots.iter().map(|k| Knot::at(lead + k.t, k.a, k.f)));
        let end = before + shake.sweep_end;
        // Both, a knot wherever either has one.
        let mut knots: Vec<Knot> = Vec::with_capacity(own.len() + under.len());
        let mut sweep_end = 0;
        let (mut next, mut piece) = (1, 0);
        for (i, k) in own.iter().enumerate() {
            if let Some(prev) = i.checked_sub(1).map(|i| own[i]) {
                while let Some(&(t, ga)) = under.get(next).filter(|g| g.0 < k.t - SAME) {
                    next += 1;
                    if t > prev.t + SAME {
                        let a = line(t, (prev.t, prev.a), (k.t, k.a));
                        let mut both = Knot::at(t, a + ga, prev.f);
                        both.ga = ga;
                        both.own = false;
                        knots.push(both);
                    }
                }
            }
            if i == end {
                sweep_end = knots.len();
            }
            let ga = value(&under, &mut piece, k.t);
            let mut both = Knot::at(k.t, k.a + ga, k.f);
            both.ga = ga;
            knots.push(both);
        }
        let mut s = Schedule {
            knots,
            band,
            a_cap: shake.a_cap,
            glide_accel: glide.accel,
            lead,
            sweep_end,
            stopped_at: None,
        };
        s.integrate(0);
        if let Some(k) = s.knots.last_mut() {
            debug_assert!(k.v.abs() < 1e-6 && k.p.abs() < 1e-6, "{k:?}");
            (k.a, k.v, k.p) = (0.0, 0.0, 0.0);
            (k.ga, k.gv) = (0.0, 0.0);
        }
        Ok(s)
    }

    /// Velocity and displacement at every knot from knot `from` on.
    fn integrate(&mut self, from: usize) {
        for i in from..self.knots.len().saturating_sub(1) {
            let (k0, k1) = (self.knots[i], self.knots[i + 1]);
            let (v, p) = advance(k0.v, k0.p, k0.a, k1.a, k1.t - k0.t);
            self.knots[i + 1].v = v;
            self.knots[i + 1].p = p;
            self.knots[i + 1].gv = k0.gv + (k1.t - k0.t) * (k0.ga + k1.ga) / 2.0;
        }
    }

    /// The stop's knots after knot `k` (`k` itself excluded), from `k`'s
    /// state. The shaking: `M` to 0 over one period at the local frequency
    /// (an odd knot `-a_k / 2`, then 0: the ramp changes the velocity by
    /// exactly 0), then two pieces `0 -> A -> 0` of length
    /// `t = max(CLOSE_MIN, τ, |v_k| / lim)` with `A = -v_k / t`, which zero
    /// the velocity with `|A| <= lim = min(ACCEL_LO, a_cap) / 2` (so the
    /// whole stop stays within `max(|a_k|, lim) <= a_cap`). From a knot
    /// inside a half period, which only the glide has, the shaking first
    /// runs on to its own next one: in between it is at its highest speed.
    /// The glide stops from `k` at once ([`glide_stop`]). Velocity and displacement of the
    /// knots are integrated exactly.
    fn stop_tail(&self, k: usize) -> Vec<Knot> {
        let from = self.knots[k];
        let kk = self.knots[k..].iter().find(|n| n.own).unwrap_or(&from);
        let f = if kk.f > 0.0 { kk.f } else { self.band.0 };
        let tau = 1.0 / (2.0 * f);
        let lim = ACCEL_LO.min(self.a_cap) / 2.0;
        let (a_k, v_k) = (kk.a - kk.ga, kk.v - kk.gv);
        // The ramp leaves the velocity at `v_k` (exactly, in arithmetic).
        let t = CLOSE_MIN.max(tau).max(v_k.abs() / lim);
        let a = -v_k / t;
        let mut out = vec![
            Knot::at(kk.t + tau, -a_k / 2.0, f),
            Knot::at(kk.t + 2.0 * tau, 0.0, 0.0),
            Knot::at(kk.t + 2.0 * tau + t, a, 0.0),
            Knot::at(kk.t + 2.0 * tau + 2.0 * t, 0.0, 0.0),
        ];
        if self.glide_accel > 0.0 {
            // Before the shaking there is only the glide to stop.
            let mut shake = vec![(from.t, from.a - from.ga)];
            if from.t >= self.lead - SAME {
                shake.extend((kk.t > from.t).then_some((kk.t, a_k)));
                shake.extend(out.iter().map(|n| (n.t, n.a)));
            }
            let mut glide = vec![(from.t, from.ga)];
            glide.extend(
                glide_stop(from.ga, from.gv, self.glide_accel)
                    .into_iter()
                    .map(|(t, a)| (from.t + t, a)),
            );
            let mut times: Vec<f64> = shake[1..].iter().chain(&glide[1..]).map(|k| k.0).collect();
            times.sort_by(f64::total_cmp);
            times.dedup_by(|b, a| *b - *a < SAME);
            let (mut i, mut j) = (0, 0);
            out = times
                .into_iter()
                .map(|t| {
                    let ga = value(&glide, &mut j, t);
                    let mut n = Knot::at(t, value(&shake, &mut i, t) + ga, 0.0);
                    n.ga = ga;
                    n
                })
                .collect();
        }
        let mut prev = from;
        for n in &mut out {
            let (v, p) = advance(prev.v, prev.p, prev.a, n.a, n.t - prev.t);
            n.v = v;
            n.p = p;
            n.gv = prev.gv + (n.t - prev.t) * (prev.ga + n.ga) / 2.0;
            prev = *n;
        }
        if let Some(end) = out.last_mut() {
            debug_assert!(end.v.abs() < 1e-6 && end.a.abs() < 1e-6, "{end:?}");
            (end.a, end.v, end.ga, end.gv) = (0.0, 0.0, 0.0, 0.0);
        }
        out
    }

    /// The same schedule up to knot `k` (kept as it is: committed motion
    /// never changes), then the stop ([`Self::stop_tail`]). From a knot at
    /// or after the sweep's end the schedule is returned unchanged: the
    /// sweep is complete and its closing returns to the start
    /// (`stopped_at` stays `None`).
    pub fn stop_after(&self, k: usize) -> Schedule {
        if k >= self.sweep_end || self.stopped_at.is_some() {
            return self.clone();
        }
        let mut s = self.clone();
        s.knots.truncate(k + 1);
        s.knots.extend(self.stop_tail(k));
        s.stopped_at = Some(k);
        s.sweep_end = k;
        s
    }

    /// The worst case of a stop begun from any knot of the sweep
    /// ([`Self::stop_after`] for every `k < sweep_end`; a stop request is
    /// applied from a knot, so this is every stop the queue can run), each
    /// tail computed on its own from its knot (O(1) per knot). Figures of
    /// the tails only; [`preflight`] joins them with the sweep's own.
    pub fn stop_bounds(&self) -> StopBounds {
        let mut b = StopBounds::default();
        // Piece starts of the sweep (for the segment rate of a window that
        // holds the sweep's last pieces and the tail's first ones).
        let mut starts = Vec::new();
        let mut first_of = Vec::with_capacity(self.sweep_end + 1);
        for i in 0..self.sweep_end {
            first_of.push(starts.len());
            let n = self.pieces_of(i);
            let (t0, t1) = (self.knots[i].t, self.knots[i + 1].t);
            for p in 0..n {
                starts.push(t0 + (t1 - t0) * p as f64 / n as f64);
            }
        }
        first_of.push(starts.len());
        let mut tail_starts = Vec::new();
        for k in 0..self.sweep_end {
            let kk = self.knots[k];
            let tail = self.stop_tail(k);
            let mut prev = kk;
            tail_starts.clear();
            for n in tail {
                let piece = [prev, n];
                let (lo, hi) = piece_extent(&piece);
                b.extent.0 = b.extent.0.min(lo);
                b.extent.1 = b.extent.1.max(hi);
                b.peak_velocity = b.peak_velocity.max(piece_peak_velocity(&piece));
                b.peak_accel = b.peak_accel.max(n.a.abs());
                let d = n.t - prev.t;
                let np = ((d / PIECE_MAX).ceil() as usize).max(1);
                for p in 0..np {
                    tail_starts.push(prev.t + d * p as f64 / np as f64);
                }
                prev = n;
            }
            b.longest = b.longest.max(prev.t - kk.t);
            // Windows of 100 ms ending at each tail start: the sweep's
            // pieces before knot `k` and the tail's own.
            let before = &starts[..first_of[k]];
            let mut from = before.partition_point(|&s| kk.t - s >= 0.1);
            let mut first = 0;
            for (j, &e) in tail_starts.iter().enumerate() {
                while from < before.len() && e - before[from] >= 0.1 {
                    from += 1;
                }
                while e - tail_starts[first] >= 0.1 {
                    first += 1;
                }
                let n = before.len() - from + j + 1 - first;
                b.segment_rate = b.segment_rate.max(n as f64 / 0.1);
            }
        }
        b
    }

    /// Total length, s.
    pub fn duration(&self) -> f64 {
        self.knots.last().map_or(0.0, |k| k.t)
    }

    /// Index of the piece containing `t` (clamped to the pieces).
    fn piece_at(&self, t: f64) -> usize {
        let i = self.knots.partition_point(|k| k.t <= t);
        i.saturating_sub(1).min(self.knots.len().saturating_sub(2))
    }

    /// `(a, j, v, p, s)` of the piece containing `t`: acceleration at its
    /// start, jerk, velocity and displacement at its start, time into it.
    fn local(&self, t: f64) -> Option<(f64, f64, f64, f64, f64)> {
        if self.knots.len() < 2 {
            return None;
        }
        let i = self.piece_at(t);
        let (k0, k1) = (self.knots[i], self.knots[i + 1]);
        let d = k1.t - k0.t;
        let j = if d > 0.0 { (k1.a - k0.a) / d } else { 0.0 };
        Some((k0.a, j, k0.v, k0.p, (t - k0.t).clamp(0.0, d)))
    }

    /// Commanded acceleration at `t`, mm/s² (0 outside the schedule): the
    /// analysis input.
    pub fn accel_at(&self, t: f64) -> f64 {
        if t <= 0.0 || t >= self.duration() {
            return 0.0;
        }
        self.local(t).map_or(0.0, |(a, j, _, _, s)| a + j * s)
    }

    /// Velocity at `t`, mm/s.
    pub fn vel_at(&self, t: f64) -> f64 {
        if t <= 0.0 || t >= self.duration() {
            return self.knots.last().filter(|_| t > 0.0).map_or(0.0, |k| k.v);
        }
        self.local(t)
            .map_or(0.0, |(a, j, v, _, s)| v + a * s + j * s * s / 2.0)
    }

    /// Displacement from the start at `t`, mm.
    pub fn pos_at(&self, t: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= self.duration() {
            return self.knots.last().map_or(0.0, |k| k.p);
        }
        self.local(t).map_or(0.0, |(a, j, v, p, s)| {
            p + v * s + a * s * s / 2.0 + j * s * s * s / 6.0
        })
    }

    /// Local chirp frequency at `t`, Hz (0 outside the sweep).
    /// Before the shaking starts, its lowest.
    pub fn frequency_at(&self, t: f64) -> f64 {
        let end = self.knots.get(self.sweep_end).map_or(0.0, |k| k.t);
        if t < 0.0 || t > end {
            return 0.0;
        }
        self.band.0 + SWEEP_RATE * (t - self.lead).max(0.0)
    }

    /// Lowest and highest displacement reached, mm (exact: the extremes of
    /// each cubic where its velocity is 0).
    pub fn extent(&self) -> (f64, f64) {
        let (mut lo, mut hi) = (0.0f64, 0.0f64);
        for w in self.knots.windows(2) {
            let (a, b) = piece_extent(&[w[0], w[1]]);
            lo = lo.min(a);
            hi = hi.max(b);
        }
        (lo, hi)
    }

    /// Largest |velocity|, mm/s (exact: each piece's velocity is quadratic,
    /// its extreme where the acceleration is 0).
    pub fn peak_velocity(&self) -> f64 {
        self.knots
            .windows(2)
            .map(|w| piece_peak_velocity(&[w[0], w[1]]))
            .fold(0.0, f64::max)
    }

    /// Largest |acceleration|, mm/s² (at the knots: linear in between).
    pub fn peak_accel(&self) -> f64 {
        self.knots.iter().map(|k| k.a.abs()).fold(0.0, f64::max)
    }

    /// Pieces of piece `i` at emission (`PIECE_MAX` at most each).
    pub fn pieces_of(&self, i: usize) -> usize {
        let d = self.knots[i + 1].t - self.knots[i].t;
        ((d / PIECE_MAX).ceil() as usize).max(1)
    }

    /// Largest segment rate per moving motor, segments/s: the most pieces
    /// (each one segment) starting in any 100 ms window (the queue's
    /// guarantee is over its 100 ms of queued time), over 100 ms. A half
    /// period `τ` is `ceil(τ / 20 ms)` pieces, so the rate is at most
    /// `2 f + 50`; 260 at 130 Hz, where a half period is one piece.
    pub fn segment_rate(&self) -> f64 {
        let mut starts = Vec::new();
        for i in 0..self.knots.len().saturating_sub(1) {
            let n = self.pieces_of(i);
            let (t0, t1) = (self.knots[i].t, self.knots[i + 1].t);
            for p in 0..n {
                starts.push(t0 + (t1 - t0) * p as f64 / n as f64);
            }
        }
        let w = 0.1;
        let mut best = 0usize;
        let mut lo = 0usize;
        for hi in 0..starts.len() {
            while starts[hi] - starts[lo] >= w {
                lo += 1;
            }
            best = best.max(hi - lo + 1);
        }
        best as f64 / w
    }
}

/// Lowest and highest displacement over one linear-acceleration piece.
fn piece_extent(w: &[Knot; 2]) -> (f64, f64) {
    let (k0, k1) = (w[0], w[1]);
    let d = k1.t - k0.t;
    let j = if d > 0.0 { (k1.a - k0.a) / d } else { 0.0 };
    let x = |s: f64| k0.p + k0.v * s + k0.a * s * s / 2.0 + j * s * s * s / 6.0;
    let (mut lo, mut hi) = (x(0.0).min(x(d)), x(0.0).max(x(d)));
    // v(s) = v + a s + j s²/2 = 0
    for s in roots(j / 2.0, k0.a, k0.v) {
        if s > 0.0 && s < d {
            lo = lo.min(x(s));
            hi = hi.max(x(s));
        }
    }
    (lo, hi)
}

/// Largest |velocity| over one piece (quadratic: its extreme where the
/// acceleration is 0).
fn piece_peak_velocity(w: &[Knot; 2]) -> f64 {
    let (k0, k1) = (w[0], w[1]);
    let d = k1.t - k0.t;
    let j = if d > 0.0 { (k1.a - k0.a) / d } else { 0.0 };
    let v = |s: f64| k0.v + k0.a * s + j * s * s / 2.0;
    let mut m = v(0.0).abs().max(v(d).abs());
    if j != 0.0 {
        let s = -k0.a / j;
        if s > 0.0 && s < d {
            m = m.max(v(s).abs());
        }
    }
    m
}

/// The worst case over every stop ([`Schedule::stop_bounds`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StopBounds {
    /// Lowest and highest displacement from the start in any tail, mm.
    pub extent: (f64, f64),
    /// Largest |velocity| in any tail, mm/s.
    pub peak_velocity: f64,
    /// Largest |acceleration| in any tail, mm/s².
    pub peak_accel: f64,
    /// Largest segment rate per moving motor in any 100 ms window that
    /// holds a tail's pieces, segments/s.
    pub segment_rate: f64,
    /// Longest tail from its knot to rest, s.
    pub longest: f64,
}

/// Real roots of `a x² + b x + c`.
fn roots(a: f64, b: f64, c: f64) -> Vec<f64> {
    if a == 0.0 {
        return if b != 0.0 { vec![-c / b] } else { vec![] };
    }
    let d = b * b - 4.0 * a * c;
    if d < 0.0 {
        return vec![];
    }
    let r = d.sqrt();
    vec![(-b - r) / (2.0 * a), (-b + r) / (2.0 * a)]
}

/// One motor as the excitation sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct MotorShare {
    /// Microsteps per mm of the measured axis (`MotorMap::c`; 0: standing).
    pub c: f64,
    /// Steps limit, microsteps per second (the planner's: margin, cap, tick
    /// rate).
    pub step_rate: f64,
    /// The stepper's own `max-accel`, mm/s² of motor travel, with its mm per
    /// mm of axis.
    pub max_accel: Option<(f64, f64)>,
    /// Segments per second its device can carry with the queued-time
    /// guarantee (`QUEUE_FILL x depth / min_queue_time`) and its link model.
    pub seg_rate: f64,
    /// Name, for messages.
    pub name: String,
}

/// What the pre-flight is given: the run's parameters and the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Axis name for messages (`X`, `Y`).
    pub axis: &'static str,
    /// Band, Hz.
    pub band: (f64, f64),
    /// The acceleration cap in force for this run, mm/s².
    pub a_cap: f64,
    /// Acceleration per frequency, mm/s² per Hz.
    pub slope: f64,
    /// The glide (`distance` above 0), `None` without one. It goes about the
    /// position, or where that does not fit towards the side of the axis with
    /// more room, or the other if only that fits (`centred` is not read).
    pub glide: Option<Glide>,
    /// Where the cap was set (for the message).
    pub a_cap_from: String,
    /// The config's `resonance-test max-accel` when the run set its own
    /// lower cap (`a_cap`), for the message that says what to raise.
    pub config_cap: Option<f64>,
    /// The axis' position now and its limits, mm.
    pub position: f64,
    /// Lower limit, mm.
    pub min: f64,
    /// Upper limit, mm.
    pub max: f64,
    /// Velocity limit of the axis (kinematics and axis), mm/s.
    pub max_velocity: f64,
    /// Every motor of the machine (moving or not).
    pub motors: Vec<MotorShare>,
    /// Accelerometer sample rate, Hz.
    pub sample_rate: f64,
}

/// What the pre-flight found, all figures for `resonance.check`. Velocity,
/// acceleration, travel and segment rate are the worst case over the sweep
/// **and over a stop begun at any moment of it** ([`Schedule::stop_bounds`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    /// The schedule to run.
    pub schedule: Schedule,
    /// Peak velocity, a stop included, mm/s.
    pub peak_velocity: f64,
    /// Peak acceleration, a stop included, mm/s² (at most the cap).
    pub peak_accel: f64,
    /// Travel from the start, a stop included: lowest and highest, mm.
    pub extent: (f64, f64),
    /// Travel of the sweep alone (it returns to the start), mm.
    pub sweep_extent: (f64, f64),
    /// Segment rate per moving motor, a stop included, segments/s.
    pub segment_rate: f64,
    /// The lowest segment capacity among the moving motors' devices.
    pub segment_capacity: f64,
    /// The smallest lobe (peak-to-peak travel of one half period at the
    /// top of the band), in microsteps of the coarsest moving motor.
    pub min_lobe_usteps: f64,
    /// The worst stop's figures.
    pub stop: StopBounds,
}

/// Margin kept to the axis limits beyond the worst-case travel (sweep and
/// any stop, both exact), mm. Ordinary moves get none; this one keeps the
/// head itself inside the limits while it rings at a resonance: the motors
/// follow the command to within 3·10⁻⁴ microstep (a stop ends on the whole
/// microstep nearest its end, at most half of one), but the toolhead moves
/// relative to them by up to the commanded lobe times the mode's
/// amplification `1 / (2ζ)` (at 48 Hz, 3600 mm/s² and ζ 0.03: 0.04 mm × 17
/// = 0.7 mm). So it grows with the slope above the default one: 1 mm there.
pub fn travel_margin(slope: f64) -> f64 {
    (slope / kiseki_config::accelerometer::RESONANCE_ACCEL_PER_HZ).max(1.0)
}

/// The lowest whole starting frequency above the band's own at which the
/// sweep and a stop from any of its knots satisfy `fits`: what to tell a
/// user whose run is too fast or too long. The low end of the sweep sets
/// both (the acceleration law's floor holds there whatever the cap above
/// it).
fn lowest_start(p: &Plan, fits: impl Fn(&Schedule, &StopBounds) -> bool) -> Option<u32> {
    (p.band.0.floor() as u32 + 1..p.band.1.ceil() as u32).find(|&f| {
        Schedule::sweep((f64::from(f), p.band.1), p.a_cap, p.slope)
            .is_ok_and(|s| fits(&s, &s.stop_bounds()))
    })
}

/// The excitation's own bounds, each checked before anything moves on the
/// whole schedule and on every stop the queue can run from it (a stop
/// request is applied from a knot: [`Schedule::stop_bounds`] covers every
/// knot). `Err` is the message for the user.
pub fn preflight(p: &Plan) -> Result<Checked, String> {
    let (f0, f1) = p.band;
    let top = kiseki_config::accelerometer::RESONANCE_F_MAX.min(p.sample_rate / 4.0);
    let bottom = kiseki_config::accelerometer::RESONANCE_F_MIN;
    if !(f0 >= bottom && f0 < f1 && f1 <= top) {
        return Err(format!(
            "frequency range {f0} to {f1} Hz: a sweep can go from {bottom} to {top} Hz, the lower frequency first"
        ));
    }
    if !(p.a_cap.is_finite() && p.a_cap > 0.0) {
        return Err(format!("acceleration cap {} mm/s² is not usable", p.a_cap));
    }
    let moving: Vec<&MotorShare> = p.motors.iter().filter(|m| m.c != 0.0).collect();
    if moving.is_empty() {
        return Err(format!("axis {}: no motor moves it", p.axis));
    }
    // Minimum amplitude: the lobe a(f) / (24 f²) decreases with f, so the
    // top of the band decides. The glide's share of the cap is not for the
    // shaking; one that would take most of it is refused below, where the cap
    // itself is not what is too low.
    let ustep = moving
        .iter()
        .map(|m| 1.0 / m.c.abs())
        .fold(0.0f64, f64::max);
    let share = p.glide.map_or(0.0, |g| g.accel);
    let greedy = share > p.a_cap / 2.0;
    let a_cap = if greedy { p.a_cap } else { p.a_cap - share };
    let lobe = |f: f64| accel_law(f, a_cap, p.slope) / (24.0 * f * f);
    if lobe(f1) < ustep {
        // Highest frequency still at one microstep (bisection on the
        // decreasing lobe).
        let (mut lo, mut hi) = (f0, f1);
        if lobe(lo) < ustep {
            hi = lo;
        }
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if lobe(mid) >= ustep {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let alone = (ustep * 24.0 * f1 * f1 - 1e-6).ceil();
        let need = alone + share.ceil();
        // What to raise: the run's own cap when it set one (up to the
        // config's), else the config's.
        let per_hz = (alone / f1).ceil();
        let slope_too = if p.slope * f1 < alone {
            format!(" and accel-per-hz to at least {per_hz:.0}")
        } else {
            String::new()
        };
        let raise = match p.config_cap {
            // The cap allows it: the slope is what keeps it lower.
            _ if p.a_cap >= need => format!(
                "raise accel-per-hz ({} mm/s² per Hz) to at least {per_hz:.0}",
                p.slope
            ),
            Some(cfg) if need <= cfg => format!(
                "raise the run's max_accel to at least {need:.0} mm/s² (resonance-test max-accel allows up to {cfg:.0}) or leave it out{slope_too}"
            ),
            Some(cfg) => format!(
                "the run's max_accel and resonance-test max-accel ({cfg:.0} mm/s²) must both be at least {need:.0} mm/s²{slope_too}"
            ),
            None => format!("set resonance-test max-accel to at least {need:.0} mm/s²{slope_too}"),
        };
        return Err(format!(
            "{} would move less than one microstep ({:.4} mm) above {:.1} Hz at {} {:.0} mm/s²: {raise} to reach {f1} Hz, or measure up to {:.0} Hz",
            p.axis,
            ustep,
            lo,
            p.a_cap_from,
            p.a_cap,
            lo.floor()
        ));
    }
    let Some(glide) = p.glide else {
        return match attempt(p, None)? {
            Ok(c) => Ok(c),
            Err(misfit) => Err(plain_refusal(p, &misfit)),
        };
    };
    if greedy {
        // What leaves the shaking its microstep too.
        let alone = (ustep * 24.0 * f1 * f1 - 1e-6).ceil();
        let less = Glide {
            accel: (p.a_cap / 2.0).min(p.a_cap - alone).floor(),
            ..glide
        };
        let least = kiseki_config::accelerometer::RESONANCE_GLIDE_ACCEL_RANGE.0;
        let lower = if less.accel >= least && glide_refusal(p, &less).is_none() {
            format!(
                "lower the glide's acceleration (`--glide-accel {:.0}`), or ",
                less.accel
            )
        } else {
            String::new()
        };
        return Err(format!(
            "{}: the glide's {share} mm/s² is more than half of {} ({} mm/s²), which leaves too little for the shaking: {lower}measure without the glide (`--glide-distance 0`)",
            p.axis, p.a_cap_from, p.a_cap
        ));
    }
    if let Some(why) = glide_refusal(p, &glide) {
        return Err(why);
    }
    match attempt(p, Some(glide))? {
        Ok(c) => Ok(c),
        Err(misfit) => Err(glide_misfit(p, &glide, &misfit)),
    }
}

/// The shortest glide of acceleration `accel`, mm, that does its work: it is
/// faster than the shaking ([`GLIDE_SPEED_MIN`]), and its first and its third
/// harmonic are below the band.
fn shortest_glide(p: &Plan, accel: f64) -> f64 {
    let speed = GLIDE_SPEED_MIN * p.slope / 8.0;
    let q = (speed / (2.5 * accel)).max(3.0 / (12.0 * p.band.0));
    26.0 / 3.0 * accel * q * q
}

/// The highest acceleration, mm/s², at which a glide of `distance` mm turns
/// seldom enough for a sweep from `f0` Hz ([`shortest_glide`]).
pub fn fastest_glide(distance: f64, f0: f64) -> f64 {
    distance * 3.0 / 26.0 * (4.0 * f0).powi(2)
}

/// Why the glide cannot do its work, whatever the room: with what would.
fn glide_refusal(p: &Plan, g: &Glide) -> Option<String> {
    let need = shortest_glide(p, g.accel);
    if g.distance >= need - 1e-9 {
        return None;
    }
    let shake = p.slope / 8.0;
    let slow = g.speed() < GLIDE_SPEED_MIN * shake;
    let why = if slow {
        format!(
            "reaches {:.0} mm/s, less than twice the shaking's own {shake:.0} mm/s: too slow to keep friction from holding the head",
            g.speed()
        )
    } else {
        format!(
            "turns {:.1} times a second, too often for a sweep that starts at {} Hz",
            1.0 / (6.0 * g.unit()),
            p.band.0
        )
    };
    let mut ways = Vec::new();
    let need = need.ceil();
    if need <= kiseki_config::accelerometer::RESONANCE_GLIDE_DISTANCE_RANGE.1 {
        ways.push(format!(
            "glide at least {need:.0} mm (`--glide-distance {need:.0}`)"
        ));
    }
    // The acceleration that would do for this distance.
    let accel = if slow {
        let v = GLIDE_SPEED_MIN * shake;
        (v * v * 26.0 / (18.75 * g.distance)).ceil()
    } else {
        fastest_glide(g.distance, p.band.0).floor()
    };
    let (least, most) = kiseki_config::accelerometer::RESONANCE_GLIDE_ACCEL_RANGE;
    let with = Glide { accel, ..*g };
    if (least..=most.min(p.a_cap / 2.0)).contains(&accel)
        && g.distance >= shortest_glide(p, with.accel) - 1e-9
    {
        let word = if slow { "at least" } else { "at most" };
        ways.push(format!(
            "accelerate it by {word} {accel:.0} mm/s² (`--glide-accel {accel:.0}`)"
        ));
    }
    ways.push("measure without the glide (`--glide-distance 0`)".into());
    Some(format!(
        "{}: a glide of {} mm at {} mm/s² {why}: {}",
        p.axis,
        g.distance,
        g.accel,
        ways.join(", or ")
    ))
}

/// What a schedule goes beyond.
enum Misfit {
    /// The velocity limit: the speed reached, mm/s.
    Speed(f64),
    /// A motor's step rate: its message.
    Steps(String),
    /// The axis' ends: the travel from the start, mm.
    Room((f64, f64)),
}

/// The ways to lay the glide, the preferred one first: about the position,
/// towards the side with more room, towards the other.
fn placed(p: &Plan, g: &Glide) -> [Glide; 3] {
    let up = if p.max - p.position >= p.position - p.min {
        g.distance
    } else {
        -g.distance
    };
    [(up, true), (up, false), (-up, false)].map(|(distance, centred)| Glide {
        distance,
        centred,
        ..*g
    })
}

/// The schedule for `p` with this glide (the first of [`placed`] that fits)
/// and everything it needs, or what it goes beyond; the outer error is a
/// refusal that neither the place nor the glide changes.
fn attempt(p: &Plan, glide: Option<Glide>) -> Result<Result<Checked, Misfit>, String> {
    let Some(g) = glide else {
        return check(p, Schedule::sweep(p.band, p.a_cap, p.slope)?);
    };
    let mut first = None;
    for g in placed(p, &g) {
        match check(p, Schedule::gliding(p.band, p.a_cap, p.slope, &g)?)? {
            Ok(c) => return Ok(Ok(c)),
            Err(m) => {
                first.get_or_insert(m);
            }
        }
    }
    Ok(Err(first.unwrap_or(Misfit::Room((0.0, 0.0)))))
}

/// Every bound of the schedule `s` for `p`.
fn check(p: &Plan, s: Schedule) -> Result<Result<Checked, Misfit>, String> {
    let moving: Vec<&MotorShare> = p.motors.iter().filter(|m| m.c != 0.0).collect();
    let stop = s.stop_bounds();
    let peak_a = s.peak_accel().max(stop.peak_accel);
    if peak_a > p.a_cap * (1.0 + 1e-12) {
        return Err(format!(
            "excitation: acceleration {peak_a:.0} above the cap {:.0} mm/s² (a bug)",
            p.a_cap
        ));
    }
    let v = s.peak_velocity().max(stop.peak_velocity);
    if v > p.max_velocity {
        return Ok(Err(Misfit::Speed(v)));
    }
    for m in &moving {
        if m.c.abs() * v > m.step_rate {
            return Ok(Err(Misfit::Steps(format!(
                "stepper `{}`: the sweep, or a stop during it, needs {:.0} microsteps/s, above its step rate limit {:.0}",
                m.name,
                m.c.abs() * v,
                m.step_rate
            ))));
        }
        if let Some((ma, share)) = m.max_accel
            && share * peak_a > ma
        {
            return Err(format!(
                "stepper `{}`: the sweep's {peak_a:.0} mm/s² is {:.0} mm/s² of motor travel, above its max-accel {ma:.0}: lower resonance-test max-accel",
                m.name,
                share * peak_a
            ));
        }
    }
    let sweep_extent = s.extent();
    let (lo, hi) = (
        sweep_extent.0.min(stop.extent.0),
        sweep_extent.1.max(stop.extent.1),
    );
    let margin = travel_margin(p.slope);
    // A message's place is rounded to 0.01 mm, and the travel ends in a
    // rounding residue: forgive that, so going exactly there passes.
    let slack = 1e-6;
    if p.position + lo - margin < p.min - slack || p.position + hi + margin > p.max + slack {
        return Ok(Err(Misfit::Room((lo, hi))));
    }
    let rate = s.segment_rate().max(stop.segment_rate);
    let cap = moving
        .iter()
        .map(|m| m.seg_rate)
        .fold(f64::INFINITY, f64::min);
    if rate > cap {
        return Err(format!(
            "{}: the sweep needs {rate:.0} segments/s per motor, above the {cap:.0} its devices carry with 100 ms queued: lower the frequency range",
            p.axis
        ));
    }
    let ustep = moving
        .iter()
        .map(|m| 1.0 / m.c.abs())
        .fold(0.0f64, f64::max);
    let f1 = p.band.1;
    Ok(Ok(Checked {
        peak_velocity: v,
        peak_accel: peak_a,
        extent: (lo, hi),
        sweep_extent,
        segment_rate: rate,
        segment_capacity: cap,
        min_lobe_usteps: accel_law(f1, s.a_cap, p.slope) / (24.0 * f1 * f1) / ustep,
        stop,
        schedule: s,
    }))
}

/// Rounded away from a limit, so that going exactly there passes.
fn up(x: f64) -> f64 {
    (x * 100.0 - 1e-6).ceil() / 100.0
}

/// See [`up`].
fn down(x: f64) -> f64 {
    (x * 100.0 + 1e-6).floor() / 100.0
}

/// The message for a sweep without a glide that goes beyond `misfit`.
fn plain_refusal(p: &Plan, misfit: &Misfit) -> String {
    let (f0, f1) = p.band;
    let (lo, hi) = match misfit {
        Misfit::Steps(why) => return why.clone(),
        Misfit::Speed(v) => {
            let softer = if p.slope > kiseki_config::accelerometer::RESONANCE_ACCEL_PER_HZ {
                format!("shake less (accel-per-hz below {}), or ", p.slope)
            } else {
                String::new()
            };
            let how = match lowest_start(p, |s, stop| {
                s.peak_velocity().max(stop.peak_velocity) <= p.max_velocity
            }) {
                Some(f) => format!(
                    "start the sweep at {f} Hz or higher (f_min, `--from {f}`; its low end sets the speed)"
                ),
                None => format!(
                    "no starting frequency brings it within the limit, which is too low for this measurement: {f0} to {f1} Hz needs a velocity limit of at least {:.1} mm/s",
                    (v * 10.0).ceil() / 10.0
                ),
            };
            return format!(
                "{}: the sweep, or a stop during it, reaches {v:.1} mm/s, above the velocity limit {:.1} mm/s: {softer}{how}",
                p.axis, p.max_velocity
            );
        }
        Misfit::Room(e) => *e,
    };
    let margin = travel_margin(p.slope);
    let room = p.max - p.min - 2.0 * margin;
    let how = if hi - lo > room {
        let from = lowest_start(p, |s, stop| {
            let e = s.extent();
            e.1.max(stop.extent.1) - e.0.min(stop.extent.0) <= room
        });
        match from {
            Some(f) => format!(
                "the axis is too short for this sweep: start it at {f} Hz or higher (f_min, `--from {f}`; its low end sets the travel)"
            ),
            None => format!(
                "the axis is too short for this measurement: {f0} to {f1} Hz needs {:.2} mm of travel, margins included",
                up(hi - lo + 2.0 * margin)
            ),
        }
    } else if p.position + lo - margin < p.min {
        go_to(p, up(p.min - lo + margin))
    } else {
        go_to(p, down(p.max - hi - margin))
    };
    format!(
        "{}: the sweep, or a stop during it, moves {:.2} to {:.2} mm from {:.2} (with {margin:.1} mm margin), outside the axis limits {} to {}: {how}",
        p.axis, lo, hi, p.position, p.min, p.max
    )
}

/// Where to move the axis: to `to` or further from the end it is near.
fn go_to(p: &Plan, to: f64) -> String {
    let (side, further) = if to > p.position {
        ("maximum", "above")
    } else {
        ("minimum", "below")
    };
    format!(
        "move {} at least {:.2} mm towards its {side} first (to {to:.2} or {further})",
        p.axis,
        up((to - p.position).abs())
    )
}

/// The message for a glide that goes beyond `misfit`: where it would fit, or
/// the longest glide that fits here, or no glide.
fn glide_misfit(p: &Plan, g: &Glide, misfit: &Misfit) -> String {
    let fits = |at: f64, distance: f64| {
        let p = Plan {
            position: at,
            ..p.clone()
        };
        let g = (distance > 0.0).then_some(Glide { distance, ..*g });
        matches!(attempt(&p, g), Ok(Ok(_)))
    };
    // The longest whole number of mm below the glide's that fits at `at`.
    let shorter = |at: f64| {
        let least = shortest_glide(p, g.accel)
            .max(kiseki_config::accelerometer::RESONANCE_GLIDE_DISTANCE_RANGE.0)
            .ceil();
        let mut hi = g.distance.ceil();
        if least >= hi || !fits(at, least) {
            return None;
        }
        let mut lo = least;
        while hi - lo > 1.0 {
            let mid = ((lo + hi) / 2.0).floor();
            if fits(at, mid) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(lo)
    };
    let glide_less = |mm: f64| format!("glide {mm:.0} mm (`--glide-distance {mm:.0}`)");
    let none = "measure without the glide (`--glide-distance 0`)";
    let mut ways = Vec::new();
    let what = match misfit {
        Misfit::Speed(v) => format!(
            "{}: the sweep with its glide of {} mm, or a stop during it, reaches {v:.1} mm/s, above the velocity limit {:.1} mm/s",
            p.axis, g.distance, p.max_velocity
        ),
        Misfit::Steps(why) => why.clone(),
        Misfit::Room((lo, hi)) => {
            // Where it does fit: the nearest place, for each way to lay it.
            let margin = travel_margin(p.slope);
            let near = placed(p, g)
                .into_iter()
                .filter_map(|g| {
                    let s = Schedule::gliding(p.band, p.a_cap, p.slope, &g).ok()?;
                    let (e, b) = (s.extent(), s.stop_bounds().extent);
                    let from = up(p.min - e.0.min(b.0) + margin);
                    let to = down(p.max - e.1.max(b.1) - margin);
                    (from <= to).then(|| p.position.clamp(from, to))
                })
                .min_by(|a, b| (a - p.position).abs().total_cmp(&(b - p.position).abs()));
            ways.extend(near.map(|to| go_to(p, to)));
            format!(
                "{}: no room for the glide of {} mm: with a stop during it and {margin:.1} mm margin the axis moves {lo:.2} to {hi:.2} mm from {:.2}, outside its limits {} to {}",
                p.axis, g.distance, p.position, p.min, p.max
            )
        }
    };
    if let Some(mm) = shorter(p.position) {
        ways.push(glide_less(mm));
    } else if fits(p.position, 0.0) {
        ways.push(none.into());
    } else if ways.is_empty() {
        // Not here: in the middle, where the most fits.
        let middle = down((p.min + p.max) / 2.0);
        if let Some(mm) = shorter(middle) {
            ways.push(format!(
                "move {} to {middle:.2} and {}",
                p.axis,
                glide_less(mm)
            ));
        } else {
            let plain = Plan {
                glide: None,
                ..p.clone()
            };
            let then = preflight(&plain).err().unwrap_or_default();
            return format!("{what}. Turn the glide off (`--glide-distance 0`); then: {then}");
        }
    }
    format!("{what}: {}", ways.join(", or "))
}

/// Emit knot interval `i` of `s` (from print time `t0` for the schedule's
/// zero) to one device's motors: `c[slot]` microsteps per mm of axis and
/// `p0[slot]` the start position (µsteps) of each motor of `tg`. A moving
/// motor gets one cubic segment per piece ([`MotorGen::add_cubic`]); a
/// standing one a constant through the ordinary merging path. With
/// `rest` the interval is the last: every motor ends at rest on its target.
/// Returns the samples given.
#[allow(clippy::too_many_arguments)]
pub fn emit_interval(
    s: &Schedule,
    i: usize,
    t0: f64,
    tg: &mut crate::trajectory::DeviceGen,
    c: &[f64],
    p0: &[f64],
    grid: &SampleGrid,
    rest: Option<&[RawPosition]>,
) -> Result<u64, GenError> {
    let (k0, k1) = (s.knots[i], s.knots[i + 1]);
    let d = k1.t - k0.t;
    let j = if d > 0.0 { (k1.a - k0.a) / d } else { 0.0 };
    let n = s.pieces_of(i);
    let start = tg.next_k;
    let period = grid.period;
    for piece in 0..n {
        let tb = t0 + k0.t + d * (piece + 1) as f64 / n as f64;
        let ka = tg.next_k;
        let mut kb = grid.first_at_or_after(tb, ka);
        let last = rest.is_some() && piece + 1 == n;
        if last {
            kb = kb.max(ka + 1);
        }
        if kb == ka {
            continue;
        }
        // The cubic of this interval in `i = k - (ka - 1)`.
        let s0 = grid.t(ka - 1) - (t0 + k0.t);
        let x = k0.p + k0.v * s0 + k0.a * s0 * s0 / 2.0 + j * s0 * s0 * s0 / 6.0;
        let xv = k0.v + k0.a * s0 + j * s0 * s0 / 2.0;
        let xa = k0.a + j * s0;
        for (slot, (_, m)) in tg.motors.iter_mut().enumerate() {
            let (cm, pm) = (
                c.get(slot).copied().unwrap_or(0.0),
                p0.get(slot).copied().unwrap_or(0.0),
            );
            if last {
                m.close()?;
            }
            if cm == 0.0 {
                m.add_with(ka, kb, |k| Quad {
                    k0: k,
                    a0: pm,
                    a1: 0.0,
                    a2: 0.0,
                    a3: 0.0,
                })?;
            } else {
                m.add_cubic(
                    ka,
                    kb,
                    Quad {
                        k0: ka - 1,
                        a0: pm + cm * x,
                        a1: cm * xv * period,
                        a2: cm * xa * period * period / 2.0,
                        a3: cm * j * period * period * period / 6.0,
                    },
                )?;
            }
            if last {
                let target = rest
                    .and_then(|r| r.get(slot).copied())
                    .ok_or_else(|| GenError("no rest target for a motor".into()))?;
                m.close_at_rest(target)?;
            }
        }
        tg.next_k = kb;
    }
    Ok(tg.next_k - start)
}

#[cfg(test)]
mod tests;
