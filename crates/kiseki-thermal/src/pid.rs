// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PID control and its relay calibration.

use crate::control::{ControlInput, Controller};

/// Gains of a [`Pid`], for a duty of 0..1 (parallel form).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PidGains {
    /// Duty per °C of error.
    pub kp: f64,
    /// Duty per °C of error and second.
    pub ki: f64,
    /// Duty per °C/s.
    pub kd: f64,
}

/// Smallest `kp`, as a fraction of `max_power` per °C. The rules that
/// catch a sensor off the block need 90 % of `max_power`; from here up the
/// proportional part alone asks for it at an error of 18 °C, which a
/// detached sensor cooling to its surroundings reaches at any target more
/// than that above them. Weaker gains would heat the block unwatched at a partial duty.
pub const MIN_KP: f64 = 0.05;
/// Longest integral time `kp / ki`, s: beyond it the target is not reached
/// in any useful time.
pub const MAX_INTEGRAL_TIME: f64 = 3600.0;
/// Longest derivative time `kd / kp`, s: beyond it the derivative cancels
/// the proportional part and the heater holds far off its target.
pub const MAX_DERIVATIVE_TIME: f64 = 300.0;

impl PidGains {
    /// Whether a heater of `max_power` may run with these gains; else which
    /// limit they break and why.
    pub fn check(&self, max_power: f64) -> Result<(), String> {
        let least = MIN_KP * max_power;
        // The margin is for the rounding of the product.
        if self.kp < least * (1.0 - 1e-9) {
            return Err(format!(
                "kp {:.4} is below {least:.4} ({MIN_KP} x max-power): so weak a control heats at a partial duty, at which a sensor off the heater block is not noticed",
                self.kp
            ));
        }
        let (ti, td) = (self.kp / self.ki, self.kd / self.kp);
        if ti > MAX_INTEGRAL_TIME {
            return Err(format!(
                "kp / ki is {ti:.0} s, above {MAX_INTEGRAL_TIME} s: the heater would hardly reach its target"
            ));
        }
        if td > MAX_DERIVATIVE_TIME {
            return Err(format!(
                "kd / kp is {td:.0} s, above {MAX_DERIVATIVE_TIME} s: the heater would hold far off its target"
            ));
        }
        Ok(())
    }
}

/// PID on the measured temperature. The derivative acts on the
/// measurement, not the error (a new target gives no kick), through a
/// first-order filter of an eighth of the derivative time, at least 1 s
/// (sensor noise). The integral only moves while the output is not
/// saturated or the error pulls it back, and stays within 0..`max_power`,
/// so the climb to a far target does not wind it up.
#[derive(Debug, Clone)]
pub struct Pid {
    /// Gains.
    pub gains: PidGains,
    integral: f64,
    last: Option<f64>,
    rate: f64,
}

impl Pid {
    /// New, integral 0.
    pub fn new(gains: PidGains) -> Self {
        Self {
            gains,
            integral: 0.0,
            last: None,
            rate: 0.0,
        }
    }
}

impl Controller for Pid {
    fn update(&mut self, i: &ControlInput) -> f64 {
        let PidGains { kp, ki, kd } = self.gains;
        let dt = i.dt.max(1e-3);
        let filter = (kd / kp / 8.0).max(1.0);
        let slope = self.last.map_or(0.0, |l| (i.temp - l) / dt);
        self.last = Some(i.temp);
        self.rate += (slope - self.rate) * dt / (filter + dt);
        let err = i.target - i.temp;
        let raw = kp * err + self.integral - kd * self.rate;
        let saturated = (raw > i.max_power && err > 0.0) || (raw < 0.0 && err < 0.0);
        if !saturated {
            self.integral = (self.integral + ki * err * dt).clamp(0.0, i.max_power);
        }
        raw.clamp(0.0, i.max_power)
    }
    fn reset(&mut self) {
        *self = Self::new(self.gains);
    }
    fn name(&self) -> &'static str {
        "pid"
    }
    fn healthy(&self) -> bool {
        self.integral.is_finite() && self.rate.is_finite()
    }
}

/// Half band of the relay, °C: above the sensor noise, so that a crossing
/// switches once.
pub const RELAY_HYSTERESIS: f64 = 0.5;
/// Cycles that must agree, and are averaged.
const CYCLES: usize = 3;
/// How far period and swing of those may be from their mean.
const AGREE: f64 = 0.15;
/// Largest mean second difference of the readings, °C: noise of ± 0.5 °C,
/// the relay's band, gives about this much, a heater's own curve hardly
/// any. Above it the noise switches the relay.
const MAX_JITTER: f64 = 0.6;
/// Give up after this many cycles.
const MAX_CYCLES: usize = 15;

/// What a relay run measured; the gains follow from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelayResult {
    /// Ultimate gain (duty per °C): a proportional control this strong
    /// would just keep oscillating.
    pub ultimate: f64,
    /// Period of the oscillation, s.
    pub period: f64,
    /// Its swing, lowest to highest reading, °C.
    pub swing: f64,
}

