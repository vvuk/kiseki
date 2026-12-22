// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A motor that is not quite where its steps say: a position error that
//! repeats with the electrical cycle (four full steps), as a real stepper
//! has from its detents, its winding currents and its magnets.
//!
//! `true position = stepped position + sum over h of A_h sin(h theta + phi_h)`
//!
//! `theta` is the driver's electrical angle ([`kiseki_sim::RotorAngle`]:
//! 2 pi `MSCNT` / 1024, exact between the steps too), `A_h` and `phi_h`
//! come from tables over the motor's speed, one per direction of rotation.
//! That speed is the mean over one electrical cycle ([`Cycle`]): the
//! ripple belongs to how fast the motor turns, and does not answer to a
//! change of speed within a cycle, such as an offset stage makes when it
//! works against this very error.
//!
//! The error reaches the mechanical plant, and through it the
//! accelerometer. Nothing else sees it: endstops, probes and the motors'
//! own positions stay with the steps.
//!
//! Everything is in the motor's own terms: up is the direction `MSCNT`
//! counts up, a positive error is further that way. A motor turned round
//! in the printer config is the same motor.

use kiseki_config::PrinterConfig;
use kiseki_sim::{RotorAngle, RotorView};
use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::sync::Mutex;

/// The error at one speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotorPoint {
    /// Motor travel speed, mm/s ([`SPEEDS`]: at rest there is no error).
    pub speed: f64,
    /// Amplitude, mm of motor travel.
    pub amplitude: f64,
    /// Phase, rad ([`MAX_PHASE_DEG`]). Between two points it goes straight
    /// from one number to the other, never the short way round.
    pub phase: f64,
}

/// The speeds a table may have, mm/s.
pub const SPEEDS: std::ops::RangeInclusive<f64> = 0.1..=10_000.0;
/// The highest harmonic: a period of 1/16 of a full step.
pub const MAX_HARMONIC: u32 = 64;
/// The largest phase, degrees either way (ten turns, for a table that goes
/// on past a whole one).
pub const MAX_PHASE_DEG: f64 = 3600.0;

/// One sine of a [`RotorError`].
#[derive(Debug, Clone, PartialEq)]
pub struct RotorHarmonic {
    /// Periods per electrical cycle.
    pub harmonic: u32,
    /// The table for the direction `MSCNT` counts up, by ascending speed;
    /// empty: nothing in that direction. Linear between the points, held
    /// above the last; below the first the phase is held and the
    /// amplitude goes smoothly to 0 at rest.
    pub up: Vec<RotorPoint>,
    /// The other direction.
    pub down: Vec<RotorPoint>,
}

/// The periodic position error of one motor
/// ([`super::SimOptions::rotor_errors`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RotorError {
    /// Stepper name in the printer config.
    pub motor: String,
    /// The sines (summed).
    pub harmonics: Vec<RotorHarmonic>,
}

fn at_speed(t: &[RotorPoint], v: f64) -> (f64, f64) {
    let (Some(first), Some(last)) = (t.first(), t.last()) else {
        return (0.0, 0.0);
    };
    if v < first.speed {
        let x = v / first.speed;
        return (first.amplitude * x * x * (3.0 - 2.0 * x), first.phase);
    }
    match t.windows(2).find(|w| v < w[1].speed) {
        Some(w) => {
            let x = (v - w[0].speed) / (w[1].speed - w[0].speed);
            let mix = |a: f64, b: f64| a + x * (b - a);
            (
                mix(w[0].amplitude, w[1].amplitude),
                mix(w[0].phase, w[1].phase),
            )
        }
        None => (last.amplitude, last.phase),
    }
}

/// [`RotorError::at`].
fn error_at(harmonics: &[RotorHarmonic], theta: f64, v: f64) -> f64 {
    harmonics
        .iter()
        .map(|h| {
            let (a, phase) = at_speed(if v < 0.0 { &h.down } else { &h.up }, v.abs());
            a * (f64::from(h.harmonic) * theta + phase).sin()
        })
        .sum()
}

