// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The electrical angle of simulated motors, between the steps too.
//!
//! The pulses of a burst step output come in whole motion ticks, so an
//! angle taken from them jumps, by times that beat with the tick: an error
//! that is a function of the angle would get lines the motor does not have.
//! The angle here is the counted one plus the part of a step the device's
//! evaluator is away from it: exact, continuous, and equal to the counter
//! at rest. It is a measurement for a model of the motor
//! (`kiseki_machine::sim::rotor`); nothing in the device depends on it.

use crate::{SimClock, SimConfig, SimOutputs, SimTmcBus};
use kiseki_fw_core::MotorMotion;
use kiseki_motion_eval::{ONE, State, whole_steps};
use kiseki_proto::{DriverKind, Tick};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// A motor's electrical angle, in the unit and the direction of its
/// driver's `MSCNT`: 1024 to a cycle of four full steps, up with DIR low.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotorAngle {
    /// The angle, 1/1024 of a cycle; whole cycles mean nothing.
    pub counts: f64,
    /// Its speed, counts per second.
    pub rate: f64,
    /// How far the motor has turned since the start, counts: `counts`
    /// without its whole cycles and jumps (a reset of the driver).
    pub travel: f64,
    /// When, s since the start.
    pub at: f64,
    /// Steps of positive direction count up (DIR is low for them).
    pub up: bool,
    /// Steps a timed output has put on the pins by now that
    /// [`SimOutputs::steps`] gets at the next motion tick.
    pub unseen: i64,
}

/// What the evaluator was at, from `at` on.
#[derive(Debug, Clone, Copy)]
struct Point {
    at: Tick,
    state: State,
    moving: bool,
}

#[derive(Debug, Default)]
struct Track {
    points: VecDeque<Point>,
    /// Steps on the pins less the evaluator's whole steps, taken at rest.
    zero: i64,
}

/// Points kept per motor: the lead of a timed step output (3 motion ticks),
/// the two samples of a late tick, and the point before.
const POINTS: usize = 8;

/// The angles of a device's tracked motors
/// ([`crate::SimHandle::rotors`]).
#[derive(Debug, Clone)]
pub struct RotorView {
    clock: SimClock,
    outputs: Arc<Mutex<SimOutputs>>,
    tmc: Arc<Mutex<SimTmcBus>>,
    drivers: Vec<Option<DriverKind>>,
    dir_active_low: u8,
    mask: u8,
    /// Device ticks per motion tick.
    mt: u32,
    /// The steps of a sample are placed inside the window before the
    /// evaluator's position (a timed output), not all at its start.
    timed: bool,
    tracks: Arc<Mutex<Vec<Track>>>,
}

fn diff(a: Tick, b: Tick) -> i32 {
    a.wrapping_sub(b) as i32
}

impl RotorView {
    pub(crate) fn new(
        cfg: &SimConfig,
        clock: &SimClock,
        outputs: &Arc<Mutex<SimOutputs>>,
        tmc: &Arc<Mutex<SimTmcBus>>,
    ) -> Option<Self> {
        let n = cfg.resources.motors.len();
        (cfg.track_rotors != 0).then(|| Self {
            clock: clock.clone(),
            outputs: outputs.clone(),
            tmc: tmc.clone(),
            drivers: cfg
                .resources
                .motors
                .iter()
                .map(|m| m.map(|d| d.kind))
                .collect(),
            dir_active_low: cfg.resources.dir_active_low,
            mask: cfg.track_rotors,
            mt: cfg.motion_tick_ticks.max(1),
            timed: cfg.step_output != crate::SimStepOutput::Burst,
            tracks: Arc::new(Mutex::new((0..n).map(|_| Track::default()).collect())),
        })
    }

    /// A new device core: its evaluators start again.
    pub(crate) fn reset(&self) {
        if let Ok(mut t) = self.tracks.lock() {
            t.iter_mut().for_each(|t| t.points.clear());
        }
    }

