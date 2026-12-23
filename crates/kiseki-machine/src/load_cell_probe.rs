// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One approach of the Z axis toward the bed through the load cell
//! (`docs/load-cell.md` "Homing and probing"), shared by Z homing and
//! the probe descents of `probe.at`, the bed mesh and Z tilt:
//!
//! 1. the stream on (every reading), the toolhead at rest;
//! 2. the tare from the last `tare-samples` readings taken at rest
//!    (refused when they spread by more than `tare-spread`);
//! 3. `TriggerCondition::LoadCell` armed with the config's direction,
//!    threshold, limit and count, the approach at `probe-speed` /
//!    `probe-accel`;
//! 4. the readings read before the device began its stop
//!    (`read_before_stop`, the stop tick from the trigger report), each
//!    placed at the axis travel of its tick (the bit-exact mirror of the
//!    approach's streams, through the clock models), windowed from the
//!    trigger position back by [`FIT_WINDOW_MM`];
//! 5. the contact fitted (`fit_contact`); a refusal is an error, never a
//!    height. The stream goes off on every exit.
//!
//! Every way this ends without a fitted contact is an error: a load cell
//! that did not configure, no or too few readings, a failed or unsteady
//! tare, an arm refused, no trigger within the travel, a fit refused, a
//! contact past the trigger, late steps; a device fault (the force limit,
//! a failed or stale reading) or a lost stop faults the machine. The
//! device stops the axis itself on the trigger, the force limit and every
//! reading fault; the host never needs to stop it.

use crate::MachineError;
use crate::homing::TrigErr;
use crate::kinematics::KinematicsModel;
use crate::machine::Inner;
use kiseki_config::Axis;
use kiseki_host::HostError;
use kiseki_host::load_cell::{Contact, FitError, FitLimits, TareError};
use kiseki_host::motion::Mirror;
use kiseki_host::trigger::{Outcome, TriggeredReport};
use kiseki_motion_eval::RawPosition;
use kiseki_proto::{GroupError, LoadCellDirection, LoadCellSample, Tick, TriggerCondition};
use std::time::Duration;

/// How far back from the trigger position the contact fit takes its
/// samples, mm of Z travel. At 2 mm/s and 80 conversions per second that
/// is 40 readings, most in free air: the contact lies the threshold's
/// compression plus a few readings before the trigger.
pub const FIT_WINDOW_MM: f64 = 1.0;

/// Longest wait for the tare's readings once at rest, in conversion
/// periods on top of `tare-samples` (the reader's batching and the median
/// filter's start included).
const TARE_WAIT_PERIODS: f64 = 12.0;

/// One approach through the load cell that found the contact.
#[derive(Debug, Clone)]
pub(crate) struct LcApproach {
    /// The triggered move's report; each motor's `at_trigger` replaced by
    /// its position at the fitted contact, `overshoot` from there.
    pub rep: TriggeredReport,
    /// Per report motor, the machine motor index.
    pub members: Vec<usize>,
    /// The fit; `position` is the travel from the start of the approach,
    /// mm.
    pub contact: Contact,
    /// Travel from the start of the approach to the trigger, mm.
    pub trigger_travel: f64,
    /// Travel from the start of the approach to where it stopped, mm.
    pub stop_travel: f64,
    /// The tare, counts.
    pub tare: i32,
    /// The largest force read before the stop, counts from the tare in
    /// the pressing direction.
    pub peak: f64,
    /// The samples of the approach and the tare before it, oldest first.
    pub samples: Vec<LoadCellSample>,
}

impl LcApproach {
    /// Travel from the contact to the trigger, mm: how far past the
    /// contact the device fired.
    pub fn past_contact(&self) -> f64 {
        self.trigger_travel - self.contact.position
    }

    /// Travel from the trigger to where the axis stopped, mm.
    pub fn overshoot_mm(&self) -> f64 {
        self.stop_travel - self.trigger_travel
    }
}

/// Where an approach that may have pressed into the bed left the Z
/// motors, and how far back up takes the nozzle off the bed: to the
/// trigger position plus [`FIT_WINDOW_MM`] (the contact lies within the
/// window before the trigger) when it triggered, else to the start.
#[derive(Debug, Clone)]
pub(crate) struct Pressed {
    /// Machine motor index, raw position to move back to, after the stop.
    pub motors: Vec<(usize, RawPosition, RawPosition)>,
    /// Axis travel from there to the stop, mm.
    pub travel: f64,
    /// How it ended, for the refusal of the next approach.
    pub why: String,
}

impl Pressed {
    /// The travel still to go back up, mm: how far the lead motor stands
    /// below the position to move back to (0 at or above it). `raw` is
    /// the machine's motor positions.
    pub fn remaining(&self, raw: impl Fn(usize) -> RawPosition) -> f64 {
        let Some(&(i, back, stop)) = self.motors.first() else {
            return 0.0;
        };
        let span = (stop - back) as f64;
        if span == 0.0 {
            return 0.0;
        }
        // Share of the way from there toward the stop, 1 at the stop.
        ((raw(i) - back) as f64 / span).max(0.0) * self.travel
    }
}

/// Why no fit: in words, for an error message.
pub(crate) fn fit_error_text(e: &FitError) -> String {
    match e {
        FitError::BadInput => "a sample position or force is not finite".into(),
        FitError::Degenerate => "the samples span no travel".into(),
        FitError::TooFewFree(n) => format!(
            "only {n} samples in free air before the contact (the approach started too close to the bed, or the bed was touched early)"
        ),
        FitError::TooFewPressed(n) => format!("only {n} samples pressed after the contact"),
        FitError::ShortPress { steps, min } => format!(
            "the press spans {steps:.1} sample steps of travel, fewer than {min} (the nozzle did not move while pressed)"
        ),
        FitError::NoRise { rise, min } => format!(
            "the force rose by {rise:.0} counts after the contact, less than {min:.0} (a soft or moving contact)"
        ),
        FitError::Noisy { rms, max } => format!(
            "the samples scatter {rms:.0} counts rms about the fit, more than {max:.0} (vibration, a noisy cell)"
        ),
        FitError::Baseline { change, max } => format!(
            "the force in free air changed by {change:.0} counts over the approach, more than {max:.0} (drift, a dragging cable, an early touch)"
        ),
    }
}

