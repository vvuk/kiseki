// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Cooling-fan law: a fan that keeps a sensor at or below a target.
//!
//! Reverse-acting and proportional: off below `min_temp`, `min_duty` at
//! `min_temp` rising linearly to `max_duty` at `target` and above. A
//! hysteresis below `min_temp` keeps the fan from chattering, and an
//! optional kick starts it at full duty. There is no integrator and no
//! plant model: the law cannot wind up and needs no tuning, and it holds
//! the sensor somewhere inside the band, wherever the fan's cooling
//! balances the heat (at `max_duty` above the target if the fan cannot do
//! better). It never raises an alarm for a temperature that does not
//! fall; the only alarm is the explicitly configured `max_temp`.

/// Parameters of a cooling fan (°C, duties 0..1, seconds).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoolingParams {
    /// Keep the sensor at or below this: `max_duty` from here up.
    pub target: f64,
    /// The fan starts at this temperature (below `target`).
    pub min_temp: f64,
    /// Duty at `min_temp` (a fan's lowest reliable speed).
    pub min_duty: f64,
    /// Duty at `target` and above.
    pub max_duty: f64,
    /// A running fan stops below `min_temp - hysteresis`.
    pub hysteresis: f64,
    /// Seconds at full duty when the fan starts from standstill (0: none).
    pub kick: f64,
    /// Duty while the sensor has no valid reading.
    pub fault_duty: f64,
    /// Optional limit: a reading at or above it for [`MAX_TEMP_HOLD_S`]
    /// is an alarm.
    pub max_temp: Option<f64>,
}

/// A reading must stay at or above `max_temp` this long before the alarm
/// (one noisy report must not stop a print).
pub const MAX_TEMP_HOLD_S: f64 = 1.0;

/// The hold counter advances by at most this per reading, whatever the time
/// since the previous one: a gap in the reports (a host stall, a link
/// hiccup) is not time spent above the limit, so the first hot reading
/// after a gap cannot trip the alarm at once. At the 4 Hz thermal report
/// rate it is two report periods.
pub const MAX_TEMP_HOLD_STEP_S: f64 = 0.5;

/// What [`CoolingFan::update`] decided.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoolingOutput {
    /// Fan duty, 0..1.
    pub duty: f64,
    /// The reading has been at or above `max_temp` for the hold time.
    pub over_max: bool,
}

/// State of one cooling fan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoolingFan {
    /// Parameters.
    pub p: CoolingParams,
    running: bool,
    kick_left: f64,
    over_for: f64,
}

impl CoolingFan {
    /// Stopped.
    pub fn new(p: CoolingParams) -> Self {
        Self {
            p,
            running: false,
            kick_left: 0.0,
            over_for: 0.0,
        }
    }

    /// The duty of the proportional band at `temp` for a running fan.
    pub fn band_duty(&self, temp: f64) -> f64 {
        let p = &self.p;
        let span = p.target - p.min_temp;
        let x = if span > 0.0 {
            ((temp - p.min_temp) / span).clamp(0.0, 1.0)
        } else if temp >= p.target {
            1.0
        } else {
            0.0
        };
        p.min_duty + (p.max_duty - p.min_duty) * x
    }