/// Relay calibration (Åström and Hägglund): full power below the target,
/// off above it, makes the heater oscillate around the target at close to
/// its critical frequency. Period and swing give the ultimate gain
/// `4 d / (pi a)` (`d`, `a`: half the duty's and the temperature's swing).
#[derive(Debug, Clone)]
pub struct RelayTune {
    target: f64,
    max_power: f64,
    on: bool,
    /// Start (the last switch-off), lowest and highest reading since.
    cycle: Option<(f64, f64, f64)>,
    /// (period, swing) of the whole cycles.
    cycles: Vec<(f64, f64)>,
    /// The two readings before.
    before: Option<(f64, f64)>,
    /// Sum and number of the second differences.
    jitter: (f64, u32),
}

impl RelayTune {
    /// Oscillate around `target` °C between duty 0 and `max_power`.
    pub fn new(target: f64, max_power: f64) -> Self {
        Self {
            target,
            max_power,
            on: true,
            cycle: None,
            cycles: Vec::new(),
            before: None,
            jitter: (0.0, 0),
        }
    }

    /// Period (s) and swing (°C) of the whole cycles so far.
    pub fn cycles(&self) -> &[(f64, f64)] {
        &self.cycles
    }

    /// One reading at `t` s: the duty until the next.
    pub fn update(&mut self, t: f64, temp: f64) -> f64 {
        let (a, b) = self.before.unwrap_or((temp, temp));
        self.before = Some((b, temp));
        self.jitter.0 += (temp - 2.0 * b + a).abs();
        self.jitter.1 += 1;
        if let Some((_, lo, hi)) = self.cycle.as_mut() {
            *lo = lo.min(temp);
            *hi = hi.max(temp);
        }
        if self.on && temp >= self.target + RELAY_HYSTERESIS {
            self.on = false;
            if let Some((t0, lo, hi)) = self.cycle.replace((t, temp, temp)) {
                self.cycles.push((t - t0, hi - lo));
            }
        } else if !self.on && temp <= self.target - RELAY_HYSTERESIS {
            self.on = true;
        }
        if self.on { self.max_power } else { 0.0 }
    }

    /// The result once the last cycles agree (the first, with the
    /// overshoot of the climb, never counts), an error when they do not
    /// come to agree or their gains are not usable
    /// ([`PidGains::check`]), `None`: go on.
    pub fn result(&self) -> Option<Result<RelayResult, String>> {
        let steady = self.cycles.get(1..).unwrap_or_default();
        let last = steady.get(steady.len().checked_sub(CYCLES)?..)?;
        let jitter = self.jitter.0 / f64::from(self.jitter.1.max(1));
        if jitter > MAX_JITTER {
            return Some(Err(format!(
                "the reading is too noisy to calibrate with (it jumps by {jitter:.1} °C from one reading to the next): check the sensor's wiring; a sensor that reads in steps of about 1 °C at this temperature does the same"
            )));
        }
        let mean = |f: fn(&(f64, f64)) -> f64| last.iter().map(f).sum::<f64>() / CYCLES as f64;
        let (period, swing) = (mean(|c| c.0), mean(|c| c.1));
        let agree = last.iter().all(|c| {
            (c.0 - period).abs() <= AGREE * period && (c.1 - swing).abs() <= AGREE * swing
        });
        if !agree {
            return (self.cycles.len() >= MAX_CYCLES).then(|| {
                Err(format!(
                    "the temperature did not settle into an even oscillation in {MAX_CYCLES} cycles (a draught, a loose sensor?)"
                ))
            });
        }
        // `swing` is at least the relay's own band, so this is finite.
        let ultimate = 4.0 * (self.max_power / 2.0) / (std::f64::consts::PI * swing / 2.0);
        let r = RelayResult {
            ultimate,
            period,
            swing,
        };
        // The other rule's gains are inside the limits if these are.
        Some(match r.tyreus_luyben().check(self.max_power) {
            Ok(()) => Ok(r),
            Err(e) => Err(format!(
                "the heater swings too widely or slowly for PID ({swing:.1} °C in {period:.0} s; {e}); use the model calibration"
            )),
        })
    }
}

impl RelayResult {
    fn gains(&self, kp: f64, ti: f64, td: f64) -> PidGains {
        let kp = kp * self.ultimate;
        PidGains {
            kp,
            ki: kp / (ti * self.period),
            kd: kp * td * self.period,
        }
    }

    /// The gains to use: Tyreus and Luyben's rule. Its long integral time
    /// suits a heater (one large lag): almost no overshoot.
    pub fn tyreus_luyben(&self) -> PidGains {
        self.gains(1.0 / 2.2, 2.2, 1.0 / 6.3)
    }

    /// Ziegler and Nichols' rule: over four times the integral gain, so
    /// a load change is made up sooner, and more overshoot.
    pub fn ziegler_nichols(&self) -> PidGains {
        self.gains(0.6, 0.5, 0.125)
    }
}
