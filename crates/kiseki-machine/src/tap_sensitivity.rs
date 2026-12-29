// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measuring the tap's `sensitivity` (`docs/eddy-probe.md` "Measuring the
//! sensitivity"): recorded descents without a contact trigger, some to the
//! bed and some that end above it, replayed through the device's filter
//! ([`kiseki_host::sensitivity`]).
//!
//! No descent relies on the trigger. Each has a planned end. The first ones
//! find the bed from above in steps of [`STEP`] and end at the first sign of
//! it, so a probe that reads the bed too low does not press the nozzle deeper
//! unless neither move shows the touch; the lowest any of them ends is
//! `max-press` below the contact, or below where the coil reads the bed.

use crate::machine::{Inner, lock};
use crate::scan::RowScan;
use crate::tap::{AGREE, NEVER, cut_short, err, fit_text, reach_deeper, spread};
use crate::{Machine, MachineError};
use kiseki_config::eddy_tap::TapConfig;
use kiseki_host::lift_fit::{LiftContact, LiftFitError, LiftLimits, descent_contact, fit_lift};
use kiseki_host::sensitivity::{DescentReading, RecordedDescent, Sensitivity, measure};
use kiseki_host::trigger::Outcome;
use std::time::Duration;

const OP: &str = "measuring the tap's sensitivity";

/// The first descent ends this far above where the coil reads the bed, mm:
/// more than a probe drifts.
const SEARCH_ABOVE: f64 = 1.0;
/// How much lower each descent of the search ends, mm. The first one that
/// presses hard enough to show the bed is pressed little more than this.
const STEP: f64 = 0.1;
/// Touches measured, after the search.
const TOUCHES: usize = 5;
/// Descents that end [`CLEAR`] above the contact, after them.
const FREE: usize = 3;
/// A descent that ended at least this far above the contact stayed above
/// the bed, mm. Play in the Z drive is less.
const CLEAR: f64 = 0.1;

/// The result of [`Machine::measure_tap_sensitivity`].
#[derive(Debug, Clone, PartialEq)]
pub struct TapSensitivity {
    /// The values that fit, and the one to use.
    pub found: Sensitivity,
    /// The setting in force while measuring, Hz.
    pub in_force: f64,
    /// Descents used that touched the bed.
    pub touches: usize,
    /// Descents used that stayed above it.
    pub free: usize,
    /// How far below the contact the deepest descent went, mm.
    pub pressed: f64,
    /// Where the nozzle touched, mm.
    pub at: (f64, f64),
}

/// A descent of the run is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensitivityEvent {
    /// Descents done.
    pub index: usize,
    /// Descents in all, at the most.
    pub total: usize,
}

/// One descent and the lift after it.
struct Recorded {
    /// Its `contact` is that of the lift, `None` unless both moves show one.
    descent: RecordedDescent,
    /// Z where the descent ended.
    end: f64,
    /// What the two moves say together.
    shows: Shows,
}

/// What a descent and the lift after it say of the bed.
#[derive(Debug, Clone, PartialEq)]
enum Shows {
    /// Both met it at the same place: Z by the lift.
    Contact(f64),
    /// Neither met it.
    Nothing,
    /// Something of a contact, in words. A touch too short for one of the
    /// fits looks like this too, and the next deeper one settles it.
    Unclear(String),
    /// Both met it, at different places.
    Apart(String),
}

impl Shows {
    fn of(down: Result<LiftContact, LiftFitError>, up: Result<LiftContact, LiftFitError>) -> Self {
        // Above the bed the signal changes faster the lower Z is, so the
        // ratio is above 1. Below 1 the coil still follows Z, but less.
        let soft = |r: &Result<LiftContact, LiftFitError>| match r {
            Err(LiftFitError::SlopesAlike { ratio, .. }) => *ratio < 1.0,
            _ => false,
        };
        match (down, up) {
            (Ok(d), Ok(u)) if (u.z - d.z).abs() <= AGREE => Self::Contact(u.z),
            (Ok(d), Ok(u)) => Self::Apart(format!(
                "the descent met the bed at Z{:.3} and the lift left it at Z{:.3}, more than {AGREE} mm apart: play in the Z drive, or a disturbed signal",
                d.z, u.z
            )),
            (d, u) if soft(&d) || soft(&u) => Self::Unclear(
                "the coil comes closer nearly as fast in contact as above it, so a touch cannot be told: a loose bed, or one that gives way"
                    .into(),
            ),
            (Err(d), Ok(u)) => Self::Unclear(format!(
                "the lift shows a contact at Z{:.3} and the descent none ({}): play in the Z drive, or a disturbed signal",
                u.z,
                fit_text(d)
            )),
            (Ok(d), Err(u)) => Self::Unclear(format!(
                "the descent shows a contact at Z{:.3} and the lift none ({}): a disturbed signal",
                d.z,
                fit_text(u)
            )),
            _ => Self::Nothing,
        }
    }
}

