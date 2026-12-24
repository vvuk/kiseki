// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The resonance measurement run: pre-flight, accelerometer stream, the
//! excitation as the queue's exclusive source (`crate::excite`), the
//! recording against the analytic commanded acceleration, the analysis
//! (`crate::resonance`).
//!
//! The run is on the caller's (command) thread; the motion thread streams
//! the excitation. From the pre-flight to the end [`Inner::measuring`]
//! refuses every motion command (`Inner::require_ready`), so nothing else
//! can queue motion whatever the callers; the excitation itself refuses a
//! move found in the window as a bug (`Inner::step_excite`). The shapers
//! are never read or changed: the excitation bypasses shaping.

use crate::excite::{self, Checked, GLIDE_SPEED_SURE, Glide, MotorShare, Plan};
use crate::kinematics::KinematicsModel;
use crate::machine::{Inner, STEP_MARGIN, step_cap};
use crate::queue::ExciteSource;
use crate::resonance::{self, AxisResult, Options, Plot, Recording};
use crate::{Machine, MachineError, State};
use kiseki_config::accelerometer::{
    RESONANCE_ACCEL_PER_HZ, RESONANCE_ACCEL_PER_HZ_RANGE, RESONANCE_GLIDE_ACCEL_RANGE,
    RESONANCE_GLIDE_DISTANCE, RESONANCE_GLIDE_DISTANCE_RANGE, RESONANCE_MAX_ACCEL_LIMIT,
    ResonanceTestConfig, glide_accel_refusal, glide_distance_refusal,
};
use kiseki_config::{Axis, Transport};
use kiseki_host::accel::{AccelEnd, AccelStream, Nominal, raw_to_g};
use kiseki_host::clock::ClockModel;
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate, AccelStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Standard gravity, mm/s² (the accelerometer's readings are in g).
const G_MM_S2: f64 = 9806.65;
/// The stream runs this long at rest before the excitation starts: the
/// first reads for the timing fit, and the first sign of a stream that
/// cannot keep up (lost samples, a silent sensor) before anything moves. A
/// clock model that a filled CAN path spoils is not caught here: it
/// degrades later, while the sweep runs, and is caught by the alignment
/// bound ([`ALIGN_MAX_MS`]).
pub const SETTLE: Duration = Duration::from_millis(1000);
/// The stream's duration beyond the schedule and the settle time (the
/// device ends it on its own after the whole, should the stop request not
/// arrive; at most `ACCEL_STREAM_MAX_S`).
pub const STREAM_MARGIN_S: f64 = 5.0;
/// The stream runs on this long after a whole sweep. The answers of the clock
/// after a moment tell most about it ([`ClockTrack::look_back`]): without
/// this the end of the sweep would be the worst known part of it.
const AFTER: Duration = Duration::from_millis(2000);
/// After a stop: the batches on their way.
const DRAIN: Duration = Duration::from_millis(100);
/// How often the run takes the batches and checks the stream, ms.
const POLL: Duration = Duration::from_millis(50);
/// A stream that sends nothing for this long during the excitation has
/// stopped answering: the excitation stops.
pub const STREAM_SILENT: Duration = Duration::from_millis(500);
/// Lost samples beyond this fraction of the whole sweep make the analysis
/// refuse anyway: the excitation stops as soon as they are reached.
const LOST_STOP: f64 = 0.01;
/// How well the samples must line up with the commanded motion, ms (the
/// stream fit plus the clock models' uncertainty), for the phase of the
/// response to be used. The bound is one of high confidence, mostly far above
/// the real error. A constant shift of this much changes nothing (the fit has
/// a delay), one that changes during the sweep bends the phase. So from here
/// on the modes are fitted to the magnitudes alone
/// ([`crate::resonance::Options::by_magnitude`]), which it hardly touches.
pub const ALIGN_MAX_MS: f64 = 3.0;
/// From this bound on, ms, there is no result: the magnitudes suffer too once
/// the samples of a segment (1.28 s at 1600 Hz) belong to motion clearly
/// outside it.
pub const ALIGN_LIMIT_MS: f64 = 20.0;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// What a measurement is asked for (`resonance.measure`): the axis, and
/// values used instead of the config's `resonance-test`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeasureRequest {
    /// X or Y.
    pub axis: Option<Axis>,
    /// The accelerometer's config name (default: the one `resonance-test`
    /// names for the axis).
    pub accel: Option<String>,
    /// Lowest frequency, Hz (default: the config's; [`excite::preflight`] has
    /// the bounds).
    pub f_min: Option<f64>,
    /// Highest frequency, Hz (default: the config's).
    pub f_max: Option<f64>,
    /// Acceleration cap, mm/s² (at most `resonance-test max-accel`).
    pub max_accel: Option<f64>,
    /// Acceleration per frequency, mm/s² per Hz (default: the config's).
    pub accel_per_hz: Option<f64>,
    /// How far the axis glides back and forth meanwhile, mm (0: no glide;
    /// default: the config's).
    pub glide_distance: Option<f64>,
    /// The glide's acceleration, mm/s² (default: the config's).
    pub glide_accel: Option<f64>,
    /// TEST HOOK: shift every sample time by this, s (the alignment test).
    #[doc(hidden)]
    pub test_time_shift: f64,
}

/// What the pre-flight found (`resonance.check`; also the start of a
/// measurement's result). Nothing moved.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureCheck {
    /// The axis.
    pub axis: Axis,
    /// The accelerometer's config name.
    pub accel: String,
    /// Its device's name.
    pub device: String,
    /// Sample rate, Hz.
    pub sample_rate: u16,
    /// Band, Hz.
    pub band: (f64, f64),
    /// Acceleration cap of this run, mm/s².
    pub max_accel: f64,
    /// Acceleration per frequency, mm/s² per Hz.
    pub accel_per_hz: f64,
    /// The glide's travel from turn to turn, mm (0: no glide).
    pub glide_distance: f64,
    /// Its acceleration, mm/s².
    pub glide_accel: f64,
    /// Peak velocity, mm/s.
    pub peak_velocity: f64,
    /// Travel from the start position: lowest, highest, mm.
    pub travel: (f64, f64),
    /// The start position on the axis, mm (the sweep returns there).
    pub start: f64,
    /// The excitation's duration, s.
    pub duration: f64,
    /// Segment rate per moving motor, segments/s, and what the devices
    /// carry with the queued-time guarantee.
    pub segment_rate: (f64, f64),
    /// The smallest half-period travel at the top of the band, microsteps
    /// of the coarsest moving motor (at least 1).
    pub min_lobe_usteps: f64,
    /// The stream duration asked of the device, s.
    pub stream_seconds: u16,
    /// The accelerometer's chip id as it answered the configuration
    /// (`resonance.check` configures it: one round trip, no stream, no
    /// motion); `None` before it was asked.
    pub chip_id: Option<u8>,
}

/// A measurement's progress (for progress events).
#[derive(Debug, Clone, PartialEq)]
pub enum MeasureProgress {
    /// The stream runs and the excitation is about to start.
    Started(MeasureCheck),
    /// The excitation is at this frequency, Hz.
    Frequency(f64),
    /// The motion ended; the recording is being analysed.
    Analysing {
        /// Samples recorded.
        samples: usize,
        /// Samples lost.
        lost: u64,
    },
    /// The sweep's samples with their times, before the analysis.
    Recorded(Arc<SweepRecording>),
    /// The measured response (no shaped curves), also when the analysis then
    /// gives no result.
    Response(Plot),
}

/// One sample of a sweep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SweepSample {
    /// Time since the sweep began, s.
    pub t: f64,
    /// The commanded acceleration of the axis then, mm/s².
    pub commanded: f64,
    /// Measured, sensor's frame, mm/s².
    pub accel: [f64; 3],
    /// How far `t` can be off by the stream's timing fit, ms.
    pub fit_ms: f64,
    /// The same by the clock model of the accelerometer's device, ms.
    pub clock_ms: f64,
}

/// The samples of a sweep that ran to its end.
#[derive(Debug, Clone, PartialEq)]
pub struct SweepRecording {
    /// The pre-flight's figures.
    pub check: MeasureCheck,
    /// In time order.
    pub samples: Vec<SweepSample>,
    /// How well their times are known.
    pub timing: SweepTiming,
}

/// How well the sample times of a sweep are known.
#[derive(Debug, Clone, PartialEq)]
pub struct SweepTiming {
    /// The bound with its terms.
    pub align: AlignBound,
    /// The accelerometer's device.
    pub device: String,
    /// The sample that had the bound: time in the sweep, s, and the sweep's
    /// frequency then, Hz.
    pub worst: Option<(f64, f64)>,
    /// The clock model of the accelerometer's device when it was at its
    /// worst as the sweep ran, with that time and frequency.
    pub clock: Option<(ClockWorst, f64, f64)>,
    /// The same for the motion devices' largest uncertainty.
    pub motion: Option<(f64, f64)>,
    /// What to do about a bound of [`ALIGN_MAX_MS`] or more, if known.
    pub remedy: Option<String>,
}

impl SweepTiming {
    /// Whether the phase of the response can be used.
    pub fn trusted(&self) -> bool {
        // NaN is not.
        self.align.bound_ms < ALIGN_MAX_MS
    }

    /// For people: the bound with its terms and when it was reached, and the
    /// clock model at its worst.
    pub fn lines(&self) -> Vec<String> {
        let a = &self.align;
        let when = |w: Option<(f64, f64)>| {
            w.map_or(String::new(), |(t, f)| {
                if f > 0.0 {
                    format!(" at {t:.1} s ({f:.0} Hz)")
                } else {
                    // Before the sweep's first or after its last period.
                    format!(" at {t:.1} s")
                }
            })
        };
        let mut v = vec![format!(
            "sample times within {:.1} ms{}: timing fit {:.1} ms, clock model of `{}` {:.1} ms, motion devices {:.1} ms{}{}",
            a.bound_ms,
            when(self.worst),
            a.fit_ms,
            self.device,
            a.clock_ms,
            a.motion_ms,
            a.motion_device
                .as_ref()
                .map_or(String::new(), |d| format!(" (`{d}`)")),
            when(self.motion),
        )];
        if let Some((c, t, f)) = &self.clock {
            v.push(format!(
                "clock model of `{}` at its worst as the sweep ran: {:.1} ms{}, {} exchanges in its window, round trip {:.1} ms{}",
                self.device,
                c.uncertainty_s * 1e3,
                when(Some((*t, *f))),
                c.exchanges,
                c.rtt_s * 1e3,
                if c.suspect { ", widened after a break" } else { "" },
            ));
        }
        if !self.trusted() {
            v.push(format!(
                "the sample times are in doubt ({}): the resonances are fitted to the height of the response alone{}",
                a.dominant(&self.device),
                self.remedy
                    .as_ref()
                    .map_or(String::new(), |r| format!("; {r}")),
            ));
        }
        v
    }
}

