// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-current Z probe on the host (`docs/eddy-probe.md`): bring-up,
//! stationary readings, the calibration session with its guarded manual Z
//! jog, and Z homing against the probe.
//!
//! The device only compares raw DATA with a raw threshold; every
//! conversion to frequency and height is here, through the calibration
//! map ([`kiseki_config::probe::FreqMap`]).
//!
//! Safety (a Z homing bug drives the nozzle into the bed): every refusal
//! is checked before motion; the approach is a triggered move bounded to
//! the axis travel plus `2 x retract`; a probe error or stale stream
//! during the approach stops the motors on the device (fw-core) and faults
//! the machine here; Z is set from a stationary reading after the stop,
//! which must agree with the trigger height; the manual jog moves at most
//! 1 mm per step and a bounded total, only during calibration.

use crate::MachineError;
use crate::homing::{Approach, HomingReport, TrigErr};
use crate::machine::Inner;
use kiseki_config::Axis;
use kiseki_config::probe::{FreqMap, MapHeight, ProbeConfig as Cfg};
use kiseki_host::HostError;
use kiseki_host::trigger::Outcome;
use kiseki_proto::{GroupError, ProbeChipId, ProbeReading, TriggerCondition};
use std::path::PathBuf;
use std::time::Duration;

/// Largest single manual Z jog, mm.
pub const MAX_JOG_MM: f64 = 1.0;
/// Stationary sampling time for homing and `probe`, ms.
pub const READ_MS: u64 = 100;
/// After the approach stops, Z from the stationary reading must lie
/// within this much below the trigger height, mm (overshoot is about
/// speed x 8 ms; more means the reading or the stop is wrong).
pub const AGREE_BELOW: f64 = 0.5;
/// ... and this much above it, mm (noise and the conversion's mean).
pub const AGREE_ABOVE: f64 = 0.25;

/// The probe at run time.
#[derive(Debug, Clone)]
pub(crate) struct ProbeRt {
    pub cfg: Cfg,
    /// Configuration result at bring-up (the chip ids or why not).
    pub ready: Result<ProbeChipId, String>,
    /// The calibration in force (from the file at load, or a new run).
    pub map: Option<FreqMap>,
    /// Why there is none.
    pub problem: Option<String>,
    /// A calibration session is open.
    pub session: Option<Session>,
}

/// A calibration session.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Session {
    /// Downward manual jog so far, mm (upward jogs are not credited).
    pub down: f64,
}

/// A stationary probe reading.
#[derive(Debug, Clone)]
pub struct ProbeMeasurement {
    /// Error-free samples averaged.
    pub samples: usize,
    /// Samples with an error (any error fails homing and calibration).
    pub errors: usize,
    /// The first error seen.
    pub first_error: Option<ProbeReading>,
    /// Mean DATA.
    pub data: f64,
    /// Mean sensor frequency, Hz.
    pub freq: f64,
    /// Standard deviation of the frequency over the samples, Hz.
    pub freq_std: f64,
    /// Through the calibration, if there is one.
    pub height: Option<MapHeight>,
}

