// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Single-move planner: one straight toolhead move, from rest to rest,
//! with a trapezoidal velocity profile inside the configured limits, turned
//! into per-motor wire segments.
//!
//! # Profile
//!
//! [`plan`] picks the continuous trapezoid (accelerate, cruise, decelerate,
//! symmetric) in host seconds: peak speed `min(feed, limits)`, acceleration
//! the limit, a triangle when the move is too short to reach the peak.
//! Limits: the toolhead `max-velocity`/`max-accel`, each axis's own limits
//! divided by that axis's share of the direction (`|u_i|`), and the
//! steps-per-tick limit of the wire (`D1_LIMIT`) for every motor.
//!
//! # Discrete trapezoid and exact segments
//!
//! A device samples its motors once per motion tick. Per device, the
//! phases become whole motion ticks of that device's clock (via its fitted
//! rate): `n1 = n3 = ceil(ta f)`, `nc = round(tc f)`. The toolhead's
//! normalised distance `σ` then advances per tick by
//!
//! ```text
//! accel:  δ_k = v (k+1)/n1      k = 0..n1      (reaches v)
//! cruise: δ_k = v               k = 0..nc
//! decel:  δ_k = v (n3-k)/n3     k = 0..n3      (reaches 0: at rest)
//! ```
//!
//! with `v = 1 / ((n1 + n3)/2 + 1 + nc)` so that `Σ δ = 1`. Each phase is
//! a linear sequence of deltas, so position is a quadratic in the tick
//! index. A motor whose travel is `Δ` (microsteps) follows `Δ σ` because
//! the kinematics is linear: **one order-2 segment per phase, exactly**;
//! the only error is rounding the coefficients to the wire's fixed-point
//! grid (`docs/motion.md`, "Error bounds"), bounded by
//! [`rounding_bound`]. The decel segment is `decel_to_rest`, which ends
//! inside `END_D1_TOLERANCE`. Peak speed and acceleration of the discrete
//! profile never exceed the continuous plan's (`n1 >= ta f`, and the
//! denominator of `v` is at least `(ta + tc) f`).
//!
//! # Seams (not built)
//!
//! * Lookahead / junction blending: [`plan`] always starts and ends at
//!   rest. A lookahead planner would hand this module per-move entry and
//!   exit speeds; the phase construction stays the same with non-zero end
//!   speeds (accel segment from `v0`, decel to `v1`), and only the last move
//!   of a released batch ends at rest.
//! * Input shaping and pressure advance (bean blt-8pad): they change the
//!   motor trajectories away from `Δ σ`, so they would sit between the
//!   profile and [`motor_segments`]: sum of shifted polynomials (stays
//!   exact) or sample and refit (needs a fitting error budget).

use bullet_host::motion::{decel_to_rest, segment_from_poly};
use bullet_motion_eval::{D1_LIMIT, MAX_DURATION, ONE, d1_frac_bits, d2_frac_bits};
use bullet_proto::WireSegment;

/// A continuous trapezoid in host seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Profile {
    /// Toolhead distance, mm.
    pub distance: f64,
    /// Peak speed, mm/s.
    pub peak: f64,
    /// Acceleration used, mm/s^2.
    pub accel: f64,
    /// Accelerating time (= decelerating time), s.
    pub ta: f64,
    /// Cruise time, s.
    pub tc: f64,
}

impl Profile {
    /// Total time, s.
    pub fn duration(&self) -> f64 {
        2.0 * self.ta + self.tc
    }
}

/// Plan a rest-to-rest move of `distance` mm at most `v` mm/s and `a`
/// mm/s^2.
pub fn plan(distance: f64, v: f64, a: f64) -> Result<Profile, String> {
    if !(distance.is_finite() && v.is_finite() && a.is_finite()) || v <= 0.0 || a <= 0.0 {
        return Err(format!(
            "bad move: distance {distance} mm, speed {v} mm/s, accel {a} mm/s^2"
        ));
    }
    let d = distance.abs();
    let ta_full = v / a;
    let (peak, ta, tc) = if a * ta_full * ta_full >= d {
        // Triangle: d = a ta^2.
        let ta = (d / a).sqrt();
        (a * ta, ta, 0.0)
    } else {
        (v, ta_full, (d - a * ta_full * ta_full) / v)
    };
    Ok(Profile {
        distance: d,
        peak,
        accel: a,
        ta,
        tc,
    })
}

/// A profile in one device's motion ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phases {
    /// Accelerating ticks (>= 1).
    pub n1: u32,
    /// Cruise ticks.
    pub nc: u32,
    /// Decelerating ticks (>= 1).
    pub n3: u32,
}

impl Phases {
    /// Phases for a device sampling `f` times per host second.
    pub fn new(p: &Profile, f: f64) -> Result<Self, String> {
        let n1 = (p.ta * f).ceil().max(1.0);
        let nc = (p.tc * f).round().max(0.0);
        let max = f64::from(u32::MAX / 4);
        if n1 > max || nc > max {
            return Err(format!("move of {:.1} s is too long", p.duration()));
        }
        Ok(Self {
            n1: n1 as u32,
            nc: nc as u32,
            n3: n1 as u32,
        })
    }

