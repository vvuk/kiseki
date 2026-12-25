// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The model calibration: what the heater does, and the model from it.
//!
//! Full power to a level 60 % of the way to the target and a short coast
//! give the rise rate and the sensor's lag ([`fit`]). Then the heater is
//! held, with a smooth duty, at that level, there with the fan at full,
//! there again without it, and at the target, until the duty is steady: metal around
//! the block soaks up heat for minutes after the block is at temperature,
//! and heat still soaking away is not loss. The steady duties give the gain
//! and the fan loss, and the gain over the rise rate the time constant.
//!
//! Soak only dies away, so a duty that rises within a hold is something
//! else, a sensor working loose above all, and ends the run. On the way to
//! the target, where no duty is taken yet, the reading must show the heat
//! put in by the lower level's gain.

use crate::control::{ControlInput, Controller, ModelController};
use crate::model::{Fit, Sample, ThermalModel, fit};
use crate::monitor::{Monitor, MonitorParams};

/// Longest sensor lag looked for, s.
const MAX_LAG: f64 = 15.0;
/// The duty is steady when its means over this many windows in a row ...
const WINDOWS: usize = 3;
/// ... lie within this fraction of the last ...
const STEADY: f64 = 0.02;
/// ... or within this duty.
const STEADY_ABS: f64 = 0.001;
/// Windows this much apart may still be a slow decay: such a hold is steady
/// at once only within [`STEADY_SOON`] ...
const STEADY_SOON: f64 = 0.006;
const STEADY_SOON_ABS: f64 = 0.0006;
/// ... and else once the window this long before the last agrees as well, s.
const LONG: f64 = 240.0;
/// A hold that is not steady after this many windows fails, ...
const MAX_WINDOWS: f64 = 30.0;
/// ... or after this long, s.
const MAX_HOLD: f64 = 1800.0;
/// The mean temperature of a steady hold is this close to its level, °C.
const CLOSE: f64 = 5.0;
/// Longest climb, s.
const MAX_CLIMB: f64 = 3600.0;
/// A reading this far below its level or the highest since the phase began,
/// whichever is lower, is lost, °C.
const LOST: f64 = 15.0;
/// A window's mean duty this fraction, and this duty, above the least of its
/// hold, degree for degree above ambient, ends the run.
const GROWN: f64 = 0.08;
const GROWN_ABS: f64 = 0.004;
/// On the way to and at the target: the most of the rise above ambient that
/// the heat put in may show beyond the reading, on top of what the lower
/// hold soaked up ...
const UNSEEN: f64 = 0.15;
/// ... and of the climb a slow sensor lags behind by, at most, °C.
const LAG_MOST: f64 = 20.0;
/// Longest wait for the duty to come back after the fan, s.
const CHECK_LONGEST: f64 = 300.0;
/// The fan comes up over this long, s, and waits while the reading is
/// [`FAN_SAG`] °C below its level: a step would sag a slow sensor.
const FAN_RAMP: f64 = 45.0;
const FAN_SAG: f64 = 4.0;
/// Longest wait for the fan to be at full, s.
const FAN_WAIT: f64 = 900.0;
/// A start above this is not a room's temperature, °C.
const WARM: f64 = 35.0;
/// The loss per °C at the target over that at the lower level: outside, the
/// two holds do not describe one heater (a cold start that was not cold, a
/// draught). One gain, their geometric mean, is off by the root of it.
const LOSS_RATIO: std::ops::RangeInclusive<f64> = 0.9..=1.4;
/// A fan loss below this is noise ...
const FAN_NOISE: f64 = 0.03;
/// ... and this far below 0 it is a disturbed measurement.
const FAN_NEGATIVE: f64 = -0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// Full power to the lower level.
    Heat,
    /// Off until this time.
    Coast(f64),
    /// Held: at the lower level, there with the fan, there again without
    /// it, and at the target.
    Low,
    Fan,
    Check,
    High,
    Done,
}