/// A clock model when its uncertainty was largest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockWorst {
    /// Its uncertainty, s.
    pub uncertainty_s: f64,
    /// Exchanges in its window.
    pub exchanges: usize,
    /// The latest round trips (their median), s.
    pub rtt_s: f64,
    /// Widened after a break in its window ([`ClockModel::suspect`]).
    pub suspect: bool,
}

/// A finished measurement.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureResult {
    /// The pre-flight's figures.
    pub check: MeasureCheck,
    /// The analysis (modes, candidates, suggestion, plot, config text).
    pub result: AxisResult,
    /// Samples analysed.
    pub samples: usize,
    /// Samples lost on the link or the device (index gaps) and in chip
    /// FIFO overflows.
    pub lost: u64,
    /// Chip FIFO overflows flagged.
    pub overflows: usize,
    /// Bound on the alignment of the samples with the commanded motion,
    /// ms (the stream fit, the clock models; section 15).
    pub alignment_ms: f64,
    /// The same with its terms and when it was reached.
    pub timing: SweepTiming,
    /// Why the result cannot be trusted and what to run instead, where the
    /// run's glide was too slow.
    pub advice: Option<String>,
}

impl Inner {
    /// The pre-flight of a measurement: everything is checked and the
    /// schedule computed; nothing is sent. `Err` is the refusal.
    pub(crate) fn resonance_plan(
        &mut self,
        req: &MeasureRequest,
    ) -> Result<(MeasureCheck, Checked, usize), MachineError> {
        match &self.state {
            State::Ready => {}
            State::Faulted(r) => return Err(MachineError::Faulted(r.clone())),
            s => {
                return Err(MachineError::State {
                    op: "measure resonances",
                    state: s.clone(),
                });
            }
        }
        if self.measuring {
            return Err(MachineError::Refused(
                "a resonance measurement is already running".into(),
            ));
        }
        if self.recording || self.streaming.is_some() {
            return Err(MachineError::Refused(
                "an accelerometer recording is running (it ends by itself; machine.abort stops it)"
                    .into(),
            ));
        }
        if self.engine.active() || !self.queue.lock().pending.is_empty() || !self.queue.lock().idle
        {
            return Err(MachineError::Refused(
                "motion is queued: a resonance measurement starts with the machine at rest (wait for the moves to finish)"
                    .into(),
            ));
        }
        let axis = match req.axis {
            Some(a @ (Axis::X | Axis::Y)) => a,
            _ => {
                return Err(MachineError::Refused(
                    "resonance measurement: give the axis, X or Y".into(),
                ));
            }
        };
        let ai = axis.index();
        // The accelerometer; without a named one, by the config's rule the
        // API's `capabilities.resonance_<axis>` reports.
        let acc = match &req.accel {
            Some(n) => self
                .cfg
                .accelerometers
                .iter()
                .position(|a| &a.name == n)
                .ok_or_else(|| {
                    MachineError::Refused(format!("no accelerometer `{n}` in the config"))
                })?,
            None => kiseki_config::capabilities::resonance(&self.cfg, axis)
                .map_err(MachineError::Refused)?,
        };
        if !self.homed[ai] {
            return Err(MachineError::NotHomed {
                axes: axis.name().to_uppercase(),
            });
        }
        self.eddy_probe_refuse_xy("measure resonances", true)?;
        let cfg = self.cfg.clone();
        let rt = &cfg.resonance_test;
        let ac = &cfg.accelerometers[acc];
        let (cf0, cf1) = rt.frequency_range;
        let f0 = req.f_min.unwrap_or(cf0);
        let f1 = req.f_max.unwrap_or(cf1);
        let (a_cap, a_from) = match req.max_accel {
            None => (rt.max_accel, "resonance-test max-accel".to_string()),
            Some(a) if a.is_finite() && a > 0.0 && a <= rt.max_accel => {
                (a, "the run's max_accel".to_string())
            }
            Some(a) => {
                return Err(MachineError::Refused(format!(
                    "max_accel {a} mm/s²: a run may only lower resonance-test max-accel ({} mm/s²)",
                    rt.max_accel
                )));
            }
        };
        let slope = req.accel_per_hz.unwrap_or(rt.accel_per_hz);
        let (lo, hi) = RESONANCE_ACCEL_PER_HZ_RANGE;
        if !(lo..=hi).contains(&slope) {
            return Err(MachineError::Refused(format!(
                "accel_per_hz {slope}: from {lo} to {hi} mm/s² per Hz"
            )));
        }
        let glide_distance = req.glide_distance.unwrap_or(rt.glide_distance);
        if let Some(why) = glide_distance_refusal(glide_distance) {
            return Err(MachineError::Refused(format!("glide_distance {why}")));
        }
        let glide_accel = req.glide_accel.unwrap_or(rt.glide_accel);
        if let Some(why) = glide_accel_refusal(glide_accel) {
            return Err(MachineError::Refused(format!("glide_accel {why}")));
        }
        let bus = |d: usize| match &cfg.devices[d].link.transport {
            Transport::Can { interface, .. } => Some(interface.clone()),
            _ => None,
        };
        // The stream's share of its CAN bus (a motor device on the same bus
        // keeps the rest of the link fraction for its segments).
        let stream_share = cfg.devices[ac.device].can_bitrate.map_or(0.0, |br| {
            f64::from(rt.sample_rate) / kiseki_proto::ACCEL_BATCH_LEN as f64
                * f64::from(kiseki_proto::ACCEL_CAN_BATCH_BITS)
                / f64::from(br)
        });
        let frac = self.opts.queue.link_fraction;
        let mut motors = Vec::new();
        for i in 0..self.motors.len() {
            let m = &self.motors[i];
            let d = m.device;
            let caps = &self.devs[d].info.caps;
            let tick_rate =
                self.devs[d].clock.rate.max(1.0) / f64::from(caps.motion_tick_ticks.max(1));
            let (rate_q, mut rate_link) = self.seg_rate_limits(d);
            if bus(d).is_some() && bus(d) == bus(ac.device) && frac > 0.0 {
                rate_link *= ((frac - stream_share) / frac).max(0.0);
            }
            let share = self.kin.worst_axis_share(i, axis);
            motors.push(MotorShare {
                c: self.motor_map(i).c[ai],
                step_rate: STEP_MARGIN * step_cap(self.step_limit(d)) * tick_rate,
                max_accel: cfg
                    .steppers
                    .get(i)
                    .and_then(|s| s.max_accel)
                    .map(|a| (a, share)),
                seg_rate: rate_q.min(rate_link),
                name: m.stepper.clone(),
            });
        }
        let axc = cfg.axis(axis);
        let position = self.toolhead()?[ai];
        let plan = Plan {
            axis: if axis == Axis::X { "X" } else { "Y" },
            band: (f0, f1),
            a_cap,
            slope,
            glide: (glide_distance > 0.0).then_some(Glide {
                distance: glide_distance,
                accel: glide_accel,
                centred: true,
            }),
            a_cap_from: a_from,
            config_cap: req.max_accel.map(|_| rt.max_accel),
            position,
            min: axc.min,
            max: axc.max,
            max_velocity: cfg.kinematics.max_velocity.min(axc.max_velocity),
            motors,
            sample_rate: f64::from(rt.sample_rate),
        };
        let checked = excite::preflight(&plan).map_err(MachineError::Refused)?;
        let total = checked.schedule.duration() + SETTLE.as_secs_f64() + STREAM_MARGIN_S;
        if total > f64::from(kiseki_proto::ACCEL_STREAM_MAX_S) {
            return Err(MachineError::Refused(format!(
                "the sweep with its settle time takes {total:.0} s, longer than the stream's {} s maximum: narrow the frequency range",
                kiseki_proto::ACCEL_STREAM_MAX_S
            )));
        }
        let check = MeasureCheck {
            axis,
            accel: ac.name.clone(),
            device: cfg.devices[ac.device].name.clone(),
            sample_rate: rt.sample_rate,
            band: (f0, f1),
            max_accel: a_cap,
            accel_per_hz: slope,
            glide_distance,
            glide_accel,
            peak_velocity: checked.peak_velocity,
            travel: checked.extent,
            start: position,
            duration: checked.schedule.duration(),
            segment_rate: (checked.segment_rate, checked.segment_capacity),
            min_lobe_usteps: checked.min_lobe_usteps,
            stream_seconds: total.ceil() as u16,
            chip_id: None,
        };
        Ok((check, checked, acc))
    }

    /// What to do after a run in which friction held the head, least where it
    /// followed least (`stuck.0`, Hz) and up to `stuck.1`: first the glide,
    /// or a faster one where it was slow beside the shaking, then more
    /// strength.
    fn shake_harder(
        &mut self,
        req: &MeasureRequest,
        run: &MeasureCheck,
        stuck: (f64, f64),
    ) -> String {
        // Not when the machine now refuses the same run too (a fault since):
        // that says nothing about what is asked for.
        let can = self.resonance_plan(req).is_ok();
        let mut no_room = None;
        for (next, weaker) in glide_first(req, run, &self.cfg.resonance_test) {
            let refused = if can {
                self.resonance_plan(&next).err()
            } else {
                None
            };
            match refused {
                None => return glide_text(&next, run, weaker),
                // A faster glide is only an improvement; a first one is worth
                // making room for.
                Some(e) if run.glide_distance == 0.0 => {
                    no_room.get_or_insert(e.to_string());
                }
                Some(_) => {}
            }
        }
        let plain = MeasureRequest {
            max_accel: None,
            ..req.clone()
        };
        // Twice as much, or what the limits of speed and travel leave of it;
        // with a glide twice as fast where the present one is too slow for it.
        let now = run.accel_per_hz;
        let cfg = self.cfg.resonance_test.clone();
        // With a glide, never a run whose result would not be trusted.
        let harder = |k: f64, glide_accel: Option<f64>| {
            sure_glide(
                &MeasureRequest {
                    accel_per_hz: Some(k),
                    glide_accel: glide_accel.or(plain.glide_accel),
                    ..plain.clone()
                },
                k,
                &cfg,
            )
        };
        let most = (2.0 * now).min(RESONANCE_ACCEL_PER_HZ_RANGE.1);
        let mut next = Ok(harder(most, None));
        if can {
            let faster = (run.glide_distance > 0.0).then_some(4.0 * run.glide_accel);
            let mut why = None;
            // The strongest shake the fastest glide still serves.
            let served = (run.glide_distance > 0.0).then(|| {
                Glide {
                    distance: run.glide_distance,
                    accel: (excite::fastest_glide(run.glide_distance, run.band.0)
                        .min(RESONANCE_GLIDE_ACCEL_RANGE.1)
                        .min(run.max_accel / 2.0)
                        / 50.0)
                        .floor()
                        * 50.0,
                    centred: true,
                }
                .speed()
                .floor()
                    * 8.0
                    / GLIDE_SPEED_SURE
            });
            let found = [most, (1.5 * now).floor(), (1.25 * now).floor()]
                .into_iter()
                .chain(served.map(f64::floor).filter(|k| *k > now && *k < most))
                .flat_map(|k| [Some(harder(k, None)), faster.map(|a| harder(k, Some(a)))])
                .flatten()
                .find(|q| match self.resonance_plan(q) {
                    Ok(_) => true,
                    Err(e) => {
                        why.get_or_insert(e.to_string());
                        false
                    }
                });
            next = found.ok_or_else(|| why.unwrap_or_default());
        }
        let cap = self.cfg.resonance_test.max_accel;
        // The highest cap to suggest: never above the printer's own limit, a
        // stepper's or the config's.
        let ai = run.axis.index();
        let limit = (0..self.motors.len())
            .filter(|&i| self.motor_map(i).c[ai] != 0.0)
            .filter_map(|i| {
                let a = self.cfg.steppers.get(i)?.max_accel?;
                Some(a / self.kin.worst_axis_share(i, run.axis))
            })
            .fold(self.cfg.kinematics.max_accel, f64::min)
            .min(RESONANCE_MAX_ACCEL_LIMIT);
        let text = shake_harder_text(run, stuck, (cap, limit), next);
        match no_room {
            Some(why) => format!(
                "A glide under the shaking would keep the head moving, but is not possible as set: {why}. Without it: {text}"
            ),
            None => text,
        }
    }