impl RotorError {
    /// The error in mm of motor travel, in the direction `MSCNT` counts
    /// up, at electrical angle `theta` (rad) and speed `v` (mm/s, that way).
    pub fn at(&self, theta: f64, v: f64) -> f64 {
        error_at(&self.harmonics, theta, v)
    }

    /// `largest`: the largest amplitude, mm.
    fn check(&self, largest: f64) -> Result<(), String> {
        if self.motor.is_empty() {
            return Err("rotor error: no motor name".into());
        }
        for h in &self.harmonics {
            let bad = |what: String| {
                Err(format!(
                    "rotor error of `{}`, harmonic {}: {what}",
                    self.motor, h.harmonic
                ))
            };
            if !(1..=MAX_HARMONIC).contains(&h.harmonic) {
                return bad(format!("a harmonic is 1 to {MAX_HARMONIC}"));
            }
            for p in h.up.iter().chain(&h.down) {
                let (um, deg) = (p.amplitude * 1e3, p.phase.to_degrees());
                if !SPEEDS.contains(&p.speed) {
                    let (from, to) = (SPEEDS.start(), SPEEDS.end());
                    return bad(format!("speed {} is not {from} to {to} mm/s", p.speed));
                }
                if !(p.amplitude >= 0.0 && p.amplitude.is_finite()) {
                    return bad(format!("amplitude {um} µm is below 0 or no number"));
                }
                if p.amplitude > largest {
                    return bad(format!(
                        "amplitude {um} µm is more than a full step ({} µm)",
                        largest * 1e3
                    ));
                }
                // A little more than the limit, for the way through radians.
                if deg.is_nan() || deg.abs() > MAX_PHASE_DEG + 1e-6 {
                    return bad(format!("phase {deg} is beyond {MAX_PHASE_DEG} degrees"));
                }
            }
            let rising = |t: &[RotorPoint]| t.windows(2).all(|w| w[0].speed < w[1].speed);
            if !rising(&h.up) || !rising(&h.down) {
                return bad("the speeds must rise from point to point".into());
            }
        }
        Ok(())
    }
}

/// `MOTOR:HARMONIC[:up|:down]:SPEED/AMPLITUDE/PHASE[,...]` in mm/s, µm and
/// degrees; without a direction the table is for both.
impl std::str::FromStr for RotorError {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let usage = || {
            format!(
                "`{s}`: MOTOR:HARMONIC[:up|:down]:SPEED/AMPLITUDE/PHASE[,...], in mm/s, µm and degrees"
            )
        };
        let parts: Vec<&str> = s.split(':').collect();
        let (motor, harmonic, dir, table) = match parts[..] {
            [m, h, t] => (m, h, None, t),
            [m, h, d @ ("up" | "down"), t] => (m, h, Some(d), t),
            _ => return Err(usage()),
        };
        let table: Vec<RotorPoint> = table
            .split(',')
            .map(|p| {
                let v: Vec<f64> = p.split('/').filter_map(|x| x.parse().ok()).collect();
                match v[..] {
                    [speed, um, deg] if p.split('/').count() == 3 => Ok(RotorPoint {
                        speed,
                        amplitude: um * 1e-3,
                        phase: f64::to_radians(deg),
                    }),
                    _ => Err(usage()),
                }
            })
            .collect::<Result<_, _>>()?;
        let side = |d| {
            if dir.is_none_or(|x| x == d) {
                table.clone()
            } else {
                Vec::new()
            }
        };
        let e = RotorError {
            motor: motor.to_string(),
            harmonics: vec![RotorHarmonic {
                harmonic: harmonic.parse().map_err(|_| usage())?,
                up: side("up"),
                down: side("down"),
            }],
        };
        // How long a full step is, only the config knows ([`steppers`]).
        e.check(f64::INFINITY)?;
        Ok(e)
    }
}