/// A finished calibration.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuned {
    /// The model, and how well it follows the heating rate.
    pub fit: Fit,
    /// Steady duty at the lower level, at the target, and at the lower
    /// level with the fan at full.
    pub duty: [Option<f64>; 3],
    /// What the user should know about it.
    pub notes: Vec<String>,
}

/// What to do until the next sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drive {
    /// Heater duty, 0..1.
    pub duty: f64,
    /// The fan's duty, 0..1.
    pub fan: f64,
}

/// One calibration run, fed with samples.
#[derive(Debug)]
pub struct ModelTune {
    target: f64,
    level: f64,
    ambient: f64,
    max_power: f64,
    with_fan: bool,
    params: MonitorParams,
    phase: Phase,
    /// Start of the phase, and when its level was first reached, s.
    since: f64,
    reached: Option<f64>,
    /// Highest reading of the phase, °C.
    peak: f64,
    /// Index of the phase's first sample.
    first: usize,
    samples: Vec<Sample>,
    /// The level each sample was held at (0: not held).
    levels: Vec<f64>,
    /// The rise rate and lag, once measured.
    rise: Option<Fit>,
    /// (steady duty, mean temperature) of the holds done: at the lower
    /// level, at the target, and with the fan.
    low: Option<(f64, f64)>,
    high: Option<(f64, f64)>,
    with_fan_on: Option<(f64, f64)>,
    controller: Option<ModelController>,
    note: Option<String>,
    /// The fan's duty.
    fan: f64,
    /// Least window mean duty per °C above ambient of this hold.
    least: f64,
    /// Holds that ended while the duty still fell.
    unsteady: Vec<String>,
    /// The most the heat put in ran ahead of the reading in the lower hold,
    /// °C.
    soaked: f64,
    /// Where the heat put in since the climb to the target began would have
    /// the heater, °C.
    heated: Option<f64>,
}

impl ModelTune {
    /// Calibrate at `target` °C a heater at rest at `ambient` °C, with a fan
    /// or not. `params`: the heater's runaway rules, which the result must
    /// not trip on the run itself.
    pub fn new(
        target: f64,
        ambient: f64,
        max_power: f64,
        with_fan: bool,
        params: MonitorParams,
    ) -> Self {
        let level = ambient + 0.6 * (target - ambient);
        Self {
            target,
            level,
            ambient,
            max_power,
            with_fan,
            params,
            phase: Phase::Heat,
            since: 0.0,
            reached: None,
            peak: f64::MIN,
            first: 0,
            samples: Vec::new(),
            levels: Vec::new(),
            rise: None,
            low: None,
            high: None,
            with_fan_on: None,
            controller: None,
            fan: 0.0,
            least: f64::MAX,
            unsteady: Vec::new(),
            soaked: 0.0,
            heated: None,
            note: Some(format!(
                "start {ambient:.1} °C; heating at full power to {level:.1} °C"
            )),
        }
    }

    /// A line for the user: what starts now. Each once.
    pub fn take_note(&mut self) -> Option<String> {
        self.note.take()
    }