/// The good readings of `samples` (in arrival order, the first within half
/// a tick wrap of `anchor`, no gap of half a wrap between two) read before
/// the extended tick `stop`, each with its extended tick: the ticks
/// unwrapped in order, each near the one before.
/// A reading counts as read at its tick plus `sample_offset_ticks`
/// ([`kiseki_host::load_cell::read_before_stop`] on extended ticks).
pub(crate) fn read_before_stop_ext(
    samples: &[LoadCellSample],
    anchor: u64,
    sample_offset_ticks: u32,
    stop: u64,
) -> Vec<(u64, i32)> {
    let mut prev = anchor;
    let mut out = Vec::new();
    for s in samples {
        let t = kiseki_proto::extend_tick(s.tick, prev);
        prev = t;
        if let kiseki_proto::LoadCellReading::Raw(v) = s.reading
            && t + u64::from(sample_offset_ticks) < stop
        {
            out.push((t, v));
        }
    }
    out
}

/// The standard error, s, of the delay error measured from the contacts
/// `a` at speed `v1` and `b` at `v2` (mm, mm/s): the standard errors of the
/// two means combined, over the speed difference (each um of scatter in a
/// mean is a ms of delay per mm/s between the speeds). Infinite with fewer
/// than two contacts at a speed.
pub(crate) fn delay_error_sd(a: &[f64], b: &[f64], v1: f64, v2: f64) -> f64 {
    let se2 = |v: &[f64]| {
        if v.len() < 2 {
            return f64::INFINITY;
        }
        let n = v.len() as f64;
        let m = v.iter().sum::<f64>() / n;
        v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0) / n
    };
    (se2(a) + se2(b)).sqrt() / (v2 - v1).abs().max(1e-9)
}

fn probe_err(msg: impl Into<String>) -> MachineError {
    MachineError::Probe(msg.into())
}

impl Inner {
    /// The load cell `name` for homing or probing: configured at bring-up
    /// (or the last recover). A cell that failed to configure is refused.
    pub(crate) fn load_cell_for_probing(
        &self,
        name: &str,
    ) -> Result<crate::load_cell::LoadCellRt, MachineError> {
        let lc = self
            .load_cells
            .iter()
            .find(|l| l.cfg.name == name)
            .ok_or_else(|| probe_err(format!("no load cell `{name}`")))?;
        if let Err(why) = &lc.ready {
            return Err(probe_err(format!(
                "load cell `{name}` is not configured: {why}"
            )));
        }
        Ok(lc.clone())
    }