/// A motor's place at one time, in counts of `MSCNT`.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// s.
    at: f64,
    travel: f64,
    /// Counts per second.
    rate: f64,
}

/// A motor's way through its last electrical cycle, for its mean speed.
///
/// The offset of a stage that corrects a periodic error is periodic too,
/// so the time of a whole cycle does not depend on it, while the speed at
/// an instant does. The mean alone would lag by half a cycle in a ramp;
/// half the change of speed over the cycle makes that good, exactly at a
/// constant acceleration and with nothing to add in a steady ripple.
#[derive(Debug, Default)]
struct Cycle(VecDeque<Place>);

/// Counts in a cycle, and between the places kept of it.
const CYCLE: f64 = 1024.0;
const APART: f64 = 16.0;
/// Below this part of the mean speed the motor stops or turns back: what
/// was before is another move, and the mean starts afresh.
const STOPS: f64 = 0.1;

impl Cycle {
    /// The speed over the last cycle up to `now`, or since the motor
    /// started if that is less. `None`: it stands, stops or turns back
    /// here, and has only the speed of this instant.
    fn speed(&self, now: Place) -> Option<f64> {
        let back = |p: &Place| (now.travel - p.travel).abs();
        let whole = self.0.iter().rposition(|p| back(p) >= CYCLE);
        let first = whole.unwrap_or(0);
        let mut from = *self.0.get(first)?;
        if whole.is_some() {
            // A cycle back, between two places: evenly accelerated.
            let to = self.0.get(first + 1).copied().unwrap_or(now);
            let way = to.travel - from.travel;
            let part = ((back(&from) - CYCLE) / way.abs()).clamp(0.0, 1.0);
            let rate = (from.rate.powi(2) + part * (to.rate.powi(2) - from.rate.powi(2))).sqrt();
            let both = from.rate.abs() + rate;
            if part > 0.0 && both > 0.0 {
                from = Place {
                    at: from.at + 2.0 * part * way.abs() / both,
                    travel: from.travel + part * way,
                    rate: rate.copysign(way),
                };
            }
        }
        let time = now.at - from.at;
        if time <= 0.0 {
            return None;
        }
        let mean = (now.travel - from.travel) / time;
        if now.rate == 0.0 || now.rate * mean <= STOPS * mean * mean {
            return None;
        }
        // A sudden change of speed would be made good beyond itself.
        let (low, high) = self.0.iter().skip(first + 1).fold(
            (from.rate.min(now.rate), from.rate.max(now.rate)),
            |r, p| (r.0.min(p.rate), r.1.max(p.rate)),
        );
        Some((mean + (now.rate - from.rate) / 2.0).clamp(low, high))
    }

    /// The motor has come to `now`.
    fn note(&mut self, now: Place) {
        if self.speed(now).is_none() {
            self.0.clear();
        }
        let back = |p: &Place| (now.travel - p.travel).abs();
        while self.0.get(1).is_some_and(|p| back(p) >= CYCLE) {
            self.0.pop_front();
        }
        if self.0.back().is_none_or(|p| back(p) >= APART) {
            self.0.push_back(now);
        }
    }
}

/// A motor of the toolhead in the running printer, with or without an error.
#[derive(Debug)]
struct Rotor {
    stepper: usize,
    motor: usize,
    /// What a driver without registers is set to and starts at.
    microsteps: u16,
    start: u16,
    view: RotorView,
    /// Motor travel per 1/1024 of an electrical cycle, mm.
    mm_per_count: f64,
    /// Positive steps move the axis's motor coordinate up.
    forward: bool,
    harmonics: Vec<RotorHarmonic>,
    cycle: Mutex<Cycle>,
}

/// Every motor of the toolhead: also one without an error is felt when its
/// steps are on the pins, or two motors that share an axis would come apart.
/// Empty when the model is off.
#[derive(Debug, Default)]
pub(super) struct Rotors(Vec<Rotor>);