    /// Samples taken.
    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    /// One sample (`u`: the duty the heater has now): the duty and fan until
    /// the next. An error ends the run: the heater must go off.
    pub fn update(&mut self, s: Sample) -> Result<Drive, String> {
        if self.samples.is_empty() {
            self.since = s.t;
        }
        let dt = self.samples.last().map_or(0.0, |l| s.t - l.t);
        self.samples.push(s);
        self.levels.push(self.hold_level().unwrap_or(0.0));
        if self.phase == Phase::High {
            self.shows_the_heat(s, dt)?;
        }
        match self.phase {
            Phase::Heat => {
                if s.temp >= self.level {
                    let heat = s.t - self.since;
                    let coast = (heat / 2.0).clamp(10.0, 60.0);
                    self.note = Some(format!(
                        "reached {:.1} °C after {heat:.0} s; coasting for {coast:.0} s",
                        self.level
                    ));
                    self.phase = Phase::Coast(s.t + coast);
                } else if s.t - self.since > MAX_CLIMB {
                    return Err(self.not_reached(self.level));
                }
            }
            Phase::Coast(until) => {
                if s.t >= until {
                    self.rise = Some(fit(&self.samples, self.ambient, MAX_LAG)?);
                    self.start(Phase::Low, s.t);
                }
            }
            Phase::Low | Phase::Fan | Phase::Check | Phase::High => {
                if let Some(h) = self.settled(s)? {
                    let next = match self.phase {
                        Phase::Low => {
                            self.low = Some(h);
                            self.soaked = self.ran_ahead();
                            if self.with_fan {
                                Phase::Fan
                            } else {
                                Phase::High
                            }
                        }
                        Phase::Fan => {
                            self.with_fan_on = Some(h);
                            Phase::Check
                        }
                        // The fan's hold hides a sensor that worked loose in
                        // it: the duty without the fan shows it, while the
                        // heater is still at the lower level.
                        Phase::Check => {
                            self.back_to(h)?;
                            Phase::High
                        }
                        _ => {
                            self.high = Some(h);
                            Phase::Done
                        }
                    };
                    self.start(next, s.t);
                }
            }
            Phase::Done => {}
        }
        let duty = match (self.phase, self.hold_level(), &mut self.controller) {
            (Phase::Heat, ..) => self.max_power,
            (_, Some(target), Some(c)) => c.update(&ControlInput {
                dt,
                temp: s.temp,
                target,
                fan: 0.0,
                max_power: self.max_power,
            }),
            _ => 0.0,
        };
        if self.phase != Phase::Fan {
            self.fan = 0.0;
        } else if self
            .low
            .is_some_and(|(_, held)| s.temp >= held.min(self.level) - FAN_SAG)
        {
            self.fan = (self.fan + dt / FAN_RAMP).min(1.0);
        }
        Ok(Drive {
            duty,
            fan: self.fan,
        })
    }

    /// `None`: go on.
    pub fn result(&self) -> Option<Result<Tuned, String>> {
        (self.phase == Phase::Done).then(|| self.identify())
    }

    /// Where `s` puts a heater that was at `x` °C `dt` s before, by the
    /// lower hold's gain.
    fn heat(&self, x: f64, s: Sample, dt: f64) -> f64 {
        let Some(low) = self.low else {
            return s.temp;
        };
        let cooling = (x - self.ambient) / self.gain(low);
        x + dt * self.rise_rate() * (s.u - cooling)
    }

    /// The most the heat put in ran ahead of the reading in this hold: the
    /// metal around the block soaking it up.
    fn ran_ahead(&self) -> f64 {
        let held = self.samples.get(self.first..).unwrap_or_default();
        let Some(first) = held.first() else {
            return 0.0;
        };
        let (mut x, mut t, mut most) = (first.temp, first.t, 0.0_f64);
        for &s in held {
            x = self.heat(x, s, s.t - t);
            t = s.t;
            most = most.max(x - s.temp);
        }
        most
    }

    /// The reading follows the heat put in on the way to the target and
    /// there. A sensor working loose meanwhile is over before the hold there
    /// takes its first duty.
    fn shows_the_heat(&mut self, s: Sample, dt: f64) -> Result<(), String> {
        let x = self.heat(self.heated.unwrap_or(s.temp), s, dt);
        self.heated = Some(x);
        let lag = self.rise.map_or(0.0, |f| f.model.dead_time);
        let most = UNSEEN * (self.target - self.ambient)
            + self.soaked
            + (lag * self.rise_rate()).min(LAG_MOST);
        if x - s.temp > most {
            return Err(format!(
                "heating to {:.1} °C took the heat for {x:.0} °C, but the reading is {:.1} °C (sensor or heater working loose? a draught?)",
                self.target, s.temp
            ));
        }
        Ok(())
    }

    fn hold_level(&self) -> Option<f64> {
        match self.phase {
            Phase::Low | Phase::Fan | Phase::Check => Some(self.level),
            Phase::High => Some(self.target),
            _ => None,
        }
    }