    /// The motion tick at `now` has run.
    pub(crate) fn record(&self, now: Tick, motion: impl Fn(u8) -> Option<MotorMotion>) {
        let Ok(mut tracks) = self.tracks.lock() else {
            return;
        };
        for (i, t) in tracks.iter_mut().enumerate().take(8) {
            if self.mask & (1 << i) == 0 {
                continue;
            }
            let Some(m) = motion(i as u8) else { continue };
            // When the motor is where the evaluator is now. A timed output
            // places the steps inside their window. A burst puts them out
            // at the first motion tick from the window's start on, all at
            // once: on average half a tick later.
            let sampled = if self.timed {
                m.next_sample
            } else {
                let ahead = i64::from(diff(m.next_sample, now));
                let window = self.clock.since_start() as i64 + ahead;
                let wait = (-window).rem_euclid(i64::from(self.mt)) as u32;
                m.next_sample.wrapping_add(wait).wrapping_sub(self.mt / 2)
            };
            let last = t.points.back().copied();
            let point = |at| Point {
                at,
                state: m.state,
                moving: m.moving,
            };
            match last {
                _ if m.moving => {
                    if last.is_none_or(|l| !l.moving || l.at != sampled) {
                        t.points.push_back(point(sampled));
                    }
                }
                // The stream has just ended: the last sample's position.
                Some(l) if l.moving => t.points.push_back(point(sampled)),
                Some(l) if diff(l.at, now) > 0 => {}
                // At rest. Everything played: the counts meet.
                _ => {
                    let settled = last.is_none_or(|l| {
                        t.points.len() == 1 || diff(now, l.at) as u32 > 2 * self.mt
                    });
                    if settled {
                        t.points.clear();
                        t.points.push_back(point(now));
                        if let Ok(o) = self.outputs.lock() {
                            let on_pins = o.steps.get(i).copied().unwrap_or(0);
                            t.zero = on_pins - whole_steps(m.state.position);
                        }
                    }
                }
            }
            while t.points.len() > POINTS {
                t.points.pop_front();
            }
        }
    }

    /// The angle of `motor` now. `None`: not tracked.
    ///
    /// With registers the angle is the driver's own `MSCNT` (0 after a
    /// reset of the driver, stepping by its `CHOPCONF.mres`). A driver
    /// without them is set to `microsteps` per full step and stood at
    /// `start` when the device started.
    pub fn angle(&self, motor: usize, microsteps: u16, start: u16) -> Option<RotorAngle> {
        if motor >= 8 || self.mask & (1 << motor) == 0 {
            return None;
        }
        let (now, frac) = self.clock.exact();
        let mt = f64::from(self.mt);
        let (p, zero) = {
            let tracks = self.tracks.lock().ok()?;
            let t = tracks.get(motor)?;
            let known = t.points.iter().rev().find(|p| diff(now, p.at) >= 0);
            (*known.or(t.points.front())?, t.zero)
        };
        let on_pins = self.outputs.lock().ok()?.steps.get(motor).copied()?;
        // Steps from the counted position, whose place is mid-step.
        let one = ONE as f64;
        let whole = whole_steps(p.state.position);
        let part = p
            .state
            .position
            .wrapping_sub(i128::from(whole) * i128::from(ONE)) as f64
            / one;
        let mut from_count = (whole + zero - on_pins) as f64 + part - 0.5;
        let mut speed = 0.0;
        if p.moving {
            // Newton's form through the samples to come; a sample that is
            // late is not extrapolated far.
            let k = ((f64::from(diff(now, p.at)) + frac) / mt).clamp(0.0, 2.0);
            let (d1, d2, d3) = (
                p.state.d1 as f64 / one,
                p.state.d2 as f64 / one,
                p.state.d3 as f64 / one,
            );
            from_count += k * (d1 + (k - 1.0) / 2.0 * (d2 + (k - 2.0) / 3.0 * d3));
            speed = d1 + (2.0 * k - 1.0) / 2.0 * d2 + (3.0 * k * k - 6.0 * k + 2.0) / 6.0 * d3;
        }
        let up = self.dir_active_low & (1 << motor) != 0;
        let sign = if up { 1.0 } else { -1.0 };
        let (counted, width) = match self.drivers.get(motor).copied().flatten() {
            Some(kind) => {
                let b = self.tmc.lock().ok()?;
                b.counter(motor, kind)?
            }
            None => {
                let width = 256.0 / f64::from(microsteps.max(1));
                (f64::from(start) + sign * width * on_pins as f64, width)
            }
        };
        Some(RotorAngle {
            counts: counted + sign * width * from_count,
            rate: sign * width * speed / mt * self.clock.true_rate(),
            travel: sign * width * (on_pins as f64 + from_count),
            at: self.clock.secs(),
            up,
            unseen: if self.timed {
                (from_count + 0.5).floor() as i64
            } else {
                0
            },
        })
    }
}
