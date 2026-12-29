// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The tap (`docs/eddy-probe.md` "Tap"): the nozzle touches the bed and the
//! eddy probe sees it, because the coil then comes no closer although the Z
//! motors turn.
//!
//! [`Inner::tap_ready`] refuses what can be refused before anything moves,
//! [`Inner::tap_point`] measures one bed point with as many taps as it takes
//! for enough of them to agree, and [`Machine::home_tap`] makes such a point
//! Z's reference. The procedures (`PROBE`, bed mesh, Z tilt, gantry level)
//! check every point of theirs with [`Inner::tap_start`] and measure one with
//! [`Inner::tap_bed`] or [`Inner::tap_seen`].
//!
//! One tap ([`Inner::tap_once`]) is a descent that the device's contact
//! trigger stops and a slow lift, both with every reading recorded. The
//! height comes from the lift. The descent has to show the contact too:
//! after a trigger in free air, play in the Z drive makes the lift look
//! exactly like one off the bed.

use crate::eddy_probe::device_fault;
use crate::guard::Planned;
use crate::homing::TrigErr;
use crate::machine::{Inner, lock};
use crate::probe::{BedProbe, PointProbe, ProbeKind, mm};
use crate::references::{MotorChange, Which};
use crate::scan::RowScan;
use crate::{HomingReport, Machine, MachineError, State};
use kiseki_config::eddy_probe::{EddyProbeConfig, MapHeight};
use kiseki_config::eddy_tap::{MAX_PRESS_LIMIT, TapConfig};
use kiseki_config::{Axis, HeaterKind};
use kiseki_host::HostError;
use kiseki_host::contact::contact_trigger;
use kiseki_host::lift_fit::{LiftFitError, LiftLimits, descent_contact, fit_lift};
use kiseki_host::trigger::{Outcome, TriggeredReport};
use kiseki_proto::{GroupError, TriggerCondition};
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The part of the lift at `lift-speed`, mm: what the fit looks at.
const SLOW_LIFT: f64 = 1.0;
/// How far apart the contacts of the descent and the lift may lie, mm: the
/// play of the Z drive, and what the readings lag.
pub(crate) const AGREE: f64 = 0.06;
/// How far the coil's height at the start may be from the start height, mm:
/// the slope of the bed between coil and nozzle.
const START_AGREE: f64 = 1.0;
/// How far Z moves to show that the coil's reading follows it, mm. What the
/// reading says of the bed may change by half of this meanwhile: drift, and
/// play in the Z drive.
const FOLLOW: f64 = 0.5;
/// How far above where the coil reads the bed a contact may lie, mm: as far
/// as a drift that the correction would put right.
const DRIFT_ABOVE: f64 = crate::eddy_correction::MAX_OFFSET;
/// The same with the correction in force and a bed read within
/// [`CORRECTED_SPAN`] of `scan-height`, mm. The correction leaves up to 0.09
/// there; a soft contact and play in the Z drive add about as much.
const CORRECTED_ABOVE: f64 = 0.2;
/// How far from `scan-height` the correction is that good, mm.
const CORRECTED_SPAN: f64 = 1.0;
/// What the error of a tap that was cut short ends with.
pub(crate) const CUT: &str = "; the nozzle may be on the bed: home all axes, which lifts it first (with a Z `hop` of 0, or to home X or Y alone, raise Z first)";
/// How long the polls are watched before a tap.
const WATCH_POLLS: Duration = Duration::from_millis(300);
/// A reading at the start height.
const START_READ: Duration = Duration::from_millis(100);

/// Never true: the move runs to its end, and a sensor error stops it.
pub(crate) const NEVER: TriggerCondition = TriggerCondition::EddyProbe {
    eddy_probe: 0,
    above: true,
    threshold: 0x0FFF_FFFF,
    count: 1,
};

/// A bed point measured by tapping ([`Inner::tap_point`]).
#[derive(Debug, Clone, PartialEq)]
pub struct TapPoint {
    /// Where the nozzle touched, mm.
    pub at: (f64, f64),
    /// Z of the contact (the mean of the taps used, with `adjust`), mm, in
    /// the Z reference in force while tapping.
    pub z: f64,
    /// The contacts used, mm (without `adjust`).
    pub used: Vec<f64>,
    /// The setting `adjust`, in `z`, mm.
    pub adjust: f64,
    /// Largest difference between them, mm.
    pub spread: f64,
    /// Every tap of the run, in order.
    pub taps: Vec<Tap>,
}

/// One tap ([`Inner::tap_once`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tap {
    /// Z at which the nozzle left the bed on the lift, mm.
    pub z: f64,
    /// How far below that Z stopped, mm.
    pub pressed: f64,
    /// How far the contact seen on the descent lies below `z`, mm.
    pub descent: f64,
}

/// Where a tap is to find the bed, by a reading of the coil over that place
/// ([`Inner::tap_go`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Expected {
    /// Z of the contact, mm.
    pub(crate) z: f64,
    /// How far above it a contact is believed, mm.
    pub(crate) above: f64,
}

impl Expected {
    /// Refuse a contact at Z `z` that lies too far above the expected one: a
    /// signal that stands still over a band of heights looks like the bed on
    /// the way down and on the way up.
    pub(crate) fn check(&self, z: f64) -> Result<(), MachineError> {
        // Written so that a NaN refuses.
        if z - self.z <= self.above {
            return Ok(());
        }
        Err(err(format!(
            "a contact at Z{z:.3}, {:.3} mm above where the coil reads the bed (at most {} mm): either the coil's signal is disturbed there, then set `arm-height` lower than that, or the coil has drifted, then home by tap again or calibrate the probe",
            z - self.z,
            self.above
        )))
    }
}

/// A fault between the start of a tap's descent and the end of its lift.
pub(crate) fn cut_short(e: MachineError) -> MachineError {
    match e {
        MachineError::Faulted(m) => MachineError::Faulted(m + CUT),
        e => e,
    }
}

pub(crate) fn err(msg: impl Into<String>) -> MachineError {
    MachineError::Probe(msg.into())
}

