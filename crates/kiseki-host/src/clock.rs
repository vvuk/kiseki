// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device clock estimation.
//!
//! Each `GetClock` exchange gives (host send time, device tick, host receive
//! time). We take the midpoint as the host time of the device reading,
//! extend the 32-bit tick to 64 bits, and fit `tick = offset + rate * t` by
//! least squares over a sliding window (preferring low-RTT samples).
//! PROVISIONAL: no outlier rejection beyond RTT filtering.

use kiseki_proto::Tick;
use std::time::{Duration, Instant};

/// Extends wrapping 32-bit ticks to monotonic 64-bit ticks. Correct as long
/// as consecutive observations are less than 2^31 ticks apart.
#[derive(Debug, Clone, Copy, Default)]
pub struct TickExtender {
    last: Option<u64>,
}

impl TickExtender {
    /// Extend `t`.
    pub fn extend(&mut self, t: Tick) -> u64 {
        let v = match self.last {
            None => u64::from(t),
            Some(last) => {
                let d = t.wrapping_sub(last as u32) as i32;
                last.wrapping_add_signed(i64::from(d))
            }
        };
        self.last = Some(v);
        v
    }
}

/// One clock exchange.
#[derive(Debug, Clone, Copy)]
pub struct ClockObs {
    /// Host time of the reading (midpoint), seconds since the model epoch.
    pub host_s: f64,
    /// Extended device tick.
    pub tick: u64,
    /// Round-trip time.
    pub rtt: Duration,
}

/// Linear clock model for one device.
#[derive(Debug, Clone)]
pub struct ClockModel {
    clock: kiseki_time::Clock,
    epoch: Instant,
    ext: TickExtender,
    obs: Vec<ClockObs>,
    window: usize,
    nominal_hz: f64,
    /// Fitted rate (ticks per second).
    pub rate: f64,
    /// Fitted tick at epoch.
    pub offset: f64,
    /// Quality of the last fit (see [`ClockModel::uncertainty`]).
    quality: Quality,
}

#[derive(Debug, Clone, Default)]
struct Quality {
    /// Kept samples: (host seconds, error bound seconds).
    kept: Vec<(f64, f64)>,
    /// Mean host time of the kept samples.
    t_mean: f64,
    /// Sum of squared deviations of the kept host times.
    sxx: f64,
    /// Host time of the newest sample, seconds since epoch.
    last_s: f64,
}

impl ClockModel {
    /// New model with a nominal rate from the device's capabilities, on
    /// the host time source `clock` (the device client's,
    /// [`crate::Client::clock`]).
    pub fn new(nominal_hz: u32, clock: &kiseki_time::Clock) -> Self {
        Self {
            clock: clock.clone(),
            epoch: clock.now(),
            ext: TickExtender::default(),
            obs: Vec::new(),
            window: 64,
            nominal_hz: f64::from(nominal_hz),
            rate: f64::from(nominal_hz),
            offset: 0.0,
            quality: Quality::default(),
        }
    }

    /// Add an exchange.
    pub fn add(&mut self, sent: Instant, tick: Tick, received: Instant) {
        let rtt = received.saturating_duration_since(sent);
        let mid = sent + rtt / 2;
        let host_s = mid.saturating_duration_since(self.epoch).as_secs_f64();
        let tick = self.ext.extend(tick);
        self.obs.push(ClockObs { host_s, tick, rtt });
        if self.obs.len() > self.window {
            self.obs.remove(0);
        }
        self.fit();
    }

    /// Round-trip time of the newest exchange.
    pub fn last_rtt(&self) -> Option<Duration> {
        self.obs.last().map(|o| o.rtt)
    }

    /// Least round-trip time in the model's window.
    pub fn min_rtt(&self) -> Option<Duration> {
        self.obs.iter().map(|o| o.rtt).min()
    }

    /// Number of observations.
    pub fn len(&self) -> usize {
        self.obs.len()
    }

    /// True if no observations yet.
    pub fn is_empty(&self) -> bool {
        self.obs.is_empty()
    }