    fn start(&mut self, phase: Phase, now: f64) {
        self.phase = phase;
        self.since = now;
        self.reached = None;
        self.peak = f64::MIN;
        self.first = self.samples.len();
        self.least = f64::MAX;
        let Some(level) = self.hold_level() else {
            return;
        };
        if matches!(phase, Phase::Low | Phase::Fan | Phase::High)
            && let Some(m) = self.provisional()
        {
            let response = (m.time_constant / 20.0).max(3.0 * m.dead_time);
            self.controller = Some(ModelController::new(m, response));
        }
        let w = self.window();
        self.note = Some(if phase == Phase::Check {
            format!("holding {level:.1} °C without the fan again, to see that the duty comes back")
        } else {
            format!(
                "holding {level:.1} °C{} until the duty is steady ({:.0} min or more, at most {:.0})",
                if phase == Phase::Fan {
                    " with the fan at full"
                } else {
                    ""
                },
                (WINDOWS as f64 * w / 60.0).ceil(),
                self.longest() / 60.0,
            )
        });
    }

    /// The model to hold with: the gain of the last hold, else of the climb.
    fn provisional(&self) -> Option<ThermalModel> {
        let mut m = self.rise?.model;
        if let Some(h) = self.low {
            let gain = self.gain(h);
            m.time_constant *= gain / m.gain;
            m.gain = gain;
        }
        m.fan_loss = 0.0;
        Some(m)
    }

    fn gain(&self, (duty, temp): (f64, f64)) -> f64 {
        (temp - self.ambient) / duty
    }

    /// Averaging window of the duty, s: the reading's noise over it, as the
    /// duty that would heat the block by as much, must be small.
    fn window(&self) -> f64 {
        (20.0 / self.rise_rate()).clamp(30.0, 120.0)
    }

    /// Longest hold, s.
    fn longest(&self) -> f64 {
        (MAX_WINDOWS * self.window()).min(MAX_HOLD)
    }

    /// Rise at full duty from cold, °C/s.
    fn rise_rate(&self) -> f64 {
        self.rise
            .map_or(1.0, |f| f.model.gain / f.model.time_constant)
    }