    /// What to say of a result whose glide was too slow for its shaking: why
    /// it is not trusted, and the run to do instead.
    fn glide_faster(&mut self, req: &MeasureRequest, run: &MeasureCheck) -> String {
        const WHY: &str =
            "the glide was too slow for this shaking, so friction may have shifted the result";
        let can = self.resonance_plan(req).is_ok();
        let mut why = None;
        for (next, weaker) in faster_glides(req, run, &self.cfg.resonance_test) {
            match can.then(|| self.resonance_plan(&next).err()).flatten() {
                None => {
                    let command = measure_command(run.axis, &next);
                    return if weaker {
                        format!(
                            "{WHY}: a glide fast enough for it does not fit, so measure again with weaker shaking: `{command}`"
                        )
                    } else {
                        format!("{WHY}: measure again with `{command}`")
                    };
                }
                Some(e) => {
                    why.get_or_insert(e.to_string());
                }
            }
        }
        format!(
            "{WHY}. No faster glide or weaker shaking is possible here as set{}: measure without the glide (`--glide-distance 0`)",
            why.map_or(String::new(), |w| format!(" ({w})"))
        )
    }

    /// Whether the stream of accelerometer `acc` at `rate` Hz is within the
    /// share of its device's CAN bus that is known to fit. `Err`: the bus's
    /// bit rate and the highest sample rate that is.
    pub(crate) fn can_rate_fits(&self, acc: usize, rate: u16) -> Result<(), (u32, Option<u16>)> {
        let br = self.cfg.accelerometers.get(acc).and_then(|a| {
            let d = self.cfg.devices.get(a.device)?;
            d.can_bitrate
        });
        let Some(br) = br else {
            return Ok(());
        };
        let fits = |r: u16| {
            let share = f64::from(r) / kiseki_proto::ACCEL_BATCH_LEN as f64
                * f64::from(kiseki_proto::ACCEL_CAN_BATCH_BITS)
                / f64::from(br);
            share <= kiseki_config::accelerometer::KNOWN_CAN_SHARE + 1e-9
        };
        if fits(rate) {
            return Ok(());
        }
        Err((br, [3200u16, 1600, 800].into_iter().find(|&r| fits(r))))
    }

    /// The hint for a stream that fills its CAN path (decision 11): `None`
    /// when the stream is within the share known to fit. Names the highest
    /// sample rate whose share of this bus's bit rate fits.
    fn can_rate_hint(&self, acc: usize) -> Option<String> {
        let ac = self.cfg.accelerometers.get(acc)?;
        let rate = self.cfg.resonance_test.sample_rate;
        let (br, best) = self.can_rate_fits(acc, rate).err()?;
        let remedy = match best {
            Some(r) => format!(
                "set resonance-test sample-rate to {r} (the highest rate known to fit a {} kbit/s bus)",
                br / 1000
            ),
            None => format!(
                "no sample rate is known to fit a {} kbit/s bus: use a faster CAN bus or connect the accelerometer's device over USB",
                br / 1000
            ),
        };
        Some(format!(
            "the accelerometer stream at {rate} Hz is more than device `{}`'s {} kbit/s CAN bus is known to carry: it fills the bus, so samples are lost or arrive too late to be lined up with the motion; {remedy}",
            self.cfg.devices[ac.device].name,
            br / 1000
        ))
    }

    /// Whether the machine is still in the state the measurement needs
    /// (Ready, no halt requested): `Err` is how the measurement ends, with
    /// `phase` saying where it was. A fault carries the CAN remedy when the
    /// stream is above what its bus is known to carry.
    fn measure_still_ready(&self, acc: usize, phase: &str) -> Result<(), MachineError> {
        let hint = || {
            self.can_rate_hint(acc)
                .map_or(String::new(), |h| format!("; {h}"))
        };
        if let Some(r) = self.halt_gate.pending() {
            return Err(MachineError::Faulted(format!(
                "the machine faulted during the measurement ({phase}): {r}{}",
                hint()
            )));
        }
        match &self.state {
            State::Ready => Ok(()),
            State::Faulted(r) => Err(MachineError::Faulted(format!(
                "the machine faulted during the measurement ({phase}): {r}{}",
                hint()
            ))),
            s => Err(MachineError::Resonance(format!(
                "the machine left Ready during the measurement ({phase}): it is {s}; the run ended and nothing more moves (no result)"
            ))),
        }
    }
}

/// Up to this many times the shaking's own speed (`accel-per-hz / 8` against
/// [`Glide::speed`]; 11 at the defaults) a faster glide helps more than a
/// stronger shake: in a friction model the default run's peak rises by half
/// with twice the glide's acceleration, and not with twice the strength.
const GLIDE_FAST: f64 = 15.0;

/// The distance and acceleration of the glide of a run `q` asks for.
fn glide_of(q: &MeasureRequest, cfg: &ResonanceTestConfig) -> Glide {
    Glide {
        distance: q.glide_distance.unwrap_or(cfg.glide_distance),
        accel: q.glide_accel.unwrap_or(cfg.glide_accel),
        centred: true,
    }
}

/// `q`, whose shake has `slope` mm/s² per Hz, with its glide's acceleration
/// raised where the glide was too slow for a result to be trusted.
fn sure_glide(q: &MeasureRequest, slope: f64, cfg: &ResonanceTestConfig) -> MeasureRequest {
    let g = glide_of(q, cfg);
    let mut q = q.clone();
    if g.distance > 0.0 && !g.sure(slope) {
        q.glide_accel = Some((Glide::sure_accel(g.distance, slope) / 50.0).ceil() * 50.0);
    }
    q
}

/// The runs that would be trusted after `run`, whose glide was too slow, the
/// best first; `true`: with weaker shaking.
fn faster_glides(
    req: &MeasureRequest,
    run: &MeasureCheck,
    cfg: &ResonanceTestConfig,
) -> Vec<(MeasureRequest, bool)> {
    let now = run.accel_per_hz;
    let had = Glide {
        distance: run.glide_distance,
        accel: run.glide_accel,
        centred: true,
    };
    let mut runs = vec![(sure_glide(req, now, cfg), false)];
    // A longer glide is faster too.
    let longer = (GLIDE_SPEED_SURE * now / 8.0).powi(2) * 26.0 / (18.75 * had.accel);
    runs.push((
        MeasureRequest {
            glide_distance: Some((longer / 5.0).ceil() * 5.0),
            ..req.clone()
        },
        false,
    ));
    // Weaker: the config's strength, the default's, then what the run's own
    // glide serves.
    let served = (had.speed() * 8.0 / GLIDE_SPEED_SURE).floor();
    for k in [cfg.accel_per_hz, RESONANCE_ACCEL_PER_HZ, served] {
        if k < now && k >= RESONANCE_ACCEL_PER_HZ_RANGE.0 {
            let q = MeasureRequest {
                accel_per_hz: (k != cfg.accel_per_hz).then_some(k),
                ..req.clone()
            };
            runs.push((sure_glide(&q, k, cfg), true));
        }
    }
    // Only those that are trusted.
    runs.retain(|(q, _)| {
        let g = glide_of(q, cfg);
        g.sure(q.accel_per_hz.unwrap_or(cfg.accel_per_hz))
            && g.distance <= RESONANCE_GLIDE_DISTANCE_RANGE.1
    });
    runs
}

/// The runs to try first after `run` stuck, the best first: with the glide, or
/// with a faster one where that was slow; `true`: with weaker shaking. None
/// where the glide was fast.
fn glide_first(
    req: &MeasureRequest,
    run: &MeasureCheck,
    cfg: &ResonanceTestConfig,
) -> Vec<(MeasureRequest, bool)> {
    let now = run.accel_per_hz;
    // The config's strength, where the glide cannot serve the run's.
    let weaker = (cfg.accel_per_hz < now).then(|| MeasureRequest {
        accel_per_hz: None,
        ..req.clone()
    });
    if run.glide_distance == 0.0 {
        let on = |q: &MeasureRequest, k: f64| {
            let q = MeasureRequest {
                // The config's, unless that has none.
                glide_distance: (cfg.glide_distance == 0.0).then_some(RESONANCE_GLIDE_DISTANCE),
                ..q.clone()
            };
            sure_glide(&q, k, cfg)
        };
        return std::iter::once((on(req, now), false))
            .chain(weaker.map(|q| (on(&q, cfg.accel_per_hz), true)))
            .collect();
    }
    let glide = Glide {
        distance: run.glide_distance,
        accel: run.glide_accel,
        centred: true,
    };
    let times = glide.speed() / (now / 8.0);
    if times >= GLIDE_FAST {
        return Vec::new();
    }
    // At most twice as fast, and turning no more often than it may.
    let more = (GLIDE_FAST / times).min(2.0).powi(2);
    let most = excite::fastest_glide(run.glide_distance, run.band.0)
        .min(RESONANCE_GLIDE_ACCEL_RANGE.1)
        .min(run.max_accel / 2.0);
    let need = (Glide::sure_accel(run.glide_distance, now) / 50.0).ceil() * 50.0;
    let accel = ((run.glide_accel * more / 50.0).ceil() * 50.0)
        .max(need)
        .min((most / 50.0).floor() * 50.0);
    let faster = (accel >= 1.2 * run.glide_accel && accel >= need).then(|| MeasureRequest {
        glide_accel: Some(accel),
        ..req.clone()
    });
    // A glide too slow for this strength: the config's strength instead.
    let weaker = weaker
        .filter(|_| !glide.sure(now))
        .map(|q| sure_glide(&q, cfg.accel_per_hz, cfg))
        .filter(|q| glide_of(q, cfg).accel <= most);
    faster
        .map(|q| (q, false))
        .into_iter()
        .chain(weaker.map(|q| (q, true)))
        .collect()
}