    fn fit(&mut self) {
        // Minimum-RTT filtering: keep the better (lower-RTT) half of the
        // samples; their midpoints are the least disturbed by delay jitter.
        let mut v: Vec<ClockObs> = self.obs.clone();
        v.sort_by_key(|o| o.rtt);
        let median_rtt = v.get(v.len() / 2).map_or(0.0, |o| o.rtt.as_secs_f64());
        let keep = v.len().div_ceil(2).max(2.min(v.len()));
        v.truncate(keep);
        let Some(first) = v.first().copied() else {
            return;
        };
        if v.len() < 2 {
            self.rate = self.nominal_hz;
            self.offset = first.tick as f64 - self.rate * first.host_s;
            return;
        }
        // Centre for numerical stability.
        let n = v.len() as f64;
        let t0 = v.iter().map(|o| o.host_s).sum::<f64>() / n;
        let k0 = v
            .iter()
            .map(|o| (o.tick as i64 - first.tick as i64) as f64)
            .sum::<f64>()
            / n;
        let (mut sxy, mut sxx) = (0.0, 0.0);
        for o in &v {
            let x = o.host_s - t0;
            let y = (o.tick as i64 - first.tick as i64) as f64 - k0;
            sxy += x * y;
            sxx += x * x;
        }
        let rate = if sxx > 1e-12 {
            sxy / sxx
        } else {
            self.nominal_hz
        };
        self.rate = rate;
        self.offset = first.tick as f64 + k0 - rate * t0;
        // Per-sample bound on the midpoint error for symmetric base delay:
        // |e_i| <= (rtt_i - rtt_true_min) / 2, split as the excess over the
        // best observed RTT plus an allowance for the best sample's own
        // jitter (taken as half the median excess, a heuristic).
        let rtt_min = v.first().map_or(0.0, |o| o.rtt.as_secs_f64());
        let j_best = (median_rtt - rtt_min).max(0.0) / 2.0;
        let kept: Vec<(f64, f64)> = v
            .iter()
            .map(|o| (o.host_s, (o.rtt.as_secs_f64() - rtt_min) / 2.0 + j_best))
            .collect();
        let tm = kept.iter().map(|k| k.0).sum::<f64>() / kept.len() as f64;
        let sxx = kept.iter().map(|k| (k.0 - tm) * (k.0 - tm)).sum::<f64>();
        self.quality = Quality {
            kept,
            t_mean: tm,
            sxx,
            last_s: self.obs.iter().map(|o| o.host_s).fold(0.0, f64::max),
        };
    }

    /// Time since the newest clock sample, at host instant `at`.
    pub fn age(&self, at: Instant) -> Duration {
        let s = at.saturating_duration_since(self.epoch).as_secs_f64() - self.quality.last_s;
        Duration::from_secs_f64(s.max(0.0))
    }

    /// Bound on the error of [`ClockModel::tick_at`] at host instant `at`,
    /// as host time, for links whose two directions have the same base
    /// delay. The fit is a linear combination of the kept samples,
    /// `tick(at) = sum w_i(at) * y_i`; with every sample's midpoint error
    /// bounded by `E_i` (its RTT excess over the best sample, halved, plus
    /// an allowance for the best sample's own jitter), the prediction error
    /// is at most `sum |w_i(at)| * E_i`. This grows with the distance from
    /// the sampled interval, so extrapolation is covered. Infinite with
    /// fewer than two samples. It cannot see a *constant* asymmetry
    /// between the two directions, which biases the offset by half the
    /// asymmetry without showing in any RTT.
    pub fn uncertainty(&self, at: Instant) -> Duration {
        let q = &self.quality;
        if q.kept.len() < 2 || q.sxx <= 0.0 {
            return Duration::MAX;
        }
        let t = if at >= self.epoch {
            at.duration_since(self.epoch).as_secs_f64()
        } else {
            -self.epoch.duration_since(at).as_secs_f64()
        };
        let n = q.kept.len() as f64;
        let u: f64 = q
            .kept
            .iter()
            .map(|(x, e)| (1.0 / n + (t - q.t_mean) * (x - q.t_mean) / q.sxx).abs() * e)
            .sum();
        Duration::from_secs_f64(u.max(0.0))
    }

    /// Estimated extended device tick at host instant `t`.
    pub fn tick_at(&self, t: Instant) -> u64 {
        let s = t.saturating_duration_since(self.epoch).as_secs_f64();
        (self.offset + self.rate * s).max(0.0) as u64
    }

    /// Host instant at which the device's extended tick is `tick`
    /// (inverse of [`ClockModel::tick_at`]).
    pub fn instant_at(&self, tick: f64) -> Instant {
        let s = (tick - self.offset) / self.rate.max(1.0);
        if s >= 0.0 {
            self.epoch + Duration::from_secs_f64(s)
        } else {
            self.epoch
                .checked_sub(Duration::from_secs_f64(-s))
                .unwrap_or(self.epoch)
        }
    }

    /// Extended (non-wrapping) device tick for wire tick `t`, taking the
    /// wrap nearest to the model's estimate at host instant `near`.
    pub fn extend_near(&self, t: Tick, near: Instant) -> u64 {
        let base = self.tick_at(near);
        base.wrapping_add_signed(i64::from(t.wrapping_sub(base as u32) as i32))
    }

    /// Estimated extended device tick at host instant `t`, unrounded.
    pub fn tick_at_f64(&self, t: Instant) -> f64 {
        let s = if t >= self.epoch {
            t.duration_since(self.epoch).as_secs_f64()
        } else {
            -self.epoch.duration_since(t).as_secs_f64()
        };
        self.offset + self.rate * s
    }