fn stepper(cfg: &PrinterConfig, what: &str, name: &str) -> Result<usize, String> {
    cfg.steppers
        .iter()
        .position(|s| s.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = cfg.steppers.iter().map(|s| s.name.as_str()).collect();
            format!(
                "{what}: no stepper `{name}` in the config (it has {})",
                names.join(", ")
            )
        })
}

/// `MOTOR:COUNTS`, an entry of [`super::SimOptions::mscnt`].
pub fn parse_mscnt(s: &str) -> Result<(String, u16), String> {
    match s.split_once(':').map(|(m, n)| (m, n.parse())) {
        Some((motor, Ok(counts))) if !motor.is_empty() && counts < 1024 => {
            Ok((motor.to_string(), counts))
        }
        _ => Err(format!("`{s}`: MOTOR:COUNTS, with counts from 0 to 1023")),
    }
}

/// The start of every stepper's counter ([`super::SimOptions::mscnt`]).
pub(super) fn starts(cfg: &PrinterConfig, mscnt: &[(String, u16)]) -> Result<Vec<u16>, String> {
    let mut out = vec![None; cfg.steppers.len()];
    for (motor, counts) in mscnt {
        let i = stepper(cfg, "microstep counter", motor)?;
        if *counts >= 1024 {
            return Err(format!(
                "microstep counter of `{motor}`: {counts} is not 0 to 1023"
            ));
        }
        if out[i].replace(*counts).is_some() {
            return Err(format!("microstep counter of `{motor}`: given twice"));
        }
    }
    Ok(out.into_iter().map(Option::unwrap_or_default).collect())
}

/// The steppers `errors` name, one each; refuses what cannot be modelled.
/// `drives`: which steppers move the toolhead.
pub(super) fn steppers(
    cfg: &PrinterConfig,
    errors: &[RotorError],
    drives: &[bool],
) -> Result<Vec<usize>, String> {
    if !errors.is_empty() && cfg.accelerometers.is_empty() {
        return Err(
            "a rotor error needs a config with an `accelerometer`: nothing else sees it".into(),
        );
    }
    errors
        .iter()
        .map(|e| {
            let i = stepper(cfg, "rotor error", &e.motor)?;
            let s = &cfg.steppers[i];
            e.check(s.rotation_distance / f64::from(s.full_steps))?;
            if !drives.get(i).is_some_and(|d| *d) {
                return Err(format!(
                    "rotor error: `{}` does not move the toolhead, so the accelerometer cannot feel it",
                    e.motor
                ));
            }
            Ok(i)
        })
        .collect()
}

impl Rotors {
    /// `starts`: [`starts`]; `view`: the angles of a device.
    pub(super) fn new(
        cfg: &PrinterConfig,
        errors: &[RotorError],
        drives: &[bool],
        starts: &[u16],
        view: impl Fn(usize) -> Option<RotorView>,
    ) -> Result<Self, String> {
        let with_error = steppers(cfg, errors, drives)?;
        if with_error.is_empty() {
            return Ok(Self::default());
        }
        let motors = cfg.steppers.iter().zip(drives).zip(starts).enumerate();
        motors
            .filter(|(_, ((_, drives), _))| **drives)
            .map(|(i, ((s, _), start))| {
                Ok(Rotor {
                    stepper: i,
                    motor: usize::from(s.motor.index),
                    microsteps: s.microsteps,
                    start: *start,
                    view: view(s.motor.device)
                        .ok_or_else(|| format!("rotor error: `{}` is not simulated", s.name))?,
                    mm_per_count: s.rotation_distance / f64::from(s.full_steps) / 256.0,
                    forward: !s.invert,
                    harmonics: with_error
                        .iter()
                        .zip(errors)
                        .filter(|(with, _)| **with == i)
                        .flat_map(|(_, e)| e.harmonics.iter().cloned())
                        .collect(),
                    cycle: Mutex::default(),
                })
            })
            .collect::<Result<_, String>>()
            .map(Self)
    }