/// The `ks` command for a run, with every value `q` sets.
fn measure_command(axis: Axis, q: &MeasureRequest) -> String {
    let mut command = format!("ks resonance measure {}", axis.name());
    for (name, v) in [
        ("accel-per-hz", q.accel_per_hz),
        ("max-accel", q.max_accel),
        ("glide-distance", q.glide_distance),
        ("glide-accel", q.glide_accel),
        ("from", q.f_min),
        ("to", q.f_max),
    ] {
        if let Some(v) = v {
            command.push_str(&format!(" --{name} {v}"));
        }
    }
    if let Some(a) = &q.accel {
        let safe = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        if a.chars().all(safe) {
            command.push_str(&format!(" --accel {a}"));
        } else {
            let quoted = a.replace('\'', r"'\''");
            command.push_str(&format!(" --accel '{quoted}'"));
        }
    }
    command
}

/// Whether a refusal that speaks of the sensor's mounting can come from
/// friction too: the sensor follows the motion by a part, not at all.
fn friction_too(r: &resonance::Refusal) -> bool {
    use resonance::Refusal::{LowGain, NotFollowing};
    matches!(r, NotFollowing { gain, .. } | LowGain { gain, .. } if *gain > 0.1)
}

/// What to look at when the next run does not help.
const STILL_STUCK: &str = "If this message stays, check that the head starts moving without a firm push (a dry or tight rail holds it) and that the belts are tight";

/// What to do after a run with a good glide whose frequency is not clear: the
/// shaking was right, so something moves that should not.
fn look_and_repeat(axis: Axis, req: &MeasureRequest) -> String {
    format!(
        "Check that the accelerometer sits firmly, that nothing on the head is loose and that the belts are tight, then measure again: `{}`. If this message stays, pick a shaper for this peak yourself, for example `ks resonance apply {} mzv`, and judge it by a test print",
        measure_command(axis, req),
        axis.name()
    )
}

/// The advice to measure `next`, with a glide or a faster one.
fn glide_text(next: &MeasureRequest, run: &MeasureCheck, weaker: bool) -> String {
    let command = measure_command(run.axis, next);
    if weaker {
        format!(
            "A glide fast enough for this shaking does not fit, so measure again with weaker shaking and a glide, which keeps friction from holding the head: `{command}` (this run used {}). {STILL_STUCK}",
            run.accel_per_hz
        )
    } else if run.glide_distance == 0.0 {
        format!(
            "Measure again with the glide, a slow travel back and forth under the shaking that keeps friction from holding the head: `{command}` (this run had none). {STILL_STUCK}"
        )
    } else {
        format!(
            "Measure again with a faster glide: `{command}` (this run used {}). {STILL_STUCK}",
            run.glide_accel
        )
    }
}

/// What to do after a run whose shaking was too weak at `at` and up to `top`
/// Hz: the command for the run `next`, with the `max-accel` that lets its
/// strength through (`cap`: the config's; none above `limit` is suggested), or
/// why it cannot be more (`next` an error: what the pre-flight says); then what
/// to look at when it does not help.
fn shake_harder_text(
    run: &MeasureCheck,
    (at, top): (f64, f64),
    (cap, limit): (f64, f64),
    next: Result<MeasureRequest, String>,
) -> String {
    let now = run.accel_per_hz;
    // The glide's part of the cap is not for the shaking.
    let glide = |accel: f64| {
        if run.glide_distance > 0.0 { accel } else { 0.0 }
    };
    let what = match next {
        // What the pre-flight says then is about doing without the glide.
        Err(_) if run.glide_distance > 0.0 => {
            "Stronger shaking with this glide goes beyond what the printer allows".into()
        }
        Err(why) => format!("Stronger shaking is not possible here: {why}"),
        Ok(next) => {
            let strength = next.accel_per_hz.unwrap_or(now);
            let accel = glide(next.glide_accel.unwrap_or(run.glide_accel));
            let need = (((strength * top + accel) / 500.0).ceil() * 500.0).min(limit.floor());
            if strength <= now {
                format!("This was the strongest shaking there is ({now} mm/s² per Hz)")
            } else if need <= cap
                && cap <= run.max_accel
                && cap - glide(run.glide_accel) <= now * at
            {
                format!(
                    "The shaking had already reached max-accel in resonance-test ({cap} mm/s²). You can set that above the printer's own max-accel, but a motor may then lose steps: home again after the run"
                )
            } else {
                let command = measure_command(run.axis, &next);
                let first = if cap < need {
                    format!("Set max-accel in resonance-test to {need} (now {cap}), then measure")
                } else {
                    "Measure".into()
                };
                format!("{first} again with stronger shaking: `{command}` (this run used {now})")
            }
        }
    };
    format!("{what}. {STILL_STUCK}")
}

/// Ends the measurement's hold on the machine on every exit.
struct Holding<'a> {
    m: &'a Machine,
    acc: usize,
    stream: bool,
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let mut g = self.m.inner.lock();
        if self.stream {
            let (d, idx) = {
                let a = &g.cfg.accelerometers[self.acc];
                (a.device, a.index)
            };
            // Best effort: should the request not get through, the device
            // ends the stream at its own time limit.
            let _ = g.devs[d].client.accel_stop(idx);
        }
        if let Some(x) = &mut g.engine.excite {
            x.request_stop("measurement ended");
        }
        g.measuring = false;
    }
}

/// The range every run configures.
const RANGE: AccelRange = AccelRange::G16;

/// Configure accelerometer `acc` for the run (its chip, rate, ±16 g): the
/// device checks the chip id. Returns it; `Err` names the sensor and what
/// failed.
fn configure_accel(g: &mut Inner, acc: usize, check: &MeasureCheck) -> Result<u8, MachineError> {
    let (dev, idx, kind) = {
        let a = &g.cfg.accelerometers[acc];
        (a.device, a.index, a.kind)
    };
    g.devs[dev]
        .client
        .configure_accel(&AccelConfig {
            accel: idx,
            kind,
            rate: accel_rate(check.sample_rate),
            range: RANGE,
        })
        .map(|id| id.devid)
        .map_err(|e| {
            MachineError::Resonance(format!(
                "accelerometer `{}` on device `{}` did not answer its configuration: {e} (check its wiring, and that the device's firmware was built with it)",
                check.accel, check.device
            ))
        })
}

fn accel_rate(hz: u16) -> AccelRate {
    match hz {
        800 => AccelRate::Hz800,
        3200 => AccelRate::Hz3200,
        _ => AccelRate::Hz1600,
    }
}

fn stream_end_text(e: AccelEnd) -> String {
    match e {
        AccelEnd::Device(AccelStatus::Bus) => {
            "the accelerometer reported a bus error (check its cable and wiring)".into()
        }
        AccelEnd::Device(AccelStatus::TimeLimit) => {
            "the accelerometer stream reached its time limit before the sweep ended".into()
        }
        AccelEnd::Device(AccelStatus::TriggerArmed) => {
            "the accelerometer stream was ended by a trigger armed on its device".into()
        }
        AccelEnd::Device(AccelStatus::NotConfigured) => {
            "the accelerometer lost its configuration (device reset?)".into()
        }
        AccelEnd::Device(s) => format!("the accelerometer stream ended ({s:?})"),
        AccelEnd::NewStream => {
            "the accelerometer's device started another stream (it rebooted?): the measurement was interrupted"
                .into()
        }
    }
}

impl Machine {
    /// TEST HOOK, not part of the machine API: the last measurement's
    /// recording as timed by the host, `(index, print time)` per sample
    /// with the run's epoch (print time 0), kept also when the result was
    /// refused after the sweep (alignment, analysis). For tests that compare
    /// the timing with a simulated chip's true sample instants.
    #[doc(hidden)]
    pub fn last_measure_timing(&self) -> Option<(Instant, Vec<(u64, f64)>)> {
        self.inner.lock().last_timing.clone()
    }

    /// Whether a resonance measurement holds the machine now (from its
    /// stream's start to its end; every motion command is refused
    /// meanwhile).
    pub fn resonance_running(&self) -> bool {
        self.inner.lock().measuring
    }

    /// The pre-flight of a resonance measurement (`resonance.check`):
    /// whether one could start now and with what figures. Moves nothing,
    /// sends nothing.
    pub fn resonance_check(&self, req: &MeasureRequest) -> Result<MeasureCheck, MachineError> {
        let mut g = self.inner.lock();
        let (mut c, _, acc) = g.resonance_plan(req)?;
        // The cheapest real check that the sensor answers: its
        // configuration (the device reads the chip id and sets rate and
        // range); no stream, no motion.
        c.chip_id = Some(configure_accel(&mut g, acc, &c)?);
        Ok(c)
    }