impl Machine {
    /// Measure which `sensitivity` of the tap fits this printer's coil, at
    /// the Z homing spot (within `random-distance`) and the tap's `speed`.
    /// Changes no setting and no reference; [`Machine::save_tap_sensitivity`]
    /// saves a value. The nozzle ends `start-height` above the bed.
    ///
    /// X, Y and Z homed, and everything a tap needs. After a
    /// [`MachineError::Probe`] the nozzle has gone back up.
    pub fn measure_tap_sensitivity(
        &self,
        progress: &mut dyn FnMut(SensitivityEvent),
    ) -> Result<TapSensitivity, MachineError> {
        let _busy = self.hold_busy();
        self.refuse_if_moving(OP)?;
        let mut g = lock(&self.inner);
        self.refuse_if_moving(OP)?;
        g.require_ready(OP)?;
        g.eddy_probe_refuse_xy(OP, true)?;
        if g.homed != [true; 3] {
            return Err(MachineError::Refused(format!(
                "{OP}: home X, Y and Z first; nothing moved"
            )));
        }
        g.begin_op()?;
        let at = g.tap_spot()?;
        let t = g.tap_start(OP, &[at])?;
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        g.eddy_hold()?;
        let r = g.sensitivity_run(&t, at, progress);
        g.eddy_release();
        r.map_err(|e| {
            if matches!(e, MachineError::Faulted(_)) {
                return g.unhome_left_down(e);
            }
            let up = t.start_height.max(g.cfg.probing.height.z());
            let up = g.clear_of_tap(up);
            let tail = g.probe_safe_lift(up);
            let why = match e {
                MachineError::Probe(m) => m,
                e => e.to_string(),
            };
            g.unhome_left_down(err(format!("{OP}: {why}{tail}")))
        })
    }
}

impl Machine {
    /// Test setting (`sim` feature): how long the host calculates for each
    /// value of [`Machine::measure_tap_sensitivity`]. Virtual time stands
    /// still during a calculation; this lets it pass, as on a slow host.
    #[cfg(feature = "sim")]
    pub fn sim_value_cost(&self, cost: Duration) {
        lock(&self.inner).sim_value_cost = cost;
    }
}

impl Inner {
    fn sensitivity_run(
        &mut self,
        t: &TapConfig,
        at: (f64, f64),
        progress: &mut dyn FnMut(SensitivityEvent),
    ) -> Result<TapSensitivity, MachineError> {
        let depth = self.default_probe_depth();
        let bp = self.bed_probe(Some((depth, &format!("{depth} mm (the probe-at depth)"))))?;
        let off = bp.offset();
        let seen = self.measure_bed(&bp, OP, (at.0 - off.0, at.1 - off.1), depth)?;
        let expected = self.tap_go(&bp, OP, t, at, depth, None, seen.z)?;

        let steps = ((SEARCH_ABOVE + t.max_press) / STEP).ceil() as usize;
        let total = steps + 1 + TOUCHES + FREE;
        let mut done: Vec<Recorded> = Vec::with_capacity(total);
        let mut index = 0;
        let mut run = |g: &mut Self, about: f64, end: f64, done: &mut Vec<Recorded>| {
            let r = g.record_descent(t, about + t.start_height, end)?;
            let shows = r.shows.clone();
            done.push(r);
            index += 1;
            progress(SensitivityEvent { index, total });
            Ok::<_, MachineError>(shows)
        };
        // From above, until a descent and its lift both show the bed. Two
        // unclear ones running end it: a third would press deeper on a guess.
        let mut found = None;
        let mut unclear = false;
        for i in 0..=steps {
            let end = expected.z + (SEARCH_ABOVE - STEP * i as f64).max(-t.max_press);
            match run(self, expected.z, end, &mut done)? {
                Shows::Contact(z) => {
                    found = Some(z);
                    break;
                }
                Shows::Nothing => unclear = false,
                Shows::Unclear(_) if !unclear => unclear = true,
                Shows::Unclear(why) | Shows::Apart(why) => {
                    return Err(err(format!(
                        "looking for the bed, down to Z{end:.3}: {why}"
                    )));
                }
            }
        }
        let Some(mut contact) = found else {
            return Err(err(format!(
                "no contact down to {} mm below where the coil reads the bed. {}",
                t.max_press,
                reach_deeper(t)
            )));
        };
        if done.len() == 1 {
            return Err(err(format!(
                "the bed is more than {SEARCH_ABOVE} mm above where the coil reads it: calibrate the probe"
            )));
        }
        expected.check(contact)?;
        // The search is over; its touch was a shallow one.
        done.pop();
        let mut contacts = Vec::with_capacity(TOUCHES);
        for i in 0..TOUCHES {
            let why = match run(self, contact, contact - t.max_press, &mut done)? {
                Shows::Contact(z) => {
                    contact = z;
                    None
                }
                Shows::Nothing => {
                    Some("no contact: play in the Z drive, or a disturbed signal".to_string())
                }
                Shows::Unclear(why) | Shows::Apart(why) => Some(why),
            };
            if let Some(why) = why {
                return Err(err(format!(
                    "touch {} of {TOUCHES}, {} mm below the contact: {why}",
                    i + 1,
                    t.max_press
                )));
            }
            contacts.push(contact);
            contacts.sort_by(f64::total_cmp);
            // After each: the next one ends `max-press` below this one.
            if spread(&contacts) > t.tolerance {
                return Err(err(format!(
                    "the contacts of {} touches lie {:.4} mm apart, more than `tolerance` {} mm (dirt on the nozzle or bed, a loose bed or Z drive)",
                    contacts.len(),
                    spread(&contacts),
                    t.tolerance
                )));
            }
        }
        // By the lowest and highest contact, whichever is the stricter.
        let (low, high) = (contacts[0], contacts[TOUCHES - 1]);
        for _ in 0..FREE {
            let shows = run(self, high, high + CLEAR, &mut done)?;
            if matches!(shows, Shows::Contact(_) | Shows::Apart(_)) {
                return Err(err(format!(
                    "a descent that ended {CLEAR} mm above the bed shows a contact: a disturbed signal"
                )));
            }
        }
        self.probe_abort_point(OP)?;
        let pressed = done.iter().map(|r| low - r.end).fold(0.0, f64::max);
        // Descents of the search that ended closer to the bed prove nothing.
        done.retain(|r| r.descent.contact.is_some() || r.end >= high + CLEAR - 1e-3);
        let all: Vec<RecordedDescent> = done.into_iter().map(|r| r.descent).collect();
        let cfg = &self
            .eddy_probe
            .as_ref()
            .ok_or_else(|| err("the config has no eddy probe"))?
            .cfg;
        let (rate, hz) = (1.0 / cfg.conversion_s(), hz_per_count(cfg));
        // Seconds on a slow host, and a heater that is on hears from the host
        // only through the service passes: one for every value.
        let mut ended = None;
        let found = measure(&all, rate, hz, &mut || {
            #[cfg(feature = "sim")]
            self.clock().sleep(self.sim_value_cost);
            self.wait_serviced(Duration::ZERO)
                .and_then(|()| self.probe_abort_point(OP))
                .map_err(|e| {
                    let why = e.to_string();
                    ended = Some(e);
                    why
                })
        });
        let found = found.map_err(|why| ended.unwrap_or_else(|| err(why)))?;
        Ok(TapSensitivity {
            found,
            in_force: t.sensitivity,
            touches: TOUCHES,
            free: all.len() - TOUCHES,
            pressed,
            at,
        })
    }

