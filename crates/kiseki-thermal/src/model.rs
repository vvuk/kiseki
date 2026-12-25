// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lumped first-order-plus-dead-time thermal model and its identification.
//!
//! `dT/dt = (gain * u - (T - ambient) * (1 + fan_loss * f)) / time_constant`,
//! seen by the sensor `dead_time` later; `u` = heater duty (0..1 of full
//! power), `f` = fan duty (0..1).

/// Model parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalModel {
    /// Steady-state rise above ambient at full power, fan off, °C.
    pub gain: f64,
    /// Time constant, s.
    pub time_constant: f64,
    /// Dead time (sensor lag), s.
    pub dead_time: f64,
    /// Extra loss at full fan as a fraction of the base loss (0.5 = 50 %
    /// more loss).
    pub fan_loss: f64,
    /// Ambient, °C (the controller re-measures it at start).
    pub ambient: f64,
}

impl ThermalModel {
    /// Rate of change, °C/s.
    pub fn rate(&self, t: f64, u: f64, f: f64) -> f64 {
        (self.gain * u - (t - self.ambient) * (1.0 + self.fan_loss * f)) / self.time_constant
    }

    /// Duty holding `t` steady with fan `f`.
    pub fn hold_duty(&self, t: f64, f: f64) -> f64 {
        ((t - self.ambient) * (1.0 + self.fan_loss * f) / self.gain).max(0.0)
    }

    /// Parameters are physical (positive, finite).
    pub fn valid(&self) -> bool {
        self.gain.is_finite()
            && self.gain > 0.0
            && self.time_constant.is_finite()
            && self.time_constant > 0.0
            && self.dead_time.is_finite()
            && self.dead_time >= 0.0
            && self.fan_loss.is_finite()
            && self.fan_loss >= 0.0
            && self.ambient.is_finite()
            && (-40.0..=150.0).contains(&self.ambient)
    }
}

/// One calibration sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Time, s.
    pub t: f64,
    /// Measured temperature, °C.
    pub temp: f64,
    /// Heater duty applied from this sample to the next, 0..1.
    pub u: f64,
    /// Fan duty, 0..1.
    pub fan: f64,
}

/// Fit result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// The model.
    pub model: ThermalModel,
    /// RMS of the rate residual, °C/s.
    pub rms: f64,
}

/// The rise rate and the sensor's lag from evenly spaced samples of a climb
/// at full power and a coast, without a fan. For each candidate lag `d`
/// (0..=`max_dead`, in sample steps) the rate `(T[k+s] - T[k]) / (s dt)`
/// (stride `s` = 4 s smooths noise) is regressed on the duty seen through a
/// first-order lag `d` and `T - amb` (each averaged over the stride) by
/// least squares; the lag with the smallest residual wins and is reported
/// as `dead_time` (the controller treats it as a delay).
///
/// `gain / time_constant` (the rise at full power) and the lag are good
/// from so short a run. The gain alone is not: it takes heat that metal
/// around the block still soaks up for loss ([`crate::tune`] measures it).
pub fn fit(samples: &[Sample], ambient: f64, max_dead: f64) -> Result<Fit, String> {
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return Err("no samples to fit".into());
    };
    if samples.len() < 40 {
        return Err(format!("{} samples: too few to fit", samples.len()));
    }
    let dt = (last.t - first.t) / (samples.len() - 1) as f64;
    if dt.is_nan() || dt <= 0.0 {
        return Err("samples are not spaced in time".into());
    }
    let stride = ((4.0 / dt).round() as usize).max(1);
    let max_d = (max_dead / dt).round() as usize;
    let mut best: Option<Fit> = None;
    for d in 0..=max_d {
        // The duty seen through a first-order lag of d steps: the sensor
        // lag of a two-node plant (block + sensor) enters the sensor's
        // equation exactly as a lag on the duty, `dTs/dt = a L(u) - b Ts'`.
        let lagged: Vec<f64> = if d == 0 {
            samples.iter().map(|s| s.u).collect()
        } else {
            let alpha = 1.0 - (-1.0 / d as f64).exp();
            let mut acc = first.u;
            samples
                .iter()
                .map(|s| {
                    let seen = acc;
                    acc += alpha * (s.u - acc);
                    seen
                })
                .collect()
        };
        // Rows (u, -x, y), and the sums of the normal equations. Duty and
        // temperature are averaged over the stride, so they are centred like
        // the rate.
        let rows: Vec<[f64; 3]> = samples
            .windows(stride + 1)
            .zip(lagged.windows(stride))
            .map(|(s, u)| {
                let w = stride as f64;
                let x = s.iter().take(stride).map(|s| s.temp - ambient).sum::<f64>() / w;
                let y = (s.last().map_or(0.0, |s| s.temp) - s.first().map_or(0.0, |s| s.temp))
                    / (w * dt);
                [u.iter().sum::<f64>() / w, -x, y]
            })
            .collect();
        if rows.len() < 10 {
            continue;
        }
        let dot = |i: usize, j: usize| rows.iter().map(|r| r[i] * r[j]).sum::<f64>();
        let (uu, ux, xx, uy, xy) = (dot(0, 0), dot(0, 1), dot(1, 1), dot(0, 2), dot(1, 2));
        let det = uu * xx - ux * ux;
        let (a, b) = ((uy * xx - xy * ux) / det, (uu * xy - ux * uy) / det);
        if !(a > 0.0 && b > 0.0 && a.is_finite() && b.is_finite()) {
            continue;
        }
        let ss: f64 = rows
            .iter()
            .map(|r| (r[0] * a + r[1] * b - r[2]).powi(2))
            .sum();
        let rms = (ss / rows.len() as f64).sqrt();
        let model = ThermalModel {
            gain: a / b,
            time_constant: 1.0 / b,
            dead_time: d as f64 * dt,
            fan_loss: 0.0,
            ambient,
        };
        if best.is_none_or(|bst| rms < bst.rms) {
            best = Some(Fit { model, rms });
        }
    }
    best.filter(|b| b.model.valid())
        .ok_or_else(|| "no physical model fits the samples (did the heater heat?)".into())
}