/// A seed from the system.
pub(crate) fn system_seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// The next number of the generator, 0 to 1 (SplitMix64).
fn random(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// A point of the disc of radius `r` about `centre`, each as likely.
pub(crate) fn random_point(state: &mut u64, centre: (f64, f64), r: f64) -> (f64, f64) {
    let (d, a) = (
        r * random(state).sqrt(),
        std::f64::consts::TAU * random(state),
    );
    (centre.0 + d * a.cos(), centre.1 + d * a.sin())
}

/// The `n` of `z` that lie closest together, sorted.
fn closest(z: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut v = z.to_vec();
    v.sort_by(f64::total_cmp);
    v.windows(n.max(1))
        .min_by(|a, b| spread(a).total_cmp(&spread(b)))
        .map(<[f64]>::to_vec)
}

/// Of sorted values.
pub(crate) fn spread(v: &[f64]) -> f64 {
    v.last().copied().unwrap_or(0.0) - v.first().copied().unwrap_or(0.0)
}

/// Why a fit gave no contact, in words.
pub(crate) fn fit_text(e: LiftFitError) -> String {
    match e {
        LiftFitError::BadInput => "a reading is not a number".into(),
        LiftFitError::TooFewReadings { got, min } => format!("{got} readings, {min} needed"),
        LiftFitError::TooManyReadings { got, max } => format!("{got} readings, at most {max}"),
        LiftFitError::ShortLift { travel, min } => {
            format!("readings over {travel:.3} mm, {min} mm needed")
        }
        LiftFitError::AtEdge { .. }
        | LiftFitError::NoKink
        | LiftFitError::TooFewInContact { .. }
        | LiftFitError::ShortContact { .. } => {
            "the signal shows no contact, or too little of one".into()
        }
        LiftFitError::TooFewFree { got, min } => {
            format!("{got} readings above the contact, {min} needed")
        }
        LiftFitError::Outlier { z, .. } => format!("a disturbed reading at Z{z:.3}"),
        LiftFitError::SlopesAlike { ratio, .. } => {
            format!("the signal changes nearly as fast in contact as above it (ratio {ratio:.2})")
        }
    }
}

/// What is known of the last descent of a tap, for the log when it fails.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DescentSeen {
    /// Z at which the contact was expected, mm.
    expected: f64,
    /// The lowest Z reached, mm.
    lowest: f64,
    /// Z when the trigger fired, mm, if it did; NaN if it is not known.
    trigger: Option<f64>,
}

impl std::fmt::Display for DescentSeen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "last descent: contact expected at Z{:.3}, lowest Z{:.3}, ",
            self.expected, self.lowest
        )?;
        match self.trigger {
            Some(z) if z.is_nan() => f.write_str("the trigger fired at an unknown Z"),
            Some(z) => write!(f, "the trigger fired at Z{z:.3}"),
            None => f.write_str("the trigger did not fire"),
        }
    }
}

/// How a descent ended.
enum Descent {
    /// The trigger, while Z moved at full speed.
    Contact,
    /// Nothing that proves a contact: why.
    None(String),
}

impl Machine {
    /// Home Z by tap (G-code `HOME_AXIS Z METHOD=tap`): with Z not homed by
    /// scan first, then a tapped bed point within `random-distance` of the
    /// homing spot becomes Z 0, and the coil's readings above it correct the
    /// probe (`crate::eddy_correction`). The nozzle ends `start-height` above
    /// the point.
    ///
    /// Refused with nothing moved: X or Y not homed, no `tap` block, the
    /// probe not calibrated, the hotend too hot, a conversion rate the
    /// trigger cannot work with. A failure after something moved is never
    /// [`MachineError::Refused`]. A tap that fails leaves the axes homed as
    /// they were, with Z's reference, the bed mesh and an earlier tap's
    /// correction; a fault, an abort, a guard stop that lost the homing, a
    /// lift that did not get back up and a failure of the scan before it
    /// unhome every axis as in [`Machine::home`]. `moved` as in [`Machine::home_moved`].
    pub fn home_tap(&self, moved: &mut bool) -> Result<Vec<HomingReport>, MachineError> {
        const OP: &str = "homing Z by tap";
        let _busy = self.hold_busy();
        *moved = false;
        let ready = |g: &mut Inner| -> Result<TapConfig, MachineError> {
            if !(g.homed[0] && g.homed[1]) {
                return Err(MachineError::Refused(format!("{OP}: home X and Y first")));
            }
            g.eddy_probe_refuse_xy("home", true)?;
            g.tap_ready()
                .and_then(|t| g.correction_heights(t.adjust).map(|_| t))
                .map_err(|e| match e {
                    MachineError::Probe(m) | MachineError::Refused(m) => {
                        MachineError::Refused(format!("{OP}: {m}"))
                    }
                    e => e,
                })
        };
        self.wait_idle()?;
        let mut g = lock(&self.inner);
        if g.homed[..2] == [true; 2] {
            g.require_ready("home")?;
        }
        g.begin_op()?;
        let mut t = ready(&mut g)?;
        g.tap_descent = None;
        let mut out = Vec::new();
        let z_was_homed = g.homed[2];
        if !z_was_homed {
            drop(g);
            out = self.home_moved(&[Axis::Z], moved)?;
            g = lock(&self.inner);
            g.require_ready("home")?;
            t = ready(&mut g).map_err(|e| g.home_tap_failed(OP, e, z_was_homed))?;
        }
        self.forget_tail();
        g.last_dir = None;
        g.seg_budget.reset();
        *moved = true;
        match g.home_tap_run(OP, &t) {
            Ok(r) => {
                out.push(r);
                Ok(out)
            }
            Err(e) => Err(g.home_tap_failed(OP, e, z_was_homed)),
        }
    }
}