impl std::fmt::Display for ProbeMeasurement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:.1} Hz (± {:.1} Hz, {} samples, DATA {:.0})",
            self.freq, self.freq_std, self.samples, self.data
        )?;
        match self.height {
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
pub struct ProbeCalibrationReport {
    /// The map (also in force now).
    pub map: FreqMap,
    /// Fit warnings.
    pub warnings: Vec<String>,
    /// Where it was written.
    pub file: PathBuf,
}

/// Probe status for display.
#[derive(Debug, Clone)]
pub struct ProbeStatus {
    /// Name.
    pub name: String,
    /// Configured at bring-up (chip ids) or why not.
    pub ready: Result<ProbeChipId, String>,
    /// The calibration in force, or why there is none.
    pub calibration: Result<FreqMap, String>,
    /// A calibration session is open: downward jog so far and its bound, mm.
    pub session: Option<(f64, f64)>,
    /// A reading now (if the probe is ready).
    pub reading: Option<Result<ProbeMeasurement, String>>,
}

/// The wire configuration of `p` for a device ticking at `rate` Hz.
pub(crate) fn wire_config(p: &Cfg, rate: f64) -> kiseki_proto::ProbeConfig {
    let t_c = p.conversion_s();
    let ticks = |s: f64| (s * rate).round().clamp(1.0, f64::from(u32::MAX >> 1)) as u32;
    kiseki_proto::ProbeConfig {
        probe: 0,
        bus: p.wire_bus(),
        address: p.address,
        channel: p.channel,
        rcount: p.rcount(),
        settlecount: p.settlecount(),
        clock_dividers: p.clock_dividers(),
        idrive: p.drive_current,
        clock: match p.clock {
            kiseki_config::probe::ClockSource::External => kiseki_proto::ProbeClock::External,
            kiseki_config::probe::ClockSource::Internal => kiseki_proto::ProbeClock::Internal,
        },
        deglitch: p.deglitch,
        // Half a conversion plus half the firmware's 1 ms poll.
        sample_offset_ticks: ticks(t_c / 2.0 + 0.0005),
        // Four conversions plus 10 ms of task and batch slack: at 5 mm/s
        // that is at most about 0.13 mm of blind travel before the device
        // stops on a stalled probe.
        stale_ticks: ticks(4.0 * t_c + 0.010).max(ticks(0.001)),
    }
}

impl ProbeRt {
    /// Configure the probe on its device (bring-up). A failure is kept
    /// (and reported as a warning), not fatal: the machine runs, Z homing
    /// with the probe refuses.
    pub(crate) fn connect<L: kiseki_link::BlockingLink>(
        cfg: &kiseki_config::PrinterConfig,
        devs: &mut [kiseki_host::trigger::Device<L>],
        warnings: &mut Vec<String>,
    ) -> Option<ProbeRt>
    where
        L::Error: std::fmt::Debug,
    {
        let p = cfg.probe.clone()?;
        let d = &mut devs[p.device];
        let wire = wire_config(&p, f64::from(d.info.caps.tick_rate_hz.max(1)));
        let ready = d.client.configure_probe(&wire).map_err(|e| e.to_string());
        if let Err(e) = &ready {
            warnings.push(format!(
                "probe `{}` on device `{}`: {e}; Z homing with the probe is refused",
                p.name, cfg.devices[p.device].name
            ));
        }
        let problem = match &p.calibration_problem {
            None => None,
            Some(kiseki_config::probe::CalibrationProblem::Missing) => Some(format!(
                "not calibrated ({} does not exist): run `probe-calibrate start`",
                p.calibration_file.display()
            )),
            Some(kiseki_config::probe::CalibrationProblem::Mismatch { file, config }) => {
                Some(format!(
                    "the calibration {} was made with other chip settings (file: {file}; config: {config}): run `probe-calibrate start` again",
                    p.calibration_file.display()
                ))
            }
        };
        Some(ProbeRt {
            map: p.calibration.clone(),
            cfg: p,
            ready,
            problem,
            session: None,
        })
    }
}

impl Inner {
    fn probe_ref(&self) -> Result<&ProbeRt, MachineError> {
        self.probe
            .as_ref()
            .ok_or_else(|| MachineError::Refused("the config has no `probe`".into()))
    }

    fn probe_ready(&self) -> Result<&ProbeRt, MachineError> {
        let p = self.probe_ref()?;
        if let Err(e) = &p.ready {
            return Err(MachineError::Refused(format!(
                "probe `{}` is not working ({e}); fix it and restart",
                p.cfg.name
            )));
        }
        Ok(p)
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
    pub(crate) fn probe_measure(
        &mut self,
        dwell: Duration,
    ) -> Result<ProbeMeasurement, MachineError> {
        let p = self.probe_ready()?.clone();
        let d = p.cfg.device;
        let dname = self.dname(d);
        let dev_err = |e: HostError| MachineError::Device {
            device: dname.clone(),
            source: e,
        };
        let clk = self.clock();
        let t_c = p.cfg.conversion_s();
        let rate = f64::from(self.devs[d].info.caps.tick_rate_hz.max(1));
        let _ = self.devs[d].client.take_probe();
        self.devs[d].client.probe_stream(0, 1).map_err(dev_err)?;
        let start = clk.now();
        let from = self.devs[d].clock.tick_at(start) + (t_c * rate).ceil() as u64;
        let to = from + (dwell.as_secs_f64() * rate) as u64;
        // A batch leaves the device at most every 20 ms.
        let until = dwell + Duration::from_secs_f64(t_c) + Duration::from_millis(40);
        let mut readings: Vec<ProbeReading> = Vec::new();
        let r = loop {
            if self.abort.load(std::sync::atomic::Ordering::Relaxed) {
                break Err(MachineError::Probe("aborted".into()));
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
            for b in dv.client.take_probe() {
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
        let off = self.devs[d].client.probe_stream(0, 0);
        r?;
        off.map_err(dev_err)?;
        let good: Vec<f64> = readings
            .iter()
            .filter_map(|r| r.value())
            .map(f64::from)
            .collect();
        let errors = readings.len() - good.len();
        let first_error = readings.iter().copied().find(|r| r.value().is_none());
        if good.is_empty() {
            return Err(MachineError::Probe(format!(
                "no probe sample in {} ms ({} errors{}): is the probe sampling?",
                dwell.as_millis(),
                errors,
                first_error.map_or(String::new(), |e| format!(", first {e:?}"))
            )));
        }
        let n = good.len() as f64;
        let data = good.iter().sum::<f64>() / n;
        let k = p.cfg.freq_of_data(1 << 20) / f64::from(1u32 << 20);
        let freq = data * k;
        let var = good.iter().map(|v| (v * k - freq).powi(2)).sum::<f64>() / n;
        Ok(ProbeMeasurement {
            samples: good.len(),
            errors,
            first_error,
            data,
            freq,
            freq_std: var.sqrt(),
            height: p.map.as_ref().map(|m| m.height(freq)),
        })
    }

    /// Status (with a reading when the probe works).
    pub(crate) fn probe_status(&mut self) -> Result<ProbeStatus, MachineError> {
        let p = self.probe_ref()?.clone();
        let reading = p.ready.is_ok().then(|| {
            self.probe_measure(Duration::from_millis(READ_MS))
                .map_err(|e| e.to_string())
        });
        Ok(ProbeStatus {
            name: p.cfg.name.clone(),
            ready: p.ready.clone(),
            calibration: p
                .map
                .clone()
                .ok_or_else(|| p.problem.clone().unwrap_or_default()),
            session: p.session.map(|s| (s.down, p.cfg.calibrate.max_descent)),
            reading,
        })
    }

    /// Set axis `axis`'s position to `value` where the motors stand
    /// (every motor of the axis moves only this axis: Z).
    fn set_axis_here(&mut self, axis: Axis, value: f64) {
        for (i, m) in self.motors.iter_mut().enumerate() {
            let r = self.kin.row(i);
            if r[axis.index()] != 0.0 {
                m.offset_mm += r[axis.index()] * value - m.mm();
            }
        }
    }

    // ---------------------------------------------------------- calibration

    /// Open a calibration session: X and Y homed, move to the calibration
    /// X/Y; Z becomes unhomed (the jog is blind until `accept`).
    pub(crate) fn probe_cal_begin(&mut self) -> Result<ProbeMeasurement, MachineError> {
        let p = self.probe_ready()?.clone();
        if !(self.homed[0] && self.homed[1]) {
            return Err(MachineError::Refused(
                "probe calibration: home X and Y first (`home x y`)".into(),
            ));
        }
        let (x, y) = p.cfg.calibration_xy;
        let cur = self.toolhead();
        let k = self.cfg.kinematics;
        self.move_toolhead(
            cur,
            [x, y, cur[2]],
            k.max_velocity,
            None,
            [true, true, false],
        )?;
        self.homed[2] = false;
        if let Some(pr) = self.probe.as_mut() {
            pr.session = Some(Session { down: 0.0 });
        }
        self.probe_measure(Duration::from_millis(READ_MS))
    }

    /// Manual Z jog during calibration: `d` mm (negative = down), at most
    /// [`MAX_JOG_MM`], total descent bounded.
    pub(crate) fn probe_jog(&mut self, d: f64) -> Result<ProbeMeasurement, MachineError> {
        let p = self.probe_ready()?.clone();
        let Some(s) = p.session else {
            return Err(MachineError::Refused(
                "zjog is only allowed during probe calibration (`probe-calibrate start`)".into(),
            ));
        };
        if !(d.is_finite() && d != 0.0 && d.abs() <= MAX_JOG_MM) {
            return Err(MachineError::Refused(format!(
                "zjog {d}: a step is a nonzero distance of at most {MAX_JOG_MM} mm"
            )));
        }
        let c = p.cfg.calibrate;
        let down = s.down + (-d).max(0.0);
        if down > c.max_descent + 1e-9 {
            return Err(MachineError::Refused(format!(
                "zjog {d}: the session has gone down {:.2} mm, the bound is {} mm (`calibrate {{ max-descent }}`); abort and check the setup",
                s.down, c.max_descent
            )));
        }
        let accel = self.cfg.axis(Axis::Z).max_accel;
        self.axis_move(Axis::Z, d, c.speed, accel)?;
        if let Some(pr) = self.probe.as_mut()
            && let Some(s) = pr.session.as_mut()
        {
            s.down = down;
        }
        self.probe_measure(Duration::from_millis(READ_MS))
    }

    /// End a calibration session without a result.
    pub(crate) fn probe_cal_abort(&mut self) {
        if let Some(p) = self.probe.as_mut() {
            p.session = None;
        }
    }

    /// Accept the jogged position as Z = 0, sweep up, fit, write the file.
    pub(crate) fn probe_cal_accept(&mut self) -> Result<ProbeCalibrationReport, MachineError> {
        let p = self.probe_ready()?.clone();
        if p.session.is_none() {
            return Err(MachineError::Refused(
                "no calibration session (`probe-calibrate start`)".into(),
            ));
        }
        // Whatever happens next, the session is over.
        self.probe_cal_abort();
        let r = self.probe_sweep(&p);
        if r.is_err() {
            // Z is only known relative to the paper test: not homed.
            self.homed[2] = false;
        }
        r
    }

    fn probe_sweep(&mut self, p: &ProbeRt) -> Result<ProbeCalibrationReport, MachineError> {
        let c = p.cfg.calibrate;
        self.set_axis_here(Axis::Z, 0.0);
        let zmax = self.cfg.axis(Axis::Z).max;
        let accel = self.cfg.axis(Axis::Z).max_accel;
        let n = (c.height / c.step).round() as usize;
        let mut points = Vec::with_capacity(n + 1);
        for i in 0..=n {
            let z = (i as f64 * c.step).min(zmax);
            let cur = self.toolhead();
            self.move_toolhead(
                cur,
                [cur[0], cur[1], z],
                c.speed,
                Some(accel),
                [false, false, true],
            )?;
            self.abort_point(Axis::Z)?;
            self.wait_serviced(Duration::from_secs_f64(c.settle_ms / 1000.0))?;
            let m = self.probe_measure(Duration::from_secs_f64(c.dwell_ms / 1000.0))?;
            if m.errors > 0 || m.samples < 3 {
                return Err(MachineError::Probe(format!(
                    "calibration at Z{z:.3}: {m}: the probe must read cleanly at every height"
                )));
            }
            if m.freq >= p.cfg.max_freq() * 0.98 {
                return Err(MachineError::Probe(format!(
                    "calibration at Z{z:.3}: {:.0} Hz is at the chip's limit {:.0} Hz (f_IN < f_REF/4): raise `fin-divider`",
                    m.freq,
                    p.cfg.max_freq()
                )));
            }
            points.push((z, m.freq));
        }
        let (map, warnings) =
            FreqMap::fit(&points, p.cfg.settings()).map_err(MachineError::Probe)?;
        let file = p.cfg.calibration_file.clone();
        write_atomic(&file, &map.to_kdl(&p.cfg.name))
            .map_err(|e| MachineError::Probe(format!("writing {}: {e}", file.display())))?;
        if let Some(pr) = self.probe.as_mut() {
            pr.map = Some(map.clone());
            pr.problem = None;
        }
        // Z is known from the paper test, but home it with the probe
        // before printing (the documented procedure).
        self.homed[2] = false;
        Ok(ProbeCalibrationReport {
            map,
            warnings,
            file,
        })
    }

    // ---------------------------------------------------------- homing

    /// Everything Z probe homing needs, checked before any motion.
    pub(crate) fn validate_probe_homing(&mut self) -> Result<(), MachineError> {
        let axis = Axis::Z;
        let ac = self.cfg.axis(axis).clone();
        let h = ac
            .homing
            .clone()
            .ok_or_else(|| MachineError::Refused("homing z: no `homing`".into()))?;
        let p = self.probe_ready()?.clone();
        if p.session.is_some() {
            return Err(MachineError::Refused(
                "homing z: a probe calibration session is open (`probe-calibrate accept` or `abort`)".into(),
            ));
        }
        let Some(map) = &p.map else {
            return Err(MachineError::Refused(format!(
                "homing z: probe `{}`: {}",
                p.cfg.name,
                p.problem.clone().unwrap_or_else(|| "not calibrated".into())
            )));
        };
        if !(self.homed[0] && self.homed[1]) {
            return Err(MachineError::Refused(
                "homing z: the probe homes at the Z `xy-position`: home X and Y first".into(),
            ));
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
        let travel = (ac.max - ac.min) + 2.0 * h.retract;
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

    fn probe_height_now(&mut self) -> Result<(ProbeMeasurement, MapHeight), MachineError> {
        let m = self.probe_measure(Duration::from_millis(READ_MS))?;
        if m.errors > 0 {
            return Err(self.homing_error(format!("probe reading has errors: {m}")));
        }
        let h = m.height.unwrap_or(MapHeight::AboveRange);
        Ok((m, h))
    }

    fn homing_error(&self, msg: String) -> MachineError {
        MachineError::Homing { axis: Axis::Z, msg }
    }

    /// Z homing with the probe (after [`Inner::validate_probe_homing`]).
    pub(crate) fn home_probe_run(
        &mut self,
        moved: &mut bool,
    ) -> Result<HomingReport, MachineError> {
        let axis = Axis::Z;
        let ac = self.cfg.axis(axis).clone();
        let Some(h) = ac.homing.clone() else {
            return Err(self.homing_error("no homing".into()));
        };
        let p = self.probe_ready()?.clone();
        let Some(map) = p.map.clone() else {
            return Err(self.homing_error("not calibrated".into()));
        };
        let trig = p.cfg.trigger_height;
        let safe = trig + p.cfg.safe_start;
        // 1. The coil over the bed.
        if let Some((x, y)) = h.xy {
            let cur = self.toolhead();
            let k = self.cfg.kinematics;
            let homed = self.homed;
            self.move_toolhead(cur, [x, y, cur[2]], k.max_velocity, None, homed)?;
            *moved = true;
            self.abort_point(axis)?;
        }
        let known = self.homed[2];
        let here = self.toolhead()[2];
        self.homed[2] = false;
        // 2. Too close already: lift first (bounded), then it must read
        // far enough.
        let lift = (2.0 * h.retract).max(safe + 1.0);
        let mut lifted = false;
        let near = |m: MapHeight| match m {
            MapHeight::Height(v) => v < safe,
            MapHeight::BelowRange => true,
            MapHeight::AboveRange => false,
        };
        let (_, now) = self.probe_height_now()?;
        if near(now) {
            self.probe_lift(lift, known, here, &h)?;
            *moved = true;
            lifted = true;
            let (m2, now2) = self.probe_height_now()?;
            if near(now2) {
                return Err(self.homing_error(format!(
                    "the probe still reads near the bed after lifting {lift} mm ({m2}): check the probe, its calibration and that the coil is over the bed"
                )));
            }
        }
        // 3. Approach with the device trigger at the trigger height.
        let f_trig = map
            .freq_at(trig)
            .ok_or_else(|| self.homing_error("trigger height outside the calibration".into()))?;
        let cond = TriggerCondition::Probe {
            probe: 0,
            above: true,
            threshold: p.cfg.data_of_freq(f_trig),
            count: p.cfg.trigger_samples,
        };
        let travel = (ac.max - ac.min) + 2.0 * h.retract;
        let start_z = self.toolhead()[2];
        let mut clock_retries = 0;
        let mut retried_trigger = false;
        let rep = loop {
            let (rep, members) = match self.triggered(
                axis,
                -travel,
                h.speed,
                h.accel,
                p.cfg.device,
                cond,
                0.0,
            ) {
                Ok(r) => r,
                Err(TrigErr::Refused(e)) => return Err(e),
                Err(TrigErr::Host(HostError::ClockQuality { .. })) if clock_retries < 3 => {
                    clock_retries += 1;
                    continue;
                }
                Err(TrigErr::Host(HostError::Group(GroupError::ProbeNotReady))) => {
                    // Refused at arm: nothing of this move ran.
                    return Err(self.homing_error(
                            "the device refused to arm the probe trigger (not configured, no fresh error-free sample): check `probe`".into(),
                        ));
                }
                Err(TrigErr::Host(e)) => {
                    let msg = format!("homing z: triggered move failed: {e}");
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            };
            *moved = true;
            for (r, &i) in rep.motors.iter().zip(&members) {
                self.motors[i].raw = r.final_position;
            }
            match &rep.outcome {
                Outcome::Triggered => break rep,
                Outcome::AlreadyTriggered if !retried_trigger => {
                    // Read far enough a moment ago, past the threshold at
                    // arm: lift once more and retry.
                    retried_trigger = true;
                    self.probe_lift(lift, false, 0.0, &h)?;
                    lifted = true;
                    continue;
                }
                Outcome::AlreadyTriggered => {
                    return Err(self.homing_error(
                        "the probe reads past the trigger height even after lifting: check the probe and its calibration".into(),
                    ));
                }
                Outcome::NotTriggered => {
                    return Err(self.homing_error(format!(
                        "the probe did not trigger within {travel:.1} mm: is the coil over the bed? check `probe`"
                    )));
                }
                Outcome::Fault(f) => {
                    let msg = format!(
                        "homing z: device fault {:?} on {:?} during the probe approach (motion stopped)",
                        f.code, f.source
                    );
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
                Outcome::StopUnconfirmed(_) | Outcome::StoppedAtDeadline => {
                    let msg = format!("homing z: probe approach ended badly: {:?}", rep.outcome);
                    self.fault(msg.clone());
                    return Err(MachineError::Faulted(msg));
                }
            }
        };
        self.abort_point(axis)?;
        // 4. Stationary reading through the map sets Z.
        let stop_z = self.toolhead()[2];
        let (m, now) = self.probe_height_now()?;
        let MapHeight::Height(z) = now else {
            return Err(self.homing_error(format!(
                "after the trigger the probe reads outside the calibration ({m})"
            )));
        };
        if !(trig - AGREE_BELOW..=trig + AGREE_ABOVE).contains(&z) {
            return Err(self.homing_error(format!(
                "after the trigger at {trig} mm the probe reads {z:.4} mm: expected within -{AGREE_BELOW}/+{AGREE_ABOVE} mm; check the probe and its calibration"
            )));
        }
        self.set_axis_here(axis, z);
        self.homed[2] = true;
        // 5. Retract to an absolute height.
        let cur = self.toolhead();
        let homed = self.homed;
        self.move_toolhead(
            cur,
            [cur[0], cur[1], trig + h.retract],
            h.speed,
            Some(h.accel),
            homed,
        )?;
        let overshoot = rep
            .motors
            .iter()
            .zip(self.kin.axis_motors(axis))
            .filter_map(|(r, i)| {
                r.overshoot
                    .map(|o| (o as f64 / kiseki_motion_eval::ONE as f64 / self.motors[i].spm).abs())
            })
            .fold(0.0, f64::max);
        Ok(HomingReport {
            axis,
            correction: z - stop_z,
            approaches: vec![Approach {
                speed: h.speed,
                shift: z - stop_z,
                travel: (start_z - stop_z).abs(),
                overshoot,
                uncertainty: 0.0,
                stop_latency: rep.stop_latency(),
                backed_off: lifted,
                clock_retries,
            }],
            probe: Some(m),
        })
    }

    /// Lift Z by `d` (blind unless the position is `known`).
    fn probe_lift(
        &mut self,
        d: f64,
        known: bool,
        here: f64,
        h: &kiseki_config::HomingConfig,
    ) -> Result<(), MachineError> {
        let mut d = d;
        if known {
            d = d.min((self.cfg.axis(Axis::Z).max - here).max(0.0));
        }
        if d <= 0.0 {
            return Err(self.homing_error(
                "the probe reads near the bed at the top of the Z axis: check the probe".into(),
            ));
        }
        self.axis_move(Axis::Z, d, h.speed, h.accel)?;
        self.abort_point(Axis::Z)
    }
}

/// Write `text` to `path` atomically (a temporary file in the same
/// directory, flushed, then renamed over it).
fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let tmp = path.with_extension("kdl.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}
