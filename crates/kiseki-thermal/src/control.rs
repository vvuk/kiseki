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
/// off above `target + hysteresis`, unchanged in between.
#[derive(Debug, Clone)]
pub struct BangBang {
    /// Half band, °C.
    pub hysteresis: f64,
    on: bool,
}

impl BangBang {
    /// New, off.
    pub fn new(hysteresis: f64) -> Self {
        Self {
            hysteresis,
            on: false,
        }
    }
}

impl Controller for BangBang {
    fn update(&mut self, i: &ControlInput) -> f64 {
        if i.temp <= i.target - self.hysteresis {
            self.on = true;
        } else if i.temp >= i.target + self.hysteresis {
            self.on = false;
        }
        if self.on { i.max_power } else { 0.0 }
    }
    fn reset(&mut self) {
        self.on = false;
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
/// control (proportional gain `tau / (gain * response)`, integral time
/// `tau`), with conditional integration (anti-windup: the integral only
/// moves while the output is not saturated or the error pulls it back).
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
        let raw = ff + kp * err + self.integral;
        let u = raw.clamp(0.0, i.max_power);
        let saturated_high = raw > i.max_power && err > 0.0;
        let saturated_low = raw < 0.0 && err < 0.0;
        if !saturated_high && !saturated_low {
            self.integral += kp * err * dt / m.time_constant;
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