    /// A descent from Z `start` to `end` that nothing stops but its end, and
    /// the lift back to `start`, both recorded.
    fn record_descent(
        &mut self,
        t: &TapConfig,
        start: f64,
        end: f64,
    ) -> Result<Recorded, MachineError> {
        self.probe_abort_point(OP)?;
        self.tap_cool(t)?;
        let (cfg, from) = self.tap_look(OP, t, start)?;
        let here = self.toolhead()?;
        let down = self
            .plan_guarded([here[0], here[1], end], t.speed, None)?
            .ok_or_else(|| err("the descent has no travel"))?;
        let mut scan = RowScan::new(cfg.device);
        self.tap_left_down = Some(start);
        let mut touch = || {
            let rep = self.tap_move(OP, "descent", &down, cfg.device, NEVER, &mut scan)?;
            if !matches!(rep.outcome, Outcome::NotTriggered) {
                return Err(err("the eddy probe disturbed the descent"));
            }
            let descent = self.tap_readings(&down, &rep, &mut scan)?;
            let end = self.toolhead()?[2];
            let lift = self.tap_lift(OP, t, cfg.device)?;
            self.probe_move_z(start)?;
            self.tap_left_down = None;
            Ok((descent, end, lift))
        };
        let (descent, end, lift) = touch().map_err(cut_short)?;
        self.probe_abort_point(OP)?;

        let shows = Shows::of(
            descent_contact(&descent),
            fit_lift(&lift, &LiftLimits::default()),
        );
        let contact = match shows {
            Shows::Contact(z) => Some(z),
            _ => None,
        };
        // As for a tap: a trigger while Z slows down is no contact.
        let slows = end + 0.5 * down.prof.peak * down.prof.ta;
        Ok(Recorded {
            descent: RecordedDescent {
                from,
                readings: descent
                    .iter()
                    .map(|&(z, f)| DescentReading {
                        z,
                        raw: cfg.data_of_freq(f),
                        steady: z > slows,
                    })
                    .collect(),
                contact,
                stop: t.speed * cfg.stop_latency_s(),
            },
            end,
            shows,
        })
    }
}

/// What one raw count is worth, Hz.
pub(crate) fn hz_per_count(cfg: &kiseki_config::eddy_probe::EddyProbeConfig) -> f64 {
    cfg.freq_of_data(1 << 27) / f64::from(1u32 << 27)
}
