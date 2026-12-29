// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current Z eddy probe on the host (`docs/eddy-probe.md`): bring-up,
//! stationary readings, the calibration session (Z brought to the bed by
//! `force-move`, [`crate::Machine::force_move`]), and Z homing against
//! the eddy probe.
//!
//! The device only compares raw DATA with a raw threshold; every
//! conversion to frequency and height is here, through the calibration
//! map ([`kiseki_config::eddy_probe::FreqMap`]).
//!
//! Safety (a Z homing bug drives the nozzle into the bed): every refusal
//! is checked before motion, including a plausible start reading; the
//! approach is one continuous triggered move while the reading is far,
//! then triggered steps of at most 1 mm once a height is in range,
//! bounded with Z unhomed by the Z travel (or a tighter
//! `home-max-approach`) and with Z homed by a floor above the known bed,
//! and between steps the reading must show the bed approaching
//! (`docs/eddy-probe.md`, "Approach bounds"); an eddy probe
//! error or stale stream
//! during the approach stops the motors on the device (fw-core) and faults
//! the machine here; Z is set from a stationary reading after the stop,
//! which must agree with the trigger height. An approach that does not trigger faults the
//! machine (no automatic retry): the nozzle most likely reached the bed.

use crate::MachineError;
use crate::homing::{Approach, HomingReport, TrigErr};
use crate::kinematics::KinematicsModel;
use crate::machine::Inner;
use kiseki_config::Axis;
use kiseki_config::eddy_probe::{EddyProbeConfig as Cfg, FreqMap, MapHeight};
use kiseki_host::HostError;
use kiseki_host::trigger::Outcome;
use kiseki_proto::{
    EddyProbeChipId, EddyProbeReading, Fault, FaultCode, GroupError, TriggerCondition,
};
use std::path::PathBuf;
use std::time::Duration;

/// Stationary sampling time for homing and `eddy probe`, ms.
pub const READ_MS: u64 = 100;
/// After the approach stops, Z from the stationary reading must lie
/// within this much below the trigger height, mm (overshoot is about
/// speed x 8 ms; more means the reading or the stop is wrong).
pub const AGREE_BELOW: f64 = 0.5;
/// ... and this much above it, mm (noise and the conversion's mean).
pub const AGREE_ABOVE: f64 = 0.25;
/// When the arm finds the eddy probe already past the trigger height and Z
/// position is unknown: one lift of `home-trigger-height` plus this, mm
/// (3 mm on the Ender 3 example), then a fresh reading must be far.
pub const REARM_LIFT_MARGIN: f64 = 1.0;
/// Calibration: the sweep starts this far above its top point, so the top
/// point is approached downward too, mm.
pub const SWEEP_OVERSHOOT: f64 = 0.5;
pub use kiseki_config::eddy_probe::{
    HOMED_APPROACH_BELOW, HOMED_APPROACH_FLOOR, homed_approach_floor,
};

/// The approach moves in steps of at most this, mm (and at most half the
/// trigger height): between steps the host checks the reading
/// ([`approach_progress`]), and a stalled host leaves at most one step
/// queued on the device. (The far part before a height is in range is
/// one continuous move instead: [`approach_move`].)
pub const APPROACH_STEP_MAX: f64 = 1.0;
/// Once the reading is inside the calibrated range, each approach step of
/// `d` mm must lower the measured height by at least this times `d`.
pub const APPROACH_MIN_RATIO: f64 = 0.5;
/// ... and by at most this times `d` plus [`APPROACH_SLACK`]: a height
/// that falls much faster than the commanded steps means the steps are
/// longer than the config believes (a wrong `rotation-distance` or
/// microstep setting) and every millimetre bound is off by that factor.
pub const APPROACH_MAX_RATIO: f64 = 2.0;
/// Noise allowance of the upper ratio check, mm.
pub const APPROACH_SLACK: f64 = 0.1;
/// Stationary reading between approach steps, ms.
pub const STEP_READ_MS: u64 = 20;
/// Once the reading is in range, less approach than this left (to the
/// homed floor or of the unhomed bound) counts as none, mm: the progress
/// check wants the height to fall by [`APPROACH_MIN_RATIO`] of the step,
/// which a step of a few microsteps cannot show against the reading's
/// noise, so such a step would end as "stuck" instead of the bound's fault
/// (K-488). Before the reading is in range the far move is not judged step
/// by step and one Z microstep is the limit.
pub const APPROACH_MIN_STEP: f64 = 0.05;

/// Whether `left` mm of approach is too little to take another step:
/// below one Z microstep (`z_microstep`, mm), or below
/// [`APPROACH_MIN_STEP`] once the reading is in range (`in_range`).
pub fn approach_exhausted(left: f64, z_microstep: f64, in_range: bool) -> bool {
    let judge = if in_range {
        APPROACH_MIN_STEP.max(z_microstep)
    } else {
        z_microstep
    };
    left < judge
}

/// The approach step for trigger height `trig`, mm, far from the
/// trigger height.
pub fn approach_step(trig: f64) -> f64 {
    APPROACH_STEP_MAX.min(trig / 2.0)
}

/// The approach step after the last in-range height `prev`, mm: the
/// normal [`approach_step`], but at most a third of the trigger height
/// once `prev` lies within two normal steps of the trigger height. A
/// reading that freezes during a step can pass that step's check (the
/// step really moved it) and let one more step run blind; with the near
/// steps of `trig / 3` the nozzle then still stops at least `trig / 2`
/// above the bed (`docs/eddy-probe.md`, "Approach bounds": worst case
/// `trig - 1.5 x trig / 3`).
pub fn approach_step_at(trig: f64, prev: Option<f64>) -> f64 {
    let s = approach_step(trig);
    match prev {
        Some(p) if p < trig + 2.0 * s => s.min(trig / 3.0),
        _ => s,
    }
}

/// Probe Z homing in place (no `xy-position`; user decision 2026-12-02):
/// the coil, at the toolhead X/Y `nozzle` plus the probe `offset`, must
/// lie inside the X and Y limits; else a refusal naming both (nothing is
/// moved into bounds).
pub fn coil_in_limits(
    nozzle: (f64, f64),
    offset: (f64, f64),
    xlim: (f64, f64),
    ylim: (f64, f64),
) -> Result<(), String> {
    coil_check(nozzle, offset, xlim, ylim, false)
}

/// [`coil_in_limits`], worded for `xy_unhomed`: X and Y moved earlier in
/// the same homing (a bare `G28` homing in place at the X/Y home corner),
/// so the failure has just unhomed every axis and a `G1` alone would be
/// refused: the advice names `G28 X Y` first.
pub(crate) fn coil_check(
    nozzle: (f64, f64),
    offset: (f64, f64),
    xlim: (f64, f64),
    ylim: (f64, f64),
    xy_unhomed: bool,
) -> Result<(), String> {
    let (cx, cy) = (nozzle.0 + offset.0, nozzle.1 + offset.1);
    if (xlim.0..=xlim.1).contains(&cx) && (ylim.0..=ylim.1).contains(&cy) {
        return Ok(());
    }
    // A toolhead position that puts the coil over the middle of the X/Y
    // limits (clamped so the toolhead itself stays inside them).
    let mid = |l: (f64, f64), o: f64| ((l.0 + l.1) / 2.0 - o).clamp(l.0, l.1);
    let (sx, sy) = (mid(xlim, offset.0), mid(ylim, offset.1));
    let at = format!(
        "the eddy probe coil is at X{cx:.2} Y{cy:.2} (toolhead X{:.2} Y{:.2} plus offset X{} Y{}), outside the X/Y limits X{}..{} Y{}..{}; Z did not move",
        nozzle.0, nozzle.1, offset.0, offset.1, xlim.0, xlim.1, ylim.0, ylim.1
    );
    Err(if xy_unhomed {
        format!(
            "{at}. X and Y moved in this homing, so every axis is unhomed now. Without `xy-position` Z homes where the toolhead is, and a homing of X, Y and Z together leaves it at the X/Y home corner: home X and Y (`G28 X Y`), move the toolhead so the coil is over the bed (for example `G1 X{sx:.1} Y{sy:.1}`), then home Z (`G28 Z`); or set `xy-position` in the Z homing block"
        )
    } else {
        format!(
            "homing z: {at}. Without `xy-position` Z homes where the toolhead is (after homing X and Y it is at their home corner): move the toolhead so the coil is over the bed first (for example `G1 X{sx:.1} Y{sy:.1}`), then home Z; or set `xy-position` in the Z homing block"
        )
    })
}

/// The unhomed approach bound, mm: the full Z travel `full_travel`
/// (axis travel plus a margin), or the configured `home-max-approach`
/// when that is smaller (user decision 2026-12-02: no 10 mm default).
pub fn unhomed_approach_bound(max_approach: Option<f64>, full_travel: f64) -> f64 {
    max_approach.map_or(full_travel, |m| m.min(full_travel))
}

/// The range entry height for trigger height `trig` and a calibration
/// whose top is `h_hi`, mm: the far move's trigger, strictly between the
/// two (1 mm below the top, or halfway when the range above the trigger
/// is narrower than 2 mm). The far move stops there; the checked steps
/// start from the reading after that stop.
pub fn approach_entry(trig: f64, h_hi: f64) -> f64 {
    kiseki_config::eddy_probe::range_entry(trig, h_hi)
}

/// The next approach move, mm, with `left` mm of the bound left: while
/// the reading is far or above the calibrated range (`prev` is `None`),
/// one continuous triggered move over all of `left` (the device trigger
/// ends it at the range entry height, [`approach_entry`];
/// `docs/eddy-probe.md`, "Approach bounds"); once a height is in range, the checked steps of
/// [`approach_step_at`].
pub fn approach_move(trig: f64, prev: Option<f64>, left: f64) -> f64 {
    match prev {
        None => left,
        Some(_) => approach_step_at(trig, prev).min(left),
    }
}

/// A `StopUnconfirmed` approach step whose trigger came when every member
/// had already finished its step: the position at the trigger tick is the
/// planned end and that is where each motor is, so there was nothing left
/// to stop (`docs/eddy-probe.md`, "Approach bounds"). A motor stopped
/// short, or a trigger before the last sample of any member's step (the
/// motor ran on to its end), is not this case.
pub(crate) fn every_motor_finished_before_the_trigger(
    rep: &kiseki_host::trigger::TriggeredReport,
) -> bool {
    matches!(rep.outcome, Outcome::StopUnconfirmed(_))
        && !rep.motors.is_empty()
        && rep
            .motors
            .iter()
            .all(|m| m.final_position == m.planned_end && m.at_trigger == Some(m.planned_end))
}

/// Whether a move ended at (or past) the range entry height, so the
/// stationary reading and the checked steps follow: only for the far move
/// (armed at the entry height, not the trigger height), when its entry
/// trigger fired, the reading was past the entry at arm, or the trigger
/// came with every motor already at rest at the end of the move
/// ([`every_motor_finished_before_the_trigger`]; review ksk-k3gr finding
/// 3: that case is the entry height, not the trigger height).
pub(crate) fn far_move_entered(
    far_move: bool,
    rep: &kiseki_host::trigger::TriggeredReport,
) -> bool {
    far_move
        && (matches!(rep.outcome, Outcome::Triggered | Outcome::AlreadyTriggered)
            || every_motor_finished_before_the_trigger(rep))
}

/// What a reading between approach steps says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    /// Above the calibrated range or far: no height yet.
    Far,
    /// A height inside the range, above the trigger height, mm.
    InRange(f64),
    /// At or past the trigger height (the device did not stop because the
    /// step ended between samples): the stationary check decides.
    Arrived,
}

