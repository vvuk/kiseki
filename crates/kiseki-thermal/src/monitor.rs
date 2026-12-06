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
//! * **heater stuck on** (shorted MOSFET, SSR failed closed): with duty 0,
//!   after a `stuck_grace` s settling time, any of three rules:
//!   - *rate*: the temperature rose `stuck_rise` °C within a sliding
//!     window of `stuck_grace` s. An idle heater warmed from outside (a hot
//!     bed under the hotend, a heated chamber) climbs far slower than
//!     `stuck_rise` / `stuck_grace` (hotend 0.5 °C/s, bed 10 °C/min with
//!     the defaults);
//!   - *above target*: a target is set, the temperature is `stuck_rise`
//!     above it and `stuck_rise` above its minimum since the settling time
//!     ended. The minimum follows a heater cooling to a lowered target, so
//!     that never counts; the overshoot after switch-off is over before the
//!     settling time ends;
//!   - *passive ceiling*: the temperature is above `passive_ceiling` (the
//!     hottest the surroundings can make this heater) and `stuck_rise`
//!     above its minimum since the settling time ended. Below the ceiling
//!     only the rate rule applies, so outside warming never faults;
//! * **model divergence** (model controller only): every `heating_window`
//!   s the model, started from the measured temperature with the applied
//!   duties, predicts the rise; a predicted rise of at least 10 °C of
//!   which less than 30 % is measured, or a measured rise of
//!   `stuck_rise` °C more than predicted, is a fault.

use crate::model::ThermalModel;
use std::collections::VecDeque;