    /// Total motion ticks.
    pub fn total(&self) -> u64 {
        u64::from(self.n1) + u64::from(self.nc) + u64::from(self.n3)
    }

    /// Peak normalised delta per tick (`v` in the module docs).
    pub fn peak(&self) -> f64 {
        1.0 / ((f64::from(self.n1) + f64::from(self.n3)) / 2.0 + 1.0 + f64::from(self.nc))
    }

    /// Exact ideal normalised position `σ` after `k` samples (0..=total).
    pub fn sigma(&self, k: u64) -> f64 {
        let v = self.peak();
        let (n1, nc, n3) = (u64::from(self.n1), u64::from(self.nc), u64::from(self.n3));
        let tri = |m: u64| (m * (m + 1)) as f64 / 2.0;
        if k <= n1 {
            v / n1 as f64 * tri(k)
        } else if k <= n1 + nc {
            v * (n1 + 1) as f64 / 2.0 + v * (k - n1) as f64
        } else {
            let j = (k - n1 - nc).min(n3);
            // Σ_{i<j} (n3 - i) = j n3 - j(j-1)/2
            let dec = (j * n3) as f64 - (j * j.saturating_sub(1)) as f64 / 2.0;
            v * (n1 + 1) as f64 / 2.0 + v * nc as f64 + v / n3 as f64 * dec
        }
    }
}

/// The segments of one motor travelling `delta` microsteps over `ph`
/// (refused above `max_per_tick` microsteps per motion tick):
/// accel, cruise (split into pieces of at most `max_chunk` ticks, at most
/// `MAX_DURATION`), decel to rest; all order <= 2.
pub fn motor_segments(
    delta: f64,
    ph: &Phases,
    max_per_tick: f64,
    max_chunk: u32,
) -> Result<Vec<WireSegment>, String> {
    let max_chunk = max_chunk.clamp(1, MAX_DURATION);
    let v = delta * ph.peak();
    if !v.is_finite() {
        return Err(format!("bad travel {delta}"));
    }
    if v.abs() > max_per_tick {
        return Err(format!(
            "{:.2} microsteps per motion tick exceeds the device's limit {max_per_tick:.2}",
            v.abs()
        ));
    }
    if v.abs() >= (D1_LIMIT / ONE) as f64 {
        return Err(format!(
            "{v:.1} microsteps per motion tick exceeds the wire limit {}",
            D1_LIMIT / ONE
        ));
    }
    let mut out = Vec::new();
    let a = v / f64::from(ph.n1);
    // d1 = v0 + a/2 = a, d2 = a: deltas a (k + 1).
    out.push(segment_from_poly(a / 2.0, a, 0.0, ph.n1));
    let mut left = ph.nc;
    while left > 0 {
        let n = left.min(max_chunk);
        out.push(segment_from_poly(v, 0.0, 0.0, n));
        left -= n;
    }
    out.push(decel_to_rest(v, ph.n3));
    Ok(out)
}

/// Bound (microsteps) on |evaluated - ideal| after a stream of `segs`:
/// per segment `n 2^-(f1+1) + C(n,2) 2^-(f2+1)` (order <= 2; position
/// carries over, so the bounds add). `docs/motion.md`, "Error bounds".
pub fn rounding_bound(segs: &[WireSegment]) -> f64 {
    segs.iter()
        .map(|s| {
            let n = f64::from(s.duration);
            n * 2f64.powi(-(d1_frac_bits(s.duration) as i32 + 1))
                + n * (n - 1.0) / 2.0 * 2f64.powi(-(d2_frac_bits(s.duration) as i32 + 1))
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_shapes() {
        let p = plan(100.0, 50.0, 1000.0).unwrap();
        assert!((p.ta - 0.05).abs() < 1e-12);
        assert!((p.tc - (100.0 - 2.5) / 50.0).abs() < 1e-12);
        let t = plan(1.0, 50.0, 1000.0).unwrap();
        assert_eq!(t.tc, 0.0);
        assert!((t.peak - (1000.0f64).sqrt()).abs() < 1e-9);
        assert!(plan(1.0, 0.0, 1.0).is_err());
    }

    #[test]
    fn sigma_sums_to_one() {
        for ph in [
            Phases {
                n1: 1,
                nc: 0,
                n3: 1,
            },
            Phases {
                n1: 7,
                nc: 3,
                n3: 7,
            },
            Phases {
                n1: 400,
                nc: 12345,
                n3: 400,
            },
        ] {
            assert!((ph.sigma(ph.total()) - 1.0).abs() < 1e-12, "{ph:?}");
            // Deltas: rising, flat, falling to v/n3.
            let d = |k: u64| ph.sigma(k + 1) - ph.sigma(k);
            let v = ph.peak();
            assert!((d(u64::from(ph.n1) - 1) - v).abs() < 1e-12);
            assert!((d(ph.total() - 1) - v / f64::from(ph.n3)).abs() < 1e-12);
        }
    }
}