/// The progress check between approach steps (`docs/eddy-probe.md`,
/// "Approach bounds"): `prev` is the last in-range height (if any),
/// `now` the reading after a step of `moved` mm down. Once in range the
/// height must fall by at least [`APPROACH_MIN_RATIO`] x `moved` per
/// step and by at most [`APPROACH_MAX_RATIO`] x `moved` +
/// [`APPROACH_SLACK`], and may not go back to far.
pub fn approach_progress(
    prev: Option<f64>,
    now: MapHeight,
    moved: f64,
    trig: f64,
) -> Result<Progress, String> {
    match now {
        MapHeight::BelowRange => Ok(Progress::Arrived),
        MapHeight::Height(h) if h <= trig => Ok(Progress::Arrived),
        MapHeight::AboveRange => match prev {
            Some(p) => Err(format!(
                "the eddy probe read {p:.3} mm, then far after moving {moved:.3} mm toward the bed: the reading does not follow the bed"
            )),
            None => Ok(Progress::Far),
        },
        MapHeight::Height(h) => {
            if let Some(p) = prev
                && p - h < APPROACH_MIN_RATIO * moved
            {
                return Err(format!(
                    "the eddy probe read {p:.3} mm, then {h:.3} mm after moving {moved:.3} mm toward the bed (expected at least {:.3} mm less): the reading is stuck or does not follow the bed",
                    APPROACH_MIN_RATIO * moved
                ));
            }
            if let Some(p) = prev
                && p - h > APPROACH_MAX_RATIO * moved + APPROACH_SLACK
            {
                return Err(format!(
                    "the eddy probe read {p:.3} mm, then {h:.3} mm after moving {moved:.3} mm toward the bed (expected at most {:.3} mm less): Z moves farther than commanded (check the Z `rotation-distance` and microsteps) or the calibration is wrong",
                    APPROACH_MAX_RATIO * moved + APPROACH_SLACK
                ));
            }
            Ok(Progress::InRange(h))
        }
    }
}

/// Is a start reading plausible for the calibration `map`? Far
/// (amplitude-high) is; a frequency is when it lies within one calibrated
/// span (`f_hi - f_lo`) beyond either end of the calibrated range. Far
/// outside it (another coil, a wrong `reference-clock`, dividers or
/// saved calibration, a broken coil) the map's heights mean nothing.
pub fn plausible_start(m: &EddyProbeMeasurement, map: &FreqMap) -> Result<(), String> {
    if m.samples == 0 {
        return Ok(());
    }
    let span = map.f_hi - map.f_lo;
    let (lo, hi) = (map.f_lo - span, map.f_hi + span);
    if !(lo..=hi).contains(&m.freq) {
        return Err(format!(
            "the eddy probe reads {:.0} Hz, outside the plausible {lo:.0}..{hi:.0} Hz for its calibration ({:.0}..{:.0} Hz over {:.2}..{:.2} mm): check `reference-clock`, the dividers, the coil and the saved calibration (`ks eddy start` again)",
            m.freq, map.f_lo, map.f_hi, map.h_lo, map.h_hi
        ));
    }
    Ok(())
}

/// A hop shorter than this does not show whether the reading follows it, mm.
const HOP_JUDGED: f64 = 0.5;

/// Whether the reading `now` follows a hop of `up` mm from the height
/// `seen`: out of the range upwards, or higher by at least
/// [`APPROACH_MIN_RATIO`] of the hop.
pub fn hop_followed(seen: f64, now: MapHeight, up: f64) -> bool {
    match now {
        MapHeight::AboveRange => true,
        MapHeight::BelowRange => false,
        MapHeight::Height(v) => v - seen >= APPROACH_MIN_RATIO * up,
    }
}

/// The eddy probe at run time.
#[derive(Debug, Clone)]
pub(crate) struct EddyProbeRt {
    pub cfg: Cfg,
    /// Configuration result at bring-up (the chip ids or why not).
    pub ready: Result<EddyProbeChipId, String>,
    /// The calibration in force (from the file at load, or a new run).
    pub map: Option<FreqMap>,
    /// Why there is none.
    pub problem: Option<String>,
    /// A calibration session is open.
    pub session: Option<Session>,
    /// The device shares the eddy probe bus's DMA channels with its
    /// accelerometer (the STM32F103 toolhead with both, K-553): the
    /// eddy probe samples only while its stream is on or an eddy trigger
    /// is armed, so every eddy operation holds the stream on
    /// ([`Inner::eddy_hold`]).
    pub shares_dma: bool,
    /// Nested holds open ([`Inner::eddy_hold`]).
    pub held: u32,
}

/// The stream decimation of a hold ([`Inner::eddy_hold`]): every 65 535th
/// sample, so a hold costs the link next to nothing.
const HOLD_DECIMATE: u16 = u16::MAX;

/// A calibration session.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Session {
    /// Z was homed when the session started (reported in the session
    /// info; `start` unhomes Z).
    pub z_known: bool,
}

/// Where the nozzle goes after the calibration sweep when Z has no homing, mm.
const SWEEP_LIFT: f64 = 3.0;

/// The Z targets of the calibration sweep from the accepted Z = 0: first
/// up to the top point plus [`SWEEP_OVERSHOOT`], then every point from the
/// top down to exactly 0 (each one approached downward, the direction of
/// homing's stop, so screw backlash is taken up the same way). Nothing is
/// ever below 0 (the paper height). `zmax`: the axis limit.
pub fn sweep_plan(height: f64, step: f64, zmax: f64) -> Vec<f64> {
    let top = height.min(zmax - SWEEP_OVERSHOOT).max(0.0);
    let n = (top / step).floor() as usize;
    let mut v = Vec::with_capacity(n + 2);
    v.push(top + SWEEP_OVERSHOOT);
    if (top - n as f64 * step).abs() > 1e-9 {
        v.push(top);
    }
    for i in (0..=n).rev() {
        v.push(i as f64 * step);
    }
    v
}

/// The lift after the arm found the eddy probe already past the trigger: with
/// Z's position known (`known_z`, Z homed before this homing), at most
/// `2 x retract` but never above `zmax` (refused when there is no room);
/// unknown, one blind lift of `trigger + REARM_LIFT_MARGIN`.
pub fn rearm_lift(
    known_z: Option<f64>,
    zmax: f64,
    retract: f64,
    trigger: f64,
) -> Result<f64, String> {
    match known_z {
        Some(z) => {
            let d = (2.0 * retract).min(zmax - z);
            if d < 0.1 {
                Err(format!(
                    "the eddy probe reads past the trigger height at Z{z:.2}, at the top of the Z axis: check the eddy-probe"
                ))
            } else {
                Ok(d)
            }
        }
        None => Ok(trigger + REARM_LIFT_MARGIN),
    }
}

/// A stationary eddy probe reading.
#[derive(Debug, Clone)]
pub struct EddyProbeMeasurement {
    /// Error-free samples averaged.
    pub samples: usize,
    /// Samples with an error (any error fails homing and calibration).
    pub errors: usize,
    /// Tolerated "far" samples (amplitude-high, `far-flags`): no value;
    /// a reading with any is "far" (above the range) and never a height.
    pub far: usize,
    /// The first error seen.
    pub first_error: Option<EddyProbeReading>,
    /// Mean DATA.
    pub data: f64,
    /// Mean sensor frequency, Hz.
    pub freq: f64,
    /// Standard deviation of the frequency over the samples, Hz.
    pub freq_std: f64,
    /// Through the calibration, if there is one: the plain height, without
    /// the correction of a homing tap (`crate::eddy_correction`).
    pub height: Option<MapHeight>,
}

impl std::fmt::Display for EddyProbeMeasurement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:.1} Hz (± {:.1} Hz, {} samples, DATA {:.0})",
            self.freq, self.freq_std, self.samples, self.data
        )?;
        if self.far > 0 {
            write!(
                f,
                ", {} FAR (amplitude-high: coil far from metal)",
                self.far
            )?;
        }
        match self.height {
            _ if self.far > 0 => write!(
                f,
                ", FAR (amplitude-high): no height; near the bed this means the eddy probe does not see it and homing would not trigger"
            )?,
            Some(MapHeight::Height(h)) => write!(f, ", height {h:.4} mm")?,
            Some(MapHeight::BelowRange) => {
                write!(f, ", BELOW the calibrated range (very close to the bed)")?
            }
            Some(MapHeight::AboveRange) => write!(f, ", above the calibrated range")?,
            None => write!(f, ", not calibrated")?,
        }
        if self.errors > 0 {
            write!(f, "; {} ERRORS (first {:?})", self.errors, self.first_error)?;
        }
        Ok(())
    }
}

/// Result of a calibration run.
#[derive(Debug, Clone)]
pub struct EddyProbeCalibrationReport {
    /// The map (also in force now).
    pub map: FreqMap,
    /// Fit warnings.
    pub warnings: Vec<String>,
    /// Where it was written: the config's saved data.
    pub file: PathBuf,
}

/// EddyProbe status for display.
#[derive(Debug, Clone)]
pub struct EddyProbeStatus {
    /// Name.
    pub name: String,
    /// Configured at bring-up (chip ids) or why not.
    pub ready: Result<EddyProbeChipId, String>,
    /// The calibration in force, or why there is none.
    pub calibration: Result<FreqMap, String>,
    /// The correction in force since a homing tap.
    pub correction: Option<crate::EddyCorrection>,
    /// A calibration session is open.
    pub session: bool,
    /// A reading now (if the eddy probe is ready).
    pub reading: Option<Result<EddyProbeMeasurement, String>>,
    /// Its height with the correction, mm; `None` without either.
    pub corrected: Option<f64>,
    /// The device's poll timing over that reading (since the previous
    /// status; `kiseki/eddy-probe/stats`, ksk-yr89), if the eddy probe is ready.
    pub eddy_polls: Option<Result<kiseki_proto::EddyProbeStats, String>>,
}

/// The eddy probe's calibration state from memory
/// ([`crate::Machine::eddy_probe_session`]).
#[derive(Debug, Clone)]
pub struct EddyProbeSessionInfo {
    /// Name.
    pub name: String,
    /// Configured at bring-up, or why not.
    pub ready: Result<(), String>,
    /// The calibration in force, or why there is none.
    pub calibration: Result<FreqMap, String>,
    /// The correction in force since a homing tap.
    pub correction: Option<crate::EddyCorrection>,
    /// The settings of the tap; `None`: the probe has no `tap` block.
    pub tap: Option<kiseki_config::eddy_tap::TapConfig>,
    /// The tap of the last homing of Z, if that was by tap.
    pub tap_homed: Option<crate::TapPoint>,
    /// `None`: no session; `Some(z_known)`: a session is open (Z was
    /// homed when it started).
    pub session: Option<bool>,
}

/// One point of the calibration sweep (the progress callback of
/// [`crate::Machine::eddy_probe_calibrate_accept_with`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SweepEvent {
    /// Sampled points done (1-based once a point is measured).
    pub index: usize,
    /// Points to sample in total.
    pub total: usize,
    /// The point's Z, mm from the accepted Z = 0.
    pub z: f64,
    /// Its mean frequency, Hz.
    pub freq: f64,
}

/// The wire configuration of `p` for a device ticking at `rate` Hz.
pub(crate) fn wire_config(p: &Cfg, rate: f64) -> kiseki_proto::EddyProbeConfig {
    let t_c = p.conversion_s();
    let ticks = |s: f64| (s * rate).round().clamp(1.0, f64::from(u32::MAX >> 1)) as u32;
    kiseki_proto::EddyProbeConfig {
        eddy_probe: 0,
        bus: p.wire_bus(),
        bus_mode: kiseki_proto::EddyProbeBusMode {
            khz: p.i2c_khz,
            internal_pull_ups: p.i2c_internal_pull_ups,
        }
        .code(),
        address: p.address,
        channel: p.channel,
        rcount: p.rcount(),
        settlecount: p.settlecount(),
        clock_dividers: p.clock_dividers(),
        idrive: p.drive_current,
        clock: match p.clock {
            kiseki_config::eddy_probe::ClockSource::External => {
                kiseki_proto::EddyProbeClock::External
            }
            kiseki_config::eddy_probe::ClockSource::Internal => {
                kiseki_proto::EddyProbeClock::Internal
            }
        },
        deglitch: p.deglitch,
        // Half a conversion plus half the firmware's poll (1 ms at 400 kHz,
        // 2 ms at 100 kHz).
        sample_offset_ticks: ticks(t_c / 2.0 + p.poll_s() / 2.0),
        // Four conversions plus 10 ms of task and batch slack: at 5 mm/s
        // that is at most about 0.13 mm of blind travel before the device
        // stops on a stalled eddy probe.
        stale_ticks: ticks(4.0 * t_c + 0.010).max(ticks(0.001)),
        far_status: p.far_status,
    }
}