/// Ambient error the model-consistency rule tolerates, °C (configure
/// `ambient` in the model for an enclosure warmer or colder than this).
pub const AMBIENT_TOLERANCE: f64 = 15.0;
/// Model divergence: a predicted rise of at least this, °C, ...
pub const DIVERGENCE_MIN_RISE: f64 = 10.0;
/// ... of which less than this fraction is measured, faults (from the
/// error analysis in `tests/control.rs::divergence_error_analysis`).
pub const DIVERGENCE_FRACTION: f64 = 0.2;
/// Default `passive_ceiling`, °C, hotend and bed alike (`docs/thermal.md`
/// "Stuck on": an idle hotend over a 110 °C bed reaches about 52 °C in the
/// simulator; a chamber heater counts as a bed and its air may reach 60 °C
/// from the bed in an enclosure).
pub const DEFAULT_PASSIVE_CEILING: f64 = 75.0;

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
    /// Hottest the surroundings can make this heater with it off, °C: above
    /// it a rise of `stuck_rise` since the minimum is "stuck on".
    pub passive_ceiling: f64,
    /// "Falling while heating": after `fall_grace` s of continuous hard
    /// heating the temperature must not be `fall_drop` °C below its peak
    /// since the hard heating began (a sensor coming off the block cools
    /// while the heater runs). s.
    pub fall_grace: f64,
    /// °C.
    pub fall_drop: f64,
    /// Model consistency: at hold (within 2 °C of the target) the mean duty
    /// over this window, s ...
    pub hold_window: f64,
    /// ... must be within this factor of the model's hold duty (catches a
    /// sensor reading low since calibration: wrong pull-up, partial
    /// contact).
    pub hold_ratio: f64,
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
            passive_ceiling: DEFAULT_PASSIVE_CEILING,
            fall_grace: 5.0,
            fall_drop: 3.0,
            hold_window: 60.0,
            hold_ratio: 1.1,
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
            passive_ceiling: DEFAULT_PASSIVE_CEILING,
            fall_grace: 15.0,
            fall_drop: 2.0,
            hold_window: 120.0,
            hold_ratio: 1.1,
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
    /// Falling while the heater runs hard (sensor off the block).
    FallingWhileHeating {
        /// Drop, °C.
        drop: f64,
    },
    /// Hold duty far from the calibrated model.
    ModelInconsistent {
        /// Mean duty / model hold duty.
        ratio: f64,
    },
    /// A non-finite value (NaN) in a reading, the controller or its state.
    NotFinite,
    /// Model prediction and measurement disagree over the window.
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
            Alarm::FallingWhileHeating { drop } => write!(
                f,
                "temperature fell {drop:.1} °C while the heater ran at full power (sensor off the heater block?)"
            ),
            Alarm::ModelInconsistent { ratio } => write!(
                f,
                "holding needs {ratio:.2} x the duty the calibrated model predicts (sensor reading low or high: wrong pull-up or sensor type, partial contact, changed hardware?); recalibrate after checking"
            ),
            Alarm::NotFinite => {
                write!(f, "non-finite value (NaN) in the reading or the controller")
            }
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
    /// Stuck-on window: (time, temperature) with increasing temperatures,
    /// the front the minimum over the last `stuck_grace` s.
    off_window: VecDeque<(f64, f64)>,
    /// Minimum since the settling time of the off period ended or the
    /// target changed (the above-target rule).
    off_min: Option<f64>,
    /// Minimum since the settling time of the off period ended; a target
    /// change does not restart it (the passive-ceiling rule).
    ceil_min: Option<f64>,
    /// Model divergence: (window start, measured at start, modelled
    /// block, modelled sensor, modelled sensor at start).
    model: Option<(f64, f64, f64, f64, f64)>,
    hard: Option<(f64, Option<f64>)>,
    hold: Option<(f64, f64, usize, f64)>,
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
            off_window: VecDeque::new(),
            off_min: None,
            ceil_min: None,
            model: None,
            hard: None,
            hold: None,
            last_t: None,
        }
    }

    /// The target changed: "reached" starts over, and so does the
    /// above-target rule's minimum (a low target set on a heater warmed
    /// from outside counts from the temperature at the change, not from
    /// before the warming). The passive-ceiling rule's minimum does not
    /// depend on the target and is kept.
    pub fn target_changed(&mut self) {
        self.off_min = None;
        self.hold = None;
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
            if now - s >= p.stuck_grace && temp.is_finite() {
                // Sliding minimum over the last `stuck_grace` s.
                let w = &mut self.off_window;
                while w.back().is_some_and(|b| b.1 >= temp) {
                    w.pop_back();
                }
                w.push_back((now, temp));
                while w.front().is_some_and(|f| now - f.0 > p.stuck_grace) {
                    w.pop_front();
                }
                if let Some(&(_, m)) = w.front()
                    && temp - m >= p.stuck_rise
                {
                    return Some(Alarm::StuckOn { rise: temp - m });
                }
                // Rise since the minimum, where outside warming cannot
                // explain it: `stuck_rise` above a held target (minimum
                // since the target changed), or above the passive ceiling
                // (minimum since the duty was last above 0).
                let m = self.off_min.map_or(temp, |m| m.min(temp));
                self.off_min = Some(m);
                let rise = temp - m;
                if rise >= p.stuck_rise && target > 0.0 && temp >= target + p.stuck_rise {
                    return Some(Alarm::StuckOn { rise });
                }
                let cm = self.ceil_min.map_or(temp, |m| m.min(temp));
                self.ceil_min = Some(cm);
                if temp - cm >= p.stuck_rise && temp > p.passive_ceiling {
                    return Some(Alarm::StuckOn { rise: temp - cm });
                }
            }
        } else {
            self.off_since = None;
            self.off_window.clear();
            self.off_min = None;
            self.ceil_min = None;
        }
        if !(temp.is_finite() && duty.is_finite() && target.is_finite()) {
            return Some(Alarm::NotFinite);
        }
        // Falling while heating hard.
        if max_power > 0.0 && duty >= p.heating_duty * max_power {
            // Peak since the hard heating began; after the grace (thermal
            // lag of a just-switched-on heater) no drop below it.
            let (t0, r) = self.hard.get_or_insert((now, None));
            let t0 = *t0;
            let peak = r.map_or(temp, |v: f64| v.max(temp));
            *r = Some(peak);
            if now - t0 >= p.fall_grace && temp <= peak - p.fall_drop {
                return Some(Alarm::FallingWhileHeating { drop: peak - temp });
            }
        } else {
            self.hard = None;
        }
        // Model consistency at hold. Robust to an ambient error of
        // ±AMBIENT_TOLERANCE °C: the expected duty is a band, and the rule
        // is off where that band is too wide (target close to ambient).
        if let Some(m) = model
            && target > 0.0
            && (temp - target).abs() <= 2.0
            && target - (m.ambient + AMBIENT_TOLERANCE) >= 30.0
        {
            if self.hold.is_some_and(|h| (h.3 - fan).abs() > 0.05) {
                // The fan changed: start the window over.
                self.hold = None;
            }
            let (t0, sum, n, _) = self.hold.get_or_insert((now, 0.0, 0, fan));
            *sum += duty;
            *n += 1;
            if now - *t0 >= p.hold_window && *n > 0 {
                let mean = *sum / *n as f64;
                let warm = ThermalModel {
                    ambient: m.ambient + AMBIENT_TOLERANCE,
                    ..*m
                };
                let cold = ThermalModel {
                    ambient: m.ambient - AMBIENT_TOLERANCE,
                    ..*m
                };
                let lo = warm.hold_duty(target, fan).max(1e-6);
                let hi = cold.hold_duty(target, fan).max(1e-6);
                self.hold = None;
                if mean > hi * p.hold_ratio || mean < lo / p.hold_ratio {
                    let expect = m.hold_duty(target, fan).max(1e-6);
                    return Some(Alarm::ModelInconsistent {
                        ratio: mean / expect,
                    });
                }
            }
        } else {
            self.hold = None;
        }
        // Model divergence: the model (block + first-order sensor lag of
        // `dead_time`) runs continuously on the applied duties; every
        // window its predicted sensor change is compared with the measured
        // one, then both modelled states are shifted onto the measurement
        // (the block-sensor gap, i.e. the lag state, is kept).
        if let Some(m) = model {
            let lag = m.dead_time.max(0.1);
            match self.model.as_mut() {
                None => self.model = Some((now, temp, temp, temp, temp)),
                Some((t0, start, block, sensor, sstart)) => {
                    *block += dt * m.rate(*block, duty, fan);
                    *sensor += (*block - *sensor) * (1.0 - (-dt / lag).exp());
                    if now - *t0 >= p.heating_window.max(2.0 * lag) {
                        let predicted = *sensor - *sstart;
                        let measured = temp - *start;
                        let shift = temp - *sensor;
                        *block += shift;
                        *sensor = temp;
                        *t0 = now;
                        *start = temp;
                        *sstart = temp;
                        if (predicted >= DIVERGENCE_MIN_RISE
                            && measured < DIVERGENCE_FRACTION * predicted)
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