    /// Measure the resonances of one axis: pre-flight, the accelerometer stream, the
    /// excitation, the analysis. Blocks for the whole sweep (about a
    /// minute); `progress` is called from this thread, without the
    /// machine's lock held, at least every 50 ms during the excitation, so
    /// a caller may check its own stop condition there and call
    /// [`Machine::abort`]. Every motion command
    /// is refused meanwhile; [`Machine::abort`] stops the excitation at rest
    /// (no fault) and the measurement ends with that error; [`Machine::halt`]
    /// faults the machine as for any motion. The shapers are not touched on
    /// any path. On success the axis is back at rest where it started.
    pub fn resonance_measure(
        &self,
        req: &MeasureRequest,
        progress: &mut dyn FnMut(MeasureProgress),
    ) -> Result<MeasureResult, MachineError> {
        // Busy by itself (the idle timeout): it may run with the machine
        // lock free, and a caller need not hold the machine busy.
        let _busy = self.hold_busy();
        let clock = self.clock().clone();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let (check, checked, acc, dev, idx, mut stream) = {
            let mut g = self.inner.lock();
            let (check, checked, acc) = g.resonance_plan(req)?;
            g.begin_op()?;
            let (dev, idx) = {
                let a = &g.cfg.accelerometers[acc];
                (a.device, a.index)
            };
            let near = g.devs[dev].clock.tick_at(clock.now());
            let chip = configure_accel(&mut g, acc, &check)?;
            let mut check = check;
            check.chip_id = Some(chip);
            let ticks = f64::from(g.devs[dev].info.caps.tick_rate_hz.max(1));
            let nominal = Nominal::new(ticks, f64::from(check.sample_rate));
            let c = &mut g.devs[dev].client;
            let sid = c.accel_start(idx, check.stream_seconds).map_err(|e| {
                MachineError::Resonance(format!(
                    "accelerometer `{}` on device `{}`: start: {e}",
                    check.accel, check.device
                ))
            })?;
            g.measuring = true;
            (
                check,
                checked,
                acc,
                dev,
                idx,
                AccelStream::new(idx, near)
                    .with_stream(sid)
                    .with_nominal(nominal),
            )
        };
        let hold = Holding {
            m: self,
            acc,
            stream: true,
        };
        let _ = idx;
        progress(MeasureProgress::Started(check.clone()));
        let mut stopped: Option<String> = None;
        let mut last_batch = clock.now();
        let total = checked.schedule.duration();
        let expected = total * f64::from(check.sample_rate);
        // Take the batches into the assembler; stop the excitation (once)
        // with a reason when the stream ends or loses too much.
        let mut clocks = ClockTrack::new(dev);
        clocks.mark(&self.inner.lock(), clock.now(), false);
        let mut take = |g: &mut Inner, stream: &mut AccelStream, moving: bool| -> Option<String> {
            let got = g.devs[dev].client.take_accel();
            if !got.is_empty() {
                last_batch = clock.now();
            }
            for b in got {
                let _ = stream.push(&b);
            }
            clocks.mark(g, clock.now(), moving);
            if let Some(e) = stream.ended() {
                return Some(stream_end_text(e));
            }
            if moving && clock.elapsed(last_batch) > STREAM_SILENT {
                return Some(format!(
                    "the accelerometer sent nothing for {} ms (check its cable)",
                    STREAM_SILENT.as_millis()
                ));
            }
            let lost = stream.lost() as f64 + 8.0 * stream.overflows().len() as f64;
            if lost > LOST_STOP * expected {
                let mut m = format!(
                    "too many lost samples ({lost:.0}, more than {:.0} % of the sweep): lower the sample-rate or check the link",
                    LOST_STOP * 100.0
                );
                if let Some(h) = g.can_rate_hint(acc) {
                    m.push_str("; ");
                    m.push_str(&h);
                }
                return Some(m);
            }
            None
        };
        // Settle: the stream runs at rest first. Every pass ends the run at
        // once if the machine left Ready (fault, halt, disable, shutdown)
        // or an abort came.
        let settle_end = clock.now() + SETTLE;
        while clock.now() < settle_end {
            clock.sleep(POLL);
            let mut g = self.inner.lock();
            g.measure_still_ready(acc, "before the excitation started; nothing moved")?;
            if g.abort.load(Ordering::SeqCst) {
                drop(g);
                drop(hold);
                return Err(MachineError::Resonance(
                    "aborted before the excitation started; nothing moved".into(),
                ));
            }
            if let Some(why) = take(&mut g, &mut stream, false) {
                drop(g);
                drop(hold);
                return Err(MachineError::Resonance(format!(
                    "{why} (before the excitation started; nothing moved)"
                )));
            }
        }
        // The excitation: the queue's exclusive source. Installed under the
        // same lock that re-checks the state, the axis' homing, a halt or an
        // abort requested: nothing can change them between the check and
        // the install (they all take this lock).
        {
            let mut g = self.inner.lock();
            g.measure_still_ready(acc, "before the excitation started; nothing moved")?;
            let ai = check.axis.index();
            if !g.homed[ai] {
                return Err(MachineError::Resonance(format!(
                    "{} is no longer homed (before the excitation started; nothing moved)",
                    check.axis.name().to_uppercase()
                )));
            }
            if g.abort.load(Ordering::SeqCst) {
                drop(g);
                drop(hold);
                return Err(MachineError::Resonance(
                    "aborted before the excitation started; nothing moved".into(),
                ));
            }
            if g.engine.active() || !g.queue.lock().idle {
                drop(g);
                drop(hold);
                return Err(MachineError::Refused(
                    "motion was queued meanwhile (a bug: refused while measuring)".into(),
                ));
            }
            let n = g.motors.len();
            let c: Vec<f64> = (0..n).map(|i| g.motor_map(i).c[ai]).collect();
            let start: Vec<_> = g.motors.iter().map(|m| m.raw).collect();
            g.engine.excite = Some(ExciteSource::new(id, checked.schedule.clone(), c, start));
            g.engine.excite_end = None;
            let mut s = g.queue.lock();
            // The motors move outside the planner's view: its tail (the
            // last move, where the next one starts) is forgotten, so the
            // next move plans from where the excitation leaves the motors
            // (after a stop, not where the last move ended).
            s.tail = None;
            s.last = None;
            s.idle = false;
            s.kicked = true;
            drop(s);
            g.queue.notify_all();
        }
        let cap = ((total + 30.0) / POLL.as_secs_f64()) as usize;
        let mut end = None;
        for _ in 0..cap {
            clock.sleep(POLL);
            let mut g = self.inner.lock();
            if let Some(e) = g.engine.excite_end.take_if(|e| e.id == id) {
                end = Some(e);
                break;
            }
            g.measure_still_ready(acc, "during the sweep")?;
            if g.engine.excite.as_ref().is_none_or(|x| x.id != id) {
                // Dropped without an end while the machine stayed Ready
                // (the queue cleared under it): ended at once, not at the
                // loop's bound.
                let why = g
                    .engine
                    .stats
                    .last_fault
                    .clone()
                    .unwrap_or_else(|| "the motion queue was cleared".into());
                return Err(MachineError::Resonance(format!(
                    "the excitation was dropped during the sweep ({why}); no result"
                )));
            }
            if let Some(why) = take(&mut g, &mut stream, true)
                && stopped.is_none()
            {
                stopped = Some(why.clone());
                if let Some(x) = &mut g.engine.excite {
                    x.request_stop(&why);
                }
                let mut s = g.queue.lock();
                s.kicked = true;
                drop(s);
                g.queue.notify_all();
            }
            let now = clock.now();
            let f = g
                .engine
                .print_time(now)
                .map_or(0.0, |t| checked.schedule.frequency_at(t));
            // The callback runs without the machine's lock (a daemon takes
            // its own locks there, and calls `Machine::abort`).
            drop(g);
            if f > 0.0 {
                progress(MeasureProgress::Frequency(f));
            }
        }
        let Some(end) = end else {
            drop(hold);
            return Err(MachineError::Resonance(
                "the excitation did not end in time (a bug)".into(),
            ));
        };
        // The stream's last batches and the clock's answers after them, then
        // the stop. The motion is over: whatever happens now only ends this
        // early.
        let whole = end.stop.is_none() && stopped.is_none();
        let until = clock.now() + if whole { AFTER } else { DRAIN };
        loop {
            clock.sleep(POLL);
            let mut g = self.inner.lock();
            let _ = take(&mut g, &mut stream, false);
            if clock.now() >= until
                || !matches!(g.state, State::Ready)
                || g.abort.load(Ordering::SeqCst)
            {
                clocks.look_back(&g.devs[dev].clock);
                break;
            }
        }
        drop(hold);
        if let Some(why) = end.stop.as_ref().or(stopped.as_ref()) {
            let Some(k) = end.sched.stopped_at else {
                // The stop came once the whole sweep was committed: the
                // motion ran to its end, closing included, and the head is
                // back at its start. The recording is not analysed (the
                // stop's reason, an abort or a stream that ended or lost
                // samples, stands).
                return Err(MachineError::Resonance(format!(
                    "{why}, after the sweep had completed: the excitation ran to its end and the head is back where it started (position kept, no result)"
                )));
            };
            let at = checked
                .schedule
                .frequency_at(end.sched.knots.get(k).map_or(0.0, |k| k.t));
            let off = end.sched.knots.last().map_or(0.0, |k| k.p);
            return Err(MachineError::Resonance(format!(
                "{why}; the excitation stopped at {at:.0} Hz and is at rest {off:+.3} mm from where it started (position kept, no result)"
            )));
        }
        progress(MeasureProgress::Analysing {
            samples: stream.samples().len(),
            lost: stream.lost(),
        });
        // Every refusal after the sweep names the CAN remedy when the rate
        // is above what the bus is known to carry (decision 11).
        let with_hint = |msg: String| {
            let mut msg = msg;
            if let Some(h) = self.inner.lock().can_rate_hint(acc) {
                msg.push_str("; ");
                msg.push_str(&h);
            }
            MachineError::Resonance(msg)
        };
        let (kind, tick_rate) = {
            let g = self.inner.lock();
            let ticks = g.devs[dev].info.caps.tick_rate_hz.max(1);
            (g.cfg.accelerometers[acc].kind, f64::from(ticks))
        };
        let nominal = Nominal::new(tick_rate, f64::from(check.sample_rate));
        // Without the machine's lock: a stop or a heater must not wait for
        // the fit of a minute's reads.
        let (rec, lost, timed) =
            recording(kind, &nominal, &stream, &clocks, &end, req.test_time_shift)
                .map_err(with_hint)?;
        let align = {
            let mut g = self.inner.lock();
            g.last_timing = Some((
                end.epoch,
                rec.3.iter().copied().zip(rec.0.iter().copied()).collect(),
            ));
            // The motion devices' clock models add their uncertainty (the
            // commanded motion's own time base).
            align_bound(&g, dev, timed.iter().copied(), clocks.motion.clone())
        };
        let align_ms = align.bound_ms;
        let at = |t: f64| (t, checked.schedule.frequency_at(t));
        let at_instant = |i: Instant| at(pt(end.epoch, i));
        let mut timing = SweepTiming {
            device: check.device.clone(),
            worst: align.worst.and_then(|i| rec.0.get(i)).map(|t| at(*t)),
            clock: clocks.worst.map(|(when, c)| {
                let (t, f) = at_instant(when);
                (c, t, f)
            }),
            motion: clocks.motion_at.map(at_instant),
            remedy: None,
            align,
        };
        if !timing.trusted() {
            timing.remedy = self.inner.lock().can_rate_hint(acc);
        }
        let samples = (0..rec.0.len())
            .map(|i| SweepSample {
                t: rec.0[i],
                commanded: rec.2[i],
                accel: rec.1[i],
                fit_ms: timed[i].1 / tick_rate * 1e3,
                clock_ms: timed[i].2 * 1e3,
            })
            .collect();
        progress(MeasureProgress::Recorded(Arc::new(SweepRecording {
            check: check.clone(),
            samples,
            timing: timing.clone(),
        })));
        // NaN refuses too.
        if align_ms.partial_cmp(&ALIGN_LIMIT_MS) != Some(std::cmp::Ordering::Less) {
            let align = &timing.align;
            return Err(with_hint(format!(
                "the accelerometer's samples cannot be lined up with the motion within {ALIGN_LIMIT_MS} ms (bound {align_ms:.1} ms: {}; fit {:.1} ms, clock model {:.1} ms, motion devices {:.1} ms); no result",
                align.dominant(&check.device),
                align.fit_ms,
                align.clock_ms,
                align.motion_ms
            )));
        }
        let rec_ref = Recording {
            times: &rec.0,
            accel: &rec.1,
            commanded: &rec.2,
        };
        let mut opts = Options::new(check.band.0, check.band.1);
        if !timing.trusted() {
            opts = opts.by_magnitude();
        }
        let glide = Glide {
            distance: check.glide_distance,
            accel: check.glide_accel,
            centred: true,
        };
        let sure = glide.sure(check.accel_per_hz);
        if check.glide_distance > 0.0 && sure {
            opts = opts.glided();
        }
        let mut response = None;
        let result = resonance::analyse_keeping(check.axis, &rec_ref, &opts, &mut response);
        if let Some(plot) = response {
            progress(MeasureProgress::Response(plot));
        }
        let mut result = result.map_err(|r| match r {
            resonance::Refusal::Friction { at, top, .. } => {
                let next = self.inner.lock().shake_harder(req, &check, (at, top));
                MachineError::Resonance(format!("{r}. {next}"))
            }
            // Friction too, up to the peak.
            resonance::Refusal::Bent { at, .. } => {
                let next = self.inner.lock().shake_harder(req, &check, (at, at));
                MachineError::Resonance(format!("{r}. {next}"))
            }
            // The head follows badly at the bottom of the range, where the
            // sensor reads something: friction can do that too.
            _ if friction_too(&r) => {
                let lo = check.band.0;
                let next = self
                    .inner
                    .lock()
                    .shake_harder(req, &check, (lo + 5.0, lo + 10.0));
                with_hint(format!(
                    "{r}. Friction holding the head can cause this too. {next}"
                ))
            }
            r => with_hint(r.to_string()),
        })?;
        let advice = if check.glide_distance > 0.0 && !sure {
            result.slow_glide = true;
            result.unresolved = true;
            result.flagged = true;
            Some(self.inner.lock().glide_faster(req, &check))
        } else if result.unresolved && !result.by_magnitude {
            let at = result.modes.first().map_or(check.band.0, |m| m.frequency);
            let next = if check.glide_distance > 0.0 {
                look_and_repeat(check.axis, req)
            } else {
                self.inner.lock().shake_harder(req, &check, (at, at))
            };
            Some(format!("{}. {next}", result.why_not_clear()))
        } else {
            None
        };
        Ok(MeasureResult {
            advice,
            check,
            samples: rec.0.len(),
            lost,
            overflows: stream.overflows().len(),
            alignment_ms: align_ms,
            timing,
            result,
        })
    }
}