impl EddyProbeRt {
    /// Configure the eddy probe on its device (bring-up). A failure is kept
    /// (and reported as a warning), not fatal: the machine runs, Z homing
    /// with the eddy probe refuses.
    pub(crate) fn connect<L: kiseki_link::BlockingLink>(
        cfg: &kiseki_config::PrinterConfig,
        devs: &mut [kiseki_host::trigger::Device<L>],
        warnings: &mut Vec<String>,
    ) -> Option<EddyProbeRt>
    where
        L::Error: std::fmt::Debug,
    {
        let p = cfg.eddy_probe.clone()?;
        let d = &mut devs[p.device];
        let wire = wire_config(&p, f64::from(d.info.caps.tick_rate_hz.max(1)));
        let ready = d
            .client
            .configure_eddy_probe(&wire)
            .map_err(|e| e.to_string());
        if let Err(e) = &ready {
            warnings.push(format!(
                "eddy probe `{}` on device `{}`: {e}; Z homing with the eddy probe is refused",
                p.name, cfg.devices[p.device].name
            ));
        }
        let problem = match &p.calibration_problem {
            None => None,
            Some(kiseki_config::eddy_probe::CalibrationProblem::Missing) => Some(format!(
                "not calibrated (no calibration of it in the config or in {}, or one skipped because the chip settings changed: see the config warnings): run `ks eddy start`",
                cfg.saved_data.display()
            )),
            Some(kiseki_config::eddy_probe::CalibrationProblem::Mismatch {
                saved,
                config,
                origin,
            }) => Some(format!(
                "the calibration at {origin} was made with other chip settings (saved: {saved}; config: {config}): run `ks eddy start` again"
            )),
        };
        // The STM32F103 image with the accelerometer too shares their DMA
        // channels (K-553): the device says so, whatever the config.
        let shares_dma = d.info.caps.sensor_dma_shared;
        Some(EddyProbeRt {
            map: p.calibration.clone(),
            cfg: p,
            ready,
            problem,
            session: None,
            shares_dma,
            held: 0,
        })
    }
}

/// The wait after a hold turns the eddy stream on, before an eddy trigger
/// may be armed: an accelerometer stream stopped just before gives the
/// shared channels back within
/// [`kiseki_proto::accel_timing::RELEASE_LAG_US`] (the device task's own
/// bound, tested there); then the eddy task notices the hold within a
/// poll, opens the bus and reads the conversion the chip kept making: two
/// polls and two conversions, with 5 ms of slack.
pub(crate) fn hold_settle(p: &kiseki_config::eddy_probe::EddyProbeConfig) -> Duration {
    Duration::from_micros(u64::from(kiseki_proto::accel_timing::RELEASE_LAG_US))
        + Duration::from_secs_f64(2.0 * p.conversion_s() + 2.0 * p.poll_s())
        + Duration::from_millis(5)
}

impl Inner {
    fn eddy_probe_ref(&self) -> Result<&EddyProbeRt, MachineError> {
        // The config's rule, the one the API's `capabilities.eddy_calibration`
        // reports.
        kiseki_config::capabilities::eddy_calibration(&self.cfg).map_err(MachineError::Refused)?;
        self.eddy_probe
            .as_ref()
            .ok_or_else(|| MachineError::Refused("the config has no `eddy probe`".into()))
    }

    fn eddy_probe_ready(&self) -> Result<&EddyProbeRt, MachineError> {
        let p = self.eddy_probe_ref()?;
        if let Err(e) = &p.ready {
            return Err(MachineError::Refused(format!(
                "eddy probe `{}` is not working ({e}); fix it and restart",
                p.cfg.name
            )));
        }
        Ok(p)
    }

    /// Hold the eddy probe sampling on a device that shares its DMA
    /// channels with the accelerometer (K-553, user decision 2026-12-09:
    /// one sensor at a time): the first hold turns the eddy stream on
    /// ([`HOLD_DECIMATE`]) and waits until the device has a fresh sample
    /// (an eddy trigger is armed only on one); nested holds only count.
    /// Every hold is paired with [`Inner::eddy_release`]. A no-op on every
    /// other device (the eddy probe samples whenever it is configured).
    /// The device refuses the stream while its accelerometer measures:
    /// the error names it.
    pub(crate) fn eddy_hold(&mut self) -> Result<(), MachineError> {
        let Some(p) = self.eddy_probe.as_mut() else {
            return Ok(());
        };
        if !p.shares_dma {
            return Ok(());
        }
        p.held += 1;
        if p.held > 1 {
            return Ok(());
        }
        let d = p.cfg.device;
        let settle = hold_settle(&p.cfg);
        let on = self.devs[d].client.eddy_probe_stream(0, HOLD_DECIMATE);
        if let Err(e) = on {
            if let Some(p) = self.eddy_probe.as_mut() {
                p.held = 0;
            }
            return Err(MachineError::Device {
                device: self.dname(d),
                source: e,
            });
        }
        if let Err(e) = self.wait_serviced(settle) {
            self.eddy_release();
            return Err(e);
        }
        Ok(())
    }

    /// End a hold ([`Inner::eddy_hold`]): the last one turns the stream
    /// off, which lets the device's accelerometer run. A device that does
    /// not answer keeps the stream until the host is lost (the device
    /// then ends it itself).
    pub(crate) fn eddy_release(&mut self) {
        let Some(p) = self.eddy_probe.as_mut() else {
            return;
        };
        if !p.shares_dma || p.held == 0 {
            return;
        }
        p.held -= 1;
        if p.held == 0 {
            let d = p.cfg.device;
            let _ = self.devs[d].client.eddy_probe_stream(0, 0);
        }
    }

    /// The eddy stream's decimation between measurements: a hold's while
    /// one is open, else off.
    pub(crate) fn eddy_stream_idle(&self) -> u16 {
        match &self.eddy_probe {
            Some(p) if p.shares_dma && p.held > 0 => HOLD_DECIMATE,
            _ => 0,
        }
    }

    /// Wait `d` with the machine serviced (host-loss timers, thermal).
    pub(crate) fn wait_serviced(&mut self, d: Duration) -> Result<(), MachineError> {
        let clk = self.clock();
        let start = clk.now();
        loop {
            if let Err(l) = self.service(&[]) {
                return Err(self.fault_lost(l));
            }
            let left = d.saturating_sub(clk.elapsed(start));
            if left.is_zero() {
                return Ok(());
            }
            clk.sleep(left.min(Duration::from_millis(2)));
        }
    }

    /// A stationary reading over `dwell`: samples whose whole conversion
    /// lies after the call are averaged.
    pub(crate) fn eddy_probe_measure(
        &mut self,
        dwell: Duration,
    ) -> Result<EddyProbeMeasurement, MachineError> {
        // Not ready: refused before anything goes to the device.
        self.eddy_probe_ready()?;
        self.eddy_hold()?;
        let r = self.eddy_probe_measure_held(dwell);
        self.eddy_release();
        r
    }

    fn eddy_probe_measure_held(
        &mut self,
        dwell: Duration,
    ) -> Result<EddyProbeMeasurement, MachineError> {
        let p = self.eddy_probe_ready()?.clone();
        let d = p.cfg.device;
        let dname = self.dname(d);
        let dev_err = |e: HostError| MachineError::Device {
            device: dname.clone(),
            source: e,
        };
        let clk = self.clock();
        let t_c = p.cfg.conversion_s();
        let rate = f64::from(self.devs[d].info.caps.tick_rate_hz.max(1));
        let _ = self.devs[d].client.take_eddy_probe();
        let dec = p.cfg.stream_decimate();
        self.devs[d]
            .client
            .eddy_probe_stream(0, dec)
            .map_err(dev_err)?;
        let start = clk.now();
        let from = self.devs[d].clock.tick_at(start) + (t_c * rate).ceil() as u64;
        let to = from + (dwell.as_secs_f64() * rate) as u64;
        // A batch leaves the device at most every EDDY_PROBE_BATCH_MIN_MS.
        let until = dwell
            + Duration::from_secs_f64(t_c * f64::from(dec))
            + Duration::from_millis(2 * u64::from(kiseki_proto::EDDY_PROBE_BATCH_MIN_MS) + 10);
        let mut readings: Vec<EddyProbeReading> = Vec::new();
        let r = loop {
            if self.abort.load(std::sync::atomic::Ordering::Relaxed) {
                break Err(MachineError::EddyProbe("aborted".into()));
            }
            if let Err(l) = self.service(&[]) {
                let e = self.fault_lost(l);
                break Err(e);
            }
            let now = clk.now();
            let dv = &mut self.devs[d];
            if let Err(e) = dv.client.pump(Duration::ZERO) {
                break Err(dev_err(e));
            }
            for b in dv.client.take_eddy_probe() {
                for s in b.samples.iter().take(usize::from(b.count)) {
                    let t = dv.clock.extend_near(s.tick, now);
                    if t >= from && t <= to {
                        readings.push(s.reading);
                    }
                }
            }
            if clk.elapsed(start) >= until {
                break Ok(());
            }
            clk.sleep(Duration::from_millis(2));
        };
        let idle = self.eddy_stream_idle();
        let off = self.devs[d].client.eddy_probe_stream(0, idle);
        r?;
        off.map_err(dev_err)?;
        let good: Vec<f64> = readings
            .iter()
            .filter_map(|r| r.value())
            .map(f64::from)
            .collect();
        let is_far = |r: &EddyProbeReading| matches!(r, EddyProbeReading::Far(_));
        let far = readings.iter().filter(|r| is_far(r)).count();
        let errors = readings.len() - good.len() - far;
        let first_error = readings
            .iter()
            .copied()
            .find(|r| r.value().is_none() && !is_far(r));
        if good.is_empty() && far > 0 {
            return Ok(EddyProbeMeasurement {
                samples: 0,
                errors,
                far,
                first_error,
                data: 0.0,
                freq: 0.0,
                freq_std: 0.0,
                height: p.map.as_ref().map(|_| MapHeight::AboveRange),
            });
        }
        if good.is_empty() {
            return Err(MachineError::EddyProbe(format!(
                "no eddy probe sample in {} ms ({} errors{}): is the eddy probe sampling?{}",
                dwell.as_millis(),
                errors,
                first_error.map_or(String::new(), |e| format!(", first {e:?}")),
                match first_error {
                    Some(EddyProbeReading::Status(w))
                        if w & kiseki_proto::EDDY_PROBE_STATUS_AHE != 0 =>
                        " (amplitude-high: the coil is far from metal; `far-flags \"amplitude-high\"` tolerates it as far)",
                    _ => "",
                }
            )));
        }
        let n = good.len() as f64;
        let data = good.iter().sum::<f64>() / n;
        let k = p.cfg.freq_of_data(1 << 20) / f64::from(1u32 << 20);
        let freq = data * k;
        let var = good.iter().map(|v| (v * k - freq).powi(2)).sum::<f64>() / n;
        Ok(EddyProbeMeasurement {
            samples: good.len(),
            errors,
            far,
            first_error,
            data,
            freq,
            freq_std: var.sqrt(),
            // Any far sample: far (never a height from a mixed reading).
            height: p.map.as_ref().map(|m| {
                if far > 0 {
                    MapHeight::AboveRange
                } else {
                    m.height(freq)
                }
            }),
        })
    }

