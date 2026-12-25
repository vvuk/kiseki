// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Heater controllers. A controller runs once per sensor report (the
//! machine calls it at the report rate, through the `kiseki-time` clock)
//! and returns the duty for the next period; the machine sends it to the
//! device as a duty with a deadline.

use crate::model::ThermalModel;

/// One control step's input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlInput {
    /// Time since the previous step, s.
    pub dt: f64,
    /// Measured temperature, °C.
    pub temp: f64,
    /// Target, °C (> 0).
    pub target: f64,
    /// Fan duty now, 0..1 (of the fan the model names; 0 without one).
    pub fan: f64,
    /// Largest duty allowed, 0..1.
    pub max_power: f64,
}

/// A heater controller.
pub trait Controller: Send + std::fmt::Debug {
    /// Duty 0..=`max_power` for the next period.
    fn update(&mut self, i: &ControlInput) -> f64;
    /// Forget state (target set from 0, after a fault).
    fn reset(&mut self);
    /// Short name for status output.
    fn name(&self) -> &'static str;
    /// Internal state is finite (a NaN must fault, not silently zero).
    fn healthy(&self) -> bool {
        true
    }
}

/// Bang-bang with hysteresis: full `max_power` below `target - hysteresis`,
/// off above `target + hysteresis`, unchanged in between. With a `lead`
/// (s) it switches off early, once `temp + rate x lead` reaches the upper
/// edge (`rate` = rise over the last 3 s): with a sensor lagging the block
/// by about `lead` seconds this removes most of the overshoot.
#[derive(Debug, Clone)]
pub struct BangBang {
    /// Half band, °C.
    pub hysteresis: f64,
    /// Prediction horizon, s (0: classic bang-bang).
    pub lead: f64,
    on: bool,
    hist: std::collections::VecDeque<(f64, f64)>,
    t: f64,
}

impl BangBang {
    /// New, off, classic (no lead).
    pub fn new(hysteresis: f64) -> Self {
        Self::with_lead(hysteresis, 0.0)
    }

    /// New, off, predictive switch-off with `lead` s.
    pub fn with_lead(hysteresis: f64, lead: f64) -> Self {
        Self {
            hysteresis,
            lead: lead.max(0.0),
            on: false,
            hist: std::collections::VecDeque::new(),
            t: 0.0,
        }
    }
}

impl Controller for BangBang {
    fn update(&mut self, i: &ControlInput) -> f64 {
        self.t += i.dt.max(0.0);
        self.hist.push_back((self.t, i.temp));
        while self.hist.front().is_some_and(|&(t, _)| self.t - t > 3.0) {
            self.hist.pop_front();
        }
        let rate = match (self.hist.front(), self.hist.back()) {
            (Some(&(t0, v0)), Some(&(t1, v1))) if t1 - t0 >= 1.0 => (v1 - v0) / (t1 - t0),
            _ => 0.0,
        };
        let predicted = i.temp + rate.max(0.0) * self.lead;
        if i.temp <= i.target - self.hysteresis && predicted < i.target + self.hysteresis {
            self.on = true;
        } else if predicted >= i.target + self.hysteresis {
            self.on = false;
        }
        if self.on { i.max_power } else { 0.0 }
    }
    fn reset(&mut self) {
        self.on = false;
        self.hist.clear();
    }
    fn name(&self) -> &'static str {
        "bang-bang"
    }
}

/// Model-based controller: feed-forward from the identified model, a
/// Smith predictor that removes the dead time from the feedback (the model
/// runs ahead of the sensor; the difference between the measured and the
/// delayed modelled temperature corrects the estimate of the block's
/// temperature now) and a PI on the estimate tuned by internal model
/// control (proportional gain `tau / (gain * response)`). The integral adds
/// up what the model does not know (heat soaking away, filament, a draught):
/// the error less what the block's own movement accounts for, so a climb at
/// the pace asked for adds nothing and the integral time can be short (4 x
/// `response`, at most `tau`) without overshoot. It only moves while the
/// output is not saturated or it pulls it back (anti-windup).
/// The fan term in the model makes the feed-forward follow a part fan
/// switching on before any error appears.
#[derive(Debug, Clone)]
pub struct ModelController {
    /// Model.
    pub model: ThermalModel,
    /// Closed-loop time constant, s (smaller: faster, more overshoot risk
    /// with a wrong model).
    pub response: f64,
    x: Option<f64>,
    /// The last estimate of the block's temperature.
    before: Option<f64>,
    history: std::collections::VecDeque<f64>,
    integral: f64,
}

impl ModelController {
    /// New. `response` is clamped to at least the dead time.
    pub fn new(model: ThermalModel, response: f64) -> Self {
        Self {
            model,
            response: response.max(model.dead_time).max(1.0),
            x: None,
            before: None,
            history: std::collections::VecDeque::new(),
            integral: 0.0,
        }
    }

    /// The estimate of the block temperature now (model + measured
    /// correction), after the last update.
    pub fn estimate(&self) -> Option<f64> {
        self.x
    }
}

impl Controller for ModelController {
    fn update(&mut self, i: &ControlInput) -> f64 {
        let m = self.model;
        let dt = i.dt.max(1e-3);
        let delay = ((m.dead_time / dt).round() as usize).min(10_000);
        let x = *self.x.get_or_insert(i.temp);
        if self.history.is_empty() {
            for _ in 0..=delay {
                self.history.push_back(i.temp);
            }
        }
        while self.history.len() > delay + 1 {
            self.history.pop_front();
        }
        let delayed = self.history.front().copied().unwrap_or(x);
        let estimate = x + (i.temp - delayed);
        let err = i.target - estimate;
        let kp = m.time_constant / (m.gain * self.response);
        let ff = m.hold_duty(i.target, i.fan);
        // What the plant does beyond the model, seen as the block not closing
        // the error at the pace asked for (`err / response`).
        let moved = estimate - self.before.replace(estimate).unwrap_or(estimate);
        let missing = err * dt - self.response * moved;
        let raw = ff + kp * err + self.integral;
        let u = raw.clamp(0.0, i.max_power);
        let add = kp * missing / m.time_constant.min(4.0 * self.response);
        let saturated_high = raw > i.max_power && add > 0.0;
        let saturated_low = raw < 0.0 && add < 0.0;
        if !saturated_high && !saturated_low {
            self.integral += add;
            self.integral = self.integral.clamp(-i.max_power, i.max_power);
        }
        // Advance the undelayed model with the applied duty.
        let nx = x + dt * m.rate(x, u, i.fan);
        self.x = Some(nx);
        self.history.push_back(nx);
        u
    }
    fn reset(&mut self) {
        self.x = None;
        self.before = None;
        self.history.clear();
        self.integral = 0.0;
    }
    fn name(&self) -> &'static str {
        "model"
    }
    fn healthy(&self) -> bool {
        self.integral.is_finite()
            && self.x.is_none_or(f64::is_finite)
            && self.history.iter().all(|v| v.is_finite())
    }
}