    /// Wait `d` with the machine serviced, the load cell's device pumped
    /// and its batches kept in `out` (those of load cell `index`).
    fn lc_collect(
        &mut self,
        dev: usize,
        index: u8,
        d: Duration,
        out: &mut Vec<LoadCellSample>,
    ) -> Result<(), MachineError> {
        let clk = self.clock();
        let start = clk.now();
        loop {
            if let Err(l) = self.service(&[]) {
                return Err(self.fault_lost(l));
            }
            if let Err(e) = self.devs[dev].client.pump(Duration::ZERO) {
                let msg = format!("load cell: device `{}`: {e}", self.dname(dev));
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
            self.lc_take(dev, index, out);
            let left = d.saturating_sub(clk.elapsed(start));
            if left.is_zero() {
                return Ok(());
            }
            clk.sleep(left.min(Duration::from_millis(2)));
        }
    }

    /// The batches of load cell `index` received so far, appended to
    /// `out`.
    fn lc_take(&mut self, dev: usize, index: u8, out: &mut Vec<LoadCellSample>) {
        for b in self.take_load_cell(dev) {
            if b.load_cell != index {
                continue;
            }
            let n = usize::from(b.count).min(b.samples.len());
            out.extend_from_slice(&b.samples[..n]);
        }
    }

    /// One approach of Z by `d` mm (negative: toward the bed) through the
    /// load cell `name` (see the module docs). `moved` is set once the
    /// triggered move ran. The motors' positions are updated from the
    /// report whatever the outcome. Errors: [`MachineError::Probe`] (the
    /// machine Ready, the axis stopped), [`MachineError::Faulted`].
    /// At `speed` instead of the cell's `probe-speed` when given (the
    /// sample-delay calibration).
    pub(crate) fn lc_approach(
        &mut self,
        name: &str,
        d: f64,
        speed: Option<f64>,
        moved: &mut bool,
    ) -> Result<LcApproach, MachineError> {
        let lc = self.load_cell_for_probing(name)?;
        let dev = lc.cfg.device;
        let idx = lc.cfg.index;
        let _ = self.devs[dev].client.take_load_cell();
        if let Err(e) = self.devs[dev].client.load_cell_stream(idx, 1) {
            // The request may have reached the device (a lost reply).
            let _ = self.devs[dev].client.load_cell_stream(idx, 0);
            let _ = self.devs[dev].client.take_load_cell();
            return Err(probe_err(format!(
                "load cell `{name}`: the stream did not start: {e}"
            )));
        }
        let mut samples = Vec::new();
        let mut pressed = None;
        let r = self.lc_approach_streaming(&lc, d, speed, moved, &mut samples, &mut pressed);
        let off = self.devs[dev].client.load_cell_stream(idx, 0);
        let mut tail = Vec::new();
        self.lc_take(dev, idx, &mut tail);
        // The approach's tare stops applying here, whatever the outcome.
        let now = self.clock().now();
        self.lc_tele_mark(name, now, "end", None);
        let r = match (r, pressed) {
            (Err(e), Some(p)) => Err(self.lc_back_off(&lc.cfg, p, e)),
            (r, _) => r,
        };
        let mut a = r?;
        if let Some(l) = self.load_cells.iter_mut().find(|l| l.cfg.name == name) {
            l.free_tare = Some(a.tare);
            l.pressed = None;
        }
        if let Err(e) = off {
            // The approach is done and fitted; a stream left on only
            // costs link bandwidth, and the next approach or recover
            // turns it off again. Reported, not fatal.
            note!("load cell `{name}`: turning the stream off failed: {e}");
        }
        a.samples = samples;
        Ok(a)
    }

    /// After an approach that triggered, or ended in a fault after it
    /// moved, and gave no height (`e`): the Z motors back to where the
    /// approach started (a move of known length, not a blind one), so a
    /// retry does not tare on the press this one made and press further.
    /// When the machine is faulted, or the move back fails, the cell keeps
    /// the [`Pressed`] marker: the next approach is refused until Z has
    /// moved back up by that travel.
    fn lc_back_off(
        &mut self,
        c: &kiseki_config::load_cell::LoadCellConfig,
        p: Pressed,
        e: MachineError,
    ) -> MachineError {
        let mark = |this: &mut Self, p: Pressed| {
            if let Some(l) = this.load_cells.iter_mut().find(|l| l.cfg.name == c.name) {
                l.pressed = Some(p);
            }
        };
        let MachineError::Probe(msg) = e else {
            // Faulted (or another failure): nothing moves now. The marker
            // refuses the next approach until Z is back up.
            mark(self, p);
            return e;
        };
        if p.travel <= 0.0 {
            return MachineError::Probe(msg);
        }
        let targets: Vec<(usize, RawPosition)> =
            p.motors.iter().map(|&(i, start, _)| (i, start)).collect();
        match self.axis_move_to(Axis::Z, &targets, p.travel, c.probe_speed, c.probe_accel) {
            Ok(()) => MachineError::Probe(format!(
                "{msg}; Z moved back up {:.3} mm, off the bed",
                p.travel
            )),
            Err(e2) => {
                let tail = format!(
                    "; moving Z back up {:.3} mm, off the bed, failed ({e2}): the nozzle may still press on the bed, and the next approach is refused until Z has moved up by that",
                    p.travel
                );
                mark(self, p);
                match e2 {
                    MachineError::Faulted(m) => MachineError::Faulted(format!("{msg}{tail} [{m}]")),
                    _ => MachineError::Probe(format!("{msg}{tail}")),
                }
            }
        }
    }

    fn lc_approach_streaming(
        &mut self,
        lc: &crate::load_cell::LoadCellRt,
        d: f64,
        speed: Option<f64>,
        moved: &mut bool,
        samples: &mut Vec<LoadCellSample>,
        pressed: &mut Option<Pressed>,
    ) -> Result<LcApproach, MachineError> {
        let c = &lc.cfg;
        // The last approach ended pressed and could not move back: refused
        // until Z has moved back up by its travel (a tare there would
        // count the limit from the press).
        if let Some(p) = &lc.pressed {
            let left = p.remaining(|i| self.motors[i].raw);
            if left > self.z_half_microstep() * 2.0 {
                return Err(probe_err(format!(
                    "load cell `{}`: the last approach ended pressed into the bed ({}) and Z has not moved back up since: move Z up by at least {left:.3} mm first (with Z not homed: FORCE_MOVE Z={:.2})",
                    c.name,
                    p.why,
                    (left * 100.0).ceil() / 100.0
                )));
            }
            if let Some(l) = self.load_cells.iter_mut().find(|l| l.cfg.name == c.name) {
                l.pressed = None;
            }
        }
        let speed = speed.unwrap_or(c.probe_speed);
        let (dev, idx) = (c.device, c.index);
        let period = 1.0 / f64::from(c.rate_sps.max(1));
        let batch_slack = Duration::from_secs_f64(
            (kiseki_proto::LOAD_CELL_BATCH_LEN as f64 + 1.0) * period + c.sample_delay_s.max(0.0),
        ) + Duration::from_millis(
            2 * u64::from(kiseki_proto::LOAD_CELL_BATCH_MIN_MS),
        );
        // 1-2. At rest: readings stamped from now on, then the tare.
        let rest_from_ext = self.devs[dev].clock.tick_now();
        let rest_from = rest_from_ext as Tick;
        let n = usize::from(c.tare_samples.max(1));
        let want = Duration::from_secs_f64((n as f64 + 3.0) * period) + batch_slack;
        let cap = want + Duration::from_secs_f64(TARE_WAIT_PERIODS * period);
        let clk = self.clock();
        let t0 = clk.now();
        self.lc_collect(dev, idx, want, samples)?;
        let at_rest = |s: &[LoadCellSample]| -> Vec<LoadCellSample> {
            s.iter()
                .filter(|x| kiseki_proto::tick_diff(x.tick, rest_from) >= 0)
                .copied()
                .collect()
        };
        while at_rest(samples).len() < n && clk.elapsed(t0) < cap {
            self.lc_collect(dev, idx, Duration::from_millis(10), samples)?;
        }
        let rest = at_rest(samples);
        let tare = kiseki_host::load_cell::tare(&rest, n, i64::from(c.tare_spread)).map_err(|e| {
            probe_err(match e {
                TareError::TooFew { got, want } => format!(
                    "load cell `{}`: tare: {got} readings at rest, {want} needed (check the chip and that the image has the load-cell reader)",
                    c.name
                ),
                TareError::Failed => format!(
                    "load cell `{}`: tare: a failed reading at rest",
                    c.name
                ),
                TareError::Unsteady { spread, max } => format!(
                    "load cell `{}`: tare: the readings at rest spread by {spread} counts, more than tare-spread {max} (the toolhead not at rest, a touching nozzle, a noisy cell)",
                    c.name
                ),
            })
        })?;
        let at = clk.now();
        self.lc_tele_mark(&c.name, at, "tare", Some(tare));
        // A tare the threshold or more from the last free-air one: the
        // nozzle may rest on the bed, and the device's limit, counted from
        // this tare, would not bound the absolute force.
        // Refused once: the kept tare is dropped, so a cell that really
        // drifted that far (heat, a cable) is not locked out; the next
        // approach runs as the first after the start.
        if let Some(free) = lc.free_tare {
            let off = (i64::from(tare) - i64::from(free)).unsigned_abs();
            if off >= u64::from(c.threshold) {
                if let Some(l) = self.load_cells.iter_mut().find(|l| l.cfg.name == c.name) {
                    l.free_tare = None;
                }
                return Err(probe_err(format!(
                    "load cell `{}`: the reading at rest is {off} counts from the last tare taken in free air ({free}), at least the threshold {}: the nozzle may be resting on the bed or something presses on it; lift Z (with Z not homed: FORCE_MOVE Z=2) and try again (the next try takes the reading as it is)",
                    c.name, c.threshold
                )));
            }
        }
        // 3. Arm and approach.
        let cond = TriggerCondition::LoadCell {
            load_cell: idx,
            tare,
            direction: c.direction,
            threshold: c.threshold,
            limit: c.limit,
            count: c.count,
        };
        let (motors, members) = self
            .plan_triggered(Axis::Z, d, speed, c.probe_accel)
            .map_err(|m| probe_err(format!("the approach cannot be planned: {m}")))?;
        let mut mirrors = Vec::with_capacity(motors.len());
        for (mv, &i) in motors.iter().zip(&members) {
            let mut m = Mirror::new(self.motors[i].raw);
            for s in &mv.segments {
                m.push(s)
                    .map_err(|e| probe_err(format!("the approach: {e}")))?;
            }
            mirrors.push(m);
        }
        // A clock model too poor to arm is retried (nothing was armed or
        // sent), as for a switch descent.
        let mut retries = 0;
        // The readings so far were collected at rest; those after the move
        // are the client's last batches (it drops the oldest), collected
        // after the stop: each part is unwrapped from its own anchor.
        let n_rest = samples.len();
        let run = loop {
            match self.run_triggered(motors.clone(), members.clone(), dev, cond, 0.0, None) {
                Err(TrigErr::Host(HostError::ClockQuality { .. })) if retries < 3 => retries += 1,
                r => break r,
            }
        };
        let (rep, members) = match run {
            Ok(r) => r,
            Err(TrigErr::Refused(e)) => return Err(e),
            Err(TrigErr::Host(HostError::Group(GroupError::LoadCellNotReady))) => {
                return Err(probe_err(format!(
                    "load cell `{}`: the trigger was refused: no fresh good reading within the force limit of the tare (the chip silent, a failed reading, or the force changed by the limit since the tare)",
                    c.name
                )));
            }
            Err(TrigErr::Host(HostError::ClockQuality {
                device,
                uncertainty,
            })) => {
                return Err(probe_err(format!(
                    "clock model of device `{}` too poor ({uncertainty:?}) after {retries} retries; try again",
                    self.dname(device)
                )));
            }
            Err(TrigErr::Host(e)) => {
                let msg = format!("load cell approach: triggered move failed: {e}");
                self.fault(msg.clone());
                return Err(MachineError::Faulted(msg));
            }
        };
        *moved = true;
        if let Some(t) = rep.trigger_tick {
            let sc = &self.devs[dev].clock;
            let at = sc.instant_at(sc.extend_near(t, sc.host_clock().now()) as f64);
            self.lc_tele_mark(&c.name, at, "trigger", None);
        }
        for (r, &i) in rep.motors.iter().zip(&members) {
            self.motors[i].raw = r.final_position;
        }
        // Past the trigger (or stopped by a fault) the nozzle may press on
        // the bed: where the motors started and stopped, for the move back
        // (or the marker) if this approach gives no height.
        if !matches!(
            rep.outcome,
            Outcome::NotTriggered | Outcome::AlreadyTriggered
        ) && let Some(lead) = rep.motors.first()
        {
            let span = (lead.planned_end - lead.start_position) as f64;
            let at = |p: RawPosition| {
                if span == 0.0 {
                    0.0
                } else {
                    ((p - lead.start_position) as f64 / span * d.abs()).max(0.0)
                }
            };
            let stop = at(lead.final_position);
            let back_to = lead
                .at_trigger
                .map_or(0.0, |t| (at(t) - FIT_WINDOW_MM).max(0.0))
                .min(stop);
            let travel = stop - back_to;
            // Each motor's position at `back_to`, along its own travel.
            let frac = if d == 0.0 { 0.0 } else { back_to / d.abs() };
            *pressed = Some(Pressed {
                motors: rep
                    .motors
                    .iter()
                    .zip(&members)
                    .map(|(r, &i)| {
                        let back = r.start_position
                            + ((r.planned_end - r.start_position) as f64 * frac).round()
                                as RawPosition;
                        (i, back, r.final_position)
                    })
                    .collect(),
                travel,
                why: match &rep.outcome {
                    Outcome::Fault(f) => format!("device fault {:?}", f.code),
                    Outcome::Triggered => "triggered, no contact fitted".into(),
                    _ => "stopped without a confirmed stop".into(),
                },
            });
        }
        let fail = |this: &mut Self, msg: String| {
            this.fault(msg.clone());
            MachineError::Faulted(format!("load cell approach: {msg}"))
        };
        match &rep.outcome {
            Outcome::Triggered => {}
            Outcome::AlreadyTriggered if rep.trigger_tick.is_some() => {
                return Err(probe_err(
                    "the load cell triggered after the approach was armed but before it started (nothing moved): the nozzle was pressed or knocked",
                ));
            }
            Outcome::AlreadyTriggered => {
                return Err(probe_err(
                    "the load cell read pressed (past the threshold from the tare) when the approach was armed",
                ));
            }
            Outcome::NotTriggered if Self::ended_early(&rep) => {
                return Err(self.halted_approach("load cell approach", &rep));
            }
            Outcome::NotTriggered => {
                return Err(probe_err(format!(
                    "the load cell did not trigger within {:.2} mm of travel: no bed under the nozzle, a dead cell, `direction` wrong, or a threshold too high",
                    d.abs()
                )));
            }
            Outcome::Fault(f) => {
                return Err(fail(
                    self,
                    format!("device fault {:?} on {:?}", f.code, f.source),
                ));
            }
            Outcome::StopUnconfirmed(ds) => {
                let names: Vec<String> = ds.iter().map(|&i| self.dname(i)).collect();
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
        self.note_step_lags("load cell approach", &rep);
        if let Some(l) = rep.late_steps {
            return Err(probe_err(format!(
                "{}; the contact is refused: probe again",
                l.reason(&self.dname(l.device))
            )));
        }
        // 4. The readings still on their way, then the fit.
        self.lc_collect(dev, idx, batch_slack, samples)?;
        let fit = self.lc_fit(
            lc,
            d,
            speed,
            tare,
            &rep,
            &members,
            &mirrors,
            samples,
            (n_rest, rest_from_ext),
        )?;
        Ok(fit)
    }

    /// Steps 4-5: the points of the approach and the fit; the report's
    /// positions at the trigger replaced by those at the contact.
    #[allow(clippy::too_many_arguments)]
    fn lc_fit(
        &self,
        lc: &crate::load_cell::LoadCellRt,
        d: f64,
        speed: f64,
        tare: i32,
        rep: &TriggeredReport,
        members: &[usize],
        mirrors: &[Mirror],
        samples: &[LoadCellSample],
        (n_rest, rest_from): (usize, u64),
    ) -> Result<LcApproach, MachineError> {
        let c = &lc.cfg;
        let sensor = c.device;
        let len = d.abs();
        let lead = rep
            .motors
            .first()
            .ok_or_else(|| probe_err("the approach moved no motor"))?;
        let mirror = mirrors
            .first()
            .ok_or_else(|| probe_err("the approach moved no motor"))?;
        let span = (lead.planned_end - lead.start_position) as f64;
        if span == 0.0 || !len.is_finite() || len == 0.0 {
            return Err(probe_err("the approach has no travel"));
        }
        // Travel (mm from the start, toward the bed) at raw position `p` of
        // the lead motor: its travel is a constant share of the axis's.
        let travel_of = |p: RawPosition| (p - lead.start_position) as f64 / span * len;
        let sc = &self.devs[sensor].clock;
        let now = sc.host_clock().now();
        let md = &self.devs[lead.device];
        let mt = f64::from(md.info.caps.motion_tick_ticks.max(1));
        // Every tick on one non-wrapping time line however long the
        // approach ran: the start as extended when it was queued; the
        // readings unwrapped in order (each within a few periods of the one
        // before), those at rest from the tare's start, those collected
        // after the move (the client's last batches) from now; the stops
        // (just now) near now.
        let start = lead.start_tick_ext as f64;
        let total = mirror.total_ticks();
        // The lead motor's travel at extended sensor tick `ext` (the
        // at-trigger rule: the position after every sample at or before
        // the tick, interpolated between motion ticks).
        let travel_at = |ext: u64| -> f64 {
            let ext = ext as f64;
            let mtick = if lead.device == sensor {
                ext
            } else {
                md.clock.tick_at_f64(sc.instant_at(ext))
            };
            if mtick < start {
                return 0.0;
            }
            let n = (mtick - start) / mt + 1.0;
            let k = (n.floor() as u64).min(total);
            let f = if k >= total { 0.0 } else { n - n.floor() };
            let a = mirror.position_at(k).unwrap_or(lead.start_position);
            let b = mirror.position_at((k + 1).min(total)).unwrap_or(a);
            let pa = travel_of(a);
            pa + (travel_of(b) - pa) * f
        };
        // The stop on the sensor's time line: the earliest motor device
        // stop (the sensor's own when it drives a motor).
        let stop_tick = rep
            .stops
            .iter()
            .map(|s| {
                if s.device == sensor {
                    sc.extend_near(s.tick, now) as f64
                } else {
                    let dc = &self.devs[s.device].clock;
                    sc.tick_at_f64(dc.instant_at(dc.extend_near(s.tick, now) as f64))
                }
            })
            .fold(None::<f64>, |a, t| Some(a.map_or(t, |a| a.min(t))))
            .map(|t| t.floor() as u64)
            .or(rep.trigger_tick.map(|t| sc.extend_near(t, now)))
            .ok_or_else(|| probe_err("the approach reported no stop"))?;
        let trigger_travel = lead
            .at_trigger
            .map(travel_of)
            .ok_or_else(|| probe_err("the approach reported no position at the trigger"))?;
        let (at_rest, after) = samples.split_at(n_rest.min(samples.len()));
        let off = lc.wire.sample_offset_ticks;
        let mut read = read_before_stop_ext(at_rest, rest_from, off, stop_tick);
        read.extend(read_before_stop_ext(after, sc.tick_at(now), off, stop_tick));
        let window: Vec<(f64, i64)> = read
            .iter()
            .map(|&(t, v)| (travel_at(t), i64::from(v) - i64::from(tare)))
            .filter(|&(s, _)| s >= trigger_travel - FIT_WINDOW_MM)
            .collect();
        let sign = match c.direction {
            LoadCellDirection::Positive => 1.0,
            LoadCellDirection::Negative => -1.0,
            // The device fired on either sign: the pressed one is the
            // sign of the largest force in the window.
            LoadCellDirection::Either => window
                .iter()
                .max_by_key(|p| p.1.unsigned_abs())
                .map_or(1.0, |p| if p.1 < 0 { -1.0 } else { 1.0 }),
        };
        let points: Vec<(f64, f64)> = window.iter().map(|&(s, f)| (s, sign * f as f64)).collect();
        let contact = kiseki_host::load_cell::fit_contact(
            &points,
            &FitLimits::for_threshold(f64::from(c.threshold)),
        )
        .map_err(|e| {
            probe_err(format!(
                "load cell `{}`: the contact fit was refused: {} ({} samples in the {FIT_WINDOW_MM} mm before the trigger)",
                c.name,
                fit_error_text(&e),
                points.len()
            ))
        })?;
        // The force passed the threshold at the trigger, so the contact
        // lies before it; allow two samples of travel for the knee's
        // placement between samples.
        let step = speed / f64::from(c.rate_sps.max(1));
        if contact.position > trigger_travel + 2.0 * step {
            return Err(probe_err(format!(
                "load cell `{}`: the fitted contact lies {:.3} mm past the trigger: refused",
                c.name,
                contact.position - trigger_travel
            )));
        }
        // Free air at full speed before the contact: started pressed, the
        // force rises from the start, and the readings of the acceleration
        // (crowded near the start, smoothed by the chip's filter) can pass
        // for free air with a knee further on.
        let need = self.lc_min_free_travel(c, speed);
        if contact.position < need {
            let readings = kiseki_config::load_cell::READINGS_BEFORE_CONTACT;
            // Within two readings of the start: pressed from the start.
            // Further on: the bed met during the acceleration.
            let why = if contact.position <= 2.0 * step {
                "the nozzle started on the bed: lift Z (with Z not homed: FORCE_MOVE Z=2) and try again".to_string()
            } else {
                format!(
                    "the bed was met while the axis still accelerated: the approach started too close to it (`retract` for homing's second approach, `sample-retract` between samples, `lift` for a probe descent), or the bed is higher here than expected; give at least {need:.3} mm, or raise `probe-accel`"
                )
            };
            return Err(probe_err(format!(
                "load cell `{}`: the fitted contact lies {:.3} mm from the start of the approach, less than the {need:.3} mm the axis needs to reach {speed} mm/s and take {readings} readings before the contact: refused; {why}",
                c.name, contact.position
            )));
        }
        let peak = points.iter().map(|p| p.1).fold(0.0f64, f64::max);
        let mut rep = rep.clone();
        let frac = contact.position / len;
        for r in &mut rep.motors {
            let delta = ((r.planned_end - r.start_position) as f64 * frac).round() as RawPosition;
            let at = r.start_position + delta;
            r.at_trigger = Some(at);
            r.overshoot = Some(r.final_position - at);
        }
        Ok(LcApproach {
            rep,
            members: members.to_vec(),
            contact,
            trigger_travel,
            stop_travel: travel_of(lead.final_position),
            tare,
            peak,
            samples: Vec::new(),
        })
    }
}

impl Inner {
    /// The least travel from the start of an approach of load cell `c` at
    /// `speed` to its contact, mm: the acceleration to the speed (at
    /// `probe-accel` within the Z limits) plus the readings at
    /// that speed the fit needs before the contact.
    pub(crate) fn lc_min_free_travel(
        &self,
        c: &kiseki_config::load_cell::LoadCellConfig,
        speed: f64,
    ) -> f64 {
        let (v, a) = self.limits(None, [0.0, 0.0, 1.0], speed, Some(c.probe_accel));
        kiseki_config::load_cell::min_free_travel(c, v, v, a)
    }

    /// [`Inner::validate_homing`] for Z through the load cell `name`: the
    /// config, the cell configured, both approaches (planned and queueable
    /// whole at `probe-speed`), the retracts and their target.
    pub(crate) fn validate_load_cell_homing(&mut self, name: &str) -> Result<(), MachineError> {
        let refuse = |m: String| MachineError::Refused(format!("homing Z: {m}"));
        let zc = self.cfg.axis(Axis::Z).clone();
        let h = zc.homing.clone().ok_or_else(|| MachineError::Homing {
            axis: Axis::Z,
            msg: "the axis has no `homing` in the config".into(),
        })?;
        if let Some((x, y)) = h.xy {
            if !(self.homed[0] && self.homed[1]) {
                return Err(MachineError::Homing {
                    axis: Axis::Z,
                    msg: format!("Z homes at X{x} Y{y}: home X and Y first"),
                });
            }
            if self.toolhead().is_err() {
                return Err(refuse(format!(
                    "the move to the Z `xy-position`: {}",
                    crate::homing::NO_POSITION_FOR_HOMING
                )));
            }
        }
        let lc = self.load_cell_for_probing(name).map_err(|e| match e {
            MachineError::Probe(m) => refuse(m),
            e => e,
        })?;
        let (v, a) = (lc.cfg.probe_speed, lc.cfg.probe_accel);
        let travel = (zc.max - zc.min) + 2.0 * h.retract;
        self.plan_triggered(Axis::Z, -travel, v, a)
            .map_err(|m| refuse(format!("approach: {m}")))?;
        if h.second_speed.is_some() {
            self.plan_triggered(Axis::Z, -2.0 * h.retract, v, a)
                .map_err(|m| refuse(format!("second approach: {m}")))?;
            // Its contact lies about `retract` from its start, which must
            // leave the free travel the fit needs, a quarter to spare (the
            // loader checks the same with the config's limits).
            let need = self.lc_min_free_travel(&lc.cfg, v);
            let want = kiseki_config::load_cell::FREE_TRAVEL_SPARE * need;
            if h.retract < want {
                return Err(refuse(format!(
                    "the second approach starts `retract` {} mm above the bed, less than the {want:.3} mm load cell `{name}` needs ({need:.3} mm to reach probe-speed at probe-accel and take the readings the fit needs before the contact, a quarter to spare): raise `retract` or `probe-accel`",
                    h.retract
                )));
            }
        }
        let (sv, sa) = self.limits(None, [0.0, 0.0, 1.0], h.speed, Some(h.accel));
        crate::planner::plan(h.retract, sv, sa).map_err(|m| refuse(format!("retract: {m}")))?;
        let to = h.position + h.retract;
        if !(to.is_finite() && to >= zc.min && to <= zc.max) {
            return Err(refuse(format!(
                "the retract target {to} is outside the axis limits {}..{}",
                zc.min, zc.max
            )));
        }
        Ok(())
    }

    /// Home Z through the load cell `name`: at the `xy-position`, a lift
    /// to `retract` above the homing position first when Z is homed and
    /// lower; an approach over the whole travel at `probe-speed`, its
    /// fitted contact the reference (`position`); with a second approach
    /// (the default) a retract by `retract` and a second approach of
    /// `2 x retract` from there with a fresh tare, whose contact is the
    /// reference; then the retract to `position + retract`.
    pub(crate) fn home_load_cell_run(
        &mut self,
        name: &str,
        moved: &mut bool,
    ) -> Result<crate::HomingReport, MachineError> {
        let zc = self.cfg.axis(Axis::Z).clone();
        let Some(h) = zc.homing.clone() else {
            return Err(MachineError::Homing {
                axis: Axis::Z,
                msg: "the axis has no `homing` in the config".into(),
            });
        };
        self.move_to_homing_xy(Axis::Z, &h, moved)?;
        let lift_to = h.position + h.retract;
        if self.homed[2]
            && let Ok(t) = self.toolhead()
            && t[2] < lift_to
        {
            let homed = self.homed;
            self.retract_axis_to(Axis::Z, lift_to, h.speed, h.accel, homed)?;
            *moved = true;
            self.abort_point(Axis::Z)?;
        }
        self.homed[2] = false;
        let speed = self
            .load_cell_for_probing(name)
            .map(|l| l.cfg.probe_speed)
            .unwrap_or(h.speed);
        // Before anything moved a refusal; after, a homing error.
        let lc_err = |moved: bool, e: MachineError| match e {
            MachineError::Probe(m) if moved => MachineError::Homing {
                axis: Axis::Z,
                msg: format!("{m} (the axis is not homed)"),
            },
            MachineError::Probe(m) => MachineError::Refused(format!("homing Z: {m}")),
            e => e,
        };
        let mut notes = Vec::new();
        let mut approaches = Vec::new();
        let travel = (zc.max - zc.min) + 2.0 * h.retract;
        let mut a = self
            .lc_approach(name, -travel, None, moved)
            .map_err(|e| lc_err(*moved, e))?;
        notes.push(Self::lc_note("approach", &a));
        let first = self.set_reference(Axis::Z, &a.rep, &a.members, h.position, speed, false, 0)?;
        approaches.push(first);
        self.abort_point(Axis::Z)?;
        if h.second_speed.is_some() {
            let mut check = self.homed;
            check[2] = true;
            self.retract_axis_to(Axis::Z, lift_to, h.speed, h.accel, check)?;
            self.abort_point(Axis::Z)?;
            a = self
                .lc_approach(name, -2.0 * h.retract, None, moved)
                .map_err(|e| lc_err(*moved, e))?;
            notes.push(Self::lc_note("second approach", &a));
            let second =
                self.set_reference(Axis::Z, &a.rep, &a.members, h.position, speed, false, 0)?;
            approaches.push(second);
            self.abort_point(Axis::Z)?;
        }
        self.homed[2] = true;
        let homed = self.homed;
        self.retract_axis_to(Axis::Z, lift_to, h.speed, h.accel, homed)?;
        let correction = approaches.last().map_or(0.0, |a| a.shift);
        Ok(crate::HomingReport {
            axis: Axis::Z,
            approaches,
            correction,
            eddy_probe: None,
            notes,
        })
    }

    /// The report line of one approach: where the trigger fired against
    /// the fitted contact, the tare and the fit.
    pub(crate) fn lc_note(what: &str, a: &LcApproach) -> String {
        format!(
            "load cell {what}: trigger {:.3} mm past the fitted contact, overshoot {:.3} mm past the trigger, peak force {:.0} counts (tare {}, {} free and {} pressed samples, {:.0} counts/mm, fit rms {:.0} counts)",
            a.past_contact(),
            a.overshoot_mm(),
            a.peak,
            a.tare,
            a.contact.free,
            a.contact.pressed,
            a.contact.stiffness,
            a.contact.rms
        )
    }
}

impl Inner {
    /// One probe descent through load cell `i` (index into the machine's
    /// load cells) by at most `travel` mm: the logical Z at the fitted
    /// contact. Nothing is re-referenced.
    pub(crate) fn load_cell_descent(
        &mut self,
        i: usize,
        travel: f64,
        speed: Option<f64>,
    ) -> Result<f64, MachineError> {
        let name = self
            .load_cells
            .get(i)
            .map(|l| l.cfg.name.clone())
            .ok_or_else(|| probe_err("no such load cell"))?;
        let from = self.toolhead()?[2];
        let mut moved = false;
        let a = self.lc_approach(&name, -travel, speed, &mut moved)?;
        // Where the motors stopped must have a toolhead position (as for
        // a switch descent): otherwise where the nozzle is is unknown.
        if self.toolhead().is_err() {
            let msg = "load cell descent: the descent stopped and the kinematics gives no toolhead position for where the motors stand: where the nozzle is is unknown (it may be at the bed)".to_string();
            self.fault(msg.clone());
            return Err(MachineError::Faulted(msg));
        }
        Ok(from - a.contact.position)
    }
}

/// Touches per speed of [`crate::Machine::load_cell_calibrate_delay`]
/// without `SAMPLES=`.
pub const CALIBRATE_DELAY_SAMPLES: usize = 5;
/// Most touches per speed.
pub const CALIBRATE_DELAY_MAX_SAMPLES: usize = 50;
/// Fewest touches per speed: the scatter of the touches (the standard
/// error of the result) needs at least three.
pub const CALIBRATE_DELAY_MIN_SAMPLES: usize = 3;
/// Largest standard error of a saved delay, in conversion periods: the
/// touches' scatter must pin the delay to a quarter period.
pub const CALIBRATE_DELAY_MAX_ERROR_PERIODS: f64 = 0.25;

/// The result of [`crate::Machine::load_cell_calibrate_delay`].
#[derive(Debug, Clone, PartialEq)]
pub struct DelayCalibration {
    /// The load cell.
    pub name: String,
    /// The two probe speeds, mm/s (half the cell's `probe-speed`, then
    /// `probe-speed`).
    pub speeds: (f64, f64),
    /// The fitted contact Z of every touch at each speed, mm.
    pub contacts: (Vec<f64>, Vec<f64>),
    /// The mean contact Z at each speed, mm.
    pub means: (f64, f64),
    /// The sample delay the touches ran with, s.
    pub old_delay_s: f64,
    /// How much longer the true delay is than that, s.
    pub error_s: f64,
    /// The standard error of `error_s` from the touches' scatter, s.
    pub error_sd_s: f64,
    /// The new sample delay, s: saved and in force.
    pub new_delay_s: f64,
    /// The conversion period, s (the error in periods is `error_s /
    /// period_s`).
    pub period_s: f64,
    /// Where it was saved.
    pub saved: std::path::PathBuf,
}

impl Inner {
    /// Measure the load cell's sample delay ([`crate::Machine::load_cell_calibrate_delay`]).
    pub(crate) fn load_cell_calibrate_delay(
        &mut self,
        samples: usize,
    ) -> Result<DelayCalibration, MachineError> {
        const OP: &str = "load cell delay calibration";
        if !(CALIBRATE_DELAY_MIN_SAMPLES..=CALIBRATE_DELAY_MAX_SAMPLES).contains(&samples) {
            return Err(MachineError::Refused(format!(
                "{OP}: SAMPLES must be {CALIBRATE_DELAY_MIN_SAMPLES} to {CALIBRATE_DELAY_MAX_SAMPLES}, not {samples}"
            )));
        }
        let depth = self.default_probe_depth();
        let bp = self.bed_probe(None)?;
        let crate::probe::BedProbe::Switch {
            trigger,
            lift,
            load_cell: Some(i),
            ..
        } = bp
        else {
            return Err(MachineError::Refused(format!(
                "{OP}: Z does not home through a load cell (`axis \"z\" {{ endstop load-cell=\"<name>\" }}`)"
            )));
        };
        if !(self.homed[0] && self.homed[1] && self.homed[2]) {
            let axes: String = ["X", "Y", "Z"]
                .iter()
                .zip(self.homed)
                .filter(|(_, h)| !h)
                .map(|(a, _)| *a)
                .collect();
            return Err(MachineError::NotHomed { axes });
        }
        let lc = self.load_cells[i].clone();
        let c = lc.cfg.clone();
        kiseki_config::saved_data::check_writable(&self.cfg.saved_data)
            .map_err(|e| MachineError::Refused(format!("{OP}: the result cannot be saved: {e}")))?;
        let rate = f64::from(c.rate_sps.max(1));
        let relayed = self
            .kin
            .axis_motors(Axis::Z)
            .iter()
            .any(|&m| self.motors[m].device != c.device);
        let travel_at = |delay: f64, v: f64| {
            kiseki_config::load_cell::check_delay_s(rate, c.count, delay, relayed) * v
        };
        let (v1, v2) = (c.probe_speed / 2.0, c.probe_speed);
        for v in [v1, v2] {
            let t = travel_at(c.sample_delay_s, v);
            if t > c.max_overtravel * (1.0 + 1e-9) {
                return Err(MachineError::Refused(format!(
                    "{OP}: at {v} mm/s the Z axis can move {t:.2} mm before it stops, more than max-overtravel {} mm",
                    c.max_overtravel
                )));
            }
        }
        let xy = self
            .cfg
            .axis(Axis::Z)
            .homing
            .as_ref()
            .and_then(|h| h.xy)
            .ok_or_else(|| MachineError::Refused(format!("{OP}: Z homing has no `xy-position`")))?;
        let t = self.cfg.probing.clone();
        let r = (|| -> Result<(Vec<f64>, Vec<f64>), MachineError> {
            self.probe_travel(&bp, OP, &t, xy, depth, None)?;
            self.probe_abort_point(OP)?;
            let floor = trigger - depth - kiseki_config::ztilt::PROBE_DEPTH_MARGIN;
            let (mut a, mut b) = (Vec::new(), Vec::new());
            // Alternating speeds: a slow drift acts on both alike.
            for _ in 0..samples {
                for (v, out) in [(v1, &mut a), (v2, &mut b)] {
                    let from = self.toolhead()?[2];
                    out.push(self.load_cell_descent(i, from - floor, Some(v))?);
                    self.probe_abort_point(OP)?;
                    self.probe_move_z(lift)?;
                    self.probe_abort_point(OP)?;
                }
            }
            Ok((a, b))
        })();
        let (a, b) = match r {
            Ok(v) => v,
            Err(e @ (MachineError::Faulted(_) | MachineError::NotHomed { .. })) => return Err(e),
            Err(e) => {
                let tail = self.probe_safe_lift(lift);
                let why = match e {
                    MachineError::Probe(m) => m,
                    e => e.to_string(),
                };
                return Err(probe_err(format!("{OP}: {why}{tail}")));
            }
        };
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        let (m1, m2) = (mean(&a), mean(&b));
        // Travel toward the bed is -Z: a deeper contact is a lower Z.
        let e = kiseki_host::load_cell::delay_error_from_two_speeds(-m1, v1, -m2, v2)
            .ok_or_else(|| probe_err(format!("{OP}: no delay from the contacts {m1} and {m2}")))?;
        let new = c.sample_delay_s + e;
        let shown = |d: f64| format!("{:.2} ms", d * 1e3);
        let sd = delay_error_sd(&a, &b, v1, v2);
        let period = 1.0 / rate;
        if sd.is_nan() || sd > CALIBRATE_DELAY_MAX_ERROR_PERIODS * period {
            return Err(probe_err(format!(
                "{OP}: the touches scatter too much: the delay comes out {} +- {} (one standard error), more than a quarter conversion period ({}): not saved (touches that do not repeat: a loose nozzle or bed, debris, vibration; more SAMPLES narrow it)",
                shown(new),
                shown(sd),
                shown(CALIBRATE_DELAY_MAX_ERROR_PERIODS * period)
            )));
        }
        if !(0.0..=1.0).contains(&new) {
            return Err(probe_err(format!(
                "{OP}: the contacts (mean Z {m1:.4} at {v1} mm/s, {m2:.4} at {v2} mm/s) give a sample delay of {}, outside 0 to 1 s: not saved (a moving bed, debris, or touches that do not repeat)",
                shown(new)
            )));
        }
        let t = travel_at(new, c.probe_speed);
        if t > c.max_overtravel * (1.0 + 1e-9) {
            return Err(probe_err(format!(
                "{OP}: the measured sample delay {} lets the Z axis move {t:.2} mm before it stops at probe-speed {} mm/s, more than max-overtravel {} mm: not saved (the config would not load); lower `probe-speed` and calibrate again",
                shown(new),
                c.probe_speed,
                c.max_overtravel
            )));
        }
        let block = kiseki_config::load_cell::saved_block(&c.name, new);
        let file = self.cfg.saved_data.clone();
        kiseki_config::saved_data::save(&file, &block)
            .map_err(|e| probe_err(format!("{OP}: saving to {}: {e}", file.display())))?;
        // In force at once: the device back-dates readings by the new
        // delay from its next configuration.
        let tick_rate = f64::from(self.devs[c.device].info.caps.tick_rate_hz.max(1));
        self.load_cells[i].cfg.sample_delay_s = new;
        self.load_cells[i].wire = crate::load_cell::wire_config(&self.load_cells[i].cfg, tick_rate);
        // (The loaded config keeps the old value until the next start,
        // which loads the saved one; the machine reads the run-time copy.)
        // Z's reference was fitted with the old delay: unhomed, so the
        // next G28 (or print start) sets it again with the new one.
        self.homed[2] = false;
        self.load_cells_reconfigure(|_| Ok(()))?;
        Ok(DelayCalibration {
            name: c.name.clone(),
            speeds: (v1, v2),
            contacts: (a, b),
            means: (m1, m2),
            old_delay_s: c.sample_delay_s,
            error_s: e,
            error_sd_s: sd,
            new_delay_s: new,
            period_s: 1.0 / rate,
            saved: file,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kiseki_proto::LoadCellReading;

    #[test]
    fn the_configs_free_readings_are_the_fits() {
        assert_eq!(
            FitLimits::for_threshold(1000.0).min_free,
            kiseki_config::load_cell::FIT_MIN_FREE as usize
        );
        assert_eq!(
            kiseki_host::load_cell::MAX_ROUNDING_STEPS,
            kiseki_config::load_cell::FIT_MAX_ROUNDING as usize
        );
    }

    #[test]
    fn readings_unwrap_in_order_across_the_tick_wrap() {
        // A stream that starts 3e9 ticks after an anchor near the wrap and
        // runs 2^32 + 1e9 ticks: more than half a wrap, across two wraps.
        let anchor: u64 = (1 << 32) - 1000;
        let step: u64 = 100_000_000;
        let ticks: Vec<u64> = (0..55).map(|i| anchor + 500 + i * step).collect();
        let samples: Vec<LoadCellSample> = ticks
            .iter()
            .map(|&t| LoadCellSample {
                tick: t as Tick,
                reading: LoadCellReading::Raw((t / step) as i32),
            })
            .collect();
        let stop = ticks[50] + 10;
        let got = read_before_stop_ext(&samples, anchor, 0, stop);
        assert_eq!(got.len(), 51);
        for (g, &t) in got.iter().zip(&ticks) {
            assert_eq!(g.0, t);
        }
        // The read offset moves the cut: a reading counts from its read.
        let got = read_before_stop_ext(&samples, anchor, 20, stop);
        assert_eq!(got.len(), 50);
    }

    #[test]
    fn the_delay_error_sd_comes_from_the_scatter_of_both_speeds() {
        // Contacts scattering +-3 um about each mean (sample sd 3.46 um
        // with four), 1 mm/s apart: sqrt(2 * 12e-6 / 4) mm / (1 mm/s).
        let a = [0.010, 0.016, 0.010, 0.016];
        let b = [-0.020, -0.014, -0.020, -0.014];
        let sd = delay_error_sd(&a, &b, 1.0, 2.0);
        assert!((sd - (2.0 * 12e-6 / 4.0f64).sqrt()).abs() < 1e-12, "{sd}");
        // 2.45 ms: within a quarter period at 80 SPS (3.125 ms).
        assert!(sd < CALIBRATE_DELAY_MAX_ERROR_PERIODS / 80.0);
        // Twice the scatter is not.
        let a2 = a.map(|x| 0.013 + 2.0 * (x - 0.013));
        let b2 = b.map(|x| -0.017 + 2.0 * (x + 0.017));
        assert!(delay_error_sd(&a2, &b2, 1.0, 2.0) > CALIBRATE_DELAY_MAX_ERROR_PERIODS / 80.0);
        // Equal touches: 0; one touch: unknown.
        assert_eq!(delay_error_sd(&[0.01; 3], &[0.02; 3], 1.0, 2.0), 0.0);
        assert!(delay_error_sd(&[0.01], &[0.02; 3], 1.0, 2.0).is_infinite());
    }
}