/// Times, sensor values (mm/s²) and the commanded acceleration at the same
/// instants, from the stream: the sample times per stretch between chip FIFO
/// overflows (an overflow loses samples before any index is given, so
/// the indices after it no longer follow the same line).
/// Times are print time of the excitation's run (its epoch is 0, where
/// the schedule starts). Returns the arrays (times, values, commanded,
/// sample indices), the samples lost, and for [`align_bound`] every sample's
/// stretch and errors.
#[allow(clippy::type_complexity)]
fn recording(
    kind: AccelKind,
    nominal: &Nominal,
    stream: &AccelStream,
    clocks: &ClockTrack,
    end: &crate::queue::ExciteEnd,
    shift: f64,
) -> Result<
    (
        (Vec<f64>, Vec<[f64; 3]>, Vec<f64>, Vec<u64>),
        u64,
        Vec<(u64, f64, f64)>,
    ),
    String,
> {
    let ov: Vec<u64> = stream.overflows().to_vec();
    let samples = stream.samples();
    // Stretches [lo, hi) of indices between overflow flags.
    let mut bounds = vec![0u64];
    bounds.extend(ov.iter().copied());
    bounds.push(u64::MAX);
    let sched = &end.sched;
    let (t_lo, t_hi) = (-0.2, sched.duration() + 0.2);
    let mut out = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut lost = stream.lost();
    let mut timed: Vec<(u64, f64, f64)> = Vec::new();
    // The last timed sample of the previous stretch: a chip FIFO overflow
    // loses samples that never get an index, so what it lost is counted
    // from the time between the stretches.
    let mut prev: Option<f64> = None;
    for w in bounds.windows(2) {
        let (lo, hi) = (w[0], w[1]);
        let times = stream.times(lo, hi, nominal).map(|(t, _)| t);
        for s in samples.iter().filter(|s| s.index >= lo && s.index < hi) {
            let Some(times) = &times else {
                lost += 1;
                continue;
            };
            let (tick, error) = times.at(s.index);
            if let Some(p) = prev.take()
                && times.fit.period > 0.0
            {
                let missed = ((tick - p) / times.fit.period).round() - 1.0;
                if missed > 0.0 {
                    lost += missed as u64;
                }
            }
            let Some((at, clock_s)) = clocks.at(tick) else {
                lost += 1;
                continue;
            };
            let t = pt(end.epoch, at) + shift;
            if t < t_lo || t > t_hi {
                continue;
            }
            timed.push((lo, error, clock_s));
            let gv = raw_to_g(kind, RANGE, s.raw);
            out.0.push(t);
            out.1.push(gv.map(|v| v * G_MM_S2));
            out.2.push(sched.accel_at(t));
            out.3.push(s.index);
        }
        prev = samples
            .iter()
            .rfind(|s| s.index >= lo && s.index < hi)
            .and_then(|s| times.as_ref().map(|t| t.at(s.index).0));
    }
    if out.0.is_empty() {
        return Err(
            "no accelerometer sample could be timed (the stream's reads did not give a timing fit)"
                .into(),
        );
    }
    Ok((out, lost, timed))
}

/// The alignment bound of a recording ([`ALIGN_MAX_MS`]) with its terms,
/// ms. The bound is the worst, over the samples, of the stretch fit's
/// stated error plus the accelerometer device's clock uncertainty at the
/// sample (`fit_ms` and `clock_ms` are those two at that worst sample),
/// plus the largest clock uncertainty among the motion devices while the
/// run was committed (`motion_ms`). The motion term is of the clock model
/// as it was then, the sample term of that one or a later
/// ([`ClockTrack::look_back`]).
#[derive(Debug, Clone, PartialEq)]
pub struct AlignBound {
    /// The bound, ms (what `resonance.measure` compares with
    /// [`ALIGN_MAX_MS`]).
    pub bound_ms: f64,
    /// The fit's stated error at the worst sample, ms.
    pub fit_ms: f64,
    /// The accelerometer device's clock uncertainty at the worst sample, on
    /// CAN with half a clock answer's time, ms.
    pub clock_ms: f64,
    /// The motion devices' clock uncertainty, ms (0 with none).
    pub motion_ms: f64,
    /// The motion device that has it.
    pub motion_device: Option<String>,
    /// First sample index of the stretch that held the worst sample
    /// (`None`: no sample).
    pub stretch_from: Option<u64>,
    /// Which of the samples was the worst, by its place among them.
    pub worst: Option<usize>,
}

impl AlignBound {
    /// Which term is the largest, as the sentence of a refusal: the
    /// timing fit, the accelerometer device's clock model or a motion
    /// device's. `accel_device` names the accelerometer's device.
    pub fn dominant(&self, accel_device: &str) -> String {
        if self.fit_ms > self.clock_ms && self.fit_ms > self.motion_ms {
            "the timing fit is too poor: the chip's rate changes too fast, or its reads came too irregularly".into()
        } else if self.motion_ms > self.clock_ms {
            format!(
                "the clock model of device `{}` is too poor",
                self.motion_device.as_deref().unwrap_or("?")
            )
        } else {
            format!("the clock model of device `{accel_device}` is too poor")
        }
    }
}

/// How far a clock model over CAN may be off without a sign of it, s: a
/// clock's answer is two frames and takes longer than the question, and half
/// of the difference goes into the clock. At most that is all of the
/// answer, at two frame times per frame.
fn one_way_s(can_bitrate: Option<u32>) -> f64 {
    const ANSWER_BITS: f64 = 2.0 * 2.0 * 135.0;
    can_bitrate.map_or(0.0, |br| ANSWER_BITS / 2.0 / f64::from(br.max(1)))
}

/// From the device's count of a chip's samples to its first read, s: at most
/// this, with no sign of it in the reads. The fit takes the count to be at the
/// first read, so all its times are late by it.
const COUNT_TO_READ_S: f64 = 140e-6;

/// Marks between two looks back, about 1 s.
const LOOK_BACK_EVERY: usize = 20;

/// Fewest exchanges in a model's window for it to look back, about 5 s of
/// them: just after a cut of the window a model can rest on a few slow
/// answers and state too small an error for them.
const LOOK_BACK_MIN: usize = 48;

/// The device clocks as their models had them while a stream ran.
///
/// A model knows only the last seconds: run back over a whole sweep it is
/// off by far more than it was when the samples came. But within its window
/// a later model knows an instant better than the one of that instant did,
/// so a time when few good clock answers came is made good by those after it
/// ([`ClockTrack::look_back`]). The motion has no such hindsight: it was
/// timed by the model of its moment (the queue takes the current one at
/// every commit).
pub(crate) struct ClockTrack {
    dev: usize,
    /// Tick of `dev`, its host instant, and how far that can be off, s.
    marks: Vec<(f64, Instant, f64)>,
    /// The largest clock uncertainty so far of a device that moves X or Y, s
    /// (a sweep moves nothing else, whatever the extruder's device is).
    pub motion: (f64, Option<String>),
    /// When that was.
    motion_at: Option<Instant>,
    /// The accelerometer device's model at its worst, before any look back.
    worst: Option<(Instant, ClockWorst)>,
}

impl ClockTrack {
    pub fn new(dev: usize) -> Self {
        Self {
            dev,
            marks: Vec::new(),
            motion: (0.0, None),
            motion_at: None,
            worst: None,
        }
    }

    /// Note the models at `now`. Before the first sample, and then every few
    /// ten ms to after the last. `moving`: motion is being committed, so that
    /// the models as they are now count for it.
    pub fn mark(&mut self, g: &Inner, now: Instant, moving: bool) {
        let c = &g.devs[self.dev].clock;
        self.note(c, now);
        if !moving {
            return;
        }
        let u = c.uncertainty(now).as_secs_f64();
        if self.worst.is_none_or(|w| w.1.uncertainty_s < u) {
            let w = ClockWorst {
                uncertainty_s: u,
                exchanges: c.len(),
                rtt_s: c.recent_rtt().unwrap_or_default().as_secs_f64(),
                suspect: c.suspect(),
            };
            self.worst = Some((now, w));
        }
        // What is committed now moves up to a horizon later.
        let m = motion_clock(g, self.dev, now + g.opts.queue.horizon, |c| {
            c[0] != 0.0 || c[1] != 0.0
        });
        if m.0 > self.motion.0 {
            self.motion = m;
            self.motion_at = Some(now);
        }
    }

    /// Note the accelerometer device's model `c` at `now`.
    fn note(&mut self, c: &ClockModel, now: Instant) {
        let tick = c.tick_at_f64(now);
        if self.marks.last().is_none_or(|m| m.0 < tick) {
            let u = c.uncertainty(now).as_secs_f64();
            self.marks.push((tick, now, u));
        }
        if self.marks.len().is_multiple_of(LOOK_BACK_EVERY) {
            self.look_back(c);
        }
    }

    /// Take the marks inside the window of the accelerometer device's
    /// present model `c` by it where it knows them better. Not those before
    /// the window: the clock may have changed its rate there, which is why
    /// the window begins where it does. Nor by a model that has only begun
    /// ([`LOOK_BACK_MIN`]), or whose window may have such a change inside.
    pub fn look_back(&mut self, c: &ClockModel) {
        if c.len() < LOOK_BACK_MIN || c.suspect() {
            return;
        }
        let Some(since) = c.since() else { return };
        let from = self.marks.partition_point(|m| m.1 < since);
        for i in from..self.marks.len() {
            let at = self.marks[i].1;
            let (tick, u) = (c.tick_at_f64(at), c.uncertainty(at).as_secs_f64());
            let after = i == 0 || self.marks[i - 1].0 < tick;
            let before = self.marks.get(i + 1).is_none_or(|m| tick < m.0);
            if u < self.marks[i].2 && after && before {
                self.marks[i] = (tick, at, u);
            }
        }
    }

