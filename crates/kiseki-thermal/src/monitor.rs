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
//!   which less than 20 % is measured, or a measured rise of
//!   `stuck_rise` °C more than predicted, is a fault.
//!
//! The model is the steady state: for the first `settle` s at a target, while
//! the metal around the block still takes up heat, the duty that holds it is
//! higher (after a step down, lower), and the two rules that use the model
//! allow for it. That soak only dies away, so the allowance ends where the
//! heat the model misses grows: a sensor working loose.
//! Too little rise is also not counted in a window that began above the
//! target. A target more than [`RESETTLE`] °C from the one reached starts
//! the settling time over.
//!
//! The model knows no filament. The heat that the filament fed takes away
//! ([`Monitor::melt`]) only ever widens the two rules that use the model:
//! each limit is the one with or without that heat, whichever is further
//! out, because filament that is commanded may not flow (a jam, a runout).

use crate::model::ThermalModel;
use std::collections::VecDeque;

/// Ambient error the model-consistency rule tolerates, °C (configure
/// `ambient` in the model for an enclosure warmer or colder than this).
pub const AMBIENT_TOLERANCE: f64 = 15.0;
/// Default `hold_ratio`. A print moves the hold duty by more than the
/// ambient error alone (air from the part fan, the bed, the supply
/// voltage), so the band has room for that.
pub const HOLD_RATIO: f64 = 1.3;
/// The hold duty this factor outside the model's band is a warning
/// ([`Monitor::warning`]), below `hold_ratio`.
pub const HOLD_WARN_RATIO: f64 = 1.1;
/// A reading this close to the target holds it, °C.
pub const HOLD_NEAR: f64 = 2.0;
/// A target is reached, and settling begins, this close to it, °C.
pub const ARRIVED: f64 = 15.0;
/// While settling, a reading that falls by this much in a divergence window
/// is not explained by heat soaking away, °C.
pub const FALLING: f64 = 10.0;
/// A target this far from the one that was reached starts settling over, °C.
pub const RESETTLE: f64 = ARRIVED;
/// Heat that melts filament, J per mm³ and °C above ambient: density times
/// mean specific heat, 2.2 to 2.5e-3 for the common plastics.
pub const FILAMENT_HEAT: f64 = 2.4e-3;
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
    /// Time after a target is first reached (within [`ARRIVED`]) in which
    /// the metal around the block still takes up or gives back heat, s: the
    /// duty that holds the target is then not the model's. The hold window
    /// starts after it, and until then a reading at the target that does
    /// not fall is no divergence.
    pub settle: f64,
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
            hold_ratio: HOLD_RATIO,
            settle: 300.0,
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
            hold_ratio: HOLD_RATIO,
            settle: 600.0,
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

/// Duty that filament fed at `flow` mm³/s takes from a heater of `wattage`
/// W at `temp` °C.
pub fn melt_duty(flow: f64, temp: f64, ambient: f64, wattage: f64) -> f64 {
    let d = flow * FILAMENT_HEAT * (temp - ambient) / wattage;
    if d.is_finite() { d.max(0.0) } else { 0.0 }
}

/// The model run on the applied duties since the window started.
#[derive(Debug, Clone, Copy)]
struct Track {
    block: f64,
    sensor: f64,
    /// `sensor` at the window's start.
    start: f64,
}

impl Track {
    fn new(temp: f64) -> Self {
        Self {
            block: temp,
            sensor: temp,
            start: temp,
        }
    }
    fn step(&mut self, m: &ThermalModel, dt: f64, lag: f64, duty: f64, fan: f64) {
        self.block += dt * m.rate(self.block, duty, fan);
        self.sensor += (self.block - self.sensor) * (1.0 - (-dt / lag).exp());
    }
    /// The predicted rise; shifts both states onto the measurement (the
    /// block-sensor gap, i.e. the lag state, is kept).
    fn close(&mut self, temp: f64) -> f64 {
        let predicted = self.sensor - self.start;
        self.block += temp - self.sensor;
        self.sensor = temp;
        self.start = temp;
        predicted
    }
}

/// The model divergence window.
#[derive(Debug, Clone, Copy)]
struct Divergence {
    since: f64,
    /// Measured at its start.
    start: f64,
    /// Without the filament's heat, and with it.
    dry: Track,
    fed: Track,
    /// Settling at the target at the last report ...
    soaking: bool,
    /// ... before a target change in this window.
    excused: bool,
}

/// The hold window: sums over `n` reports since `since`, at one fan duty.
#[derive(Debug, Clone, Copy)]
struct Hold {
    since: f64,
    duty: f64,
    melt: f64,
    n: usize,
    fan: f64,
}

/// Monitor state for one heater.
#[derive(Debug, Clone)]
pub struct Monitor {
    /// Numbers.
    pub p: MonitorParams,
    /// Duty the filament fed now takes away ([`melt_duty`]; 0: none). Set
    /// before each [`Monitor::update`].
    pub melt: f64,
    /// A hold duty off the model by less than a fault, once per target;
    /// the caller takes it.
    pub warning: Option<Alarm>,
    warned: bool,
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
    model: Option<Divergence>,
    hard: Option<(f64, Option<f64>)>,
    hold: Option<Hold>,
    /// When the target was first reached ([`ARRIVED`]), and that target.
    arrived: Option<(f64, f64)>,
    /// The least a divergence window at the target has missed of the model's
    /// prediction, °C.
    least_short: Option<f64>,
    last_t: Option<f64>,
}

