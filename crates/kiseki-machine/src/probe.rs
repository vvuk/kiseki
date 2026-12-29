// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The bed's height at a point, for both probe kinds (bean ksk-owpg,
//! `docs/host-architecture.md` "Probe at a
//! point"): the one measurement `probe.at`, the bed mesh and Z tilt call.
//!
//! [`Inner::bed_probe`] resolves which probe measures (the Z endstop's
//! probe) and makes every refusal that needs no motion; it runs once per
//! procedure, before the first move. [`Inner::measure_bed`] measures one
//! point: Z to the travel height (`probing { lift }` for a switch probe,
//! `probing { scan-height }` for the eddy probe, carried in [`BedProbe`]),
//! across, then either `samples` triggered descents of the switch probe or
//! `samples` stationary readings of the eddy probe at the scan height.
//!
//! Meaning of the result ([`PointProbe::z`], both kinds): the Z of the bed
//! surface at the probed X/Y in the frame the last Z homing set
//! (compensation off). 0 is the bed where Z homing measured it; + is a bed
//! higher there (closer to the nozzle). Switch: logical Z at the trigger
//! minus the Z homing `position`; eddy: the toolhead's Z during the
//! readings minus the mean calibrated height.

use crate::MachineError;
use crate::guard::{GUARD_LIFT_MARGIN, GuardLift, GuardedTravel};
use crate::homing::TrigErr;
use crate::kinematics::KinematicsModel;
use crate::machine::Inner;
use kiseki_config::Axis;
use kiseki_config::capabilities::ZProbe;
use kiseki_config::eddy_probe::MapHeight;
use kiseki_config::probing::GuardNeed;
use kiseki_config::ztilt::PROBE_DEPTH_MARGIN;
use kiseki_host::HostError;
use kiseki_host::trigger::Outcome;
use kiseki_proto::TriggerCondition;
use std::time::Duration;

/// Which kind of probe measured a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    /// A switch-type probe as the Z endstop: triggered descents.
    Switch,
    /// The eddy-current probe as the Z endstop: stationary readings.
    Eddy,
    /// The nozzle's load cell as the Z endstop: triggered descents, each
    /// height the contact fitted from the force samples.
    LoadCell,
    /// The nozzle on the bed, seen by the eddy probe (`METHOD=tap`,
    /// `crate::tap`).
    Tap,
}

impl ProbeKind {
    /// `"switch"` or `"eddy"`.
    pub fn as_str(self) -> &'static str {
        match self {
            ProbeKind::Switch => "switch",
            ProbeKind::Eddy => "eddy",
            ProbeKind::LoadCell => "load-cell",
            ProbeKind::Tap => "tap",
        }
    }
}

impl std::fmt::Display for ProbeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One measured point.
#[derive(Debug, Clone)]
pub struct PointProbe {
    /// Nozzle X/Y.
    pub nozzle: (f64, f64),
    /// Where the bed was measured: nozzle + `probe-offset` (switch) or
    /// nozzle + the eddy probe's `offset` (the coil centre). The nozzle's
    /// own place for a tap.
    pub probe: (f64, f64),
    /// Bed surface Z there (mean of the samples), mm, in the frame the last
    /// Z homing set: 0 = the bed where Z homing measured it, + = higher
    /// (closer to the nozzle). See the module docs.
    pub z: f64,
    /// Every sample (descent or reading), as a bed surface Z, mm.
    pub samples: Vec<f64>,
    /// Samples' max - min, mm.
    pub spread: f64,
    /// The probe that measured.
    pub kind: ProbeKind,
}

/// How the bed is asked to be measured (`METHOD=` of `PROBE`,
/// `Z_TILT_ADJUST` and `QUAD_GANTRY_LEVEL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeMethod {
    /// Readings at the scan height: the eddy probe only.
    Scan,
    /// The nozzle touches the bed under an eddy probe (`crate::tap`).
    Tap,
}

/// What [`crate::Machine::probe`] measures.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProbeRequest {
    /// Nozzle X, mm; `None`: so that the bed is measured at the nozzle's X
    /// of now, where the nozzle returns afterwards.
    pub x: Option<f64>,
    /// Nozzle Y, as `x`.
    pub y: Option<f64>,
    /// `None`: what the probe does.
    pub method: Option<ProbeMethod>,
}

/// How far outside the axis limits a point worked out from where the motors
/// stand may lie and still count as at the limit, mm: the toolhead stands on
/// whole microsteps.
const AT_LIMIT: f64 = 0.01;

/// The probe that measures the bed: the Z endstop's probe.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BedProbe {
    /// Switch-type probe as the Z endstop: triggered descents.
    Switch {
        /// Z homing `position`: logical Z at the trigger at the homing
        /// point.
        trigger: f64,
        /// `probe-offset`.
        offset: (f64, f64),
        /// `probing { lift }`: travel Z and the start of every descent.
        lift: f64,
        /// The descents go through this load cell (index into the
        /// machine's load cells) instead of the switch input: each height
        /// the fitted contact ([`ProbeKind::LoadCell`]).
        load_cell: Option<usize>,
    },
    /// Eddy probe as the Z endstop: stationary readings at the scan
    /// height.
    Eddy {
        /// The eddy probe's `offset` (coil centre from the nozzle).
        offset: (f64, f64),
        /// `probing { scan-height }`: travel Z and the Z of the readings.
        scan_height: f64,
    },
}