    /// One step: `dt` seconds since the last, `temp` the reading (`None`
    /// or not finite: no valid reading).
    pub fn update(&mut self, dt: f64, temp: Option<f64>) -> CoolingOutput {
        let p = self.p;
        let Some(temp) = temp.filter(|t| t.is_finite()) else {
            // No reading: the safe duty, and no kick state kept. The hold
            // counter neither advances nor resets: an intermittent sensor
            // that reads hot between drop-outs still reaches the alarm.
            self.running = p.fault_duty > 0.0;
            self.kick_left = 0.0;
            return CoolingOutput {
                duty: p.fault_duty,
                over_max: false,
            };
        };
        match p.max_temp {
            Some(m) if temp >= m => self.over_for += dt.clamp(0.0, MAX_TEMP_HOLD_STEP_S),
            _ => self.over_for = 0.0,
        }
        let over_max = p.max_temp.is_some() && self.over_for >= MAX_TEMP_HOLD_S;
        if !self.running && temp >= p.min_temp {
            self.running = true;
            self.kick_left = p.kick;
        } else if self.running && temp < p.min_temp - p.hysteresis {
            self.running = false;
            self.kick_left = 0.0;
        }
        let duty = if !self.running {
            0.0
        } else if self.kick_left > 0.0 {
            self.kick_left -= dt.max(0.0);
            1.0
        } else {
            self.band_duty(temp)
        };
        CoolingOutput { duty, over_max }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> CoolingParams {
        CoolingParams {
            target: 50.0,
            min_temp: 40.0,
            min_duty: 0.3,
            max_duty: 1.0,
            hysteresis: 2.0,
            kick: 0.0,
            fault_duty: 1.0,
            max_temp: None,
        }
    }

    #[test]
    fn max_temp_hold_counts_time_with_readings_and_ignores_gaps() {
        let mut p = params();
        p.max_temp = Some(60.0);
        let mut f = CoolingFan::new(p);
        // A long gap before the first hot reading is one step, not 10 s.
        assert!(!f.update(10.0, Some(65.0)).over_max);
        assert!(!f.update(0.25, Some(65.0)).over_max);
        // 0.5 + 0.25 + 0.25: the hold (1 s) is reached on the third.
        assert!(f.update(0.25, Some(65.0)).over_max);
        // A reading below the limit resets it.
        let mut f = CoolingFan::new(p);
        f.update(0.5, Some(65.0));
        f.update(0.25, Some(59.0));
        assert!(!f.update(0.5, Some(65.0)).over_max);
    }

    #[test]
    fn max_temp_hold_survives_missing_readings() {
        let mut p = params();
        p.max_temp = Some(60.0);
        let mut f = CoolingFan::new(p);
        f.update(0.5, Some(65.0));
        f.update(0.25, None);
        f.update(0.25, None);
        assert!(
            f.update(0.5, Some(65.0)).over_max,
            "hot, gap, hot: 1 s of hot readings"
        );
    }

    #[test]
    fn band_is_linear_between_min_temp_and_target() {
        let mut f = CoolingFan::new(params());
        assert_eq!(f.update(0.25, Some(30.0)).duty, 0.0);
        assert_eq!(f.update(0.25, Some(39.9)).duty, 0.0);
        assert!((f.update(0.25, Some(40.0)).duty - 0.3).abs() < 1e-12);
        assert!((f.update(0.25, Some(45.0)).duty - 0.65).abs() < 1e-12);
        assert!((f.update(0.25, Some(50.0)).duty - 1.0).abs() < 1e-12);
        assert!((f.update(0.25, Some(90.0)).duty - 1.0).abs() < 1e-12);
    }

    #[test]
    fn hysteresis_keeps_a_running_fan_on_just_below_min_temp() {
        let mut f = CoolingFan::new(params());
        f.update(0.25, Some(41.0));
        // Between min_temp - hysteresis and min_temp: stays at min duty.
        assert!((f.update(0.25, Some(39.0)).duty - 0.3).abs() < 1e-12);
        assert!((f.update(0.25, Some(38.0)).duty - 0.3).abs() < 1e-12);
        assert_eq!(f.update(0.25, Some(37.9)).duty, 0.0);
        // And does not restart until min_temp.
        assert_eq!(f.update(0.25, Some(39.5)).duty, 0.0);
        assert!(f.update(0.25, Some(40.0)).duty > 0.0);
    }

    #[test]
    fn noise_around_min_temp_switches_once() {
        let mut f = CoolingFan::new(params());
        let mut switches = 0;
        let mut was = false;
        for i in 0..400 {
            let t = 40.0 + if i % 2 == 0 { 0.8 } else { -0.8 };
            let on = f.update(0.25, Some(t)).duty > 0.0;
            switches += usize::from(on != was);
            was = on;
        }
        assert_eq!(switches, 1);
    }

    #[test]
    fn kick_runs_full_for_its_time_on_each_start() {
        let mut f = CoolingFan::new(CoolingParams {
            kick: 0.5,
            ..params()
        });
        assert_eq!(f.update(0.25, Some(40.0)).duty, 1.0);
        assert_eq!(f.update(0.25, Some(40.0)).duty, 1.0);
        assert!((f.update(0.25, Some(40.0)).duty - 0.3).abs() < 1e-12);
        f.update(0.25, Some(30.0));
        assert_eq!(f.update(0.25, Some(41.0)).duty, 1.0);
    }

    #[test]
    fn no_reading_gives_the_fault_duty_and_nan_counts_as_none() {
        let mut f = CoolingFan::new(CoolingParams {
            fault_duty: 0.8,
            ..params()
        });
        assert_eq!(f.update(0.25, None).duty, 0.8);
        assert_eq!(f.update(0.25, Some(f64::NAN)).duty, 0.8);
        // A valid cold reading again: the fan stops.
        assert_eq!(f.update(0.25, Some(20.0)).duty, 0.0);
    }

    /// A temperature that never falls (the fan cannot win) is never an
    /// alarm without `max_temp`; with it, only at or above it for 1 s.
    #[test]
    fn steady_hot_is_not_an_alarm_and_max_temp_needs_the_hold_time() {
        let mut f = CoolingFan::new(params());
        for _ in 0..100_000 {
            let o = f.update(0.25, Some(75.0));
            assert!(!o.over_max);
            assert_eq!(o.duty, 1.0);
        }
        let mut f = CoolingFan::new(CoolingParams {
            max_temp: Some(80.0),
            ..params()
        });
        for _ in 0..10_000 {
            assert!(!f.update(0.25, Some(79.9)).over_max);
        }
        assert!(!f.update(0.25, Some(80.0)).over_max);
        assert!(!f.update(0.25, Some(79.0)).over_max, "a single spike");
        for _ in 0..3 {
            assert!(!f.update(0.25, Some(81.0)).over_max);
        }
        assert!(f.update(0.25, Some(81.0)).over_max);
    }
}