    /// Status (with a reading when the eddy probe works).
    pub(crate) fn eddy_probe_status(&mut self) -> Result<EddyProbeStatus, MachineError> {
        let p = self.eddy_probe_ref()?.clone();
        let reading = p.ready.is_ok().then(|| {
            self.eddy_probe_measure(Duration::from_millis(READ_MS))
                .map_err(|e| e.to_string())
        });
        let eddy_polls = p.ready.is_ok().then(|| {
            self.devs[p.cfg.device]
                .client
                .eddy_probe_stats(0)
                .map_err(|e| e.to_string())
        });
        Ok(EddyProbeStatus {
            name: p.cfg.name.clone(),
            ready: p.ready.clone(),
            calibration: p
                .map
                .clone()
                .ok_or_else(|| p.problem.clone().unwrap_or_default()),
            correction: self.eddy_correction(),
            session: p.session.is_some(),
            corrected: reading
                .as_ref()
                .and_then(|r| self.eddy_shown_height(r.as_ref().ok()?)),
            reading,
            eddy_polls,
        })
    }

    /// Set axis `axis`'s position to `value` where the motors stand
    /// (every motor of the axis moves only this axis: Z), each motor
    /// through its constant share along the axis; no toolhead position is
    /// needed. Refused, with nothing changed, when a motor lacks a share
    /// (config validation refuses such a kinematics for a homing axis).
    pub(crate) fn set_axis_here(&mut self, axis: Axis, value: f64) -> Result<(), MachineError> {
        let shares = (0..self.motors.len())
            .map(|i| self.axis_share(i, axis))
            .collect::<Result<Vec<f64>, String>>()
            .map_err(|m| MachineError::Refused(format!("setting {axis}: {m}")))?;
        self.reference_lost(
            crate::references::Which::Axis(axis),
            crate::MotorChange::Homed,
        );
        for (m, c) in self.motors.iter_mut().zip(shares) {
            if c != 0.0 {
                m.offset_mm += c * value - m.mm();
            }
        }
        Ok(())
    }

    // ---------------------------------------------------------- calibration

    /// Open a calibration session: X and Y homed, move to the calibration
    /// X/Y; Z becomes unhomed (the user force-moves it to the bed, then `accept`).
    pub(crate) fn eddy_probe_cal_begin(&mut self) -> Result<EddyProbeMeasurement, MachineError> {
        let p = self.eddy_probe_ready()?.clone();
        if !(self.homed[0] && self.homed[1]) {
            return Err(MachineError::Refused(
                "eddy probe calibration: home X and Y first (`home x y`)".into(),
            ));
        }
        // `calibration-xy` is where the coil goes.
        let (x, y) = p.cfg.calibration_xy;
        let (x, y) = (x - p.cfg.offset.0, y - p.cfg.offset.1);
        if !p.cfg.calibrate.height.is_finite() {
            return Err(MachineError::Refused(
                "eddy probe calibration: bad height".into(),
            ));
        }
        kiseki_config::saved_data::check_writable(&self.cfg.saved_data)
            .map_err(|e| MachineError::Refused(format!("eddy probe calibration: {e}")))?;
        let cur = self.toolhead()?;
        let k = self.cfg.kinematics;
        self.move_toolhead(
            cur,
            [x, y, cur[2]],
            k.max_velocity,
            None,
            [true, true, false],
        )?;
        let z_known = self.homed[2];
        self.homed[2] = false;
        if let Some(pr) = self.eddy_probe.as_mut() {
            pr.session = Some(Session { z_known });
        }
        self.eddy_probe_measure(Duration::from_millis(READ_MS))
    }

    /// A calibration session is open.
    pub(crate) fn eddy_probe_session_open(&self) -> bool {
        self.eddy_probe
            .as_ref()
            .is_some_and(|p| p.session.is_some())
    }

    /// Refuse an operation that moves X or Y (`moves_xy`) while a
    /// calibration session is open: `accept` sweeps Z at the current X/Y,
    /// so the coil must stay where `start` put it (DECIDED 2026-12-02).
    pub(crate) fn eddy_probe_refuse_xy(
        &self,
        op: &str,
        moves_xy: bool,
    ) -> Result<(), MachineError> {
        if moves_xy && self.eddy_probe_session_open() {
            return Err(MachineError::Refused(format!(
                "{op}: an eddy probe calibration session is open and X/Y must stay at the calibration point (`ks eddy accept` or `abort` first)"
            )));
        }
        Ok(())
    }

    /// The session, read from memory (no device access).
    pub(crate) fn eddy_probe_session_info(&self) -> Option<EddyProbeSessionInfo> {
        let p = self.eddy_probe.as_ref()?;
        Some(EddyProbeSessionInfo {
            name: p.cfg.name.clone(),
            ready: p.ready.as_ref().map(|_| ()).map_err(Clone::clone),
            calibration: p
                .map
                .clone()
                .ok_or_else(|| p.problem.clone().unwrap_or_else(|| "not calibrated".into())),
            correction: self.eddy_correction(),
            tap: p.cfg.tap,
            tap_homed: self.tap_homed.clone(),
            session: p.session.map(|s| s.z_known),
        })
    }

    /// End a calibration session without a result.
    pub(crate) fn eddy_probe_cal_abort(&mut self) {
        if let Some(p) = self.eddy_probe.as_mut() {
            p.session = None;
        }
    }

    /// Accept the current position as Z = 0, sweep, lift the nozzle off the
    /// bed, fit, write the file.
    pub(crate) fn eddy_probe_cal_accept(
        &mut self,
        progress: &mut dyn FnMut(&SweepEvent),
    ) -> Result<EddyProbeCalibrationReport, MachineError> {
        let p = self.eddy_probe_ready()?.clone();
        if p.session.is_none() {
            return Err(MachineError::Refused(
                "no calibration session (`ks eddy start`)".into(),
            ));
        }
        // Whatever happens next, the session is over.
        self.eddy_probe_cal_abort();
        let r = self.set_axis_here(Axis::Z, 0.0).and_then(|()| {
            let points = self.eddy_probe_sweep(&p, progress);
            // Off the bed also when a reading failed.
            let up = self.eddy_probe_sweep_lift(&p);
            let points = match (points, up) {
                (Ok(p), Ok(())) => p,
                (Err(e), Ok(())) | (_, Err(e @ MachineError::Faulted(_))) => return Err(e),
                (r, Err(up)) => {
                    let why = r.err().map_or(String::new(), |e| format!("{e}; "));
                    return Err(MachineError::EddyProbe(format!(
                        "{why}lifting the nozzle after the calibration failed: {up}; the nozzle may be on the bed: raise Z first (`ks force-move z=2`)"
                    )));
                }
            };
            self.eddy_probe_cal_save(&p, &points)
        });
        if r.is_err() {
            // Z is only known relative to the paper test: not homed.
            self.homed[2] = false;
        }
        r
    }

    /// After the sweep, which ends on the bed: up to where a homing of Z by
    /// scan ends, or [`SWEEP_LIFT`] with no homing of Z. Nothing when Z is
    /// higher, or after a fault.
    fn eddy_probe_sweep_lift(&mut self, p: &EddyProbeRt) -> Result<(), MachineError> {
        if !matches!(self.state, crate::State::Ready) {
            return Ok(());
        }
        self.abort_point(Axis::Z)?;
        let z = self.cfg.axis(Axis::Z);
        let to = z
            .homing
            .as_ref()
            .map_or(SWEEP_LIFT, |h| p.cfg.trigger_height + h.retract)
            .min(z.max);
        let accel = z.max_accel;
        if self.toolhead()?[2] < to {
            let speed = p.cfg.calibrate.speed;
            self.retract_axis_to(Axis::Z, to, speed, accel, [false, false, true])?;
        }
        self.abort_point(Axis::Z)
    }

    /// The readings at every height: Z and frequency.
    fn eddy_probe_sweep(
        &mut self,
        p: &EddyProbeRt,
        progress: &mut dyn FnMut(&SweepEvent),
    ) -> Result<Vec<(f64, f64)>, MachineError> {
        let c = p.cfg.calibrate;
        let zmax = self.cfg.axis(Axis::Z).max;
        let accel = self.cfg.axis(Axis::Z).max_accel;
        let plan = sweep_plan(c.height, c.step, zmax);
        let mut points = Vec::with_capacity(plan.len());
        for (i, &z) in plan.iter().enumerate() {
            if !(z >= 0.0 && z <= zmax) {
                return Err(MachineError::EddyProbe(format!(
                    "calibration: sweep target Z{z} outside 0..{zmax} (bug)"
                )));
            }
            let cur = self.toolhead()?;
            self.move_toolhead(
                cur,
                [cur[0], cur[1], z],
                c.speed,
                Some(accel),
                [false, false, true],
            )?;
            self.abort_point(Axis::Z)?;
            if i == 0 {
                // The overshoot above the top point: not sampled.
                continue;
            }
            self.wait_serviced(Duration::from_secs_f64(c.settle_ms / 1000.0))?;
            let m = self.eddy_probe_measure(Duration::from_secs_f64(c.dwell_ms / 1000.0))?;
            if m.far > 0 {
                return Err(MachineError::EddyProbe(format!(
                    "calibration at Z{z:.3}: {m}: amplitude-high inside the calibrated range; lower `drive-current` or `calibrate {{ height }}`"
                )));
            }
            if m.errors > 0 || m.samples < 3 {
                return Err(MachineError::EddyProbe(format!(
                    "calibration at Z{z:.3}: {m}: the eddy probe must read cleanly at every height"
                )));
            }
            if m.freq >= p.cfg.max_freq() * 0.98 {
                return Err(MachineError::EddyProbe(format!(
                    "calibration at Z{z:.3}: {:.0} Hz is at the chip's limit {:.0} Hz (f_IN < f_REF/4): raise `fin-divider`",
                    m.freq,
                    p.cfg.max_freq()
                )));
            }
            points.push((z, m.freq));
            progress(&SweepEvent {
                index: points.len(),
                total: plan.len() - 1,
                z,
                freq: m.freq,
            });
        }
        Ok(points)
    }

    fn eddy_probe_cal_save(
        &mut self,
        p: &EddyProbeRt,
        points: &[(f64, f64)],
    ) -> Result<EddyProbeCalibrationReport, MachineError> {
        let (map, warnings) =
            FreqMap::fit(points, p.cfg.settings()).map_err(MachineError::EddyProbe)?;
        let file = self.cfg.saved_data.clone();
        kiseki_config::saved_data::save(&file, &map.saved_block(&p.cfg))
            .map_err(|e| MachineError::EddyProbe(format!("saving the calibration: {e}")))?;
        if let Some(pr) = self.eddy_probe.as_mut() {
            pr.map = Some(map.clone());
            pr.problem = None;
        }
        // Z is known from the paper test, but home it with the eddy probe
        // before printing (the documented procedure).
        self.homed[2] = false;
        Ok(EddyProbeCalibrationReport {
            map,
            warnings,
            file,
        })
    }

    // ---------------------------------------------------------- homing

    /// The text of a Z eddy probe homing in place (no `xy-position`)
    /// refused because the coil is outside the X/Y limits, worded for a
    /// homing in which X and Y had moved first ([`coil_check`]); `None`
    /// for any other set-up or when the coil is inside the limits.
    pub(crate) fn eddy_probe_coil_outside_after_xy(&mut self) -> Option<String> {
        let z = self.cfg.axis(Axis::Z);
        if z.eddy_probe.is_none() || z.homing.as_ref().is_none_or(|h| h.xy.is_some()) {
            return None;
        }
        let offset = self.eddy_probe_ready().ok()?.cfg.offset;
        let t = self.toolhead().ok()?;
        coil_check(
            (t[0], t[1]),
            offset,
            (self.cfg.axis(Axis::X).min, self.cfg.axis(Axis::X).max),
            (self.cfg.axis(Axis::Y).min, self.cfg.axis(Axis::Y).max),
            true,
        )
        .err()
    }