    /// The host time source this model reads "now" from.
    pub fn host_clock(&self) -> &kiseki_time::Clock {
        &self.clock
    }

    /// Estimated extended device tick now.
    pub fn tick_now(&self) -> u64 {
        self.tick_at(self.clock.now())
    }

    /// Estimated device tick `d` in the future (wire form).
    pub fn tick_in(&self, d: Duration) -> Tick {
        self.tick_at(self.clock.now() + d) as u32
    }

    /// Estimated rate error vs nominal, ppm.
    pub fn ppm(&self) -> f64 {
        (self.rate / self.nominal_hz - 1.0) * 1e6
    }

    /// Max |residual| (ticks) of the fit over current samples.
    pub fn max_residual(&self) -> f64 {
        self.obs
            .iter()
            .map(|o| (o.tick as f64 - (self.offset + self.rate * o.host_s)).abs())
            .fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic generator (no extra crate).
    struct Lcg(u64);
    impl Lcg {
        fn f(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
        }
    }

    /// Over many seeds of symmetric random delay jitter (incl. outliers),
    /// extrapolated and interpolated predictions stay within the stated
    /// uncertainty, every time.
    #[test]
    fn uncertainty_bounds_error_for_symmetric_jitter() {
        let mut worst = 0.0f64;
        for seed in 0..600u64 {
            let mut g = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let ppm = (g.f() - 0.5) * 400.0;
            let rate = 2.5e6 * (1.0 + ppm * 1e-6);
            // Ticks stay below 2^32 (the model extends from the first one).
            let off = g.f() * 4.2e9;
            let d = 1e-4 + g.f() * 2e-3;
            let jmax = [5e-6, 20e-6, 100e-6, 500e-6][(seed % 4) as usize];
            let gap = 0.2 + g.f() * 2.0;
            let jit = |g: &mut Lcg| {
                if g.f() < 0.05 {
                    g.f() * 5e-3
                } else {
                    g.f() * jmax
                }
            };
            let true_tick = |t: f64| off + rate * t;
            let c = kiseki_time::World::new(seed);
            let mut m = ClockModel::new(2_500_000, &c);
            // Host instants after the model's epoch.
            let base = c.now() + Duration::from_millis(1);
            let at = |s: f64| base + Duration::from_secs_f64(s);
            let mut t = 0.01;
            let sample = |m: &mut ClockModel, t: f64, g: &mut Lcg| {
                let (j1, j2) = (jit(g), jit(g));
                let read = t + d + j1;
                let tick = (true_tick(read) as u64) as u32;
                m.add(at(t), tick, at(read + d + j2));
            };
            for _ in 0..24 {
                sample(&mut m, t, &mut g);
                t += 0.005;
            }
            // Extrapolation over the gap.
            let q = t + gap;
            let check = |m: &ClockModel, q: f64, worst: &mut f64| {
                let err = (m.tick_at_f64(at(q)) - true_tick(q)) / rate;
                let u = m.uncertainty(at(q)).as_secs_f64();
                *worst = worst.max(err.abs() / u);
                assert!(
                    err.abs() <= u,
                    "seed {seed}: error {err:e} s > bound {u:e} s"
                );
            };
            // The model's tick extension starts from the first sample.
            check(&m, q, &mut worst);
            t += gap;
            for _ in 0..8 {
                sample(&mut m, t, &mut g);
                t += 0.005;
            }
            // Interpolation inside the gap.
            check(&m, t - gap / 2.0, &mut worst);
            check(&m, t + 0.5, &mut worst);
        }
        println!("worst error / stated bound: {worst:.3}");
    }

    #[test]
    fn inverse_and_extend_near() {
        let c = kiseki_time::World::new(0);
        let mut m = ClockModel::new(1_000_000, &c);
        let t0 = c.now();
        m.add(t0, u32::MAX - 10, t0);
        m.add(
            t0 + Duration::from_secs(1),
            999_989,
            t0 + Duration::from_secs(1),
        );
        let at = t0 + Duration::from_millis(500);
        let k = m.tick_at_f64(at);
        let back = m.instant_at(k);
        let err = if back > at { back - at } else { at - back };
        assert!(err < Duration::from_micros(1));
        // A wire tick just past the wrap maps beyond 2^32.
        let e = m.extend_near(5, t0);
        assert_eq!(e, u64::from(u32::MAX) + 6);
    }

    #[test]
    fn extender_wraps() {
        let mut e = TickExtender::default();
        assert_eq!(e.extend(u32::MAX - 1), u64::from(u32::MAX - 1));
        assert_eq!(e.extend(3), u64::from(u32::MAX) + 4);
        assert_eq!(e.extend(1), u64::from(u32::MAX) + 2);
    }
}