impl BedProbe {
    pub(crate) fn kind(&self) -> ProbeKind {
        match self {
            BedProbe::Switch {
                load_cell: Some(_), ..
            } => ProbeKind::LoadCell,
            BedProbe::Switch { .. } => ProbeKind::Switch,
            BedProbe::Eddy { .. } => ProbeKind::Eddy,
        }
    }

    /// The same probe travelling (and starting its descents, or reading)
    /// at `z`.
    pub(crate) fn at_travel_z(mut self, z: f64) -> Self {
        match &mut self {
            BedProbe::Switch { lift: h, .. } | BedProbe::Eddy { scan_height: h, .. } => *h = z,
        }
        self
    }

    pub(crate) fn offset(&self) -> (f64, f64) {
        match *self {
            BedProbe::Switch { offset, .. } | BedProbe::Eddy { offset, .. } => offset,
        }
    }

    /// The Z of travel between points: `lift` (switch) or `scan-height`
    /// (eddy; also the Z of the readings).
    pub(crate) fn travel_z(&self) -> f64 {
        match *self {
            BedProbe::Switch { lift, .. } => lift,
            BedProbe::Eddy { scan_height, .. } => scan_height,
        }
    }
}

/// A coordinate in an error message: at most three decimals, no trailing
/// zeros.
pub(crate) fn mm(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn spread(v: &[f64]) -> f64 {
    let max = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min = v.iter().copied().fold(f64::INFINITY, f64::min);
    max - min
}

/// In the message of an eddy reading outside the calibrated range: the bed
/// there lies outside the reading window, beyond what the procedure can
/// measure ([`out_of_window`]).
pub(crate) const OUT_OF_WINDOW: &str = "outside the eddy reading window";

/// Did a measurement fail because an eddy reading was outside the
/// calibrated range (the bed too far from its height at the homing point),
/// as opposed to a sensor error, a far reading or noise?
pub(crate) fn out_of_window(e: &MachineError) -> bool {
    matches!(e, MachineError::Probe(m) if m.contains(OUT_OF_WINDOW))
}

/// `METHOD=scan` is the eddy probe's.
pub(crate) fn scan_needs_eddy(
    op: &str,
    bp: &BedProbe,
    method: Option<ProbeMethod>,
) -> Result<(), MachineError> {
    if method == Some(ProbeMethod::Scan) && bp.kind() != ProbeKind::Eddy {
        return Err(MachineError::Refused(format!(
            "{op}: METHOD=scan needs an eddy probe, and Z homes with a {} probe",
            bp.kind()
        )));
    }
    Ok(())
}

fn probe_err(msg: impl Into<String>) -> MachineError {
    MachineError::Probe(msg.into())
}

impl Inner {
    /// Which probe measures the bed, and every refusal that needs no
    /// motion: no Z homing, Z homing not toward min or without
    /// `xy-position`, no probe as the Z endstop (sensorless or none); eddy: not
    /// working, not calibrated, a calibration session open, and, when
    /// `window` is `Some((depth, name))`, the probing scan height outside
    /// the reading window of the calling procedure's depth
    /// ([`kiseki_config::probing::eddy_window_problem`]). Each procedure
    /// passes its own depth, the one config load checks it with: the bed
    /// mesh `max-range`, `probe.at` [`Self::default_probe_depth`]; Z tilt
    /// passes `None` and checks its own depth right after (`zt_depth`),
    /// still before any motion. Clears the travel guard's last stop
    /// ([`Inner::guard_stop`]). A switch probe
    /// is any switch endstop on Z (as Z tilt has always used it), offset
    /// by `probe-offset` (0, 0 when absent). Called before a
    /// procedure moves anything.
    pub(crate) fn bed_probe(
        &mut self,
        window: Option<(f64, &str)>,
    ) -> Result<BedProbe, MachineError> {
        // A new procedure: the travel guard's record of an earlier one goes.
        self.guard_stop = None;
        // The config's rule, the one the API's `capabilities.probe` reports
        // (`kiseki_config::capabilities::probe`); then what the moment
        // allows.
        let zp = kiseki_config::capabilities::probe(&self.cfg).map_err(probe_err)?;
        let trigger = self
            .cfg
            .axis(Axis::Z)
            .homing
            .as_ref()
            .map_or(0.0, |h| h.position);
        match zp {
            ZProbe::Eddy { scan_height } => {
                let p = self
                    .eddy_probe
                    .as_ref()
                    .ok_or_else(|| probe_err("the config has no `probe`"))?;
                if let Err(e) = &p.ready {
                    return Err(probe_err(format!(
                        "probe `{}` is not working ({e})",
                        p.cfg.name
                    )));
                }
                if p.map.is_none() {
                    return Err(probe_err(format!(
                        "probe `{}` is not calibrated: {}",
                        p.cfg.name,
                        p.problem.clone().unwrap_or_default()
                    )));
                }
                if p.session.is_some() {
                    return Err(probe_err(
                        "a probe calibration session is open (`ks eddy accept` or `abort`)",
                    ));
                }
                // The reading window of the caller's depth (config load
                // checks the same for the bed mesh and Z tilt; `probe.at`,
                // and a config built in code, are checked only here).
                if let Some((depth, name)) = window
                    && let Some(m) = kiseki_config::probing::eddy_window_problem(
                        scan_height,
                        depth,
                        name,
                        p.cfg.calibrate.height,
                    )
                {
                    return Err(probe_err(m));
                }
                // The travel guard's rule for the same depth (config load
                // checks it for the bed mesh and Z tilt, and for `probe.at`
                // when neither is configured).
                if let Some((depth, name)) = window
                    && let Some((m, help)) = kiseki_config::probing::guard_problem(
                        &self.cfg.probing,
                        p.cfg.offset,
                        self.guard_speeds(),
                        (depth, name),
                        p.cfg.calibrate.height,
                    )
                {
                    return Err(probe_err(format!("{m}: {help}")));
                }
                Ok(BedProbe::Eddy {
                    offset: self.cfg.probe_xy_offset(),
                    scan_height,
                })
            }
            ZProbe::LoadCell { index, lift } => {
                let n = self.cfg.load_cells[index].name.clone();
                self.load_cell_for_probing(&n)?;
                let i = self
                    .load_cells
                    .iter()
                    .position(|l| l.cfg.name == n)
                    .ok_or_else(|| probe_err(format!("no load cell `{n}`")))?;
                Ok(BedProbe::Switch {
                    trigger,
                    offset: (0.0, 0.0),
                    lift,
                    load_cell: Some(i),
                })
            }
            ZProbe::Switch { offset, lift } => Ok(BedProbe::Switch {
                trigger,
                offset,
                lift,
                load_cell: None,
            }),
        }
    }

    /// How far below the homing trigger position a switch descent of
    /// `probe.at` may go (before `PROBE_DEPTH_MARGIN`), and the half-width
    /// of its eddy reading window: the bed mesh's `max-range`, else Z
    /// tilt's `max-correction`, else 1 mm
    /// ([`kiseki_config::probing::probe_at_depth`]).
    pub(crate) fn default_probe_depth(&self) -> f64 {
        kiseki_config::probing::probe_at_depth(
            self.cfg.bed_mesh.as_ref().map(|m| m.max_range),
            self.cfg.z_tilt.as_ref().map(|t| t.max_correction),
        )
    }

    /// Abort check between stages (nothing moving): the fault path, as
    /// for homing.
    pub(crate) fn probe_abort_point(&mut self, op: &str) -> Result<(), MachineError> {
        if self.abort.load(std::sync::atomic::Ordering::SeqCst) {
            let r = self.abort_reason(format!("{op}: aborted"));
            self.fault(r.clone());
            return Err(MachineError::Faulted(r));
        }
        Ok(())
    }

    /// Refused unless X, Y and Z are homed.
    fn probe_needs_homed(&self) -> Result<(), MachineError> {
        if self.homed == [true; 3] {
            return Ok(());
        }
        let axes: String = ["X", "Y", "Z"]
            .iter()
            .zip(self.homed)
            .filter(|(_, h)| !h)
            .map(|(a, _)| *a)
            .collect();
        Err(MachineError::NotHomed { axes })
    }

    /// [`crate::Machine::probe`] under the lock, the machine at rest.
    pub(crate) fn probe_run(&mut self, req: &ProbeRequest) -> Result<PointProbe, MachineError> {
        for (v, a) in [(req.x, Axis::X), (req.y, Axis::Y)] {
            let c = self.cfg.axis(a);
            if let Some(v) = v
                && !(v.is_finite() && v >= c.min && v <= c.max)
            {
                return Err(MachineError::OutOfLimits {
                    axis: a,
                    value: v,
                    min: c.min,
                    max: c.max,
                });
            }
        }
        let depth = self.default_probe_depth();
        let bp = self.bed_probe(Some((depth, &format!("{depth} mm (the probe-at depth)"))))?;
        if req.method == Some(ProbeMethod::Tap) {
            return self.probe_tap(&bp, req, depth);
        }
        scan_needs_eddy("probe", &bp, req.method)?;
        let [nozzle, back] = match (req.x, req.y) {
            (Some(x), Some(y)) => [(x, y); 2],
            _ => self.probe_under_nozzle(&bp, req)?,
        };
        if back == nozzle {
            return self.measure_bed(&bp, "probe", nozzle, depth);
        }
        // One eddy hold over the measurement and the way back.
        let eddy = bp.kind() == ProbeKind::Eddy;
        if eddy {
            self.eddy_hold()?;
        }
        let r = self
            .measure_bed(&bp, "probe", nozzle, depth)
            .and_then(|r| self.probe_return(&bp, back, depth).map(|()| r));
        if eddy {
            self.eddy_release();
        }
        r
    }

    /// `PROBE METHOD=tap`: the nozzle touches the bed at the request's X and
    /// Y, by default where it stands.
    fn probe_tap(
        &mut self,
        bp: &BedProbe,
        req: &ProbeRequest,
        depth: f64,
    ) -> Result<PointProbe, MachineError> {
        self.probe_needs_homed()?;
        let here = self.toolhead()?;
        let along = |given: Option<f64>, a: Axis| {
            let (v, c) = (here[a.index()], self.cfg.axis(a));
            given.unwrap_or(if (v.clamp(c.min, c.max) - v).abs() <= AT_LIMIT {
                v.clamp(c.min, c.max)
            } else {
                v
            })
        };
        let at = (along(req.x, Axis::X), along(req.y, Axis::Y));
        let t = self.tap_start("probe", &[at])?;
        self.tap_bed(bp, "probe", &t, at, depth, None)
    }

    /// After a measurement: the nozzle to `back` at the travel height, by
    /// the travel of [`Inner::measure_bed`] (guarded with the eddy probe).
    fn probe_return(
        &mut self,
        p: &BedProbe,
        back: (f64, f64),
        depth: f64,
    ) -> Result<(), MachineError> {
        const OP: &str = "probe";
        let t = self.cfg.probing.clone();
        let r = self
            .probe_abort_point(OP)
            .and_then(|()| self.probe_travel(p, OP, &t, back, depth, None))
            .and_then(|()| self.probe_abort_point(OP));
        r.map_err(|e| {
            if matches!(e, MachineError::Faulted(_)) {
                return e;
            }
            let tail = self.probe_safe_lift(p.travel_z());
            let why = match e {
                MachineError::Probe(m) => m,
                e => e.to_string(),
            };
            probe_err(format!(
                "measured, but going back to X{} Y{} failed: {why}{tail}",
                mm(back.0),
                mm(back.1)
            ))
        })
    }

    /// For a [`ProbeRequest`] that leaves out an axis: where the nozzle goes
    /// to measure, and where it goes afterwards (an axis left out: where it
    /// stands now; a given one: where it was sent). Refused, with nothing
    /// moved, where it cannot go to either.
    fn probe_under_nozzle(
        &self,
        p: &BedProbe,
        req: &ProbeRequest,
    ) -> Result<[(f64, f64); 2], MachineError> {
        self.probe_needs_homed()?;
        let here = self.toolhead()?;
        let off = p.offset();
        let refused = |why: String| {
            MachineError::Refused(format!(
                "probe: the {} probe, X{} Y{} from the nozzle, cannot reach the bed under the nozzle at X{} Y{}: {why}; nothing moved; move the nozzle, or give X= and Y=",
                p.kind(),
                mm(off.0),
                mm(off.1),
                mm(here[0]),
                mm(here[1]),
            ))
        };
        let along = |given: Option<f64>, a: Axis, off: f64| {
            if let Some(v) = given {
                return Ok((v, v));
            }
            let (v, c) = (here[a.index()] - off, self.cfg.axis(a));
            let to = v.clamp(c.min, c.max);
            if (to - v).abs() > AT_LIMIT {
                return Err(refused(format!(
                    "the nozzle would go to {a}{}, outside {} to {}",
                    mm(v),
                    mm(c.min),
                    mm(c.max)
                )));
            }
            // Without an offset there is nothing to go back from.
            let back = if off == 0.0 {
                to
            } else {
                here[a.index()].clamp(c.min, c.max)
            };
            Ok((to, back))
        };
        let (x, y) = (along(req.x, Axis::X, off.0)?, along(req.y, Axis::Y, off.1)?);
        let (to, back) = ((x.0, y.0), (x.1, y.1));
        // A workspace that is not the box of the axis limits.
        let z = p.travel_z();
        let (at, end) = ([to.0, to.1, z], [back.0, back.1, z]);
        self.check_line([here[0], here[1], z], at)
            .and_then(|()| self.motors_for(at, None))
            .and_then(|_| self.check_line(at, end))
            .and_then(|()| self.motors_for(end, None))
            .map_err(|e| refused(e.to_string()))?;
        Ok([to, back])
    }

    /// Move Z alone to `z` (absolute; only the upper limit is checked: a
    /// probe trigger can lie below `position-min`).
    pub(crate) fn probe_move_z(&mut self, z: f64) -> Result<(), MachineError> {
        let zc = self.cfg.axis(Axis::Z).clone();
        if z > zc.max + 1e-9 {
            return Err(MachineError::OutOfLimits {
                axis: Axis::Z,
                value: z,
                min: zc.min,
                max: zc.max,
            });
        }
        let speed = zc.homing.as_ref().map_or(zc.max_velocity, |h| h.speed);
        let cur = self.toolhead()?;
        let mut to = cur;
        to[2] = z;
        self.move_toolhead(cur, to, speed, None, [true, true, false])
            .map(|_| ())
    }

    /// Half the coarsest Z motor microstep, mm: a move to the travel height
    /// ends within it (the toolhead is computed from whole microsteps).
    pub(crate) fn z_half_microstep(&self) -> f64 {
        self.kin
            .axis_motors(Axis::Z)
            .iter()
            .map(|&i| 0.5 / self.motors[i].spm.max(1e-9))
            .fold(1e-6, f64::max)
    }

    /// Best effort after a failure: Z back up to the travel height `lift`
    /// (`lift` or `scan-height`; only while Ready; a faulted machine does
    /// not move).
    pub(crate) fn probe_safe_lift(&mut self, lift: f64) -> String {
        if !matches!(self.state, crate::State::Ready) {
            return " (machine faulted: the bed stays where it stopped)".into();
        }
        let Ok(here) = self.toolhead() else {
            return " (no toolhead position: Z not moved back)".into();
        };
        if here[2] >= lift - self.z_half_microstep() {
            return String::new();
        }
        match self.probe_move_z(lift) {
            Ok(()) => format!(" (bed moved back to Z{})", mm(lift)),
            Err(e) => format!(" (moving back to Z{} failed too: {e})", mm(lift)),
        }
    }

    /// Measure the bed with the nozzle at `nozzle` (the probe at nozzle +
    /// its offset) with the `probing` settings; the toolhead ends at the
    /// travel height ([`BedProbe::travel_z`]). `depth`: switch, how far below the Z homing
    /// trigger position a descent may go, plus `PROBE_DEPTH_MARGIN`; eddy,
    /// the half-width of the procedure's reading window, from which the
    /// travel guard height follows ([`Inner::travel_guard_height`]; the
    /// Z descent to the scan height and the X/Y travel are
    /// [`Inner::guarded_travel`] unless the guard is off: a guard stop is a
    /// `Probe` refusal containing `GUARD_STOPPED`, the machine Ready). `op`
    /// names the procedure in the abort fault. Requires X, Y, Z homed
    /// (`NotHomed` otherwise). A device fault, unconfirmed stop, link loss,
    /// abort, or a stopped descent for whose motors the kinematics gives no
    /// toolhead position faults the machine (`Faulted`); every other failure is
    /// [`MachineError::Probe`] `"probing at X.. Y.. (<kind> probe at X..
    /// Y..): <why>"`, after a best-effort lift back to the travel height (the
    /// message says so).
    pub(crate) fn measure_bed(
        &mut self,
        p: &BedProbe,
        op: &str,
        nozzle: (f64, f64),
        depth: f64,
    ) -> Result<PointProbe, MachineError> {
        self.measure_bed_with(p, op, nozzle, depth, None)
    }

    /// [`Inner::measure_bed`] with the travel at `speed` instead of
    /// `probing { speed }` when given (Z tilt after a coarse step).
    pub(crate) fn measure_bed_with(
        &mut self,
        p: &BedProbe,
        op: &str,
        nozzle: (f64, f64),
        depth: f64,
        speed: Option<f64>,
    ) -> Result<PointProbe, MachineError> {
        let mut t = self.cfg.probing.clone();
        if let Some(v) = speed {
            t.speed = v;
        }
        // An eddy probe point runs inside one eddy hold (K-553).
        let eddy = p.kind() == ProbeKind::Eddy;
        let r = if eddy {
            self.eddy_hold()
                .and_then(|()| self.measure_bed_run(p, op, &t, nozzle, depth))
        } else {
            self.measure_bed_run(p, op, &t, nozzle, depth)
        };
        if eddy {
            self.eddy_release();
        }
        if let Err(e) = &r
            && !matches!(e, MachineError::Faulted(_) | MachineError::NotHomed { .. })
        {
            let tail = self.probe_safe_lift(p.travel_z());
            let why = match e {
                MachineError::Probe(m) => m.clone(),
                e => e.to_string(),
            };
            let off = p.offset();
            return Err(probe_err(format!(
                "probing at X{} Y{} ({} probe at X{} Y{}): {why}{tail}",
                mm(nozzle.0),
                mm(nozzle.1),
                p.kind(),
                mm(nozzle.0 + off.0),
                mm(nozzle.1 + off.1),
            )));
        }
        r
    }

    fn measure_bed_run(
        &mut self,
        p: &BedProbe,
        op: &str,
        t: &kiseki_config::probing::ProbingConfig,
        nozzle: (f64, f64),
        depth: f64,
    ) -> Result<PointProbe, MachineError> {
        self.probe_needs_homed()?;
        self.probe_travel(p, op, t, nozzle, depth, None)?;
        self.probe_abort_point(op)?;
        let samples = match *p {
            BedProbe::Switch {
                trigger,
                lift,
                load_cell,
                ..
            } => self.switch_samples(op, t, trigger, lift, depth, load_cell)?,
            BedProbe::Eddy { .. } => self.eddy_samples(op, t)?,
        };
        let s = spread(&samples);
        if s > t.sample_tolerance {
            let what = match p {
                BedProbe::Switch {
                    load_cell: Some(_), ..
                } => "contact not repeatable (debris on the nozzle or bed, a loose bed, noise)",
                BedProbe::Switch { .. } => "probe not repeatable (loose mount, debris, noise)",
                BedProbe::Eddy { .. } => "noise, a moving bed",
            };
            return Err(probe_err(format!(
                "samples {} spread {s:.4} mm, more than sample-tolerance {} mm ({what})",
                samples
                    .iter()
                    .map(|v| format!("{v:.4}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                t.sample_tolerance
            )));
        }
        let off = p.offset();
        Ok(PointProbe {
            nozzle,
            probe: (nozzle.0 + off.0, nozzle.1 + off.1),
            z: samples.iter().sum::<f64>() / samples.len().max(1) as f64,
            samples,
            spread: s,
            kind: p.kind(),
        })
    }

    /// The travel of a bed measurement: Z to the travel height (the eddy
    /// probe's descent watched by the travel guard), then across to
    /// `nozzle` at that height (guarded with the eddy probe unless the
    /// guard is off), at `t.speed`. With `up_to: Some(z)` (Z tilt's travel
    /// to where coarse steps park, `crate::ztilt`) Z only goes up, to `z`
    /// when lower, and the travel runs at the Z that leaves. Errors as
    /// [`Inner::measure_bed`]'s, without its "probing at" prefix and lift.
    pub(crate) fn probe_travel(
        &mut self,
        p: &BedProbe,
        op: &str,
        t: &kiseki_config::probing::ProbingConfig,
        nozzle: (f64, f64),
        depth: f64,
        up_to: Option<f64>,
    ) -> Result<(), MachineError> {
        // Up first, then across: the probe never travels low.
        let travel = p.travel_z();
        let here = self.toolhead()?;
        let z_now = here[2];
        // Both legs refused before the first one moves where the
        // kinematics cannot reach them (a workspace that is not the box):
        // the descent never runs for a travel refused after it.
        let z_leg = up_to.map_or(travel, |z| z.max(z_now));
        let (low, end) = ([here[0], here[1], z_leg], [nozzle.0, nozzle.1, z_leg]);
        self.check_line(here, low)?;
        self.check_line(low, end)?;
        self.motors_for(end, None)?;
        if let Some(z) = up_to {
            if z > z_now + 1e-9 {
                self.probe_move_z(z)?;
                self.probe_abort_point(op)?;
            }
        } else if (z_now - travel).abs() > 1e-9 {
            match *p {
                // The eddy probe watches the bed under the coil on the way
                // down (`crate::guard`; nothing to watch going up).
                BedProbe::Eddy {
                    offset,
                    scan_height,
                } if z_now > travel => {
                    let v = self.guard_speeds();
                    let vz = v.descent;
                    match self
                        .travel_guard_height(GuardNeed::z_descent(offset, vz, v.stop_s), depth)
                    {
                        Some(g) => {
                            let cur = self.toolhead()?;
                            self.guarded_travel(
                                op,
                                GuardedTravel::Descent,
                                [cur[0], cur[1], travel],
                                vz,
                                None,
                                offset,
                                g,
                                GuardLift {
                                    by: scan_height - g + GUARD_LIFT_MARGIN,
                                    z_known: true,
                                },
                            )?;
                        }
                        None => self.probe_move_z(travel)?,
                    }
                }
                _ => self.probe_move_z(travel)?,
            }
            self.probe_abort_point(op)?;
        }
        let cur = self.toolhead()?;
        let to = [nozzle.0, nozzle.1, cur[2]];
        // The eddy probe watches the bed under the coil on the way
        // (`crate::guard`): a bed that comes within the guard height stops
        // the travel. With `guard-height "off"`, and for a switch probe, a
        // plain move.
        let guarded = match *p {
            BedProbe::Eddy {
                offset,
                scan_height,
            } => self
                .travel_guard_height(
                    GuardNeed::xy_travel(offset, t.speed, self.guard_speeds().stop_s),
                    depth,
                )
                .map(|g| (offset, scan_height, g)),
            BedProbe::Switch { .. } => None,
        };
        match guarded {
            Some((offset, scan_height, g)) => self.guarded_travel(
                op,
                GuardedTravel::Travel,
                [nozzle.0, nozzle.1, cur[2]],
                t.speed,
                None,
                offset,
                g,
                GuardLift {
                    by: scan_height - g + GUARD_LIFT_MARGIN,
                    z_known: true,
                },
            )?,
            None => {
                let homed = self.homed;
                self.move_toolhead(cur, to, t.speed, None, homed)?;
            }
        }
        Ok(())
    }

    /// `samples` triggered descents with `sample-retract` between, back to
    /// the lift height: each the bed surface Z (trigger Z - `trigger`).
    /// With `load_cell` the descents go through that load cell (at its
    /// `probe-speed`), each Z the fitted contact.
    fn switch_samples(
        &mut self,
        op: &str,
        t: &kiseki_config::probing::ProbingConfig,
        trigger: f64,
        lift: f64,
        depth: f64,
        load_cell: Option<usize>,
    ) -> Result<Vec<f64>, MachineError> {
        if load_cell.is_none() && self.endstop_state(Axis::Z)?.is_some_and(|e| e.2) {
            return Err(probe_err(format!(
                "the probe reads triggered at Z{} before the descent: check the probe (stuck, wiring, `trigger=`)",
                mm(lift)
            )));
        }
        // Deepest descent: past the trigger position by `depth` (Z tilt:
        // the largest correction one round may make, a point lower than
        // that would need more than max-correction at a screw, refused
        // anyway; bed mesh: max-range, a mesh that deep is refused), plus a
        // margin: a dead probe presses the bed into the nozzle by at most
        // depth + PROBE_DEPTH_MARGIN.
        let floor = trigger - depth - PROBE_DEPTH_MARGIN;
        let mut samples = Vec::new();
        for k in 0..t.samples {
            let from = self.toolhead()?[2];
            let z = match load_cell {
                Some(i) => self.load_cell_descent(i, from - floor, None)?,
                None => self.probe_descent(from - floor, t.probe_speed)?,
            };
            samples.push(z - trigger);
            self.probe_abort_point(op)?;
            let up = if k + 1 < t.samples {
                (z + t.sample_retract).min(lift)
            } else {
                lift
            };
            self.probe_move_z(up)?;
            self.probe_abort_point(op)?;
        }
        Ok(samples)
    }

    /// One triggered descent of the Z probe by at most `travel` mm at
    /// `speed`: logical Z at the trigger tick (the bit-exact mirror at that
    /// tick, the reference homing uses). Nothing is re-referenced.
    fn probe_descent(&mut self, travel: f64, speed: f64) -> Result<f64, MachineError> {
        let zc = self.cfg.axis(Axis::Z).clone();
        let es = zc
            .endstop
            .clone()
            .ok_or_else(|| probe_err("the Z axis has no endstop (probe)"))?;
        let accel = zc.homing.as_ref().map_or(zc.max_accel, |h| h.accel);
        let cond = TriggerCondition::Digital {
            input: es.index,
            level: es.active_high,
            min_ticks: 0,
        };
        let mut retries = 0;
        let (rep, members) = loop {
            match self.triggered(
                Axis::Z,
                -travel,
                speed,
                accel,
                es.device,
                cond,
                es.min_duration_us,
            ) {
                Ok(r) => break r,
                Err(TrigErr::Refused(e)) => {
                    let m = e.to_string();
                    let m = m.strip_prefix("homing z: ").unwrap_or(&m);
                    return Err(probe_err(format!("probe descent refused: {m}")));
                }
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    if retries < 3 {
                        retries += 1;
                        continue;
                    }
                    return Err(probe_err(format!(
                        "clock model of device `{}` too poor ({uncertainty:?}) after {retries} retries; try again",
                        self.dname(device)
                    )));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("probe: triggered move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        for (r, &i) in rep.motors.iter().zip(&members) {
            self.motors[i].raw = r.final_position;
        }
        let fail = |this: &mut Self, msg: String| {
            this.fault(msg.clone());
            MachineError::Faulted(format!("probe: {msg}"))
        };
        let mut at: Vec<f64> = self.motors.iter().map(crate::machine::Motor::mm).collect();
        for (r, &i) in rep.motors.iter().zip(&members) {
            if let Some(p) = r.at_trigger {
                at[i] = self.motors[i].mm_at(p);
            }
        }
        // The descent has stopped (on the device, before anything here).
        // Without a toolhead position where the motors stand, or at the
        // trigger, nothing below can say where the nozzle is or move it
        // back: the machine faults (every device halted, every axis
        // unhomed), as the travel guard does on the same condition
        // (`docs/decisions.md`, 2026-12-09). The outcomes below that fault
        // anyway keep their own reason.
        let triggered = matches!(rep.outcome, Outcome::Triggered);
        let stopped_here = match rep.outcome {
            Outcome::Triggered | Outcome::AlreadyTriggered => true,
            Outcome::NotTriggered => !Self::ended_early(&rep),
            _ => false,
        };
        if stopped_here
            && (self.toolhead().is_err() || (triggered && self.toolhead_of(&at).is_err()))
        {
            return Err(fail(
                self,
                format!(
                    "the descent stopped ({}), and the kinematics gives no toolhead position for where the motors stand: where the nozzle is is unknown (it may be at the bed)",
                    if matches!(rep.outcome, Outcome::NotTriggered) {
                        "no trigger"
                    } else {
                        "the probe triggered"
                    }
                ),
            ));
        }
        match &rep.outcome {
            Outcome::Triggered => {}
            // A trigger tick: it fired after the arm, before the descent
            // started (K-798); none: the arm was refused.
            Outcome::AlreadyTriggered if rep.trigger_tick.is_some() => {
                return Err(probe_err(
                    "the probe triggered after the descent was armed but before it started (nothing moved): a glitch or noise on the probe input; check the probe (wiring, `trigger=`)",
                ));
            }
            Outcome::AlreadyTriggered => {
                return Err(probe_err(
                    "the probe was already triggered when the descent was armed: check the probe (stuck, wiring, `trigger=`)",
                ));
            }
            Outcome::NotTriggered if Self::ended_early(&rep) => {
                return Err(self.halted_approach("probing", &rep));
            }
            Outcome::NotTriggered => {
                return Err(probe_err(format!(
                    "the probe did not trigger within {travel:.2} mm of descent (down to {:.2}): no bed under the probe, a dead probe, or a bed tilted more than the probing depth (z-tilt max-correction, quad-gantry-level max-depth, bed-mesh max-range) from the homing point (level it by hand first)",
                    self.toolhead()?[2]
                )));
            }
            Outcome::Fault(f) => {
                return Err(fail(
                    self,
                    format!("device fault {:?} on {:?} while probing", f.code, f.source),
                ));
            }
            Outcome::StopUnconfirmed(d) => {
                let names: Vec<String> = d.iter().map(|&i| self.dname(i)).collect();
                return Err(fail(
                    self,
                    format!(
                        "triggered, but no stop confirmed by device(s) {}",
                        names.join(", ")
                    ),
                ));
            }
            Outcome::StoppedAtDeadline => {
                return Err(fail(
                    self,
                    "motors still moving at the deadline; stopped by disarm".into(),
                ));
            }
        }
        self.note_step_lags("probe", &rep);
        // A motor device that ran late where the trigger tick cannot
        // account for it: the height at the trigger tick is not where the
        // nozzle was (K-793).
        if let Some(l) = rep.late_steps {
            return Err(probe_err(format!(
                "{}; the probe result is refused: probe again",
                l.reason(&self.dname(l.device))
            )));
        }
        // Checked above: a position at the trigger exists.
        Ok(self.toolhead_of(&at)?[2])
    }

    /// [`Inner::eddy_heights`] as the bed surface Z under the coil, with the
    /// correction in force (`crate::eddy_correction`).
    fn eddy_samples(
        &mut self,
        op: &str,
        t: &kiseki_config::probing::ProbingConfig,
    ) -> Result<Vec<f64>, MachineError> {
        let (z, read) = self.eddy_heights(op, t)?;
        Ok(read
            .into_iter()
            .map(|h| self.bed_under_coil(z, h))
            .collect())
    }

    /// `settle-ms`, then `samples` stationary readings of `dwell-ms` where
    /// the toolhead stands: its Z, and each reading's height by the plain
    /// calibration. Nothing moves. Refused on any error sample, any
    /// far sample, a height outside the calibrated range (the message
    /// contains [`OUT_OF_WINDOW`] and how far the bed at least lies from
    /// its height at the homing point), no samples.
    pub(crate) fn eddy_heights(
        &mut self,
        op: &str,
        t: &kiseki_config::probing::ProbingConfig,
    ) -> Result<(f64, Vec<f64>), MachineError> {
        self.wait_serviced(Duration::from_secs_f64(t.settle_ms / 1000.0))?;
        let z = self.toolhead()?[2];
        let (h_lo, h_hi) = self
            .eddy_probe
            .as_ref()
            .and_then(|p| p.map.as_ref())
            .map_or((0.0, 0.0), |m| (m.h_lo, m.h_hi));
        let mut samples = Vec::new();
        for _ in 0..t.samples {
            let m = match self.eddy_probe_measure(Duration::from_secs_f64(t.dwell_ms / 1000.0)) {
                Ok(m) => m,
                Err(MachineError::EddyProbe(e)) if e == "aborted" => {
                    self.probe_abort_point(op)?;
                    return Err(probe_err("aborted"));
                }
                Err(e @ MachineError::Faulted(_)) => return Err(e),
                Err(e) => return Err(probe_err(format!("reading at Z{z:.3}: {e}"))),
            };
            let bad = |why: &str| probe_err(format!("reading at Z{z:.3}: {m}: {why}"));
            if m.errors > 0 {
                return Err(bad("the probe reported errors"));
            }
            if m.far > 0 {
                return Err(bad(READS_FAR));
            }
            match m.height {
                Some(MapHeight::Height(v)) => samples.push(v),
                Some(MapHeight::BelowRange) => return Err(bad(&bed_too_high(z, h_lo))),
                Some(MapHeight::AboveRange) => return Err(bad(&bed_too_low(z, h_hi))),
                None => return Err(bad("not calibrated")),
            }
            self.probe_abort_point(op)?;
        }
        if samples.is_empty() {
            return Err(probe_err("no readings (probing samples 0)"));
        }
        Ok((z, samples))
    }
}

/// An eddy reading that is not a height: the coil sees no bed.
pub(crate) const READS_FAR: &str =
    "the probe reads far (amplitude-high): no bed seen under the coil";

/// An eddy reading at toolhead height `z` closer than the lowest
/// calibrated height `h_lo`.
pub(crate) fn bed_too_high(z: f64, h_lo: f64) -> String {
    format!(
        "the bed is very close: the bed there is more than {:.2} mm higher than at the homing point, {OUT_OF_WINDOW}: level it by hand first",
        z - h_lo
    )
}

/// An eddy reading at toolhead height `z` farther than the highest
/// calibrated height `h_hi`.
pub(crate) fn bed_too_low(z: f64, h_hi: f64) -> String {
    format!(
        "no bed in reach, or the bed there is more than {:.2} mm lower than at the homing point, {OUT_OF_WINDOW}: level it by hand first",
        h_hi - z
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_in_messages() {
        assert_eq!(mm(150.0), "150");
        assert_eq!(mm(25.000_000_000_004), "25");
        assert_eq!(mm(-0.0001), "0");
        assert_eq!(mm(12.5), "12.5");
        assert_eq!(mm(-3.125), "-3.125");
    }
}