    /// Everything Z eddy probe homing needs, checked before any motion.
    pub(crate) fn validate_eddy_probe_homing(&mut self) -> Result<(), MachineError> {
        let axis = Axis::Z;
        let ac = self.cfg.axis(axis).clone();
        let h = ac
            .homing
            .clone()
            .ok_or_else(|| MachineError::Refused("homing z: no `homing`".into()))?;
        let p = self.eddy_probe_ready()?.clone();
        if p.session.is_some() {
            return Err(MachineError::Refused(
                "homing z: an eddy probe calibration session is open (`ks eddy accept` or `abort`)"
                    .into(),
            ));
        }
        let Some(map) = &p.map else {
            return Err(MachineError::Refused(format!(
                "homing z: eddy probe `{}`: {}",
                p.cfg.name,
                p.problem.clone().unwrap_or_else(|| "not calibrated".into())
            )));
        };
        // X and Y must be homed: with an `xy-position` the coil goes there
        // first; without one Z homes in place (user decision 2026-12-02:
        // no X/Y move), and the coil's position must be known to check it
        // lies inside the X/Y limits.
        if !(self.homed[0] && self.homed[1]) {
            return Err(MachineError::Refused(
                "homing z: the eddy probe homes with X and Y known (at the Z `xy-position`, or in place with the coil checked inside the X/Y limits): home X and Y first".into(),
            ));
        }
        let xy = self.cfg.axis(Axis::Z).homing.as_ref().and_then(|h| h.xy);
        // The coil over the bed is checked (in place) or moved to (`xy-position`)
        // by X and Y: a kinematics without a position while Z is not homed
        // cannot do either (never "home first": this is the homing).
        let t = self.toolhead().map_err(|_| {
            MachineError::Refused(format!(
                "homing z: the eddy probe homes at a known X/Y: {}",
                crate::homing::NO_POSITION_FOR_HOMING
            ))
        })?;
        if xy.is_none() {
            coil_in_limits(
                (t[0], t[1]),
                p.cfg.offset,
                (self.cfg.axis(Axis::X).min, self.cfg.axis(Axis::X).max),
                (self.cfg.axis(Axis::Y).min, self.cfg.axis(Axis::Y).max),
            )
            .map_err(MachineError::Refused)?;
        }
        for hh in [
            p.cfg.trigger_height,
            p.cfg.trigger_height + p.cfg.safe_start,
        ] {
            if map.freq_at(hh).is_none() {
                return Err(MachineError::Refused(format!(
                    "homing z: height {hh} mm is outside the calibration's {:.3}..{:.3} mm",
                    map.h_lo, map.h_hi
                )));
            }
        }
        let travel = (ac.max - ac.min) + 2.0 * h.retract + h.hop.abs();
        self.plan_triggered(axis, -travel, h.speed, h.accel)
            .map_err(|m| MachineError::Refused(format!("homing z: approach: {m}")))?;
        let to = p.cfg.trigger_height + h.retract;
        if !(ac.min..=ac.max).contains(&to) {
            return Err(MachineError::Refused(format!(
                "homing z: the retract target {to} is outside the axis limits {}..{}",
                ac.min, ac.max
            )));
        }
        Ok(())
    }

    fn eddy_probe_height_now(&mut self) -> Result<(EddyProbeMeasurement, MapHeight), MachineError> {
        let m = self.eddy_probe_measure(Duration::from_millis(READ_MS))?;
        if m.errors > 0 {
            return Err(self.homing_error(format!("eddy probe reading has errors: {m}")));
        }
        let h = m.height.unwrap_or(MapHeight::AboveRange);
        Ok((m, h))
    }

    fn homing_error(&self, msg: String) -> MachineError {
        MachineError::Homing { axis: Axis::Z, msg }
    }

    /// What is known about a triggered move whose stop path did not end
    /// cleanly, for the fault message: per motor where the trigger fell
    /// and where the motor ended, every stop the devices recorded, and the
    /// relay's own timestamps of the last stop it forwarded.
    pub(crate) fn stop_path_detail(
        &self,
        rep: &kiseki_host::trigger::TriggeredReport,
        members: &[usize],
    ) -> String {
        use std::fmt::Write as _;
        let one = kiseki_motion_eval::ONE as f64;
        let mut s = String::new();
        for (r, &i) in rep.motors.iter().zip(members) {
            let spm = self.motors[i].spm;
            let mm = |a: i128, b: i128| ((a - b) as f64 / one / spm).abs();
            let _ = write!(s, "motor {} on `{}`: ", r.motor, self.dname(r.device));
            match r.at_trigger {
                Some(t) => {
                    let _ = write!(
                        s,
                        "trigger {:.4} mm before the planned end, ",
                        mm(r.planned_end, t)
                    );
                }
                None => s.push_str("no trigger position, "),
            }
            if r.final_position == r.planned_end {
                s.push_str("ran to the planned end; ");
            } else {
                let _ = write!(
                    s,
                    "ended {:.4} mm short of the planned end; ",
                    mm(r.planned_end, r.final_position)
                );
            }
        }
        if rep.stops.is_empty() {
            s.push_str("no device recorded a stop; ");
        }
        for st in &rep.stops {
            let _ = write!(
                s,
                "`{}` stopped by {:?}{}; ",
                self.dname(st.device),
                st.cause,
                st.latency
                    .map(|l| format!(" {:.2} ms after the trigger", l * 1e3))
                    .unwrap_or_default()
            );
        }
        match self.hub.last_relay() {
            Some(rec) => {
                let us = |a: std::time::Instant, b: std::time::Instant| {
                    b.saturating_duration_since(a).as_micros()
                };
                let _ = write!(
                    s,
                    "last relayed stop: group seq {}, queued {} us after the trigger arrived, written ",
                    rec.group.seq,
                    us(rec.received, rec.queued)
                );
                for w in &rec.written {
                    match w {
                        Some(w) => {
                            let _ = write!(s, "{} us after ", us(rec.received, *w));
                        }
                        None => s.push_str("NOT "),
                    }
                }
                let _ = write!(s, "(this move: seq {})", self.seq);
            }
            None => s.push_str("the relay forwarded no stop"),
        }
        if !rep.unreachable.is_empty() {
            let _ = write!(s, "; unreachable devices {:?}", rep.unreachable);
        }
        s
    }

    /// Z homing with the eddy probe (after [`Inner::validate_eddy_probe_homing`]).
    pub(crate) fn home_eddy_probe_run(
        &mut self,
        moved: &mut bool,
    ) -> Result<HomingReport, MachineError> {
        // One hold over the whole homing (its readings and triggered
        // moves), K-553.
        self.eddy_probe_ready()?;
        self.eddy_hold()?;
        let r = self.home_eddy_probe_held(moved);
        self.eddy_release();
        r
    }

