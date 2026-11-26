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

use bullet_proto::Tick;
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

#[derive(Debug, Clone, Copy, Default)]
struct Quality {
    /// Max |residual| of the kept samples, seconds.
    residual_s: f64,
    /// Median minus minimum RTT of the kept samples, seconds.
    jitter_s: f64,
    /// Host time spanned by the kept samples, seconds.
    span_s: f64,
    /// Host time of the newest sample, seconds since epoch.
    last_s: f64,
}

impl ClockModel {
    /// New model with a nominal rate from the device's capabilities.
    pub fn new(nominal_hz: u32) -> Self {
        Self {
            epoch: Instant::now(),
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

    /// Number of observations.
    pub fn len(&self) -> usize {
        self.obs.len()
    }

    /// True if no observations yet.
    pub fn is_empty(&self) -> bool {
        self.obs.is_empty()
    }

    fn fit(&mut self) {
        // Keep the better (lower-RTT) 75% of samples.
        let mut v: Vec<ClockObs> = self.obs.clone();
        v.sort_by_key(|o| o.rtt);
        let keep = (v.len() * 3).div_ceil(4).max(1);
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
        let rate = rate.max(1.0);
        let resid = v
            .iter()
            .map(|o| (o.tick as f64 - (self.offset + self.rate * o.host_s)).abs())
            .fold(0.0, f64::max);
        let (lo, hi) = v.iter().fold((f64::MAX, f64::MIN), |(lo, hi), o| {
            (lo.min(o.host_s), hi.max(o.host_s))
        });
        let rtt_min = v.first().map_or(0.0, |o| o.rtt.as_secs_f64());
        let rtt_med = v.get(v.len() / 2).map_or(0.0, |o| o.rtt.as_secs_f64());
        self.quality = Quality {
            residual_s: resid / rate,
            jitter_s: rtt_med - rtt_min,
            span_s: hi - lo,
            last_s: self.obs.iter().map(|o| o.host_s).fold(0.0, f64::max),
        };
    }

    /// Time since the newest clock sample, at host instant `at`.
    pub fn age(&self, at: Instant) -> Duration {
        let s = at.saturating_duration_since(self.epoch).as_secs_f64() - self.quality.last_s;
        Duration::from_secs_f64(s.max(0.0))
    }

    /// Estimated uncertainty of [`ClockModel::tick_at`] at host instant
    /// `at`, as host time. PROVISIONAL heuristic: the worst fit residual,
    /// grown linearly with the extrapolation distance relative to the span
    /// the samples cover (rate error), plus half the RTT jitter (one-way
    /// delay variation the midpoint cannot see). Infinite with fewer than
    /// two samples. It cannot see a *constant* asymmetry between the two
    /// link directions: that biases the offset by half the asymmetry
    /// without showing in any residual.
    pub fn uncertainty(&self, at: Instant) -> Duration {
        if self.obs.len() < 2 || self.quality.span_s <= 0.0 {
            return Duration::MAX;
        }
        let q = self.quality;
        let age = self.age(at).as_secs_f64();
        let u = q.residual_s * (1.0 + age / q.span_s) + q.jitter_s / 2.0;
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

    /// Estimated device tick `d` in the future (wire form).
    pub fn tick_in(&self, d: Duration) -> Tick {
        self.tick_at(Instant::now() + d) as u32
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

    #[test]
    fn inverse_and_extend_near() {
        let mut m = ClockModel::new(1_000_000);
        let t0 = Instant::now();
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
