// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Lumped first-order-plus-dead-time thermal model and its identification.
//!
//! `dT/dt = (gain * u - (T - ambient) * (1 + fan_loss * f)) / time_constant`,
//! seen by the sensor `dead_time` later; `u` = heater duty (0..1 of full
//! power), `f` = fan duty (0..1).

use crate::sensor::solve3;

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

/// Identify a model from evenly spaced samples (heating, coasting and,
/// for `fan_loss`, a part with the fan on). For each candidate dead time
/// sensor lag `d` (0..=`max_dead`, in sample steps) the rate
/// `(T[k+s] - T[k]) / (s dt)` (stride `s` = 4 s smooths noise and
/// bang-bang switching) is regressed on the duty seen through a
/// first-order lag `d`, `T - amb` and `f (T - amb)` (each averaged over the
/// stride) by least squares; the lag with the smallest residual wins and
/// is reported as `dead_time` (the controller treats it as a delay). Without fan variation the fan term is dropped.
pub fn fit(samples: &[Sample], ambient: f64, max_dead: f64) -> Result<Fit, String> {
    if samples.len() < 40 {
        return Err(format!("{} samples: too few to fit", samples.len()));
    }
    let dt = (samples[samples.len() - 1].t - samples[0].t) / (samples.len() - 1) as f64;
    if dt.is_nan() || dt <= 0.0 {
        return Err("samples are not spaced in time".into());
    }
    let stride = ((4.0 / dt).round() as usize).max(1);
    let fan_used = samples.iter().any(|s| s.fan > 0.05);
    let max_d = (max_dead / dt).round() as usize;
    let mut best: Option<Fit> = None;
    for d in 0..=max_d {
        let mut ata = [[0.0f64; 3]; 3];
        let mut atb = [0.0f64; 3];
        let mut n = 0usize;
        let mut rows = Vec::new();
        // The duty seen through a first-order lag of d steps: the sensor
        // lag of a two-node plant (block + sensor) enters the sensor's
        // equation exactly as a lag on the duty, `dTs/dt = a L(u) - b Ts'`.
        let tau_s = d as f64 * dt;
        let alpha = if d == 0 {
            1.0
        } else {
            1.0 - (-dt / tau_s).exp()
        };
        let mut lagged = Vec::with_capacity(samples.len());
        let mut acc = samples[0].u;
        for s in samples {
            lagged.push(acc);
            acc += alpha * (s.u - acc);
        }
        for k in 0..samples.len().saturating_sub(stride) {
            let y = (samples[k + stride].temp - samples[k].temp) / (stride as f64 * dt);
            // Duty and fan averaged over the stride (delayed by d).
            // Duty (delayed by d), fan and temperature averaged over the
            // stride, so every regressor is centred like the rate.
            let mut u = 0.0;
            let mut fx = 0.0;
            let mut x = 0.0;
            for j in 0..stride {
                let xj = samples[k + j].temp - ambient;
                u += if d == 0 {
                    samples[k + j].u
                } else {
                    lagged[k + j]
                };
                fx += samples[k + j].fan * xj;
                x += xj;
            }
            let w = stride as f64;
            let (u, fx, x) = (u / w, fx / w, x / w);
            let row = [u, -x, if fan_used { -fx } else { 0.0 }];
            for i in 0..3 {
                for j in 0..3 {
                    ata[i][j] += row[i] * row[j];
                }
                atb[i] += row[i] * y;
            }
            rows.push((row, y));
            n += 1;
        }
        if n < 10 {
            continue;
        }
        if !fan_used {
            ata[2][2] = 1.0;
        }
        let m = [
            [ata[0][0], ata[0][1], ata[0][2], atb[0]],
            [ata[1][0], ata[1][1], ata[1][2], atb[1]],
            [ata[2][0], ata[2][1], ata[2][2], atb[2]],
        ];
        let Some([a, b, c]) = solve3(m) else { continue };
        let ss: f64 = rows
            .iter()
            .map(|(r, y)| {
                let e = r[0] * a + r[1] * b + r[2] * c - y;
                e * e
            })
            .sum();
        let rms = (ss / n as f64).sqrt();
        if !(b > 0.0 && a > 0.0) {
            continue;
        }
        let model = ThermalModel {
            gain: a / b,
            time_constant: 1.0 / b,
            dead_time: d as f64 * dt,
            fan_loss: (c / b).max(0.0),
            ambient,
        };
        if best.is_none_or(|bst| rms < bst.rms) {
            best = Some(Fit { model, rms });
        }
    }
    best.filter(|b| b.model.valid())
        .ok_or_else(|| "no physical model fits the samples (did the heater heat?)".into())
}