    fn home_eddy_probe_held(&mut self, moved: &mut bool) -> Result<HomingReport, MachineError> {
        let axis = Axis::Z;
        let ac = self.cfg.axis(axis).clone();
        let Some(h) = ac.homing.clone() else {
            return Err(self.homing_error("no homing".into()));
        };
        let p = self.eddy_probe_ready()?.clone();
        let Some(map) = p.map.clone() else {
            return Err(self.homing_error("not calibrated".into()));
        };
        let trig = p.cfg.trigger_height;
        let safe = trig + p.cfg.safe_start;
        let lift = (2.0 * h.retract).max(safe + 1.0);
        let mut lifted = false;
        // Before the lifts, which are not part of the hop.
        let hopped = self.hopped_away(axis)?;
        // 1. The coil over the bed: `xy-position` is where the coil goes,
        // the nozzle goes there minus the coil offset (both inside the X/Y
        // limits, checked at config load).
        if let Some((x, y)) = h.xy {
            let (x, y) = (x - p.cfg.offset.0, y - p.cfg.offset.1);
            lifted = self.eddy_homing_travel(&p, &h, (x, y), lift, moved)?;
            *moved = true;
            self.abort_point(axis)?;
        }
        // Z's position is known for the lifts only if Z was homed before
        // (the motors' position then stays valid through the lifts).
        // A kinematics with no position until homed has none to bound by:
        // then Z counts as unknown.
        let known = self.homed[2] && self.toolhead().is_ok();
        self.homed[2] = false;
        // 2. Too close already: lift first (bounded), then it must read
        // far enough.
        let near = |m: MapHeight| match m {
            MapHeight::Height(v) => v < safe,
            MapHeight::BelowRange => true,
            MapHeight::AboveRange => false,
        };
        let (m0, mut start) = self.eddy_probe_height_now()?;
        plausible_start(&m0, &map).map_err(|e| self.homing_error(e))?;
        if near(start) {
            self.eddy_probe_lift(lift, known, &h)?;
            *moved = true;
            lifted = true;
            let (m2, now2) = self.eddy_probe_height_now()?;
            if near(now2) {
                return Err(self.homing_error(format!(
                    "the eddy probe still reads near the bed after lifting {lift} mm ({m2}): check the eddy-probe, its calibration and that the coil is over the bed"
                )));
            }
            plausible_start(&m2, &map).map_err(|e| self.homing_error(e))?;
            start = now2;
        }
        // 3. Approach in steps with the device trigger at the trigger
        // height armed in each; between steps the reading must show the
        // bed approaching (`docs/eddy-probe.md`, "Approach bounds").
        let f_trig = map
            .freq_at(trig)
            .ok_or_else(|| self.homing_error("trigger height outside the calibration".into()))?;
        let cond = TriggerCondition::EddyProbe {
            eddy_probe: 0,
            above: true,
            threshold: p.cfg.data_of_freq(f_trig),
            count: p.cfg.trigger_samples,
        };
        // The far move's trigger: the range entry height, inside the
        // calibrated range above the trigger height (`approach_entry`).
        let entry = approach_entry(trig, map.h_hi);
        let f_entry = map.freq_at(entry).ok_or_else(|| {
            self.homing_error("range entry height outside the calibration".into())
        })?;
        let entry_cond = TriggerCondition::EddyProbe {
            eddy_probe: 0,
            above: true,
            threshold: p.cfg.data_of_freq(f_entry),
            count: p.cfg.trigger_samples,
        };
        let full_travel = (ac.max - ac.min) + 2.0 * h.retract;
        // Unhomed: the whole Z travel plus a margin (user decision
        // 2026-12-02), or `home-max-approach` when set (never more).
        // From where Z stood before its hop.
        let unhomed_bound = unhomed_approach_bound(p.cfg.max_approach, full_travel) + hopped;
        let floor = homed_approach_floor(trig);
        let z_microstep = self
            .kin
            .axis_motors(axis)
            .iter()
            .map(|&i| 1.0 / self.motors[i].spm.abs())
            .fold(1e-6, f64::max);
        // Z on its own motors (`homing_coord`): no position is needed
        // before the probe sets Z; only differences are taken until then.
        let (start_z, _) = self.homing_coord_here(axis)?;
        let mut prev = match start {
            MapHeight::Height(v) => Some(v),
            _ => None,
        };
        let mut ran = 0.0f64;
        // Clock re-sync retries: all of the approach (reported), and of
        // the current step (each step gets its own three).
        let mut clock_retries = 0;
        let mut step_clock_retries = 0;
        let mut retried_trigger = false;
        let mut notes = Vec::new();
        let rep = loop {
            // Z homed before: never below `floor` of the known Z. Unhomed:
            // at most `unhomed_bound` of travel in this approach.
            let left = if known {
                self.homing_toolhead(axis)?[2] - floor
            } else {
                unhomed_bound - ran
            };
            // Less than a Z microstep left counts as none: a move that
            // short runs one microstep or none (the position is quantised),
            // below what the progress check can judge from the reading. In
            // range, less than `APPROACH_MIN_STEP` (K-488).
            if approach_exhausted(left, z_microstep, prev.is_some()) {
                let msg = if known && ran == 0.0 {
                    return Err(self.homing_error(format!(
                        "the known Z {:.2} is at or {} the approach floor {floor:.2} mm: {}",
                        self.homing_toolhead(axis)?[2],
                        if left < z_microstep {
                            "below".to_string()
                        } else {
                            format!("less than {APPROACH_MIN_STEP} mm above")
                        },
                        HOMED_BOUND_ADVICE
                    )));
                } else if known {
                    format!(
                        "homing z: the eddy probe did not trigger before the approach floor Z{floor:.2} (trigger height {trig} - {HOMED_APPROACH_BELOW} mm, at least {HOMED_APPROACH_FLOOR} mm, of the Z known from the last homing): {HOMED_BOUND_ADVICE}"
                    )
                } else {
                    format!(
                        "homing z: the eddy probe did not see the bed within the unhomed approach bound {unhomed_bound:.1} mm ({}{}); the last reading was {}. The eddy probe does not see the bed (no metal under the coil, the coil not over the bed, a lifted or unplugged coil, a stuck reading), or the nozzle started higher than that above the bed. Check `eddy probe` a few mm above the bed before `recover`",
                        if p.cfg.max_approach.is_some_and(|m| m < full_travel) {
                            "`home-max-approach`"
                        } else {
                            "the Z travel"
                        },
                        if hopped > 0.0 {
                            format!(" and the {hopped:.1} mm Z hopped")
                        } else {
                            String::new()
                        },
                        match prev {
                            Some(v) => format!("{v:.3} mm"),
                            None => "far".into(),
                        }
                    )
                };
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
            // Far (no in-range height yet): one continuous triggered move
            // over all that is left, stopped by the device when the
            // reading enters the calibrated range; in range: the checked
            // steps with the trigger at the trigger height.
            let far_move = prev.is_none();
            // After a hop the far move pauses where Z would have started
            // without it: there the reading is judged as a start reading,
            // which it could not be from higher up. Not where Z is known
            // to have stood above the calibrated range.
            let to_start = hopped - ran;
            let low =
                !known || self.homing_toolhead(axis)?[2] - to_start <= map.h_hi + APPROACH_STEP_MAX;
            let pause = far_move && to_start > APPROACH_MIN_STEP && low;
            let d = approach_move(trig, prev, if pause { left.min(to_start) } else { left });
            let (z_before, _) = self.homing_coord_here(axis)?;
            let (rep, members) = match self.triggered(
                axis,
                -d,
                h.speed,
                h.accel,
                p.cfg.device,
                if far_move { entry_cond } else { cond },
                0.0,
            ) {
                Ok(r) => r,
                Err(TrigErr::Refused(e)) => return Err(e),
                Err(TrigErr::Host(HostError::ClockQuality { .. })) if step_clock_retries < 3 => {
                    clock_retries += 1;
                    step_clock_retries += 1;
                    continue;
                }
                Err(TrigErr::Host(HostError::ClockQuality {
                    device,
                    uncertainty,
                })) => {
                    // The clock check runs before anything is armed or
                    // sent: this step did not start and nothing moves. Not
                    // a fault (as the switch-endstop approach): Z stays
                    // where the earlier steps left it, energised and
                    // unhomed.
                    return Err(self.homing_error(format!(
                        "clock model of device `{}` too poor ({uncertainty:?}, limit {:?}) after {step_clock_retries} retries; nothing was armed, Z moved down {ran:.3} mm in the approach; try again",
                        self.dname(device),
                        self.clock_limit(device)
                    )));
                }
                Err(TrigErr::Host(HostError::Group(GroupError::EddyProbeNotReady)))
                    if ran == 0.0 =>
                {
                    // Refused at arm: nothing of this move ran.
                    return Err(self.homing_error(
                            "the device refused to arm the eddy probe trigger (not configured, no fresh error-free sample): check `eddy probe`".into(),
                        ));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("homing z: triggered move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            };
            // Also when the far move's entry trigger was already met at
            // arm (nothing moved): on the safe side.
            *moved = true;
            step_clock_retries = 0;
            for (r, &i) in rep.motors.iter().zip(&members) {
                self.motors[i].raw = r.final_position;
            }
            // The far move ended by its entry trigger (or the reading was
            // past the entry height at arm: nothing moved): a stationary
            // reading follows, as after a step.
            let entered = far_move_entered(far_move, &rep);
            if entered && matches!(rep.outcome, Outcome::StopUnconfirmed(_)) {
                // At rest at the end of the far move when the entry
                // trigger came: absorbed as the entry stop, but reported
                // (ksk-38qu).
                notes.push(format!(
                    "homing z: the eddy probe entry trigger came after the motors had finished the far move (stop not confirmed: {:?}; taken as the range entry): {}",
                    rep.outcome,
                    self.stop_path_detail(&rep, &members)
                ));
            }
            let measure =
                entered || matches!(rep.outcome, Outcome::NotTriggered) && !Self::ended_early(&rep);
            if measure {
                {
                    // The move ended without the trigger at the trigger
                    // height: the reading must show the bed approaching.
                    let moved_now = (z_before - self.homing_coord_here(axis)?.0).max(0.0);
                    ran += moved_now;
                    self.abort_point(axis)?;
                    let m = self.eddy_probe_measure(Duration::from_millis(STEP_READ_MS));
                    if pause && let Ok(m) = &m {
                        // Nothing has gone below that place: no fault, as
                        // for a start reading.
                        plausible_start(m, &map).map_err(|e| self.homing_error(e))?;
                    }
                    // The lowest a reading that follows the bed can show
                    // after the far move: the entry height less what Z ran
                    // on after the trigger and during its samples.
                    let ran_on = self.overshoot_mm(&rep)
                        + h.speed * (f64::from(p.cfg.trigger_samples) + 1.0) * p.cfg.conversion_s();
                    let lowest = entry - ran_on - APPROACH_SLACK;
                    let verdict = match m {
                        Ok(m) if m.errors > 0 => Err(format!("eddy probe reading has errors: {m}")),
                        Ok(m) => match m.height.unwrap_or(MapHeight::AboveRange) {
                            MapHeight::AboveRange if entered => Err(format!(
                                "the eddy probe crossed the range entry height {entry:.3} mm during the approach, then read far or above the calibrated range ({m}): the reading does not follow the bed"
                            )),
                            MapHeight::Height(v) if far_move && v <= trig && trig < lowest => {
                                Err(format!(
                                    "the eddy probe reads {v:.3} mm where the far move ended, which is at least {lowest:.3} mm above the bed: the reading is stuck or does not follow the bed"
                                ))
                            }
                            now => approach_progress(prev, now, moved_now, trig),
                        },
                        Err(MachineError::Faulted(f)) => return Err(MachineError::Faulted(f)),
                        Err(e) => Err(e.to_string()),
                    };
                    match verdict {
                        Ok(Progress::Far) => {}
                        Ok(Progress::InRange(v)) => prev = Some(v),
                        Ok(Progress::Arrived) => break rep,
                        Err(e) => {
                            let msg = format!(
                                "homing z: stopped the eddy probe approach after {ran:.2} mm: {e}; check the eddy-probe, the coil and its `offset` before `recover`"
                            );
                            self.fault(msg.clone());
                            return Err(MachineError::Faulted(msg));
                        }
                    }
                }
                continue;
            }
            match &rep.outcome {
                Outcome::Triggered => break rep,
                // Past the threshold at the arm of a later step: the last
                // step ended between samples just at the trigger height.
                Outcome::AlreadyTriggered if prev.is_some() => break rep,
                Outcome::AlreadyTriggered if !retried_trigger => {
                    // Read far enough a moment ago, past the threshold at
                    // arm: one bounded lift (limit-checked when Z's
                    // position is known), a fresh reading that must be far,
                    // then one retry.
                    retried_trigger = true;
                    let zmax = self.cfg.axis(axis).max;
                    let known_z = if known {
                        Some(self.homing_toolhead(axis)?[2])
                    } else {
                        None
                    };
                    let d = rearm_lift(known_z, zmax, h.retract, trig)
                        .map_err(|m| self.homing_error(m))?;
                    self.axis_move(axis, d, h.speed, h.accel)?;
                    self.abort_point(axis)?;
                    lifted = true;
                    let (m2, now2) = self.eddy_probe_height_now()?;
                    if near(now2) {
                        return Err(self.homing_error(format!(
                            "the eddy probe read past the trigger height at arm and still reads near the bed after lifting {d:.2} mm ({m2}): check the eddy probe and its calibration"
                        )));
                    }
                    continue;
                }
                Outcome::AlreadyTriggered => {
                    return Err(self.homing_error(
                        "the eddy probe reads past the trigger height even after lifting: check the eddy probe and its calibration".into(),
                    ));
                }
                Outcome::NotTriggered => {
                    return Err(self.halted_approach("homing Z", &rep));
                }
                Outcome::Fault(f) => {
                    let msg = format!(
                        "homing z: {} during the eddy probe approach (motion stopped)",
                        device_fault(f)
                    );
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
                // The trigger came when every member had already finished
                // its step (the position at the trigger tick is the planned
                // end, and that is where the motor is): there was nothing
                // left to stop, so a stop the motor device never recorded
                // is not a failed stop path. The step ended at the trigger
                // height; the stationary reading below sets Z.
                Outcome::StopUnconfirmed(_) if every_motor_finished_before_the_trigger(&rep) => {
                    // Absorbed, but reported (the cause on hardware is
                    // not known yet: ksk-38qu).
                    notes.push(format!(
                        "homing z: the eddy probe triggered after the motors had finished the step (stop not confirmed: {:?}; taken as the end of the approach): {}",
                        rep.outcome,
                        self.stop_path_detail(&rep, &members)
                    ));
                    break rep;
                }
                Outcome::StopUnconfirmed(_) | Outcome::StoppedAtDeadline => {
                    let msg = format!(
                        "homing z: eddy probe approach ended badly: {:?}; {}",
                        rep.outcome,
                        self.stop_path_detail(&rep, &members)
                    );
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        self.abort_point(axis)?;
        // 4. Stationary reading through the map sets Z.
        let (stop_z, stop_known) = self.homing_coord_here(axis)?;
        let (m, now) = self.eddy_probe_height_now()?;
        if m.far > 0 {
            return Err(self.homing_error(format!(
                "after the trigger the eddy probe reads far (amplitude-high) ({m}): check the eddy-probe"
            )));
        }
        let MapHeight::Height(z) = now else {
            return Err(self.homing_error(format!(
                "after the trigger the eddy probe reads outside the calibration ({m})"
            )));
        };
        if !(trig - AGREE_BELOW..=trig + AGREE_ABOVE).contains(&z) {
            return Err(self.homing_error(format!(
                "after the trigger at {trig} mm the eddy probe reads {z:.4} mm: expected within -{AGREE_BELOW}/+{AGREE_ABOVE} mm; check the eddy probe and its calibration"
            )));
        }
        self.set_axis_here(axis, z)?;
        self.homed[2] = true;
        // 5. Retract to an absolute height.
        let homed = self.homed;
        self.retract_axis_to(axis, trig + h.retract, h.speed, h.accel, homed)?;
        let overshoot = self.overshoot_mm(&rep);
        // No position before the probe set Z: nothing was corrected.
        let shift = if stop_known { z - stop_z } else { 0.0 };
        Ok(HomingReport {
            axis,
            correction: shift,
            approaches: vec![Approach {
                speed: h.speed,
                shift,
                travel: (start_z - stop_z).abs(),
                overshoot,
                uncertainty: 0.0,
                stop_latency: rep.stop_latency(),
                backed_off: lifted,
                clock_retries,
            }],
            eddy_probe: Some(m),
            notes,
        })
    }

    /// How far the Z motors ran on after the trigger of `rep`, mm.
    fn overshoot_mm(&self, rep: &kiseki_host::trigger::TriggeredReport) -> f64 {
        rep.motors
            .iter()
            .zip(self.kin.axis_motors(Axis::Z))
            .filter_map(|(r, &i)| {
                r.overshoot
                    .map(|o| (o as f64 / kiseki_motion_eval::ONE as f64 / self.motors[i].spm).abs())
            })
            .fold(0.0, f64::max)
    }

    /// The start reading of Z homing, taken before its hop, from where the
    /// coil may read only far: not plausible is a homing error with nothing
    /// moved. The coil is wherever the toolhead stands: over no metal it
    /// reads far or free air, which is plausible. `Some`: the height it
    /// reads, for [`Inner::eddy_hop`].
    pub(crate) fn eddy_before_hop(&mut self) -> Result<Option<f64>, MachineError> {
        let p = self.eddy_probe_ready()?;
        let Some(map) = p.map.clone() else {
            return Err(MachineError::Refused(format!(
                "homing z: eddy probe `{}`: {}",
                p.cfg.name,
                p.problem.clone().unwrap_or_else(|| "not calibrated".into())
            )));
        };
        let (m, h) = self.eddy_probe_height_now()?;
        if let Err(e) = plausible_start(&m, &map) {
            // Nearer than plausible: with the guarded move to `xy-position`
            // Z is lifted off whatever is there before it is judged.
            if !(m.freq > map.f_hi && self.guarded_homing_travel()) {
                return Err(self.homing_error(format!(
                    "{e}. The coil is where the toolhead stands; nothing moved"
                )));
            }
        }
        Ok(match h {
            MapHeight::Height(v) => Some(v),
            MapHeight::BelowRange | MapHeight::AboveRange => None,
        })
    }

    /// Z homing goes on with a guarded move to its `xy-position`.
    fn guarded_homing_travel(&self) -> bool {
        let h = self.cfg.axis(Axis::Z).homing.as_ref();
        !self.cfg.probing.guard.off && h.is_some_and(|h| h.xy.is_some())
    }

    /// Z's hop where the eddy probe read `seen` mm before it: the reading
    /// must rise with it. Not judged when a guarded move to `xy-position`
    /// follows: the coil may be off the bed until then, over metal that does
    /// not move with it, and what comes after that move finds a frozen
    /// reading.
    pub(crate) fn eddy_hop(
        &mut self,
        hop: &crate::homing::Hop,
        seen: f64,
        moved: &mut bool,
    ) -> Result<(), MachineError> {
        let (from, _) = self.homing_coord_here(Axis::Z)?;
        self.run_hop(hop, moved)?;
        let up = self.homing_coord_here(Axis::Z)?.0 - from;
        if up < HOP_JUDGED || self.guarded_homing_travel() {
            return Ok(());
        }
        let (m, now) = self.eddy_probe_height_now()?;
        self.abort_point(Axis::Z)?;
        if hop_followed(seen, now, up) {
            return Ok(());
        }
        Err(self.homing_error(format!(
            "the eddy probe read {seen:.3} mm, then {m} after Z went up by {up:.2} mm: the reading is stuck, or the coil is over metal that is not the bed. Check the eddy probe, or move the toolhead so that the coil is over the bed"
        )))
    }

    /// Eddy Z homing's move of the nozzle to `to` (the coil over the Z
    /// `xy-position`), at Z unchanged, the homing `xy-speed` (at most the
    /// kinematics' `max-velocity`) and the X/Y homing acceleration.
    /// With the travel guard on (`probing { guard-height }` not `"off"`)
    /// it is a guarded travel ([`GuardedTravel::Homing`], the guard height
    /// of a move at that speed with the `probe.at` depth's distance): when
    /// the coil reads within the guard height (+ `GUARD_MARGIN`) before it, Z
    /// first lifts by `lift` (blind unless Z is homed, as step 2's lift;
    /// with Z not homed at most once until Z homes, together with the lift
    /// after a stop: `Inner::guard_blind_lift`, else refused), and must
    /// then read farther; a guard stop is a homing failure after
    /// motion (`moved` set) containing the guard's message. Off: a plain
    /// move, as before.
    /// `Ok(true)`: Z lifted first.
    fn eddy_homing_travel(
        &mut self,
        p: &EddyProbeRt,
        h: &kiseki_config::HomingConfig,
        to: (f64, f64),
        lift: f64,
        moved: &mut bool,
    ) -> Result<bool, MachineError> {
        let cur = self.homing_toolhead(Axis::Z)?;
        // The homing `xy-speed` (at most the kinematics' `max-velocity`),
        // as the load check assumes.
        let speeds = self.guard_speeds();
        let v = speeds.homing;
        let offset = p.cfg.offset;
        let r = (to.0 - cur[0]).hypot(to.1 - cur[1]);
        let g = self.travel_guard_height(
            kiseki_config::probing::GuardNeed::xy_travel(offset, v, speeds.stop_s),
            self.default_probe_depth(),
        );
        let Some(g) = g.filter(|_| r > 1e-9) else {
            let homed = self.homed;
            self.move_toolhead(cur, [to.0, to.1, cur[2]], v, Some(h.xy_accel), homed)?;
            return Ok(false);
        };
        let close = |m: MapHeight| match m {
            MapHeight::Height(v) => v <= g + kiseki_config::probing::GUARD_MARGIN,
            MapHeight::BelowRange => true,
            MapHeight::AboveRange => false,
        };
        let (m0, now) = self.eddy_probe_height_now()?;
        let lifted = close(now);
        if lifted {
            // Z not homed: at most one blind lift by the travel guard until
            // Z homes (`Inner::guard_blind_lift`).
            let blind = !self.homed[2];
            if blind && self.guard_blind_lift {
                // A refusal: Z did not move. In a `G28` after X and Y
                // homed, `Machine::home` turns it into a homing failure
                // that says every axis is unhomed.
                return Err(MachineError::Refused(format!(
                    "the eddy probe reads near the bed (within the travel guard height {g:.2} mm + {} mm, {m0}) before the move to the Z `xy-position`, and Z is not homed and was already lifted blind once by the travel guard since it was last homed: it is not lifted blind again (its height is unknown); Z did not move. {}",
                    kiseki_config::probing::GUARD_MARGIN,
                    crate::guard::GUARD_RAISE_Z_ADVICE
                )));
            }
            if blind {
                // Counted before the move, so an abort or fault part way
                // still uses it up (as the lift after a stop).
                self.guard_blind_lift = true;
            }
            self.eddy_probe_lift(lift, self.homed[2], h)?;
            *moved = true;
            let (m2, now2) = self.eddy_probe_height_now()?;
            if close(now2) {
                return Err(self.homing_error(format!(
                    "the eddy probe still reads near the bed (within the travel guard height {g:.2} mm + {} mm) after lifting {lift} mm before the move to the Z `xy-position` ({m2}): check the eddy probe and what is under the coil",
                    kiseki_config::probing::GUARD_MARGIN
                )));
            }
        }
        let z = self.homing_toolhead(Axis::Z)?[2];
        let z_known = self.homed[2];
        self.guarded_travel(
            "homing z",
            crate::guard::GuardedTravel::Homing,
            [to.0, to.1, z],
            v,
            Some(h.xy_accel),
            offset,
            g,
            crate::guard::GuardLift { by: lift, z_known },
        )
        .map_err(|e| {
            // A guard stop moved (X/Y, or Z's lift after a stop at the
            // start): the homing failed after motion, which unhomes every
            // axis in `Machine::home`.
            if crate::guard::guard_stopped(&e) {
                *moved = true;
            }
            match e {
                MachineError::Probe(m) => self.homing_error(m),
                e => e,
            }
        })?;
        Ok(lifted)
    }

    /// Lift Z by `d` (blind unless the position is `known`: then never
    /// above the axis maximum).
    fn eddy_probe_lift(
        &mut self,
        d: f64,
        known: bool,
        h: &kiseki_config::HomingConfig,
    ) -> Result<(), MachineError> {
        let mut d = d;
        if known {
            let here = self.homing_toolhead(Axis::Z)?[2];
            d = d.min((self.cfg.axis(Axis::Z).max - here).max(0.0));
        }
        if d <= 0.0 {
            return Err(self.homing_error(
                "the eddy probe reads near the bed at the top of the Z axis: check the eddy-probe"
                    .into(),
            ));
        }
        self.axis_move(Axis::Z, d, h.speed, h.accel)?;
        self.abort_point(Axis::Z)
    }
}

/// Why a homed eddy probe approach stopped at its floor, and how to home over
/// the full travel.
const HOMED_BOUND_ADVICE: &str = "either the eddy probe does not see the bed (every reading far: too much `drive-current`, another sheet, a hot bed, a moved coil, no metal under the coil) or the known Z is wrong (lost steps, the bed or the coil moved). To home over the full travel: release the motors (Z becomes unhomed), check the eddy probe near the bed with `eddy probe` (a numeric height, not far), then home Z";

/// `device fault CODE on SOURCE` for a fault that ended a move with an
/// eddy trigger armed, with the reading's error in words when the eddy
/// probe reported one.
pub(crate) fn device_fault(f: &Fault) -> String {
    let what = format!("device fault {:?} on {:?}", f.code, f.source);
    match f.code {
        FaultCode::EddyProbeError => format!("{what} ({})", error_cause(f.detail)),
        _ => what,
    }
}

/// The detail of an `EddyProbeError` fault ([`EddyProbeReading::code`]) in
/// words. The flags: `docs/eddy-probe.md`, "Chip error flags".
fn error_cause(detail: u32) -> String {
    const UNDER: &str = "conversion under range";
    const OVER: &str = "conversion over range";
    const WATCHDOG: &str = "the coil stopped oscillating";
    if detail == EddyProbeReading::Bus.code() {
        return "I2C transfer to the chip failed: no acknowledge, a bus error or a timeout".into();
    }
    // A STATUS word is 16 bits; a DATA word in error has a flag in 31:28.
    let (word, flags): (_, &[(u32, &str)]) = if detail <= u32::from(u16::MAX) {
        (
            "STATUS",
            &[
                (1 << 13, UNDER),
                (1 << 12, OVER),
                (1 << 11, WATCHDOG),
                (1 << 10, "amplitude too high"),
                (1 << 9, "amplitude too low"),
                (1 << 8, "no zero crossings"),
            ],
        )
    } else {
        (
            "DATA",
            &[
                (1 << 31, UNDER),
                (1 << 30, OVER),
                (1 << 29, WATCHDOG),
                (1 << 28, "amplitude out of range"),
            ],
        )
    };
    let set: Vec<&str> = flags
        .iter()
        .filter(|(bit, _)| detail & bit != 0)
        .map(|&(_, name)| name)
        .collect();
    let set = if set.is_empty() {
        "unknown error".to_string()
    } else {
        set.join(", ")
    };
    format!("chip error: {set}; {word} {detail:#x}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_device_fault_names_the_eddy_probe_error() {
        let f = |code, detail| {
            device_fault(&Fault {
                code,
                source: kiseki_proto::FaultSource::EddyProbe(0),
                severity: kiseki_proto::Severity::StopMotion,
                tick: Default::default(),
                detail,
            })
        };
        let e = |r: EddyProbeReading| f(FaultCode::EddyProbeError, r.code());
        let p = "device fault EddyProbeError on EddyProbe(0)";
        for (r, why) in [
            (
                EddyProbeReading::Bus,
                "I2C transfer to the chip failed: no acknowledge, a bus error or a timeout",
            ),
            (
                EddyProbeReading::Status(0x0208),
                "chip error: amplitude too low; STATUS 0x208",
            ),
            (
                EddyProbeReading::Status(0x0900),
                "chip error: the coil stopped oscillating, no zero crossings; STATUS 0x900",
            ),
            (
                EddyProbeReading::Data(0x4000_0001),
                "chip error: conversion over range; DATA 0x40000001",
            ),
            (
                EddyProbeReading::Status(0),
                "chip error: unknown error; STATUS 0x0",
            ),
        ] {
            assert_eq!(e(r), format!("{p} ({why})"));
        }
        // Its detail is an age, not a reading.
        assert_eq!(
            f(FaultCode::EddyProbeStale, 0x0208),
            "device fault EddyProbeStale on EddyProbe(0)"
        );
    }

    /// K-553 review 3: the hold's settle wait covers the accelerometer
    /// task's release lag on top of the eddy probe's own start (the device
    /// side of the bound is tested in `kiseki-fw-support`).
    #[test]
    fn the_hold_settle_wait_covers_the_accelerometer_release() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let o = kiseki_config::LoadOptions {
            board_dirs: vec![root.join("configs/boards"), root.join("configs/sim")],
            include_dirs: Vec::new(),
            ..Default::default()
        };
        let cfg = kiseki_config::PrinterConfig::load(
            root.join("configs/sim/ender3-zero-toolhead.kdl"),
            &o,
        )
        .unwrap();
        let p = cfg.eddy_probe.as_ref().unwrap();
        let own = Duration::from_secs_f64(2.0 * p.conversion_s() + 2.0 * p.poll_s());
        let lag = Duration::from_micros(u64::from(kiseki_proto::accel_timing::RELEASE_LAG_US));
        let s = hold_settle(p);
        assert!(s >= lag + own + Duration::from_millis(5), "{s:?}");
        assert!(
            lag >= Duration::from_micros(u64::from(kiseki_proto::accel_timing::poll_us(
                kiseki_proto::AccelRate::Hz800
            )))
        );
        // About 32 ms at the fixture's 250 Hz on a 400 kHz bus.
        assert!(s < Duration::from_millis(50), "{s:?}");
    }

    #[test]
    fn sweep_goes_up_once_then_only_down_to_exactly_zero() {
        for (height, step, zmax) in [
            (5.0, 0.1, 250.0),
            (5.05, 0.1, 250.0),
            (5.0, 0.1, 3.0),
            (2.5, 0.3, 250.0),
        ] {
            let v = sweep_plan(height, step, zmax);
            assert!(v[0] <= zmax + 1e-12, "{v:?}");
            let top = height.min(zmax - SWEEP_OVERSHOOT);
            assert!((v[0] - (top + SWEEP_OVERSHOOT)).abs() < 1e-9, "{v:?}");
            assert!((v[1] - top).abs() < 1e-9, "{v:?}");
            for w in v.windows(2).skip(1) {
                assert!(w[1] < w[0], "downward only: {v:?}");
            }
            assert!(v.iter().all(|&z| z >= 0.0), "never below Z=0: {v:?}");
            assert_eq!(*v.last().unwrap(), 0.0);
            // No duplicate point (height above zmax).
            let mut d = v.clone();
            d.dedup();
            assert_eq!(d.len(), v.len());
        }
        let v = sweep_plan(5.0, 0.1, 250.0);
        assert_eq!(v.len(), 1 + 51);
        assert!((v[1] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn coil_in_limits_uses_the_offset() {
        let l = (0.0, 235.0);
        assert!(coil_in_limits((100.0, 100.0), (-40.0, -10.0), l, l).is_ok());
        let e = coil_in_limits((20.0, 100.0), (-40.0, -10.0), l, l).unwrap_err();
        assert!(e.contains("X-20.00") && e.contains("xy-position"), "{e}");
        assert!(e.contains("`G1 X157.5 Y127.5`"), "{e}");
        assert!(coil_in_limits((100.0, 5.0), (0.0, -10.0), l, l).is_err());
    }

    /// K-488: in range, a leftover of a few microsteps is the bound
    /// reached (its fault), not a step the progress check would call stuck;
    /// far, one microstep is still the limit.
    #[test]
    fn a_few_microsteps_left_in_range_count_as_none() {
        let us = 0.0025;
        assert!(approach_exhausted(0.002, us, false));
        assert!(!approach_exhausted(0.01, us, false));
        assert!(approach_exhausted(0.002, us, true));
        assert!(approach_exhausted(4.0 * us, us, true));
        assert!(approach_exhausted(APPROACH_MIN_STEP - 1e-9, us, true));
        assert!(!approach_exhausted(APPROACH_MIN_STEP, us, true));
        // A coarse Z (microstep over the minimum step): the microstep rules.
        assert!(approach_exhausted(0.06, 0.08, true));
    }

    #[test]
    fn far_part_is_one_move_to_the_range_entry() {
        assert_eq!(unhomed_approach_bound(None, 254.0), 254.0);
        assert_eq!(unhomed_approach_bound(Some(10.0), 254.0), 10.0);
        assert_eq!(unhomed_approach_bound(Some(1000.0), 254.0), 254.0);
        assert_eq!(approach_entry(2.0, 5.0), 4.0);
        assert_eq!(approach_entry(2.0, 3.0), 2.5);
        assert_eq!(approach_move(2.0, None, 200.0), 200.0);
        assert_eq!(approach_move(2.0, Some(4.5), 200.0), 1.0);
        assert_eq!(approach_move(2.0, Some(4.5), 0.4), 0.4);
    }

    #[test]
    fn approach_progress_rules() {
        use MapHeight::*;
        let t = 2.0;
        // Far until the range: fine.
        assert_eq!(
            approach_progress(None, AboveRange, 1.0, t),
            Ok(Progress::Far)
        );
        assert_eq!(
            approach_progress(None, Height(4.5), 1.0, t),
            Ok(Progress::InRange(4.5))
        );
        // Following the bed (exactly the minimum ratio passes).
        assert_eq!(
            approach_progress(Some(4.5), Height(3.5), 1.0, t),
            Ok(Progress::InRange(3.5))
        );
        assert_eq!(
            approach_progress(Some(4.0), Height(3.5), 1.0, t),
            Ok(Progress::InRange(3.5))
        );
        // Too little, unchanged, rising, back to far: refused.
        for now in [Height(3.6), Height(4.0), Height(4.2), AboveRange] {
            assert!(
                approach_progress(Some(4.0), now, 1.0, t).is_err(),
                "{now:?}"
            );
        }
        // Falling more than twice the step (+0.1 mm): the steps are longer
        // than believed (review finding 6: a rotation distance 4x off).
        assert_eq!(
            approach_progress(Some(5.0), Height(3.0), 1.0, t),
            Ok(Progress::InRange(3.0))
        );
        let e = approach_progress(Some(5.0), Height(2.8), 1.0, t).unwrap_err();
        assert!(e.contains("rotation-distance"), "{e}");
        // At or past the trigger: arrived (also with no earlier height).
        assert_eq!(
            approach_progress(Some(3.0), Height(2.0), 1.0, t),
            Ok(Progress::Arrived)
        );
        assert_eq!(
            approach_progress(None, BelowRange, 1.0, t),
            Ok(Progress::Arrived)
        );
        // Step size: at most 1 mm, at most half the trigger height.
        assert_eq!(approach_step(2.0), 1.0);
        assert_eq!(approach_step(1.0), 0.5);
        assert_eq!(approach_step(5.0), 1.0);
        // Near the trigger height: a third of it.
        assert_eq!(approach_step_at(2.0, None), 1.0);
        assert_eq!(approach_step_at(2.0, Some(4.5)), 1.0);
        assert!((approach_step_at(2.0, Some(3.9)) - 2.0 / 3.0).abs() < 1e-12);
        assert!((approach_step_at(1.0, Some(1.5)) - 1.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn plausible_start_is_one_span_beyond_the_calibration() {
        let map = FreqMap {
            f_lo: 3.0e6,
            f_hi: 3.1e6,
            h_lo: 0.0,
            h_hi: 5.0,
            coeffs: vec![],
            rms: 0.0,
            max_residual: 0.0,
            points: vec![],
            settings: String::new(),
        };
        let m = |freq: f64, samples: usize, far: usize| EddyProbeMeasurement {
            samples,
            errors: 0,
            far,
            first_error: None,
            data: 0.0,
            freq,
            freq_std: 0.0,
            height: None,
        };
        assert!(
            plausible_start(&m(0.0, 0, 5), &map).is_ok(),
            "far is plausible"
        );
        for f in [2.9e6, 3.0e6, 3.05e6, 3.2e6] {
            assert!(plausible_start(&m(f, 10, 0), &map).is_ok(), "{f}");
        }
        for f in [2.89e6, 3.21e6, 2.25e6, 6.0e6] {
            assert!(plausible_start(&m(f, 10, 0), &map).is_err(), "{f}");
        }
    }

    #[test]
    fn rearm_lift_is_limit_checked_when_known_and_small_when_not() {
        // Unknown Z: trigger height + 1 mm.
        assert_eq!(rearm_lift(None, 250.0, 2.0, 2.0), Ok(3.0));
        // Known: 2 x retract, clamped to the axis top.
        assert_eq!(rearm_lift(Some(10.0), 250.0, 2.0, 2.0), Ok(4.0));
        assert_eq!(rearm_lift(Some(248.5), 250.0, 2.0, 2.0), Ok(1.5));
        assert!(rearm_lift(Some(249.95), 250.0, 2.0, 2.0).is_err());
        assert!(rearm_lift(Some(250.0), 250.0, 2.0, 2.0).is_err());
    }
}

#[cfg(test)]
mod at_rest_tests {
    use super::*;
    use kiseki_host::trigger::{MotorResult, TriggeredReport};

    fn motor(planned_end: i128, at_trigger: Option<i128>, final_position: i128) -> MotorResult {
        MotorResult {
            device: 0,
            motor: 0,
            start_tick: 0,
            start_tick_ext: 0,
            start_position: 0,
            planned_end,
            trigger_tick: at_trigger.map(|_| 0.0),
            at_trigger,
            final_position,
            final_stream_ticks: 0,
            overshoot: None,
            at_trigger_uncertainty: None,
        }
    }

    fn report(outcome: Outcome, motors: Vec<MotorResult>) -> TriggeredReport {
        TriggeredReport {
            outcome,
            trigger_tick: Some(0),
            motors,
            stops: Vec::new(),
            unreachable: Vec::new(),
            recovered: Vec::new(),
            lost_arming: Vec::new(),
            unanswered: Vec::new(),
            reference_uncertainty: None,
            late_steps: None,
            step_lags: Vec::new(),
        }
    }

    #[test]
    fn at_rest_only_when_every_member_finished_before_the_trigger() {
        let u = || Outcome::StopUnconfirmed(vec![0]);
        // The at-rest case (hardware session 2026-12-02).
        assert!(every_motor_finished_before_the_trigger(&report(
            u(),
            vec![motor(100, Some(100), 100)]
        )));
        // Trigger mid-step, the stop never reached the motor device (relay
        // route gone): the motor ran on to its end. A failed stop path.
        assert!(!every_motor_finished_before_the_trigger(&report(
            u(),
            vec![motor(100, Some(60), 100)]
        )));
        // Stopped short of the planned end.
        assert!(!every_motor_finished_before_the_trigger(&report(
            u(),
            vec![motor(100, Some(100), 80)]
        )));
        // No trigger position.
        assert!(!every_motor_finished_before_the_trigger(&report(
            u(),
            vec![motor(100, None, 100)]
        )));
        // Several Z motors: one not at rest fails the check.
        assert!(!every_motor_finished_before_the_trigger(&report(
            u(),
            vec![motor(100, Some(100), 100), motor(100, Some(70), 100)]
        )));
        // No members, or another outcome.
        assert!(!every_motor_finished_before_the_trigger(&report(
            u(),
            vec![]
        )));
        assert!(!every_motor_finished_before_the_trigger(&report(
            Outcome::StoppedAtDeadline,
            vec![motor(100, Some(100), 100)]
        )));
    }

    #[test]
    fn far_move_at_rest_is_the_range_entry_not_the_end() {
        let at_rest = || {
            report(
                Outcome::StopUnconfirmed(vec![0]),
                vec![motor(100, Some(100), 100)],
            )
        };
        // The far move: an at-rest unconfirmed stop goes on to the
        // stationary reading and the checked steps like an entry stop.
        assert!(far_move_entered(true, &at_rest()));
        assert!(far_move_entered(true, &report(Outcome::Triggered, vec![])));
        assert!(far_move_entered(
            true,
            &report(Outcome::AlreadyTriggered, vec![])
        ));
        // Not at rest, or not a stop: not an entry.
        assert!(!far_move_entered(
            true,
            &report(
                Outcome::StopUnconfirmed(vec![0]),
                vec![motor(100, Some(60), 100)]
            )
        ));
        assert!(!far_move_entered(
            true,
            &report(Outcome::NotTriggered, vec![])
        ));
        assert!(!far_move_entered(
            true,
            &report(Outcome::StoppedAtDeadline, vec![])
        ));
        // A step (armed at the trigger height) is never an entry: its
        // at-rest case is the end of the approach (ksk-94fx).
        assert!(!far_move_entered(false, &at_rest()));
        assert!(!far_move_entered(
            false,
            &report(Outcome::Triggered, vec![])
        ));
    }
}