    /// Host instant of `tick`, and how far it can be off, s. `None` with
    /// fewer than two marks.
    pub fn at(&self, tick: f64) -> Option<(Instant, f64)> {
        let i = self.marks.partition_point(|m| m.0 <= tick);
        let i = i.clamp(1, self.marks.len().max(2) - 1);
        let (a, b) = (self.marks.get(i - 1)?, self.marks.get(i)?);
        let s = (b.1 - a.1).as_secs_f64() * (tick - a.0) / (b.0 - a.0);
        let at = if s >= 0.0 {
            a.1 + Duration::from_secs_f64(s)
        } else {
            a.1.checked_sub(Duration::from_secs_f64(-s))?
        };
        Some((at, a.2.max(b.2)))
    }
}

/// The largest clock uncertainty at `at`, s, among the devices of the motors
/// that `moves` picks by their microsteps per mm of X, Y, Z and E, and the
/// device that has it, for samples of an accelerometer on device `dev`.
pub(crate) fn motion_clock(
    g: &Inner,
    dev: usize,
    at: Instant,
    moves: impl Fn([f64; 4]) -> bool,
) -> (f64, Option<String>) {
    let mut worst = (0.0f64, None);
    for (i, m) in g.motors.iter().enumerate() {
        if !moves(g.motor_map(i).c) {
            continue;
        }
        let mut u = g.devs[m.device].clock.uncertainty(at).as_secs_f64();
        // What is wrong with one clock both ways cancels.
        if m.device != dev {
            u += one_way_s(g.cfg.devices[m.device].can_bitrate);
        }
        if u > worst.0 {
            worst = (u, Some(m.device));
        }
    }
    (worst.0, worst.1.map(|d| g.cfg.devices[d].name.clone()))
}

/// The alignment bound over `samples` (stretch's first index, how far its
/// tick can be off in ticks, and how far the clock model of device `dev` in
/// s) and the motion devices' clocks ([`motion_clock`]). Shared by
/// `resonance.measure`, `accel.record` and the live streams.
pub(crate) fn align_bound(
    g: &Inner,
    dev: usize,
    samples: impl IntoIterator<Item = (u64, f64, f64)>,
    (motion_s, motion_device): (f64, Option<String>),
) -> AlignBound {
    let tick_rate = f64::from(g.devs[dev].info.caps.tick_rate_hz.max(1));
    let one_way = one_way_s(g.cfg.devices[dev].can_bitrate);
    let mut worst = 0.0f64;
    let (mut fit_s, mut clock_s) = (0.0f64, 0.0f64);
    let mut stretch_from = None;
    let mut at = None;
    for (i, (from, err_ticks, clock)) in samples.into_iter().enumerate() {
        let f = err_ticks / tick_rate + COUNT_TO_READ_S;
        let c = clock + one_way;
        // As `f64::max`: a NaN never becomes the worst.
        if f + c > worst {
            (worst, fit_s, clock_s) = (f + c, f, c);
            stretch_from = Some(from);
            at = Some(i);
        } else if stretch_from.is_none() && !(f + c).is_nan() {
            stretch_from = Some(from);
        }
    }
    AlignBound {
        bound_ms: (worst + motion_s) * 1e3,
        fit_ms: fit_s * 1e3,
        clock_ms: clock_s * 1e3,
        motion_ms: motion_s * 1e3,
        motion_device,
        stretch_from,
        worst: at,
    }
}

fn pt(epoch: Instant, t: Instant) -> f64 {
    if t >= epoch {
        (t - epoch).as_secs_f64()
    } else {
        -(epoch - t).as_secs_f64()
    }
}

#[cfg(test)]
mod align_tests {
    use super::*;

    fn bound(fit: f64, clock: f64, motion: f64) -> AlignBound {
        AlignBound {
            bound_ms: fit + clock + motion,
            fit_ms: fit,
            clock_ms: clock,
            motion_ms: motion,
            motion_device: Some("mcu".into()),
            stretch_from: Some(0),
            worst: Some(0),
        }
    }

    /// A tick's host time is by the clock as it was around it, whatever the
    /// clock was like later, and no better known than at the worse of the
    /// two marks.
    #[test]
    fn a_tick_is_timed_by_the_clock_of_its_moment() {
        let t0 = kiseki_time::Clock::real().now() + Duration::from_secs(10);
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut c = ClockTrack::new(0);
        assert!(c.at(0.0).is_none());
        c.marks.push((1000.0, ms(0), 1e-4));
        assert!(c.at(1000.0).is_none(), "one mark has no rate");
        c.marks.push((1050.0, ms(50), 3e-4));
        c.marks.push((1200.0, ms(100), 5e-3));
        assert_eq!(c.at(1000.0), Some((ms(0), 3e-4)));
        assert_eq!(c.at(1010.0).unwrap().1, 3e-4);
        let near = |tick: f64, want: Instant| {
            let at = c.at(tick).unwrap().0;
            let off = at.max(want) - at.min(want);
            assert!(off < Duration::from_nanos(10), "{tick}: {off:?}");
        };
        near(1010.0, ms(10));
        near(1125.0, ms(75));
        assert_eq!(c.at(1125.0).unwrap().1, 5e-3);
        // Outside the marks by the pair at that end.
        near(990.0, t0 - Duration::from_millis(10));
        near(1230.0, ms(110));
    }

    /// Clock answers that wait for a USB frame of 1 ms, for some seconds all
    /// of them long: the marks of that time are made good by the answers
    /// after it, and on these seeds no mark is off by more than it says, also
    /// where the device's clock changes its rate on the way (the model's own
    /// bound is one of high confidence, not certain: a few seeds in a
    /// hundred have a mark beyond it, with or without the look back).
    #[test]
    fn a_poor_stretch_of_clock_answers_is_made_good_by_the_next() {
        for (seed, step) in (1..=8u64).flat_map(|s| [(s, 0.0), (s, 10e-6), (s, 20e-6)]) {
            let w = kiseki_time::World::new(seed);
            let mut m = ClockModel::new(8_000_000, &w).on_can(Some(1_000_000));
            let base = w.now() + Duration::from_millis(1);
            let at = |t: f64| base + Duration::from_secs_f64(t);
            let truth = |t: f64| 1e9 + 8e6 * (t * (1.0 + 40e-6) + step * (t - 30.0).max(0.0));
            let dice = || w.random_u64() as f64 / u64::MAX as f64;
            let mut c = ClockTrack::new(0);
            let mut live = 0.0f64;
            for i in 0..1200 {
                let t = f64::from(i) * 0.05;
                if i % 2 == 0 {
                    let sent = t + dice() * 1e-3;
                    // Behind the batches, on the way back only.
                    let behind = if (20.0..25.0).contains(&t) {
                        1.5e-3 + 2e-3 * dice()
                    } else {
                        0.0
                    };
                    let back = ((sent + 0.8e-3 + behind) / 1e-3).ceil() * 1e-3;
                    m.add(at(sent), truth(sent + 0.4e-3) as u32, at(back));
                }
                let now = t + 0.004;
                if i > 40 {
                    c.note(&m, at(now));
                    if (20.0..30.0).contains(&t) {
                        live = live.max(m.uncertainty(at(now)).as_secs_f64());
                    }
                }
            }
            c.look_back(&m);
            let mut after = 0.0f64;
            for (tick, when, u) in &c.marks {
                let t = (*when - base).as_secs_f64();
                let e = (tick - truth(t)).abs() / 8e6;
                assert!(e <= *u, "{seed} {step} at {t:.2} s: {e:.6} > {u:.6}");
                if (20.0..29.0).contains(&t) {
                    after = after.max(*u);
                }
            }
            println!(
                "{seed} {step}: {:.0} us at the time, {:.0} after",
                live * 1e6,
                after * 1e6
            );
            assert!(after < live, "{seed} {step}: {after} {live}");
            assert!(after < 3.5e-4, "{seed} {step}: {after}");
        }
    }

    /// K-642: the refusal names the larger term.
    #[test]
    fn the_dominant_term_is_named() {
        let t = bound(15.0, 0.14, 0.1).dominant("tool");
        assert!(
            t.contains("timing fit") && t.contains("rate changes"),
            "{t}"
        );
        let t = bound(0.5, 6.0, 0.1).dominant("tool");
        assert_eq!(t, "the clock model of device `tool` is too poor");
        let t = bound(0.5, 0.2, 4.0).dominant("tool");
        assert_eq!(t, "the clock model of device `mcu` is too poor");
    }

    /// Ties: the clock model is preferred over the fit, a motion device
    /// over the fit, and the accelerometer's clock over the motion's.
    #[test]
    fn ties_prefer_the_clock_terms() {
        let t = bound(2.0, 2.0, 0.1).dominant("tool");
        assert_eq!(t, "the clock model of device `tool` is too poor");
        let t = bound(2.0, 0.1, 2.0).dominant("tool");
        assert_eq!(t, "the clock model of device `mcu` is too poor");
        let t = bound(2.0, 2.0, 2.0).dominant("tool");
        assert_eq!(t, "the clock model of device `tool` is too poor");
        let t = bound(0.0, 0.0, 0.0).dominant("tool");
        assert_eq!(t, "the clock model of device `tool` is too poor");
    }
}

#[cfg(test)]
mod shake_tests {
    use super::*;

    fn run(per_hz: f64, run_cap: f64, glide: (f64, f64)) -> MeasureCheck {
        MeasureCheck {
            axis: Axis::X,
            accel: "a".into(),
            device: "d".into(),
            sample_rate: 1600,
            band: (5.0, 150.0),
            max_accel: run_cap,
            accel_per_hz: per_hz,
            glide_distance: glide.0,
            glide_accel: glide.1,
            peak_velocity: 0.0,
            travel: (0.0, 0.0),
            start: 0.0,
            duration: 0.0,
            segment_rate: (0.0, 0.0),
            min_lobe_usteps: 1.0,
            stream_seconds: 1,
            chip_id: None,
        }
    }

    fn text(req: MeasureRequest, per_hz: f64, run_cap: f64, cap: f64, limit: f64) -> String {
        let next = MeasureRequest {
            accel_per_hz: Some((2.0 * per_hz).min(500.0)),
            max_accel: None,
            ..req
        };
        let run = run(per_hz, run_cap, (0.0, 400.0));
        let t = shake_harder_text(&run, (45.0, 90.0), (cap, limit), Ok(next));
        assert!(t.contains("firm push"), "{t}");
        t
    }

