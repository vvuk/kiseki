// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host-side thermal runaway monitor (°C, with the target; complements the
//! device's raw-unit rules, which know no target).
//!
//! Rules, each with configurable numbers:
//!
//! * **not heating**: the duty stayed at or above `heating_duty` x the
//!   heater's maximum for `heating_window` s without the temperature rising
//!   `heating_rise` °C (sensor off the block, heater disconnected);
//! * **temperature lost**: once the target was reached, the temperature
//!   stayed more than `hold_band` °C below it for `hold_time` s (sensor
//!   falling off at temperature, heater failing);
//! * **heater stuck on**: with duty 0 (after a `stuck_grace` s settling
//!   time) the temperature rose `stuck_rise` °C above its minimum since
//!   (shorted MOSFET, SSR failed closed);
//! * **model divergence** (model controller only): every `heating_window`
//!   s the model, started from the measured temperature with the applied
//!   duties, predicts the rise; a predicted rise of at least 10 °C of
//!   which less than 30 % is measured, or a measured rise of
//!   `stuck_rise` °C more than predicted, is a fault.

use crate::model::ThermalModel;

/// Monitor numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorParams {
    /// s.
    pub heating_window: f64,
    /// °C.
    pub heating_rise: f64,
    /// Fraction of the maximum duty counted as "heating hard".
    pub heating_duty: f64,
    /// °C.
    pub hold_band: f64,
    /// s.
    pub hold_time: f64,
    /// °C.
    pub stuck_rise: f64,
    /// s.
    pub stuck_grace: f64,
}

impl MonitorParams {
    /// Defaults for a hotend.
    pub fn hotend() -> Self {
        Self {
            heating_window: 20.0,
            heating_rise: 2.0,
            heating_duty: 0.9,
            hold_band: 15.0,
            hold_time: 30.0,
            stuck_rise: 10.0,
            stuck_grace: 20.0,
        }
    }
    /// Defaults for a bed (slower).
    pub fn bed() -> Self {
        Self {
            heating_window: 60.0,
            heating_rise: 2.0,
            heating_duty: 0.9,
            hold_band: 10.0,
            hold_time: 60.0,
            stuck_rise: 10.0,
            stuck_grace: 60.0,
        }
    }
}

/// What the monitor found.
#[derive(Debug, Clone, PartialEq)]
pub enum Alarm {
    /// Rule "not heating": temperature rise over the window.
    NotHeating {
        /// Rise, °C.
        rise: f64,
    },
    /// Rule "temperature lost".
    TemperatureLost {
        /// Temperature, °C.
        temp: f64,
    },
    /// Rule "heater stuck on".
    StuckOn {
        /// Rise with the heater off, °C.
        rise: f64,
    },
    /// Model prediction and measurement disagree.
    ModelDivergence {
        /// Predicted rise, °C.
        predicted: f64,
        /// Measured rise, °C.
        measured: f64,
    },
}

impl std::fmt::Display for Alarm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Alarm::NotHeating { rise } => write!(
                f,
                "not heating: rose {rise:.1} °C at full power within the window (sensor off the heater block? heater disconnected?)"
            ),
            Alarm::TemperatureLost { temp } => write!(
                f,
                "temperature lost: {temp:.1} °C, far below the target it had reached (sensor fell off? heater failing?)"
            ),
            Alarm::StuckOn { rise } => write!(
                f,
                "heater stuck on: rose {rise:.1} °C with the heater off (shorted switch?)"
            ),
            Alarm::ModelDivergence {
                predicted,
                measured,
            } => write!(
                f,
                "model divergence: predicted {predicted:+.1} °C, measured {measured:+.1} °C over the window"
            ),
        }
    }
}

/// Monitor state for one heater.
#[derive(Debug, Clone)]
pub struct Monitor {
    /// Numbers.
    pub p: MonitorParams,
    heat: Option<(f64, f64)>,
    reached: bool,
    low_since: Option<f64>,
    off_since: Option<f64>,
    off_min: Option<f64>,
    model: Option<(f64, f64, f64)>,
    last_t: Option<f64>,
}

impl Monitor {
    /// New.
    pub fn new(p: MonitorParams) -> Self {
        Self {
            p,
            heat: None,
            reached: false,
            low_since: None,
            off_since: None,
            off_min: None,
            model: None,
            last_t: None,
        }
    }

    /// The target changed: "reached" starts over.
    pub fn target_changed(&mut self) {
        self.reached = false;
        self.low_since = None;
        self.heat = None;
    }

    /// One report: time `now` s, temperature, target (0 = off), applied
    /// duty and maximum (0..1), fan, model if the controller has one.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        now: f64,
        temp: f64,
        target: f64,
        duty: f64,
        max_power: f64,
        fan: f64,
        model: Option<&ThermalModel>,
    ) -> Option<Alarm> {
        let p = self.p;
        let dt = self.last_t.map_or(0.0, |l| (now - l).max(0.0));
        self.last_t = Some(now);
        // Not heating.
        if max_power > 0.0 && duty >= p.heating_duty * max_power {
            match self.heat {
                None => self.heat = Some((now, temp)),
                Some((t0, r)) => {
                    if temp >= r + p.heating_rise {
                        self.heat = Some((now, temp));
                    } else if now - t0 >= p.heating_window {
                        return Some(Alarm::NotHeating { rise: temp - r });
                    }
                }
            }
        } else {
            self.heat = None;
        }
        // Temperature lost.
        if target > 0.0 {
            if temp >= target - 1.0 {
                self.reached = true;
            }
            if self.reached && temp < target - p.hold_band {
                let s = *self.low_since.get_or_insert(now);
                if now - s >= p.hold_time {
                    return Some(Alarm::TemperatureLost { temp });
                }
            } else {
                self.low_since = None;
            }
        } else {
            self.reached = false;
            self.low_since = None;
        }
        // Stuck on.
        if duty <= 0.0 {
            let s = *self.off_since.get_or_insert(now);
            if now - s >= p.stuck_grace {
                let m = self.off_min.get_or_insert(temp);
                *m = m.min(temp);
                if temp - *m >= p.stuck_rise {
                    return Some(Alarm::StuckOn { rise: temp - *m });
                }
            }
        } else {
            self.off_since = None;
            self.off_min = None;
        }
        // Model divergence.
        if let Some(m) = model {
            match self.model.as_mut() {
                None => self.model = Some((now, temp, temp)),
                Some((t0, start, pred)) => {
                    *pred += dt * m.rate(*pred, duty, fan);
                    if now - *t0 >= p.heating_window {
                        let predicted = *pred - *start;
                        let measured = temp - *start;
                        self.model = Some((now, temp, temp));
                        if (predicted >= 10.0 && measured < 0.3 * predicted)
                            || measured - predicted >= p.stuck_rise + 0.5 * predicted.abs()
                        {
                            return Some(Alarm::ModelDivergence {
                                predicted,
                                measured,
                            });
                        }
                    }
                }
            }
        }
        None
    }
}