impl Inner {
    /// The error of a homing by tap that failed after something had moved.
    /// Nothing has changed Z's reference yet, so the axes stay homed as they
    /// were before the command, unless the position was lost on the way or
    /// the nozzle did not come back up.
    /// `z_was_homed`: before the command, so without its scan.
    fn home_tap_failed(&mut self, op: &str, e: MachineError, z_was_homed: bool) -> MachineError {
        let down = self.take_left_down();
        let e = if down { with_cut(e, "") } else { e };
        self.log_failed_tap(op, &e);
        let e = match e {
            MachineError::Probe(msg) => MachineError::Homing { axis: Axis::Z, msg },
            e => e,
        };
        let kept = matches!(self.state, State::Ready)
            && self.homed == [true; 3]
            // X and Y must not move with the nozzle on the bed.
            && !down
            && !self.abort.load(Ordering::SeqCst);
        if kept && z_was_homed {
            return stays(e, "X, Y and Z stay homed, with Z 0 where it was");
        }
        self.mesh = None;
        if !matches!(self.state, State::Faulted(_)) {
            self.homed[2] = false;
            self.reference_changed(Which::Axis(Axis::Z), MotorChange::Unhomed);
        }
        if kept {
            return stays(e, "X and Y stay homed, Z is not homed");
        }
        self.homing_failed_after_move(Axis::Z, e, false)
    }

    /// Whether the nozzle may still be on the bed after a tap that failed.
    /// Asked once, where the command ends: something in between may have
    /// lifted it.
    pub(crate) fn take_left_down(&mut self) -> bool {
        self.tap_lifted();
        self.tap_left_down.take().is_some()
    }

    /// Forget a tap that is back up where it began. After a fault it is not
    /// known where Z stands.
    pub(crate) fn tap_lifted(&mut self) {
        if !matches!(self.state, State::Faulted(_))
            && self.tap_left_down.is_some_and(|up| !self.left_down(up))
        {
            self.tap_left_down = None;
        }
    }

    /// `z`, or where a tap that may still be down began, if that is higher:
    /// how far to lift.
    pub(crate) fn clear_of_tap(&self, z: f64) -> f64 {
        self.tap_left_down.map_or(z, |up| up.max(z))
    }

    /// The error of a command other than a homing that ended with `e`: with
    /// the nozzle left on the bed by a tap no axis stays homed, so that X and
    /// Y cannot drag it, and homing all axes lifts it first.
    pub(crate) fn unhome_left_down(&mut self, e: MachineError) -> MachineError {
        if !self.take_left_down() {
            return e;
        }
        if matches!(self.state, State::Faulted(_)) {
            // The fault has unhomed every axis, and says so.
            return with_cut(e, "");
        }
        self.homed = [false; 3];
        with_cut(e, "; no axis is homed any more")
    }