impl Monitor {
    /// New.
    pub fn new(p: MonitorParams) -> Self {
        Self {
            p,
            melt: 0.0,
            warning: None,
            warned: false,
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
            arrived: None,
            least_short: None,
            last_t: None,
        }
    }

    /// The target changed: "reached" starts over, and so does the
    /// above-target rule's minimum (a low target set on a heater warmed
    /// from outside counts from the temperature at the change, not from
    /// before the warming). The passive-ceiling rule's minimum does not
    /// depend on the target and is kept.
    pub fn target_changed(&mut self) {
        // A target changed just before a divergence window ends does not
        // undo what soaked up in it.
        if let Some(w) = self.model.as_mut() {
            w.excused |= w.soaking;
        }
        self.off_min = None;
        self.hold = None;
        self.warned = false;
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
        // Holding the target, and settling there.
        let off_by = |d: f64| target > 0.0 && (temp - target).abs() <= d;
        let near = off_by(HOLD_NEAR);
        // A target nudged a little keeps what has soaked.
        if target <= 0.0
            || self
                .arrived
                .is_some_and(|a| (target - a.1).abs() > RESETTLE)
        {
            self.arrived = None;
            self.least_short = None;
        }
        if off_by(ARRIVED) {
            self.arrived.get_or_insert((now, target));
        }
        let settling = self.arrived.is_some_and(|a| now - a.0 < p.settle);
        // Model consistency at hold. Robust to an ambient error of
        // ±AMBIENT_TOLERANCE °C: the expected duty is a band, and the rule
        // is off where that band is too wide (target close to ambient).
        if let Some(m) = model
            && near
            && !settling
            && target - (m.ambient + AMBIENT_TOLERANCE) >= 30.0
        {
            if self.hold.is_some_and(|h| (h.fan - fan).abs() > 0.05) {
                // The fan changed: start the window over.
                self.hold = None;
            }
            let h = self.hold.get_or_insert(Hold {
                since: now,
                duty: 0.0,
                melt: 0.0,
                n: 0,
                fan,
            });
            h.duty += duty;
            h.melt += self.melt;
            h.n += 1;
            if now - h.since >= p.hold_window {
                let mean = h.duty / h.n as f64;
                let melt = h.melt / h.n as f64;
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
                let high = mean > hi + melt;
                let expect = m.hold_duty(target, fan).max(1e-6) + if high { melt } else { 0.0 };
                let off = |r: f64| mean > hi * r + melt || mean < lo / r;
                let alarm = Alarm::ModelInconsistent {
                    ratio: mean / expect,
                };
                if off(p.hold_ratio) {
                    return Some(alarm);
                }
                if off(HOLD_WARN_RATIO) && !self.warned {
                    self.warned = true;
                    self.warning = Some(alarm);
                }
            }
        } else {
            self.hold = None;
        }
        // Model divergence: the model (block + first-order sensor lag of
        // `dead_time`) runs continuously on the applied duties; every
        // window its predicted sensor change is compared with the measured
        // one.
        if model.is_none() {
            self.model = None;
            self.least_short = None;
        }
        if let Some(m) = model {
            let lag = m.dead_time.max(0.1);
            let w = self.model.get_or_insert(Divergence {
                since: now,
                start: temp,
                dry: Track::new(temp),
                fed: Track::new(temp),
                soaking: false,
                excused: false,
            });
            w.soaking = settling && off_by(ARRIVED);
            w.dry.step(m, dt, lag, duty, fan);
            w.fed.step(m, dt, lag, duty - self.melt, fan);
            if now - w.since >= p.heating_window.max(2.0 * lag) {
                let measured = temp - w.start;
                let at_target = self.arrived.is_some_and(|a| w.since >= a.0);
                let (dry, fed) = (w.dry.close(temp), w.fed.close(temp));
                // A window that began above the target: the reading is on
                // its way down, and after a step down the soak pulls it
                // further than the model has it.
                let cooling = w.start > target + HOLD_NEAR;
                w.since = now;
                w.start = temp;
                // Too little rise is judged with the filament's heat or
                // without it, whichever predicts less (after a burst of
                // filament the block that has fed it recovers in the model,
                // a rise that nothing need show), too much without it.
                let fed = fed.min(dry);
                // While the surroundings still take up heat, the duty that
                // holds the target raises nothing. A lost sensor or heater
                // shows as a falling reading.
                // What soaks up the heat only fills, so what a window
                // misses may not grow: that is a sensor working loose.
                let short = fed - measured;
                let growing = at_target
                    && self
                        .least_short
                        .is_some_and(|l| short > l.max(0.0) + DIVERGENCE_MIN_RISE);
                if at_target {
                    self.least_short = Some(self.least_short.map_or(short, |l| l.min(short)));
                }
                let soaking = (w.soaking || w.excused) && measured > -FALLING && !growing;
                w.excused = false;
                let low = !soaking
                    && !cooling
                    && fed >= DIVERGENCE_MIN_RISE
                    && measured < DIVERGENCE_FRACTION * fed;
                let high = measured - dry >= p.stuck_rise + 0.5 * dry.abs();
                if low || high {
                    return Some(Alarm::ModelDivergence {
                        predicted: if low { fed } else { dry },
                        measured,
                    });
                }
            }
        }
        None
    }
}