    /// Steady duty and mean temperature of this hold, once it is steady.
    fn settled(&mut self, s: Sample) -> Result<Option<(f64, f64)>, String> {
        let level = self.hold_level().unwrap_or(self.target);
        // The fan's hold begins once the fan is at full.
        let full = self.phase != Phase::Fan || self.fan >= 1.0;
        if (s.temp - level).abs() <= CLOSE && full && self.reached.is_none() {
            self.reached = Some(s.t);
        }
        let fan = if self.phase == Phase::Fan {
            " with the fan at full"
        } else {
            ""
        };
        self.peak = self.peak.max(s.temp);
        if s.temp < level.min(self.peak) - LOST {
            return Err(format!(
                "the reading fell to {:.1} °C while holding {level:.1} °C{fan} (sensor or heater loose? {}too little power for that temperature?)",
                s.temp,
                if fan.is_empty() {
                    ""
                } else {
                    "does that fan blow on the sensor? "
                }
            ));
        }
        if !full && s.t - self.since > FAN_WAIT {
            return Err(format!(
                "{level:.1} °C could not be held while the fan came up (too little power for that temperature? does that fan blow on the sensor?)"
            ));
        }
        let Some(reached) = self.reached else {
            return if s.t - self.since > MAX_CLIMB {
                Err(self.not_reached(level))
            } else {
                Ok(None)
            };
        };
        let w = self.window();
        let n = WINDOWS as f64;
        // Duty that rises past its least: not soak.
        // A slow sensor lets the duty swing as slowly: a longer window.
        let lag = self.rise.map_or(0.0, |f| f.model.dead_time);
        let span = w.max(10.0 * lag);
        if s.t - reached >= w + span
            && let Some((duty, temp)) = self.mean_duty(s.t - span, s.t)
        {
            let per = self.per_degree((duty, temp));
            if self.grown(per, self.least, level) {
                let rise = temp - self.ambient;
                return Err(format!(
                    "the duty holding {level:.1} °C{fan} rose from {:.1} % to {:.1} % (sensor or heater working loose? a draught?)",
                    100.0 * self.least * rise,
                    100.0 * duty
                ));
            }
            self.least = self.least.min(per);
        }
        // Back without the fan: nothing to measure, only that the duty
        // comes back down.
        if self.phase == Phase::Check {
            if s.t - reached < 2.0 * w {
                return Ok(None);
            }
            let back = self.mean_duty(s.t - w, s.t);
            let low = self.low.map(|h| self.per_degree(h));
            let up = matches!((back, low), (Some(b), Some(l)) if self.grown(self.per_degree(b), l, level));
            return Ok(back.filter(|_| !up || s.t - reached > CHECK_LONGEST));
        }
        let late = s.t - reached > self.longest();
        if s.t - reached >= n * w {
            let mean = |back: f64| self.mean_duty(s.t - back - w, s.t - back);
            let all: Option<Vec<_>> = (0..WINDOWS).map(|k| mean(k as f64 * w)).collect();
            if let Some(all) = all
                && let Some(&(last, temp)) = all.first()
                && last > 0.0
                && (temp - level).abs() <= CLOSE
            {
                // Per degree: a reading still creeping up would else hide
                // a falling soak.
                let per = self.per_degree((last, temp));
                let abs = |duty: f64| duty / (level - self.ambient).max(1.0);
                let within = |d: (f64, f64), share: f64, least: f64| {
                    (self.per_degree(d) - per).abs() <= (share * per).max(abs(least))
                };
                if all.iter().all(|&d| within(d, STEADY, STEADY_ABS)) {
                    let settled = all.iter().all(|&d| within(d, STEADY_SOON, STEADY_SOON_ABS))
                        || (s.t - reached >= LONG + w
                            && mean(LONG).is_some_and(|d| within(d, STEADY, STEADY_ABS)));
                    if !settled && late {
                        self.unsteady.push(format!(
                            "the duty holding {level:.1} °C{fan} was still changing after {:.0} min: the gain may be more than 10 % off; if so, calibrate again while the heater is still warm around the block",
                            self.longest() / 60.0
                        ));
                    }
                    if settled || late {
                        return Ok(Some((last, temp)));
                    }
                }
            }
        }
        if late {
            return Err(format!(
                "the duty holding {level:.1} °C{fan} was not steady after {:.0} min (a draught, a loose sensor, a fan that changes speed?)",
                self.longest() / 60.0
            ));
        }
        Ok(None)
    }

    fn per_degree(&self, (duty, temp): (f64, f64)) -> f64 {
        duty / (temp - self.ambient).max(1.0)
    }

    /// Whether `per` is more than noise above `least`.
    fn grown(&self, per: f64, least: f64, level: f64) -> bool {
        per - least > least.max(0.0) * GROWN + GROWN_ABS / (level - self.ambient).max(1.0)
    }

    /// Mean duty between two times of this hold, without what went into (or
    /// came out of) the block as its temperature moved, and the mean
    /// temperature.
    fn mean_duty(&self, from: f64, to: f64) -> Option<(f64, f64)> {
        let held = self.samples.get(self.first..)?;
        let v = held.get(held.partition_point(|s| s.t < from)..)?;
        let v = v.get(..v.partition_point(|s| s.t <= to))?;
        let mean = |v: &[Sample], f: fn(&Sample) -> f64| {
            (!v.is_empty()).then(|| v.iter().map(f).sum::<f64>() / v.len() as f64)
        };
        // The ends of the window, each over a sixth of it.
        let e = v.len() / 6;
        let (head, tail) = (v.get(..e)?, v.get(v.len() - e..)?);
        let moved = mean(tail, |s| s.temp)? - mean(head, |s| s.temp)?;
        let apart = mean(tail, |s| s.t)? - mean(head, |s| s.t)?;
        let stored = moved / apart / self.rise_rate();
        Some((mean(v, |s| s.u)? - stored, mean(v, |s| s.temp)?))
    }

    fn not_reached(&self, level: f64) -> String {
        format!("{level:.0} °C not reached in an hour at full power")
    }