    /// Every motor's error now, and the travel of its steps that are not
    /// in the simulated position yet: (stepper, mm, mm).
    pub(super) fn now(&self) -> impl Iterator<Item = (usize, f64, f64)> + '_ {
        self.0.iter().filter_map(|r| {
            let a = r.view.angle(r.motor, r.microsteps, r.start)?;
            let step = 256.0 / f64::from(r.microsteps) * r.mm_per_count;
            let forward = if r.forward { step } else { -step };
            Some((r.stepper, r.error_mm(a), a.unseen as f64 * forward))
        })
    }

    /// The motors have moved on: called at every step of the plant, whose
    /// interval is short against an electrical cycle, and by nothing else.
    pub(super) fn follow(&self) {
        for r in self.0.iter().filter(|r| !r.harmonics.is_empty()) {
            if let Some(a) = r.view.angle(r.motor, r.microsteps, r.start)
                && let Ok(mut c) = r.cycle.lock()
            {
                c.note(place(a));
            }
        }
    }
}

fn place(a: RotorAngle) -> Place {
    Place {
        at: a.at,
        travel: a.travel,
        rate: a.rate,
    }
}

impl Rotor {
    fn error_mm(&self, a: RotorAngle) -> f64 {
        if self.harmonics.is_empty() {
            return 0.0;
        }
        let mean = self.cycle.lock().ok().and_then(|c| c.speed(place(a)));
        let v = mean.unwrap_or(a.rate) * self.mm_per_count;
        let e = error_at(&self.harmonics, TAU * a.counts / 1024.0, v);
        if a.up == self.forward { e } else { -e }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_read_and_followed() {
        let e: RotorError = "stepper-x:4:up:10/20/90,50/40/-90".parse().unwrap();
        assert_eq!(e.motor, "stepper-x");
        let near = |got: f64, want: f64| assert!((got - want).abs() < 1e-12, "{got} vs {want}");
        // At a point, between two (phase 0), above the last.
        near(e.at(0.0, 10.0), 0.020);
        near(e.at(TAU / 16.0, 30.0), 0.030);
        near(e.at(0.0, 80.0), -0.040);
        // Below the first: smooth to nothing at rest.
        near(e.at(0.0, 5.0), 0.010);
        near(e.at(0.0, 0.0), 0.0);
        assert!(e.at(0.0, 0.01) < 1e-7);
        // Nothing the other way.
        near(e.at(0.3, -30.0), 0.0);
        let both: RotorError = "a:1:10/20/90".parse().unwrap();
        near(both.at(0.0, -10.0), 0.020);
    }

    #[test]
    fn bad_tables_are_refused() {
        for bad in [
            "x",
            "x:1",
            "x:1:sideways:1/2/3",
            "x:1:1/2",
            "x:1:1/2/3/4",
            "x:1:1/b/3",
            "x:0:1/2/3",
            "x:-1:1/2/3",
            "x:1:0/2/3",
            "x:1:1/-2/3",
            "x:1:1/2/nan",
            "x:1:inf/2/3",
            "x:1:10/2/3,10/2/3",
            "x:1:10/2/3,",
            "x:4294967295:20/2/3",
            "x:65:20/2/3",
            "x:1:1e-300/2/3",
            "x:1:1e9/2/3",
            "x:1:20/1e400/3",
            "x:1:20/2/1e9",
            ":1:20/2/3",
        ] {
            let e = bad.parse::<RotorError>().unwrap_err();
            // What is wrong is named: the motor, or what was typed.
            assert!(
                e.contains("`x`") || e.contains(bad) || e.contains("no motor name"),
                "{e}"
            );
        }
        for bad in ["x", "x:", ":3", "x:1024", "x:-1", "x:1.5", "x:1:2"] {
            assert!(parse_mscnt(bad).unwrap_err().contains(bad), "{bad}");
        }
        assert_eq!(parse_mscnt("belt-x:1023"), Ok(("belt-x".into(), 1023)));
    }

    /// Phases are numbers, not directions: 350 to 10 goes through 180.
    #[test]
    fn a_phase_does_not_wrap() {
        let at = |t: &str| t.parse::<RotorError>().unwrap().at(0.0, 30.0);
        assert!((at("x:1:20/20/350,40/20/10") - at("x:1:20/20/180")).abs() < 1e-12);
        assert!((at("x:1:20/20/350,40/20/370") - at("x:1:20/20/0")).abs() < 1e-12);
    }

    /// Runs [`Cycle`] along a motion given as speeds (counts/s, over s)
    /// with a ripple that is periodic in the position, `ripple` of the speed
    /// at most, and returns the largest difference from the speed without
    /// it, from `from` on.
    fn follow(speed: impl Fn(f64) -> f64, (from, end): (f64, f64), ripple: f64) -> f64 {
        let (dt, mut c, mut x, mut worst) = (50e-6, Cycle::default(), 0.0f64, 0.0f64);
        for k in 0..(end / dt) as usize {
            let t = k as f64 * dt;
            let v = speed(t);
            let w = TAU / CYCLE;
            let place = Place {
                at: t,
                travel: x + ripple / w * (w * x).sin(),
                rate: v * (1.0 + ripple * (w * x).cos()),
            };
            c.note(place);
            if t >= from {
                worst = worst.max((c.speed(place).unwrap_or(place.rate) - v).abs());
            }
            x += (v + speed(t + dt)) / 2.0 * dt;
        }
        assert!(c.0.len() < 70, "{}", c.0.len());
        worst
    }

    /// 64000 counts/s is 50 mm/s of a belt with 0.8 mm to a cycle: 16 ms.
    const V: f64 = 64_000.0;

    /// The ripple a correction of 20 um makes does not count.
    #[test]
    fn a_ripple_within_the_cycle_does_not_move_the_speed() {
        let steady = follow(|_| V, (0.02, 0.3), 0.16);
        // 200 mm/s^2.
        let ramp = follow(|t| 4.0 * V * t, (0.2, 1.0), 0.16);
        println!("steady {steady:.0} of {V}, in a ramp {ramp:.0}");
        assert!(steady < 0.003 * V, "{steady}");
        assert!(ramp < 0.01 * V, "{ramp}");
    }

    /// Without a ripple it is the speed of the instant: from the first
    /// moment of a start, to the last of a stop and through a turn. Where
    /// the acceleration changes it is off for a cycle, by an eighth of what
    /// it changes the speed by in one.
    #[test]
    fn the_speed_does_not_lag() {
        let ramp = follow(|t| 40.0 * V * (t - 0.01).max(0.0), (0.0, 0.05), 0.0);
        let turn = follow(|t| 40.0 * V * (0.05 - t), (0.0, 0.1), 0.0);
        println!("start {ramp:.0}, stop and turn {turn:.0}");
        assert!(ramp < 0.002 * V && turn < 0.002 * V, "{ramp} {turn}");
        // 2000 mm/s^2 up to 50 mm/s, on, to a stop, a rest, and back.
        let up = |t: f64, at: f64| V * ((t - at) / 0.025).clamp(0.0, 1.0);
        let path = |t: f64| up(t, 0.01) - up(t, 0.1) - up(t, 0.2) + up(t, 0.3);
        let kinks = follow(path, (0.0, 0.4), 0.0);
        println!("the ends of the ramps {kinks:.0}");
        assert!(kinks < 1.2 * (40.0 * V * 0.016 / 8.0), "{kinks}");
        // A sudden change of speed is not made good beyond itself.
        let step = |t: f64| if t < 0.1 { 0.2 * V } else { V };
        let sudden = follow(step, (0.0, 0.3), 0.0);
        assert!(sudden < 0.8 * V, "{sudden}");
        assert!(follow(step, (0.12, 0.3), 0.0) < 0.003 * V);
    }
}