    /// What a levelling that failed without a correction says of Z.
    pub(crate) fn z_stays_homed(&self) -> &'static str {
        if self.tap_left_down.is_some() {
            ""
        } else {
            ", Z stays homed"
        }
    }

    /// What to do about a Z that a levelling left unhomed. With the nozzle on
    /// the bed the end of the message says to home all axes instead.
    pub(crate) fn home_z_advice(&self) -> &'static str {
        if self.tap_left_down.is_some() {
            ""
        } else {
            ": home Z (G28 Z) before printing"
        }
    }

    /// One line in the log for a tap that failed: why, and what is known of
    /// its descent. A fault has its own.
    fn log_failed_tap(&mut self, op: &str, e: &MachineError) {
        if matches!(e, MachineError::Faulted(_)) || matches!(self.state, State::Faulted(_)) {
            return;
        }
        let why = e.to_string();
        let why = why.strip_prefix(&format!("{op}: ")).unwrap_or(&why);
        let descent = self
            .tap_descent
            .map_or("no descent was made".into(), |d| d.to_string());
        let line = format!("{op} failed: {why}; {descent}");
        note!("{line}");
        self.late_warnings.push(line);
    }

    /// Everything a tap needs that can be checked with nothing moving; the
    /// settings. Watches the probe's polls for 0.3 s.
    pub(crate) fn tap_ready(&mut self) -> Result<TapConfig, MachineError> {
        let bp = self.bed_probe(None)?;
        let Some((cfg, t)) = self
            .eddy_probe
            .as_ref()
            .filter(|_| matches!(bp, BedProbe::Eddy { .. }))
            .and_then(|p| Some((p.cfg.clone(), p.cfg.tap?)))
        else {
            return Err(err(
                "METHOD=tap needs an `eddy-probe` with a `tap` block as the Z endstop",
            ));
        };
        if let Some((m, help)) = t.problem(self.cfg.axis(Axis::Z).max_accel, cfg.calibrate.height) {
            return Err(err(format!("{m}: {help}")));
        }
        self.tap_cool(&t)?;
        let rate = 1.0 / cfg.conversion_s();
        if contact_trigger(0, rate, 1, tap_drop(&cfg, &t)).is_none() {
            return Err(err(format!(
                "the contact trigger cannot work with {rate:.0} conversions a second (60 to 1000) and a `sensitivity` of {} Hz: set `sample-rate` to 250, or change `sensitivity`",
                t.sensitivity
            )));
        }
        // The polls as they are while the probe is held, so a wait for the
        // accelerometer on the same bus before that does not count.
        self.eddy_hold()?;
        let device = cfg.device;
        let polls = self
            .eddy_stats(device)
            .and_then(|_| self.wait_serviced(WATCH_POLLS))
            .and_then(|()| self.eddy_stats(device));
        self.eddy_release();
        let polls = polls?;
        if polls.polls == 0 {
            return Err(err(format!(
                "eddy probe `{}` gives no readings: check `eddy probe`",
                cfg.name
            )));
        }
        let conversion_us = cfg.conversion_s() * 1e6;
        if conversion_us <= f64::from(polls.interval_max_us) {
            return Err(err(format!(
                "eddy probe `{}` converts every {conversion_us:.0} us but is read up to {} us apart, so readings are lost and the contact could be missed: lower its `sample-rate` (250 suits a tap)",
                cfg.name, polls.interval_max_us
            )));
        }
        Ok(t)
    }

    fn eddy_stats(&mut self, device: usize) -> Result<kiseki_proto::EddyProbeStats, MachineError> {
        self.devs[device]
            .client
            .eddy_probe_stats(0)
            .map_err(|e| err(format!("the eddy probe's poll times: {e}")))
    }

    /// Refused with a hotend above `max-nozzle-temperature`, by its reading
    /// or its target, or of unknown temperature.
    pub(crate) fn tap_cool(&self, t: &TapConfig) -> Result<(), MachineError> {
        let most = t.max_nozzle_temperature;
        for (h, s) in self.cfg.heaters.iter().zip(&self.peripherals.status()) {
            if h.kind != HeaterKind::Hotend {
                continue;
            }
            let Some(now) = s.temp.filter(|v| v.is_finite()) else {
                return Err(err(format!("the temperature of `{}` is not known", s.name)));
            };
            // Written so that a NaN target refuses.
            if !(now <= most && s.target <= most) {
                return Err(err(format!(
                    "`{}` is at {now:.0} C with target {:.0} C, and a tap is allowed up to `max-nozzle-temperature` {most} C: a hot nozzle marks the bed",
                    s.name, s.target
                )));
            }
        }
        Ok(())
    }

    /// Everything a procedure that taps at the bed points `at` can be
    /// refused for with nothing moving ([`Inner::tap_ready`] and the reach of
    /// every point); its settings. X, Y and Z homed.
    pub(crate) fn tap_start(
        &mut self,
        op: &str,
        at: &[(f64, f64)],
    ) -> Result<TapConfig, MachineError> {
        let refused =
            |m: String| MachineError::Refused(format!("{op}: METHOD=tap: {m}; nothing moved"));
        let r = self
            .tap_ready()
            .and_then(|t| at.iter().try_for_each(|&p| self.tap_reach(p)).map(|()| t));
        r.map_err(|e| match e {
            MachineError::Probe(m) | MachineError::Refused(m) => refused(m),
            e => e,
        })
    }

    /// Can the nozzle go to bed point `at`, and the coil?
    fn tap_reach(&self, at: (f64, f64)) -> Result<(), MachineError> {
        let off = self.cfg.probe_xy_offset();
        let coil = (at.0 - off.0, at.1 - off.1);
        for (what, p) in [
            ("the nozzle there", at),
            ("the coil there and the nozzle", coil),
        ] {
            for (a, v) in [(Axis::X, p.0), (Axis::Y, p.1)] {
                let c = self.cfg.axis(a);
                // Written so that a NaN refuses.
                if !(v >= c.min - 1e-9 && v <= c.max + 1e-9) {
                    return Err(err(format!(
                        "the bed point X{} Y{} needs {what} at X{} Y{}, outside {a}{} to {}",
                        mm(at.0),
                        mm(at.1),
                        mm(p.0),
                        mm(p.1),
                        mm(c.min),
                        mm(c.max)
                    )));
                }
            }
        }
        // A workspace that is not the box of the axis limits.
        let z = self.cfg.probing.height.z();
        let (a, b) = ([coil.0, coil.1, z], [at.0, at.1, z]);
        self.motors_for(a, None)?;
        self.motors_for(b, None)?;
        self.check_line(a, b)
    }

    /// Measure bed point `at` by tapping, for a procedure (after
    /// [`Inner::tap_start`]): `bp`, `depth` and `speed` as for
    /// [`Inner::measure_bed_with`], which reads the bed there first. The
    /// result's `nozzle` and `probe` are both `at`: the nozzle measures.
    ///
    /// Ends as [`Inner::tap_seen`].
    pub(crate) fn tap_bed(
        &mut self,
        bp: &BedProbe,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        depth: f64,
        speed: Option<f64>,
    ) -> Result<PointProbe, MachineError> {
        let off = bp.offset();
        self.tap_named(bp, op, at, |g| {
            g.tap_cool(t)?;
            let coil = (at.0 - off.0, at.1 - off.1);
            let seen = g.measure_bed_with(bp, op, coil, depth, speed)?;
            g.tap_over(bp, op, t, at, depth, speed, seen.z)
        })
    }

    /// [`Inner::tap_bed`] where the coil stands over `at` and has just read
    /// the bed there at Z `seen`.
    ///
    /// The nozzle ends over `at`, `start-height` above the bed or at the
    /// travel height of `bp`, whichever is higher; after a
    /// [`MachineError::Probe`], which names the point, at least at that
    /// travel height. A fault leaves Z where it stopped.
    pub(crate) fn tap_seen(
        &mut self,
        bp: &BedProbe,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        depth: f64,
        seen: f64,
    ) -> Result<PointProbe, MachineError> {
        self.tap_named(bp, op, at, |g| g.tap_over(bp, op, t, at, depth, None, seen))
    }

    fn tap_named(
        &mut self,
        bp: &BedProbe,
        op: &str,
        at: (f64, f64),
        run: impl FnOnce(&mut Self) -> Result<TapPoint, MachineError>,
    ) -> Result<PointProbe, MachineError> {
        // One hold over the readings and every tap (K-553).
        self.eddy_hold()?;
        self.tap_descent = None;
        let r = run(self).and_then(|p| {
            // A bed that lies low leaves `start-height` above it below the
            // height the procedures travel at.
            if self.toolhead()?[2] < bp.travel_z() - self.z_half_microstep() {
                self.probe_move_z(bp.travel_z())?;
            }
            self.probe_abort_point(op).map(|()| p)
        });
        self.eddy_release();
        match r {
            Ok(p) => Ok(PointProbe {
                nozzle: at,
                probe: at,
                z: p.z,
                // As `z`, with `adjust`.
                samples: p.used.iter().map(|z| z + p.adjust).collect(),
                spread: p.spread,
                kind: ProbeKind::Tap,
            }),
            Err(e @ (MachineError::Faulted(_) | MachineError::NotHomed { .. })) => Err(e),
            Err(e) => {
                // Tried once more if the tap could not lift.
                let up = self.clear_of_tap(bp.travel_z());
                let tail = self.probe_safe_lift(up);
                self.tap_lifted();
                let why = match e {
                    MachineError::Probe(m) => m,
                    e => e.to_string(),
                };
                let e = err(format!(
                    "tapping at X{} Y{}: {why}{tail}",
                    mm(at.0),
                    mm(at.1)
                ));
                self.log_failed_tap(op, &e);
                Err(e)
            }
        }
    }

    /// Find the bed under the nozzle at bed point `at` by tapping
    /// (after [`Inner::tap_ready`]; X, Y and Z homed). Every height is one of
    /// the motors: a bed mesh in force changes none. The coil reads the bed
    /// there first, which says where to
    /// expect the contact. Taps until `samples` of them lie within
    /// `tolerance`, at most `max-samples`; the first one that fails ends the
    /// run. Changes no reference. The nozzle ends at `at`, `start-height`
    /// above the bed, also after a [`MachineError::Probe`]; a fault leaves
    /// Z where it stopped.
    pub(crate) fn tap_point(
        &mut self,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
    ) -> Result<TapPoint, MachineError> {
        // One hold over the readings and every tap (K-553).
        self.eddy_hold()?;
        let r = self.tap_point_held(op, t, at);
        self.eddy_release();
        r
    }

    fn tap_point_held(
        &mut self,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
    ) -> Result<TapPoint, MachineError> {
        let depth = self.default_probe_depth();
        let bp = self.bed_probe(Some((depth, &format!("{depth} mm (the probe-at depth)"))))?;
        let off = bp.offset();
        let seen = self.measure_bed(&bp, op, (at.0 - off.0, at.1 - off.1), depth)?;
        let expected = Expected {
            // A homing is there to find the drift since the last one, which
            // its correction does not know.
            above: DRIFT_ABOVE,
            ..self.tap_go(&bp, op, t, at, depth, None, seen.z)?
        };
        self.tap_repeat(op, t, at, expected)
    }

    /// Prove that the coil's reading follows Z, where it has just read the
    /// bed at Z `seen`: read again [`FOLLOW`] higher, or lower if that is
    /// beyond the calibration or the axis, and find the bed where it was. A
    /// frozen reading finds it moved along. Z goes back to where it was.
    ///
    /// `seen` is the first of the two readings, so it is a live one when
    /// this succeeds, and nothing that happens to the coil later moves the
    /// end of a descent planned from it.
    fn tap_follows(&mut self, op: &str, seen: f64) -> Result<(), MachineError> {
        let z = self.toolhead()?[2];
        let mut read = None;
        for to in [z + FOLLOW, z - FOLLOW] {
            if to > self.cfg.axis(Axis::Z).max {
                continue;
            }
            self.probe_move_z(to)?;
            self.probe_abort_point(op)?;
            let m = self.eddy_probe_measure(START_READ)?;
            let here = self.toolhead()?[2];
            // Out of range upwards is no reading to compare.
            let done = m.errors > 0 || m.height != Some(MapHeight::AboveRange);
            read = Some((m, here));
            if done {
                break;
            }
        }
        self.probe_move_z(z)?;
        self.probe_abort_point(op)?;
        let (m, here) = read.ok_or_else(|| err("Z has no room to move at the bed point"))?;
        if m.errors == 0
            && let Some(MapHeight::Height(h)) = m.height
            && (self.bed_under_coil(here, h) - seen).abs() <= FOLLOW / 2.0
        {
            return Ok(());
        }
        Err(err(format!(
            "the eddy probe's reading does not follow Z: {:.2} mm above the bed by its reading, Z moved by {:+.2} mm, and it reads {m}. The reading is frozen, or the coil has drifted far from its calibration. Nothing was touched: check the probe and its cable, then calibrate the probe",
            z - seen,
            here - z
        )))
    }

    /// The nozzle over `at`, where the coil has just read the bed at Z
    /// `seen`, once that reading is proven ([`Inner::tap_follows`]); the
    /// contact expected there. See [`Inner::tap_over`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tap_go(
        &mut self,
        bp: &BedProbe,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        depth: f64,
        speed: Option<f64>,
        seen: f64,
    ) -> Result<Expected, MachineError> {
        self.tap_follows(op, seen)?;
        let mut probing = self.cfg.probing.clone();
        if let Some(v) = speed {
            probing.speed = v;
        }
        let expected = self.contact_expected(seen);
        let here = self.toolhead()?[2];
        let near = (here - seen - probing.height.z()).abs() <= CORRECTED_SPAN;
        let z = here.max(expected + t.start_height);
        self.probe_travel(&bp.at_travel_z(z), op, &probing, at, depth, None)?;
        Ok(Expected {
            z: expected,
            above: if near && self.eddy_correction().is_some() {
                CORRECTED_ABOVE
            } else {
                DRIFT_ABOVE
            },
        })
    }

    /// From where the coil read the bed at `at` as Z `seen`: the nozzle
    /// over `at`, and the taps.
    ///
    /// The nozzle goes there no lower than it stands and at least
    /// `start-height` above the contact expected there, so the bed is clear at both ends
    /// of the way; the travel guard watches it too, at `depth`'s height.
    #[allow(clippy::too_many_arguments)]
    fn tap_over(
        &mut self,
        bp: &BedProbe,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        depth: f64,
        speed: Option<f64>,
        seen: f64,
    ) -> Result<TapPoint, MachineError> {
        let expected = self.tap_go(bp, op, t, at, depth, speed, seen)?;
        self.tap_repeat(op, t, at, expected)
    }

    /// The taps where the nozzle stands, over `at`.
    fn tap_repeat(
        &mut self,
        op: &str,
        t: &TapConfig,
        at: (f64, f64),
        expected: Expected,
    ) -> Result<TapPoint, MachineError> {
        let mut next = expected.z;
        let mut taps: Vec<Tap> = Vec::new();
        loop {
            let tap = self.tap_once(op, t, next)?;
            // Against the coil, not the tap before: they may all be wrong.
            expected.check(tap.z)?;
            next = tap.z;
            taps.push(tap);
            let all: Vec<f64> = taps.iter().map(|t| t.z).collect();
            let best = closest(&all, t.samples);
            if let Some(used) = &best
                && spread(used) <= t.tolerance
            {
                return Ok(TapPoint {
                    at,
                    z: used.iter().sum::<f64>() / used.len() as f64 + t.adjust,
                    spread: spread(used),
                    used: used.clone(),
                    adjust: t.adjust,
                    taps,
                });
            }
            if taps.len() >= t.max_samples {
                let list: Vec<String> = all.iter().map(|z| format!("{z:.4}")).collect();
                return Err(err(format!(
                    "no {} of {} taps agree within `tolerance` {} mm: Z {} (dirt on the nozzle or bed, a loose bed or Z drive)",
                    t.samples,
                    taps.len(),
                    t.tolerance,
                    list.join(" ")
                )));
            }
        }
    }

    /// One tap where the nozzle stands in X and Y, with the contact
    /// expected at Z `expected`: from `start-height` above it, at most
    /// `max-press` below it, back to the start. A [`MachineError::Probe`]
    /// has gone back too; if it could not, `Inner::tap_left_down` says so.
    pub(crate) fn tap_once(
        &mut self,
        op: &str,
        t: &TapConfig,
        expected: f64,
    ) -> Result<Tap, MachineError> {
        self.probe_abort_point(op)?;
        self.tap_cool(t)?;
        self.eddy_hold()?;
        let start = expected + t.start_height;
        let r = self.tap_held(op, t, expected, start);
        self.eddy_release();
        r.map_err(|e| {
            if matches!(e, MachineError::Faulted(_)) {
                return e;
            }
            // An abort or fault meanwhile moves nothing.
            let tail = if self.abort.load(Ordering::SeqCst) {
                String::new()
            } else {
                self.probe_safe_lift(start)
            };
            self.tap_lifted();
            let why = match e {
                MachineError::Probe(m) => m,
                e => e.to_string(),
            };
            err(format!("tap: {why}{tail}"))
        })
        .and_then(|tap| self.probe_abort_point(op).map(|()| tap))
    }

    /// The way back up to Z `start` did not get there.
    pub(crate) fn left_down(&self, start: f64) -> bool {
        !self
            .toolhead()
            .is_ok_and(|p| p[2] >= start - self.z_half_microstep())
    }

    /// To the start of a tap at Z `start`; the probe's settings and the raw
    /// reading from which the trigger looks.
    pub(crate) fn tap_look(
        &mut self,
        op: &str,
        t: &TapConfig,
        start: f64,
    ) -> Result<(EddyProbeConfig, u32), MachineError> {
        self.probe_move_z(start)?;
        self.probe_abort_point(op)?;
        // From where the trigger looks, by what the coil reads here: the bed
        // under it may lie higher or lower than under the nozzle.
        let m = self.eddy_probe_measure(START_READ)?;
        let h = match m.height {
            Some(MapHeight::Height(h))
                if m.errors == 0 && (h - t.start_height).abs() <= START_AGREE =>
            {
                h
            }
            _ => {
                let (here, off) = (self.toolhead()?, self.cfg.probe_xy_offset());
                return Err(err(format!(
                    "{:.2} mm above the expected contact the eddy probe reads {m}: check the probe and its calibration, that the bed is under the coil at X{} Y{} too, and that the bed is not much out of level",
                    t.start_height,
                    mm(here[0] + off.0),
                    mm(here[1] + off.1)
                )));
            }
        };
        let from = h - (t.start_height - t.arm());
        self.eddy_probe
            .as_ref()
            .ok_or_else(|| err("the config has no eddy probe"))
            .and_then(|p| {
                let look = p
                    .map
                    .as_ref()
                    .ok_or_else(|| err("the probe is not calibrated"))?
                    .freq_at(from);
                Ok((p.cfg.clone(), look))
            })
            .and_then(|(cfg, look)| {
                let raw = look.map(|f| cfg.data_of_freq(f)).ok_or_else(|| {
                    err(format!(
                        "no contact trigger from {from:.2} mm: it lies outside the calibration"
                    ))
                })?;
                Ok((cfg, raw))
            })
    }

    fn tap_held(
        &mut self,
        op: &str,
        t: &TapConfig,
        expected: f64,
        start: f64,
    ) -> Result<Tap, MachineError> {
        let (cfg, from) = self.tap_look(op, t, start)?;
        let cond = contact_trigger(0, 1.0 / cfg.conversion_s(), from, tap_drop(&cfg, t))
            .ok_or_else(|| err("no contact trigger with this `sensitivity`"))?;
        let here = self.toolhead()?;
        let down = self
            .plan_guarded([here[0], here[1], expected - t.max_press], t.speed, None)?
            .ok_or_else(|| err("the descent has no travel"))?;
        let mut scan = RowScan::new(cfg.device);
        scan.through_stop = true;
        self.tap_left_down = Some(start);
        let mut touch = || {
            let rep = self.tap_move(op, "descent", &down, cfg.device, cond, &mut scan)?;
            // Read before the lift moves the motors.
            let trigger = rep.trigger_tick.map(|tick| {
                let tick = self.devs[cfg.device]
                    .clock
                    .extend_near(tick, self.clock().now());
                self.mirrors(&down, &rep)
                    .and_then(|m| self.travel_at(&down, &rep, &m, cfg.device, tick))
                    .map_or(f64::NAN, |p| p[2])
            });
            self.tap_descent = Some(DescentSeen {
                expected,
                lowest: self.toolhead()?[2],
                trigger,
            });
            let ended = self.tap_ended(t, &down, &rep, cfg.device)?;
            let descent = match ended {
                Descent::Contact => self.tap_readings(&down, &rep, &mut scan),
                Descent::None(why) => Err(err(why)),
            }?;
            let stop = self.toolhead()?;
            let lift = self.tap_lift(op, t, cfg.device)?;
            self.probe_move_z(start)?;
            self.tap_left_down = None;
            Ok((descent, stop, lift))
        };
        let (descent, stop, lift) = touch().map_err(cut_short)?;

        let c = fit_lift(&lift, &LiftLimits::default())
            .map_err(|e| err(format!("the lift gives no contact: {}", fit_text(e))))?;
        let d = descent_contact(&descent).map_err(|e| {
            err(format!(
                "the trigger fired at Z{:.3}, but the descent shows no contact ({}): it fired above the bed. Set `arm-height` below a height where the coil's signal is disturbed, or raise `sensitivity`",
                stop[2],
                fit_text(e)
            ))
        })?;
        if (c.z - d.z).abs() > AGREE {
            return Err(err(format!(
                "the descent met the bed at Z{:.3} and the lift left it at Z{:.3}, more than {AGREE} mm apart: play in the Z drive, or a disturbed signal",
                d.z, c.z
            )));
        }
        note!(
            "tap: contact Z{:.4} (expected {expected:.4}), pressed {:.3} mm, seen {:.4} mm lower on the descent",
            c.z,
            c.z - stop[2],
            c.z - d.z
        );
        Ok(Tap {
            z: c.z,
            pressed: c.z - stop[2],
            descent: c.z - d.z,
        })
    }

    /// The slow part of the lift from where Z stands, with its readings.
    pub(crate) fn tap_lift(
        &mut self,
        op: &str,
        t: &TapConfig,
        sensor: usize,
    ) -> Result<Vec<(f64, f64)>, MachineError> {
        let stop = self.toolhead()?;
        let up = self
            .plan_guarded([stop[0], stop[1], stop[2] + SLOW_LIFT], t.lift_speed, None)?
            .ok_or_else(|| err("the lift has no travel"))?;
        let mut scan = RowScan::new(sensor);
        let rep = self.tap_move(op, "lift", &up, sensor, NEVER, &mut scan)?;
        if !matches!(rep.outcome, Outcome::NotTriggered) {
            return Err(err("the eddy probe disturbed the lift"));
        }
        self.tap_readings(&up, &rep, &mut scan)
    }

    /// Run one recorded move of a tap. A failure that leaves motors in an
    /// unknown state faults the machine; the motors' positions are taken
    /// over from the device.
    pub(crate) fn tap_move(
        &mut self,
        op: &str,
        what: &str,
        plan: &Planned,
        sensor: usize,
        cond: TriggerCondition,
        scan: &mut RowScan,
    ) -> Result<TriggeredReport, MachineError> {
        let mut retries = 0;
        let (rep, members) = loop {
            match self.run_scanned(plan, sensor, cond, scan) {
                Ok(r) => break r,
                Err(TrigErr::Refused(e)) => return Err(err(format!("the {what}: {e}"))),
                Err(TrigErr::Host(HostError::ClockQuality { .. })) if retries < 3 => retries += 1,
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    return Err(err(format!(
                        "clock model of device `{}` too poor ({uncertainty:?}) for the {what}; try again",
                        self.dname(device)
                    )));
                }
                Err(TrigErr::Host(HostError::Group(GroupError::EddyProbeNotReady))) => {
                    return Err(err(format!(
                        "the {what} did not start: the eddy probe gives no good reading"
                    )));
                }
                Err(TrigErr::Host(e)) => {
                    self.probe_abort_point(op)?;
                    let msg = format!("{op}: the {what} of a tap failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        for (r, &i) in rep.motors.iter().zip(&members) {
            self.motors[i].raw = r.final_position;
        }
        let msg = match &rep.outcome {
            Outcome::Fault(f) => format!(
                "{op}: {} during the {what} of a tap (motion stopped)",
                device_fault(f)
            ),
            Outcome::NotTriggered if Self::ended_early(&rep) => {
                return Err(self.halted_approach(op, &rep));
            }
            Outcome::StopUnconfirmed(_)
                if crate::eddy_probe::every_motor_finished_before_the_trigger(&rep) =>
            {
                return Ok(rep);
            }
            Outcome::StopUnconfirmed(_) | Outcome::StoppedAtDeadline => format!(
                "{op}: the {what} of a tap ended badly: {:?}; {}",
                rep.outcome,
                self.stop_path_detail(&rep, &members)
            ),
            _ if self.toolhead().is_err() => format!(
                "{op}: the {what} of a tap stopped where the kinematics gives no toolhead position"
            ),
            _ => return Ok(rep),
        };
        self.fault(msg.clone());
        Err(MachineError::Faulted(msg))
    }

    /// What the end of a descent says. The rise of the signal also stops
    /// when Z slows down, so only a trigger before that is a contact.
    fn tap_ended(
        &self,
        t: &TapConfig,
        plan: &Planned,
        rep: &TriggeredReport,
        sensor: usize,
    ) -> Result<Descent, MachineError> {
        let none = format!(
            "no contact down to {} mm below where the bed was expected. {}. If the nozzle did press on the bed, `sensitivity` is too high for this coil",
            t.max_press,
            reach_deeper(t)
        );
        if matches!(rep.outcome, Outcome::AlreadyTriggered) {
            return Ok(Descent::None(
                "the coil was too close to the bed to start: calibrate the probe".into(),
            ));
        }
        let (Outcome::Triggered, Some(tick)) = (&rep.outcome, rep.trigger_tick) else {
            return Ok(Descent::None(none));
        };
        let clock = &self.devs[sensor].clock;
        let tick = clock.extend_near(tick, self.clock().now()) as f64;
        let (start, _) = self.travel_ticks(plan, rep, sensor)?;
        if tick >= start + (plan.prof.ta + plan.prof.tc) * clock.rate {
            return Ok(Descent::None(none));
        }
        Ok(Descent::Contact)
    }

    /// The readings taken while the move ran: toolhead Z and frequency, in
    /// time order. Refused when one is missing or not a value.
    pub(crate) fn tap_readings(
        &mut self,
        plan: &Planned,
        rep: &TriggeredReport,
        scan: &mut RowScan,
    ) -> Result<Vec<(f64, f64)>, MachineError> {
        self.place_samples(plan, rep, scan)?;
        let cfg = &self
            .eddy_probe
            .as_ref()
            .ok_or_else(|| err("the config has no eddy probe"))?
            .cfg;
        scan.samples
            .iter()
            .map(|s| {
                let v = s
                    .reading
                    .value()
                    .ok_or_else(|| err(format!("a reading failed: {:?}", s.reading)))?;
                Ok((s.at[2], cfg.freq_of_data(v)))
            })
            .collect()
    }

    /// A point within `random-distance` of the homing spot, drawn anew.
    pub(crate) fn tap_spot(&mut self) -> Result<(f64, f64), MachineError> {
        let h = self
            .cfg
            .axis(Axis::Z)
            .homing
            .as_ref()
            .and_then(|h| Some((h.xy?, h.random_distance)));
        let Some((spot, r)) = h else {
            return Err(err("Z homing has no `xy-position`"));
        };
        // Where the nozzle stands when Z homes by scan.
        let off = self.cfg.probe_xy_offset();
        Ok(random_point(
            &mut self.tap_rng,
            (spot.0 - off.0, spot.1 - off.1),
            r,
        ))
    }

    /// Tap within `random-distance` of the homing spot, make the contact Z 0
    /// and correct the probe there.
    fn home_tap_run(&mut self, op: &str, t: &TapConfig) -> Result<HomingReport, MachineError> {
        let at = self.tap_spot()?;
        let p = self.tap_point(op, t, at)?;
        // Still in the old reference: a failure up to here changes nothing.
        let tapped = self.measure_correction(op, t, at, p.z)?;
        let z = self.toolhead()?[2] - p.z;
        self.set_axis_here(Axis::Z, z)?;
        // Relative to the reference this replaces, as in any Z homing.
        self.mesh = None;
        self.homed[2] = true;
        self.guard_blind_lift = false;
        self.reference_changed(Which::Axis(Axis::Z), MotorChange::Homed);
        self.tapped = Some(tapped);
        self.tap_homed = Some(p.clone());
        let pressed = p.taps.iter().map(|t| t.pressed).fold(0.0, f64::max);
        Ok(HomingReport {
            axis: Axis::Z,
            correction: -p.z,
            approaches: Vec::new(),
            eddy_probe: None,
            notes: vec![
                format!(
                    "Z homed by tap at X{:.2} Y{:.2}: {} of {} taps within {:.4} mm, pressed at most {pressed:.3} mm; the bed was {:+.4} mm from the last Z 0",
                    at.0,
                    at.1,
                    p.used.len(),
                    p.taps.len(),
                    p.spread,
                    p.z
                ),
                match self.eddy_correction() {
                    Some(c) => format!("eddy probe readings corrected: {c}"),
                    None => "eddy probe readings not corrected".into(),
                },
            ],
        })
    }
}

/// `e` with `text` and [`CUT`] after its words, unless it has that already.
fn with_cut(e: MachineError, text: &str) -> MachineError {
    let add = |m: String| {
        if m.contains(CUT) { m } else { m + text + CUT }
    };
    match e {
        MachineError::Probe(m) => MachineError::Probe(add(m)),
        MachineError::Refused(m) => MachineError::Refused(add(m)),
        MachineError::Mesh(m) => MachineError::Mesh(add(m)),
        MachineError::ZTilt(m) => MachineError::ZTilt(add(m)),
        MachineError::GantryLevel(m) => MachineError::GantryLevel(add(m)),
        MachineError::Homing { axis, msg } => MachineError::Homing {
            axis,
            msg: add(msg),
        },
        MachineError::Faulted(m) => MachineError::Faulted(add(m)),
        e => MachineError::Probe(add(e.to_string())),
    }
}

/// The error of a homing by tap that failed with the position kept: never
/// [`MachineError::Refused`], and it says what is still homed.
fn stays(e: MachineError, homed: &str) -> MachineError {
    let msg = match e {
        MachineError::Homing { msg, .. } | MachineError::Refused(msg) => msg,
        e => e.to_string(),
    };
    MachineError::Homing {
        axis: Axis::Z,
        msg: format!("{msg}; {homed}"),
    }
}

/// What to do about a descent that ended above the bed.
pub(crate) fn reach_deeper(t: &TapConfig) -> String {
    let again = "recalibrating the eddy probe (`ks eddy start`)";
    if t.max_press < MAX_PRESS_LIMIT {
        format!("Consider increasing `max-press` to {MAX_PRESS_LIMIT} mm, or {again}")
    } else {
        format!("Consider {again}")
    }
}

/// `sensitivity` in raw counts.
fn tap_drop(cfg: &EddyProbeConfig, t: &TapConfig) -> u32 {
    let hz = crate::tap_sensitivity::hz_per_count(cfg);
    (t.sensitivity / hz).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_fill_the_disc_evenly_and_repeat_with_the_seed() {
        let draw = |seed: u64| -> Vec<(f64, f64)> {
            let mut s = seed;
            (0..4000)
                .map(|_| random_point(&mut s, (10.0, 20.0), 5.0))
                .collect()
        };
        let p = draw(1);
        assert_eq!(p, draw(1));
        assert_ne!(p, draw(2));
        let r = |p: &(f64, f64)| (p.0 - 10.0).hypot(p.1 - 20.0);
        assert!(p.iter().all(|p| r(p) <= 5.0));
        // Half the area lies within r / sqrt(2), a quarter in each quadrant.
        let inner = p.iter().filter(|p| r(p) < 5.0 / 2f64.sqrt()).count();
        assert!((1850..2150).contains(&inner), "{inner}");
        let q = p.iter().filter(|p| p.0 > 10.0 && p.1 > 20.0).count();
        assert!((880..1120).contains(&q), "{q}");
        let mut s = 3;
        assert_eq!(random_point(&mut s, (1.0, 2.0), 0.0), (1.0, 2.0));
    }

    #[test]
    fn the_closest_taps_are_used() {
        assert_eq!(closest(&[0.1, 0.0], 3), None);
        assert_eq!(
            closest(&[0.5, 0.01, 0.1, 0.0, 0.02], 3),
            Some(vec![0.0, 0.01, 0.02])
        );
        assert_eq!(closest(&[0.5], 1), Some(vec![0.5]));
    }
}

/// The machine is locked for the whole of a procedure, so a client's new
/// target waits for its end. What holds between two points is checked where
/// both can be reached.
#[cfg(all(test, feature = "sim"))]
#[allow(clippy::unwrap_used)]
mod between_points {
    use crate::MachineError;
    use crate::eddy_correction::separation::tapped;
    use crate::machine::lock;

    #[test]
    fn a_target_raised_after_a_point_stops_the_next_before_it_moves() {
        let (sim, m) = tapped();
        let mut g = lock(&m.inner);
        let at = [(90.0, 100.0), (130.0, 100.0)];
        let t = g.tap_start("mesh", &at).unwrap();
        let bp = g.bed_probe(None).unwrap();
        g.tap_bed(&bp, "mesh", &t, at[0], 1.0, None).unwrap();
        let i = g.peripherals.heater("hotend").unwrap();
        g.peripherals.heaters[i].target = 200.0;
        let before = sim.motor_steps();
        let e = g.tap_bed(&bp, "mesh", &t, at[1], 1.0, None).unwrap_err();
        assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
        assert!(e.to_string().contains("target 200 C"), "{e}");
        // The tap itself, without the travel before it.
        let e = g.tap_once("mesh", &t, 0.0).unwrap_err();
        assert!(e.to_string().contains("target 200 C"), "{e}");
        assert_eq!(sim.motor_steps(), before);
        assert!(sim.nozzle_gap().unwrap() > 2.4);
    }
}