    /// The next step after a run that was too weak: only what can help.
    #[test]
    fn says_how_to_shake_harder() {
        let d = MeasureRequest::default;
        // The cap has room.
        let t = text(d(), 75.0, 20_000.0, 20_000.0, 25_000.0);
        assert!(t.starts_with("Measure again with stronger shaking: `ks resonance measure x --accel-per-hz 150` (this run used 75)"), "{t}");
        // It has not: first the config's; the run's range stays.
        let q = MeasureRequest {
            f_max: Some(120.0),
            ..d()
        };
        let t = text(q, 75.0, 10_000.0, 10_000.0, 25_000.0);
        assert!(
            t.starts_with(
                "Set max-accel in resonance-test to 13500 (now 10000), then measure again"
            ),
            "{t}"
        );
        assert!(t.contains("--accel-per-hz 150 --to 120`"), "{t}");
        // Never above the machine's own limit.
        let t = text(d(), 150.0, 13_500.0, 13_500.0, 25_000.0);
        assert!(t.contains("to 25000 (now 13500)"), "{t}");
        // Only the run's own cap held it back.
        let t = text(d(), 75.0, 3000.0, 5000.0, 5000.0);
        assert!(t.starts_with("Measure again"), "{t}");
        // Nothing left.
        let t = text(d(), 150.0, 5000.0, 5000.0, 5000.0);
        assert!(t.contains("already reached max-accel"), "{t}");
        assert!(t.contains("lose steps"), "{t}");
        // At the cap only at the top of where it stuck: there is room below.
        let t = text(d(), 75.0, 5000.0, 5000.0, 5000.0);
        assert!(t.starts_with("Measure again"), "{t}");
        let q = MeasureRequest {
            accel: Some("my sensor".into()),
            ..d()
        };
        let t = text(q, 75.0, 20_000.0, 20_000.0, 25_000.0);
        assert!(t.contains("--accel 'my sensor'`"), "{t}");
        let t = text(d(), 500.0, 50_000.0, 50_000.0, 50_000.0);
        assert!(t.contains("strongest shaking there is"), "{t}");
    }

    /// Without a glide the first step is the glide; with a slow one, a faster
    /// one; with a fast one, more strength. What the run set otherwise stays.
    #[test]
    fn the_glide_comes_before_more_strength() {
        let cfg = |distance: f64| ResonanceTestConfig {
            accels: Vec::new(),
            max_accel: 10_000.0,
            accel_per_hz: 75.0,
            glide_distance: distance,
            glide_accel: 400.0,
            frequency_range: (5.0, 130.0),
            sample_rate: 1600,
        };
        let off = MeasureRequest {
            glide_distance: Some(0.0),
            f_max: Some(150.0),
            accel_per_hz: Some(100.0),
            ..MeasureRequest::default()
        };
        let stuck = run(100.0, 1e4, (0.0, 400.0));
        let t = |q: &MeasureRequest, r: &MeasureCheck, c: f64| {
            glide_first(q, r, &cfg(c))
                .first()
                .map(|(n, weaker)| glide_text(n, r, *weaker))
        };
        let e = t(&off, &stuck, 40.0).unwrap();
        println!("{e}");
        assert!(
            e.contains("`ks resonance measure x --accel-per-hz 100 --to 150` (this run had none)"),
            "{e}"
        );
        // Off in the config too: say how long.
        let e = t(&off, &stuck, 0.0).unwrap();
        assert!(e.contains(" --glide-distance 40 --to 150`"), "{e}");
        // The defaults leave something to gain, then only strength is left.
        let d = MeasureRequest::default();
        let e = t(&d, &run(75.0, 1e4, (40.0, 400.0)), 40.0).unwrap();
        assert!(
            e.contains("measure x --glide-accel 700` (this run used 400)"),
            "{e}"
        );
        assert_eq!(t(&d, &run(75.0, 1e4, (40.0, 700.0)), 40.0), None);
        // Slow beside a strong shaking: up to twice as fast.
        let e = t(&d, &run(150.0, 1e4, (40.0, 400.0)), 40.0).unwrap();
        println!("{e}");
        assert!(
            e.contains("faster glide: `ks resonance measure x --glide-accel 1600`"),
            "{e}"
        );
        // Fast enough for the strength, where twice as fast is not.
        let e = t(&d, &run(500.0, 1e4, (110.0, 400.0)), 40.0).unwrap();
        assert!(e.contains("--glide-accel 3200`"), "{e}");
        // As fast as it may turn: nothing to gain.
        let set = MeasureRequest {
            glide_distance: Some(10.0),
            glide_accel: Some(450.0),
            accel_per_hz: Some(150.0),
            ..d.clone()
        };
        assert_eq!(t(&set, &run(150.0, 1e4, (10.0, 450.0)), 40.0), None);
        // The glide's part of the cap is not for the shaking.
        let next = MeasureRequest {
            accel_per_hz: Some(150.0),
            ..d
        };
        let gliding = run(75.0, 13_500.0, (40.0, 400.0));
        let e = shake_harder_text(&gliding, (45.0, 90.0), (13_500.0, 25_000.0), Ok(next));
        println!("{e}");
        assert!(
            e.starts_with("Set max-accel in resonance-test to 14000 (now 13500)"),
            "{e}"
        );
    }

    /// After a glide too slow for its shaking: a faster one for the same
    /// strength first, a longer one, then weaker shaking; only trusted runs.
    #[test]
    fn a_slow_glide_is_answered_with_a_faster_one_or_weaker_shaking() {
        let cfg = ResonanceTestConfig {
            accels: Vec::new(),
            max_accel: 10_000.0,
            accel_per_hz: 75.0,
            glide_distance: 40.0,
            glide_accel: 400.0,
            frequency_range: (5.0, 130.0),
            sample_rate: 1600,
        };
        let d = MeasureRequest {
            accel_per_hz: Some(225.0),
            ..MeasureRequest::default()
        };
        let ways = faster_glides(&d, &run(225.0, 2e4, (40.0, 400.0)), &cfg);
        assert_eq!(ways[0].0.glide_accel, Some(1800.0));
        assert!(!ways[0].1);
        assert_eq!(ways[1].0.glide_distance, Some(180.0));
        assert_eq!((ways[2].0.accel_per_hz, ways[2].1), (None, true));
        for (q, _) in &ways {
            let k = q.accel_per_hz.unwrap_or(75.0);
            assert!(glide_of(q, &cfg).sure(k), "{q:?}");
        }
        assert!(
            Glide {
                distance: 40.0,
                accel: 400.0,
                centred: true
            }
            .sure(107.0)
        );
        assert!(
            !Glide {
                distance: 40.0,
                accel: 400.0,
                centred: true
            }
            .sure(108.0)
        );
    }

    /// K-1407: where the head follows the motion by a part, friction is named
    /// beside the sensor's mounting; where it does not follow at all, not.
    #[test]
    fn friction_is_named_where_the_head_follows_by_a_part() {
        use resonance::Refusal::{LowGain, NotFollowing};
        let n = |gain| NotFollowing {
            gain,
            residual_percent: 50.0,
        };
        assert!(friction_too(&n(0.8)));
        assert!(friction_too(&LowGain {
            gain: 0.3,
            min: 0.5
        }));
        assert!(!friction_too(&n(0.0)));
    }

    /// The values a printed command sets.
    #[cfg(feature = "sim")]
    fn parsed(text: &str) -> Option<MeasureRequest> {
        let command = text.split('`').find(|s| s.starts_with("ks resonance"))?;
        let words: Vec<&str> = command.split(' ').skip(3).collect();
        let mut q = MeasureRequest {
            axis: Some(if words[0] == "x" { Axis::X } else { Axis::Y }),
            ..MeasureRequest::default()
        };
        for w in words[1..].chunks(2) {
            let v = w[1].parse::<f64>().ok();
            match w[0] {
                "--from" => q.f_min = v,
                "--to" => q.f_max = v,
                "--max-accel" => q.max_accel = v,
                "--accel-per-hz" => q.accel_per_hz = v,
                "--glide-distance" => q.glide_distance = v,
                "--glide-accel" => q.glide_accel = v,
                "--accel" => q.accel = Some(w[1].into()),
                o => panic!("{o}"),
            }
        }
        Some(q)
    }

    /// The commands the advice prints pass the pre-flight as printed, where
    /// the axis stands; each run leads to another one until nothing is left.
    #[cfg(feature = "sim")]
    #[test]
    fn the_printed_commands_are_accepted() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut cfg = kiseki_config::PrinterConfig::load(
            root.join("configs/sim/corexy-accel-ebb36.kdl"),
            &kiseki_config::LoadOptions::default(),
        )
        .unwrap();
        cfg.resonance_test.max_accel = 50_000.0;
        let so = crate::sim::SimOptions {
            clock: Some(kiseki_time::World::new(1)),
            start: Some([150.0, 150.0, 20.0]),
            ..Default::default()
        };
        let (_sim, links) = crate::sim::SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg, links, crate::MachineOptions::default()).unwrap();
        m.enable().unwrap();
        m.home(&[]).unwrap();
        let d = MeasureRequest {
            axis: Some(Axis::X),
            ..MeasureRequest::default()
        };
        let off = MeasureRequest {
            glide_distance: Some(0.0),
            ..d.clone()
        };
        for (x, first) in [
            (150.0, d.clone()),
            (150.0, off.clone()),
            (
                150.0,
                MeasureRequest {
                    accel_per_hz: Some(300.0),
                    f_min: Some(20.0),
                    accel: Some("toolhead".into()),
                    ..off.clone()
                },
            ),
            (
                150.0,
                MeasureRequest {
                    glide_distance: Some(20.0),
                    ..d.clone()
                },
            ),
            (10.0, off),
        ] {
            m.move_to([Some(x), None, None], 100.0).unwrap();
            let mut q = first;
            let mut steps = 0;
            loop {
                let mut g = m.inner.lock();
                let run = g.resonance_plan(&q).unwrap().0;
                let text = g.shake_harder(&q, &run, (45.0, 90.0));
                println!("{text}\n");
                let Some(next) = parsed(&text) else {
                    let done = [
                        "strongest shaking there is",
                        "beyond what the printer allows",
                    ];
                    assert!(done.iter().any(|d| text.contains(d)), "{text}");
                    break;
                };
                assert_ne!(next, q);
                assert_eq!((next.f_min, next.accel.clone()), (q.f_min, q.accel.clone()));
                q = next;
                steps += 1;
                assert!(steps < 12, "{text}");
            }
            assert!(steps > 0);
        }
        // No room for the glide: that is said, with what makes room, before
        // the stronger run without it.
        m.move_to([Some(8.0), None, None], 100.0).unwrap();
        let mut g = m.inner.lock();
        Arc::make_mut(&mut g.cfg).axes[0].max = 16.0;
        let q = MeasureRequest {
            glide_distance: Some(0.0),
            ..d
        };
        let run = g.resonance_plan(&q).unwrap().0;
        let text = g.shake_harder(&q, &run, (45.0, 90.0));
        println!("{text}");
        assert!(text.starts_with("A glide under the shaking"), "{text}");
        let next = parsed(&text).unwrap();
        assert_eq!(next.glide_distance, Some(0.0));
        g.resonance_plan(&next).unwrap();
    }
}