    /// The duty at the lower level, after the fan, is what it was before.
    fn back_to(&self, now: (f64, f64)) -> Result<(), String> {
        match self.low {
            Some(before)
                if self.grown(self.per_degree(now), self.per_degree(before), self.level) =>
            {
                Err(format!(
                    "holding {:.1} °C took {:.1} % before the fan came on and {:.1} % after it (sensor or heater working loose? a draught?)",
                    self.level,
                    100.0 * before.0,
                    100.0 * now.0
                ))
            }
            _ => Ok(()),
        }
    }

    /// The two holds without the fan describe one heater.
    fn fit_together(&self) -> Result<(), String> {
        let (Some(low), Some(high)) = (self.low, self.high) else {
            return Ok(());
        };
        if LOSS_RATIO.contains(&(self.gain(low) / self.gain(high))) {
            return Ok(());
        }
        Err(format!(
            "the duties do not fit together: {:.1} % holds {:.1} °C and {:.1} % holds {:.1} °C (was the heater still warm at the start? a draught? a sensor working loose?)",
            100.0 * low.0,
            low.1,
            100.0 * high.0,
            high.1
        ))
    }

    fn identify(&self) -> Result<Tuned, String> {
        let (Some(rise), Some(low), Some(high)) = (self.rise, self.low, self.high) else {
            return Err("the calibration has not measured everything".into());
        };
        self.fit_together()?;
        let (gl, gh) = (self.gain(low), self.gain(high));
        let gain = (gl * gh).sqrt();
        let fan_loss = match self.with_fan_on {
            Some(f) => gl / self.gain(f) - 1.0,
            None => 0.0,
        };
        if fan_loss < FAN_NEGATIVE {
            return Err(format!(
                "holding {:.1} °C took less duty with the fan at full than with it off (a draught? something else heating or cooling the heater?)",
                self.level
            ));
        }
        let needed = high.0 * (1.0 + fan_loss.max(0.0));
        if needed > self.max_power {
            return Err(format!(
                "holding {:.1} °C with the fan at full would take {:.0} % of the {:.0} % the heater has (too little power for that temperature)",
                self.target,
                100.0 * needed,
                100.0 * self.max_power
            ));
        }
        let model = ThermalModel {
            gain,
            time_constant: gain / self.rise_rate(),
            fan_loss: if fan_loss < FAN_NOISE { 0.0 } else { fan_loss },
            ..rise.model
        };
        if !model.valid() {
            return Err("no physical model fits the run (did the heater heat?)".into());
        }
        let mut notes: Vec<String> = self.check(&model)?.into_iter().collect();
        notes.extend(self.unsteady.iter().cloned());
        if self.ambient > WARM {
            notes.push(format!(
                "the start read {:.1} °C and was taken as the room's temperature: with the heater still warm or the bed on, let it cool, turn the bed off and calibrate again",
                self.ambient
            ));
        }
        if self.with_fan && model.fan_loss == 0.0 {
            notes.push("the fan made no difference (fan-loss 0): check that it is the one that blows on this heater, and that it ran".into());
        }
        Ok(Tuned {
            fit: Fit {
                model,
                rms: rise.rms,
            },
            duty: [self.low, self.high, self.with_fan_on].map(|h| h.map(|h| h.0)),
            notes,
        })
    }

    /// The runaway rules with `model`, on the run that gave it: a fault
    /// refuses it, a warning is a note.
    fn check(&self, model: &ThermalModel) -> Result<Option<String>, String> {
        let mut note = None;
        let mut m = Monitor::new(self.params);
        let mut held = 0.0;
        for (s, &level) in self.samples.iter().zip(&self.levels) {
            if level != held {
                held = level;
                m.target_changed();
            }
            let alarm = m.update(s.t, s.temp, level, s.u, self.max_power, s.fan, Some(model));
            if let Some(a) = m.warning.take() {
                note = Some(format!(
                    "expect a warning while this heater settles at a target, as in this run at {level:.0} °C: {a}"
                ));
            }
            if let Some(a) = alarm {
                return Err(format!(
                    "the measured model (gain {:.0}, time-constant {:.0}, fan-loss {:.2}) does not describe the run: {a}",
                    model.gain, model.time_constant, model.fan_loss
                ));
            }
        }
        Ok(note)
    }
}
