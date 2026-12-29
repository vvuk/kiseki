// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The bed mesh by scanning (`docs/eddy-probe.md`, "Bed mesh by
//! scanning"): each grid row is one guarded travel ([`crate::guard`]) at
//! the scan height from its first to its last point, the eddy probe's
//! samples collected on the way ([`RowScan`]).
//!
//! A sample is placed where the toolhead was at the sample's own tick: the
//! tick on the probe's device becomes a tick on each motor's device through
//! the two clock models (the same device: the same tick), and the mirror of
//! that motor's stream gives its position there. Speed, acceleration and
//! the time a sample took to arrive do not matter.
//!
//! A grid value is the least-squares line through the bed heights within a
//! window of the point, evaluated at the point ([`line_at`]).

use crate::MachineError;
use crate::guard::{GUARD_LIFT_MARGIN, GuardLift, GuardedTravel, Planned};
use crate::homing::{MoveSampler, TrigErr};
use crate::machine::Inner;
use crate::probe::{BedProbe, READS_FAR, bed_too_high, bed_too_low};
use kiseki_config::eddy_probe::MapHeight;
use kiseki_config::mesh::BedMeshConfig;
use kiseki_config::probing::GuardNeed;
use kiseki_host::motion::Mirror;
use kiseki_host::relay::HubLink;
use kiseki_host::trigger::{Device, MotorResult, Outcome, TriggeredReport};
use kiseki_proto::{EddyProbeReading, TriggerCondition};
use std::time::{Duration, Instant};

/// Fewest samples a grid point is fitted from (the config asks for
/// [`kiseki_config::mesh::SCAN_WINDOW_SAMPLES`] at full speed).
const MIN_FIT: usize = 8;

/// Two samples farther apart than this many sample periods have a hole
/// between them (a lost batch is five periods; the firmware's poll moves a
/// sample's tick by less than one).
const HOLE_PERIODS: f64 = 2.5;

/// Largest RMS of a window's samples about their line, in
/// `sample-tolerance`s. The rule on the value's standard error assumes
/// independent samples; this one limits the scatter, however many there
/// are. Neither detects a movement slow enough to bend the line.
const MAX_RMS_TOLERANCES: f64 = 5.0;

/// Longest wait after a row for the sample that ends it: several batches.
const TAIL: Duration = Duration::from_millis(200);

/// The eddy probe's samples over one guarded travel.
pub(crate) struct RowScan {
    /// The probe's device.
    device: usize,
    /// Every sample received: its extended tick on `device`, the reading.
    readings: Vec<(u64, EddyProbeReading)>,
    /// Samples the device says it dropped.
    dropped: u64,
    /// The client's count of dropped batches when the stream started, and
    /// how many it dropped since.
    host_before: u64,
    host_dropped: u64,
    /// Also receive what was read up to a stop by the trigger (a tap's
    /// descent); a guard stop needs none of it.
    pub(crate) through_stop: bool,
    /// Receiving the end of the row failed.
    failed: Option<MachineError>,
    /// The samples taken during the travel, oldest first
    /// ([`Inner::place_samples`]).
    pub(crate) samples: Vec<RowSample>,
}

/// One sample of a row.
pub(crate) struct RowSample {
    /// Toolhead position at the middle of the sample's conversion.
    pub(crate) at: [f64; 3],
    pub(crate) reading: EddyProbeReading,
}

impl RowScan {
    pub(crate) fn new(device: usize) -> Self {
        Self {
            device,
            readings: Vec::new(),
            dropped: 0,
            host_before: 0,
            host_dropped: 0,
            through_stop: false,
            failed: None,
            samples: Vec::new(),
        }
    }
}

impl MoveSampler for RowScan {
    /// Take what has arrived (the client keeps only about 1.6 s of it).
    fn poll(&mut self, devs: &mut [Device<HubLink>], now: Instant) {
        let Some(d) = devs.get_mut(self.device) else {
            return;
        };
        for b in d.client.take_eddy_probe() {
            self.dropped += u64::from(b.dropped);
            for s in b.samples.iter().take(usize::from(b.count)) {
                self.readings
                    .push((d.clock.extend_near(s.tick, now), s.reading));
            }
        }
        self.host_dropped = d.client.eddy_probe_batches_dropped() - self.host_before;
    }
}

/// A line fitted to samples, at one point.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LineFit {
    /// The line's value at the point.
    value: f64,
    /// Standard error of `value` from the residuals.
    se: f64,
    /// RMS of the residuals (n - 2 degrees of freedom).
    rms: f64,
}

/// The least-squares line through `pts` (x, z) at `x0`. `None` with fewer
/// than three points or all at one x.
fn line_at(pts: &[(f64, f64)], x0: f64) -> Option<LineFit> {
    if pts.len() < 3 {
        return None;
    }
    let n = pts.len() as f64;
    let um = pts.iter().map(|p| p.0 - x0).sum::<f64>() / n;
    let zm = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut sxx, mut sxz) = (0.0, 0.0);
    for &(x, z) in pts {
        let u = x - x0 - um;
        sxx += u * u;
        sxz += u * (z - zm);
    }
    if sxx <= 1e-12 {
        return None;
    }
    let slope = sxz / sxx;
    let ss: f64 = pts
        .iter()
        .map(|&(x, z)| (z - zm - slope * (x - x0 - um)).powi(2))
        .sum();
    let var = ss / (n - 2.0);
    Some(LineFit {
        value: zm - slope * um,
        se: (var * (1.0 / n + um * um / sxx)).sqrt(),
        rms: var.sqrt(),
    })
}

/// The bed height at `x0` from a row's samples (coil X, bed Z) within `w`
/// of it, and its spread: four standard errors, assuming independent
/// samples. With the RMS of the samples about their line.
fn point_value(
    row: &[(f64, f64)],
    x0: f64,
    w: f64,
    tolerance: f64,
) -> Result<(f64, f64, f64), String> {
    let pts: Vec<(f64, f64)> = row
        .iter()
        .copied()
        .filter(|p| (p.0 - x0).abs() <= w + 1e-9)
        .collect();
    let fit = line_at(&pts, x0)
        .filter(|_| pts.len() >= MIN_FIT)
        .ok_or_else(|| {
            format!(
                "only {} samples within {w:.2} mm (at least {MIN_FIT} are needed): lower `scan-speed`",
                pts.len()
            )
        })?;
    let width = 4.0 * fit.se;
    if width > tolerance {
        return Err(format!(
            "the height is uncertain by {width:.4} mm, more than sample-tolerance {tolerance} mm (noise, a moving bed)"
        ));
    }
    if fit.rms > MAX_RMS_TOLERANCES * tolerance {
        return Err(format!(
            "the samples scatter by {:.4} mm RMS about their line, more than {MAX_RMS_TOLERANCES} x sample-tolerance {tolerance} mm (noise, a moving bed)",
            fit.rms
        ));
    }
    Ok((fit.value, width, fit.rms))
}

/// How far the device ran a stream: a trigger cuts it short.
fn ran_ticks(m: &Mirror, r: &MotorResult) -> u64 {
    if r.final_position == r.planned_end {
        m.total_ticks()
    } else {
        u64::from(r.final_stream_ticks).min(m.total_ticks())
    }
}

fn err(msg: impl Into<String>) -> MachineError {
    MachineError::Probe(msg.into())
}

impl Inner {
    /// Read one grid row: the coil over each of `beds` (bed X/Y in
    /// measuring order, one Y) in a single guarded travel at `scan-speed`.
    /// The bed's height and its uncertainty at each. Errors as
    /// [`Inner::measure_bed`]'s: `Probe` after a best-effort lift back to
    /// the travel height, or `Faulted`.
    pub(crate) fn scan_row(
        &mut self,
        bp: &BedProbe,
        op: &str,
        beds: &[(f64, f64)],
        mc: &BedMeshConfig,
    ) -> Result<Vec<(f64, f64)>, MachineError> {
        // One eddy hold over the travel to the row and the row itself.
        let r = self
            .eddy_hold()
            .and_then(|()| self.scan_row_held(bp, op, beds, mc));
        self.eddy_release();
        r.map_err(|e| {
            if matches!(e, MachineError::Faulted(_)) {
                return e;
            }
            let tail = self.probe_safe_lift(bp.travel_z());
            let why = match e {
                MachineError::Probe(m) => m,
                e => e.to_string(),
            };
            let (a, b) = (
                beds.first().copied().unwrap_or_default(),
                beds.last().copied().unwrap_or_default(),
            );
            err(format!(
                "scanning the row X{:.1}..{:.1} at Y{:.1}: {why}{tail}",
                a.0, b.0, a.1
            ))
        })
    }

    fn scan_row_held(
        &mut self,
        bp: &BedProbe,
        op: &str,
        beds: &[(f64, f64)],
        mc: &BedMeshConfig,
    ) -> Result<Vec<(f64, f64)>, MachineError> {
        let (
            BedProbe::Eddy {
                offset,
                scan_height,
            },
            Some(&first),
            Some(&last),
        ) = (*bp, beds.first(), beds.last())
        else {
            return Err(err("a scan needs the eddy probe and a row of points"));
        };
        let need = GuardNeed::xy_travel(offset, mc.scan_speed, self.guard_speeds().stop_s);
        let g = self
            .travel_guard_height(need, mc.max_range)
            .ok_or_else(|| err("a scan needs the eddy travel guard (`guard-height` is \"off\")"))?;
        let t = self.cfg.probing.clone();
        let nozzle = |b: (f64, f64)| (b.0 - offset.0, b.1 - offset.1);
        self.probe_travel(bp, op, &t, nozzle(first), mc.max_range, None)?;
        self.probe_abort_point(op)?;
        let p = self
            .eddy_probe
            .as_ref()
            .ok_or_else(|| err("the config has no `probe`"))?;
        let mut scan = RowScan::new(p.cfg.device);
        let z = self.toolhead()?[2];
        let end = nozzle(last);
        let r = self.guarded_travel_scanned(
            op,
            GuardedTravel::Travel,
            [end.0, end.1, z],
            mc.scan_speed,
            None,
            offset,
            g,
            GuardLift {
                by: scan_height - g + GUARD_LIFT_MARGIN,
                z_known: true,
            },
            Some(&mut scan),
        );
        // An abort before anything else: a refusal would lift Z.
        if !matches!(r, Err(MachineError::Faulted(_))) {
            self.probe_abort_point(op)?;
        }
        r?;
        let row = self.row_heights(&scan, offset)?;
        let (mut spread, mut rms) = (0.0f64, 0.0f64);
        let values = beds
            .iter()
            .map(|b| {
                let (z, width, r) =
                    point_value(&row, b.0, mc.scan_half_window(), t.sample_tolerance)
                        .map_err(|m| err(format!("at X{:.1}: {m}", b.0)))?;
                (spread, rms) = (spread.max(width), rms.max(r));
                Ok((z, width))
            })
            .collect::<Result<_, MachineError>>()?;
        // What a hardware run records of the noise rule's margins.
        note!(
            "bed scan: row Y{:.1}: worst spread {spread:.4} mm, worst residual RMS {rms:.4} mm",
            first.1
        );
        Ok(values)
    }

    /// The bed under the coil at every sample of a row: coil X, bed Z. One
    /// sample that is not a height refuses the row, as a static reading.
    fn row_heights(
        &self,
        scan: &RowScan,
        offset: (f64, f64),
    ) -> Result<Vec<(f64, f64)>, MachineError> {
        let (cfg, map) = self
            .eddy_probe
            .as_ref()
            .and_then(|p| Some((&p.cfg, p.map.as_ref()?)))
            .ok_or_else(|| err("the probe is not calibrated"))?;
        scan.samples
            .iter()
            .map(|s| {
                let (x, z) = (s.at[0] + offset.0, s.at[2]);
                let bad = |why: &str| {
                    err(format!(
                        "reading at X{x:.1} Y{:.1}: {why}",
                        s.at[1] + offset.1
                    ))
                };
                if matches!(s.reading, EddyProbeReading::Far(_)) {
                    return Err(bad(READS_FAR));
                }
                let Some(data) = s.reading.value() else {
                    return Err(bad(&format!(
                        "the probe reported an error: {:?}",
                        s.reading
                    )));
                };
                match map.height(cfg.freq_of_data(data)) {
                    MapHeight::Height(h) => Ok((x, self.bed_under_coil(z, h))),
                    MapHeight::BelowRange => Err(bad(&bed_too_high(z, map.h_lo))),
                    MapHeight::AboveRange => Err(bad(&bed_too_low(z, map.h_hi))),
                }
            })
            .collect()
    }

    /// Run the travel `plan` with the eddy stream on, `scan` taking the
    /// samples, until one from after its end has come. The stream is idle
    /// again on every return, before the caller acts on a failure (a
    /// faulted device refuses the request).
    pub(crate) fn run_scanned(
        &mut self,
        plan: &Planned,
        sensor: usize,
        cond: TriggerCondition,
        scan: &mut RowScan,
    ) -> Result<(TriggeredReport, Vec<usize>), TrigErr> {
        self.eddy_hold().map_err(TrigErr::Refused)?;
        let dec = self
            .eddy_probe
            .as_ref()
            .map_or(1, |p| p.cfg.stream_decimate());
        let on = self.devs[sensor].client.eddy_probe_stream(0, dec);
        let r = match on {
            Ok(()) => {
                *scan = RowScan {
                    through_stop: scan.through_stop,
                    ..RowScan::new(sensor)
                };
                // What came before the stream started is not this row's.
                let c = &mut self.devs[sensor].client;
                let _ = c.take_eddy_probe();
                scan.host_before = c.eddy_probe_batches_dropped();
                let r = self.run_triggered(
                    plan.motors.clone(),
                    plan.members.clone(),
                    sensor,
                    cond,
                    0.0,
                    Some(&mut *scan),
                );
                if let Ok((rep, _)) = &r
                    && match rep.outcome {
                        Outcome::NotTriggered => !Self::ended_early(rep),
                        Outcome::Triggered => scan.through_stop,
                        _ => false,
                    }
                {
                    scan.failed = self.receive_row_end(plan, rep, scan).err();
                }
                r
            }
            Err(e) => Err(TrigErr::Refused(MachineError::Device {
                device: self.dname(sensor),
                source: e,
            })),
        };
        let idle = self.eddy_stream_idle();
        let off = self.devs[sensor].client.eddy_probe_stream(0, idle);
        self.eddy_release();
        if let Err(e) = off
            && r.is_ok()
            && scan.failed.is_none()
        {
            scan.failed = Some(MachineError::Device {
                device: self.dname(sensor),
                source: e,
            });
        }
        r
    }

    /// Keep receiving until a sample from after the travel's end has come
    /// (the device sends full batches only), at most [`TAIL`]. None
    /// coming is not an error here: [`Inner::place_samples`] finds the row
    /// incomplete.
    fn receive_row_end(
        &mut self,
        plan: &Planned,
        rep: &TriggeredReport,
        scan: &mut RowScan,
    ) -> Result<(), MachineError> {
        let (_, end) = self.travel_ticks(plan, rep, scan.device)?;
        let clk = self.clock();
        let start = clk.now();
        loop {
            let now = clk.now();
            scan.poll(&mut self.devs, now);
            if scan.readings.last().is_some_and(|r| r.0 as f64 > end)
                || clk.elapsed(start) >= TAIL
                || self.abort.load(std::sync::atomic::Ordering::Relaxed)
            {
                // An abort is the caller's to handle (its abort point).
                return Ok(());
            }
            if let Err(l) = self.service(&[]) {
                return Err(self.fault_lost(l));
            }
            let pumped = self.devs[scan.device].client.pump(Duration::ZERO);
            pumped.map_err(|e| MachineError::Device {
                device: self.dname(scan.device),
                source: e,
            })?;
            clk.sleep(Duration::from_millis(2));
        }
    }

    /// Extended tick `t` of device `from` as a tick of device `to`, by the
    /// clock models as they are now.
    fn tick_on(&self, from: usize, t: f64, to: usize) -> f64 {
        if from == to {
            return t;
        }
        self.devs[to]
            .clock
            .tick_at_f64(self.devs[from].clock.instant_at(t))
    }

    fn motion_tick(&self, device: usize) -> f64 {
        f64::from(self.devs[device].info.caps.motion_tick_ticks.max(1))
    }

    /// The mirror of each member's stream, as the device ran it.
    pub(crate) fn mirrors(
        &self,
        plan: &Planned,
        rep: &TriggeredReport,
    ) -> Result<Vec<Mirror>, MachineError> {
        plan.motors
            .iter()
            .zip(&rep.motors)
            .map(|(m, r)| {
                let mut mirror = Mirror::new(r.start_position);
                for s in &m.segments {
                    mirror
                        .push(s)
                        .map_err(|e| err(format!("the travel's stream: {e}")))?;
                }
                Ok(mirror)
            })
            .collect()
    }

    /// The toolhead at extended tick `tick` of `device` during a finished
    /// travel, by its [`Inner::mirrors`].
    pub(crate) fn travel_at(
        &self,
        plan: &Planned,
        rep: &TriggeredReport,
        mirrors: &[Mirror],
        device: usize,
        tick: u64,
    ) -> Result<[f64; 3], MachineError> {
        let mut at: Vec<f64> = self.motors.iter().map(crate::machine::Motor::mm).collect();
        for ((m, r), &i) in mirrors.iter().zip(&rep.motors).zip(&plan.members) {
            let t = self.tick_on(device, tick as f64, r.device);
            // Motion sample k is at start + k motion ticks: the
            // position at t is the one after every sample up to t.
            let k = (t - r.start_tick_ext as f64) / self.motion_tick(r.device);
            let n = if k < 0.0 {
                0
            } else {
                (k as u64 + 1).min(ran_ticks(m, r))
            };
            at[i] = self.motors[i].mm_at(m.position_at(n).unwrap_or(r.start_position));
        }
        self.toolhead_of(&at)
    }

    /// First start and last end of the travel's streams as far as they
    /// ran, in ticks of `device`.
    pub(crate) fn travel_ticks(
        &self,
        plan: &Planned,
        rep: &TriggeredReport,
        device: usize,
    ) -> Result<(f64, f64), MachineError> {
        let (mut start, mut end) = (f64::INFINITY, f64::NEG_INFINITY);
        for (m, r) in self.mirrors(plan, rep)?.iter().zip(&rep.motors) {
            let s = r.start_tick_ext as f64;
            let e = s + ran_ticks(m, r) as f64 * self.motion_tick(r.device);
            start = start.min(self.tick_on(r.device, s, device));
            end = end.max(self.tick_on(r.device, e, device));
        }
        Ok((start, end))
    }

    /// Give every sample taken during the finished travel the toolhead
    /// position at its tick. Refused when a sample is missing anywhere in
    /// the travel, or a motor device ran late.
    pub(crate) fn place_samples(
        &mut self,
        plan: &Planned,
        rep: &TriggeredReport,
        scan: &mut RowScan,
    ) -> Result<(), MachineError> {
        if let Some(e) = scan.failed.take() {
            return Err(e);
        }
        self.note_step_lags("bed scan", rep);
        let Some(p) = &self.eddy_probe else {
            return Err(err("the config has no `probe`"));
        };
        let t_c = p.cfg.conversion_s();
        let period = 1.0 / p.cfg.stream_rate();
        // The mirror at a tick is not where a late motor was; a lag below
        // one conversion is within what each sample averages over anyway.
        if let Some((d, lag)) = rep.step_lags.iter().find(|(_, l)| l.as_secs_f64() > t_c) {
            return Err(err(format!(
                "device `{}` ran {:.1} ms late during the row, so where its samples were taken is not known",
                self.dname(*d),
                lag.as_secs_f64() * 1e3
            )));
        }
        // The device drops what exceeds its send rate: a chip clock faster
        // than the nominal one the stream's decimation assumes.
        if scan.dropped > 0 {
            return Err(err(format!(
                "the probe samples faster than the device can send ({} samples dropped during the row): lower `sample-rate` or use METHOD=static",
                scan.dropped
            )));
        }
        if scan.host_dropped > 0 {
            return Err(err(format!(
                "samples were lost during the row ({} batches dropped by the host): scan again",
                scan.host_dropped
            )));
        }
        let (start, end) = self.travel_ticks(plan, rep, scan.device)?;
        let r = &scan.readings;
        let from = r.partition_point(|s| (s.0 as f64) < start);
        let to = r.partition_point(|s| s.0 as f64 <= end);
        if from == 0 || to == r.len() {
            return Err(err(format!(
                "the probe's samples do not cover the whole row ({} received): scan again",
                r.len()
            )));
        }
        let mirrors = self.mirrors(plan, rep)?;
        let place = |tick| self.travel_at(plan, rep, &mirrors, scan.device, tick);
        // From the last sample before the row to the first one after it.
        let hole = period * HOLE_PERIODS * self.devs[scan.device].clock.rate;
        for w in r[from - 1..=to].windows(2) {
            if w[1].0.saturating_sub(w[0].0) as f64 > hole {
                let (a, b) = (place(w[0].0)?, place(w[1].0)?);
                return Err(err(format!(
                    "no samples with the nozzle between X{:.1} and X{:.1}: scan again",
                    a[0], b[0]
                )));
            }
        }
        let samples = r[from..to]
            .iter()
            .map(|&(t, reading)| {
                Ok(RowSample {
                    at: place(t)?,
                    reading,
                })
            })
            .collect::<Result<_, MachineError>>()?;
        scan.samples = samples;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_has_no_slope_bias_at_a_row_end() {
        // A slope seen from one side only: a mean would be off by
        // slope x 2.5 mm.
        let row: Vec<(f64, f64)> = (0..50)
            .map(|i| (100.0 + 0.1 * f64::from(i), 0.3 + 0.004 * 0.1 * f64::from(i)))
            .collect();
        let (z, width, _) = point_value(&row, 100.0, 5.0, 0.01).unwrap();
        assert!((z - 0.3).abs() < 1e-12 && width < 1e-9, "{z} {width}");
    }

    #[test]
    fn too_few_samples_and_noise_are_refused() {
        let row = |n: i32, noise: f64| -> Vec<(f64, f64)> {
            (0..n)
                .map(|i| {
                    let s = if i % 2 == 0 { 1.0 } else { -1.0 };
                    (f64::from(i - n / 2) * 0.1, noise * s)
                })
                .collect()
        };
        let e = point_value(&row(7, 0.0), 0.0, 5.0, 0.01).unwrap_err();
        assert!(e.contains("only 7 samples"), "{e}");
        assert!(point_value(&row(8, 0.0), 0.0, 5.0, 0.01).is_ok());
        // 50 samples at +-0.01: standard error 0.01 / sqrt(50), four of
        // them 0.0057.
        let (_, width, _) = point_value(&row(50, 0.01), 0.0, 5.0, 0.01).unwrap();
        assert!((width - 0.0057).abs() < 2e-4, "{width}");
        let e = point_value(&row(50, 0.03), 0.0, 5.0, 0.01).unwrap_err();
        assert!(
            e.contains("uncertain") && e.contains("sample-tolerance"),
            "{e}"
        );
        // Many samples average any scatter away: bounded on its own.
        let dense: Vec<(f64, f64)> = (0..4000)
            .map(|i| {
                let s = if i % 2 == 0 { 1.0 } else { -1.0 };
                (f64::from(i - 2000) * 0.002, 0.06 * s)
            })
            .collect();
        let e = point_value(&dense, 0.0, 5.0, 0.01).unwrap_err();
        assert!(e.contains("scatter"), "{e}");
    }

    #[test]
    fn samples_at_one_place_have_no_line() {
        assert_eq!(line_at(&[(1.0, 0.0); 20], 1.0), None);
        assert_eq!(line_at(&[(0.0, 0.0), (1.0, 1.0)], 0.0), None);
    }
}

/// A lift off the bed on the simulator, its readings placed as a row's are
/// and fitted for the contact.
#[cfg(all(test, feature = "sim"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod lift_tests {
    use super::*;
    use crate::Machine;
    use crate::machine::lock;
    use crate::sim::{SimOptions, SimPrinter, with_model_calibration};
    use kiseki_config::{LoadOptions, PrinterConfig};
    use kiseki_host::lift_fit::{LiftContact, LiftFitError, LiftLimits, fit_lift};
    use kiseki_sim::{SimEddyProbeSpec, SimNozzleContact};

    const BED_Z: f64 = 0.37;

    /// A printer over a bed at [`BED_Z`]. The coil sits 20 mm beside the
    /// nozzle over a bed that falls away towards it.
    fn printer(contact: SimNozzleContact) -> (SimPrinter, Machine) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut cfg = with_model_calibration(
            PrinterConfig::load(
                root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"),
                &LoadOptions::default(),
            )
            .unwrap(),
        );
        cfg.eddy_probe.as_mut().unwrap().offset = (20.0, 0.0);
        let so = SimOptions {
            clock: Some(kiseki_time::World::new(5)),
            start: Some([100.0, 100.0, 2.0]),
            bed_z: BED_Z,
            // Level under the nozzle, 0.1 mm lower under the coil.
            bed_tilt: [-0.5, 0.005, 0.0],
            eddy_probe_spec: Some(SimEddyProbeSpec {
                contact: Some(contact),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
        let m = Machine::start(cfg, links, Default::default()).unwrap();
        m.enable().unwrap();
        (sim, m)
    }

    /// Lower the nozzle to `press` mm below the bed (negative: above it),
    /// lift it by 1 mm at 1 mm/s with the eddy stream on, and fit.
    /// The fit, the toolhead Z at which the nozzle met the bed, and the
    /// lowest nozzle gap recorded.
    fn lift(
        contact: SimNozzleContact,
        press: f64,
    ) -> (Result<LiftContact, LiftFitError>, f64, f64) {
        let (sim, m) = printer(contact);
        let down = sim.nozzle_gap().unwrap() + press;
        m.force_move([None, None, Some(-down)], None).unwrap();

        let mut g = lock(&m.inner);
        let from = g.toolhead().unwrap();
        // The bed in the machine's own Z, which nothing has homed.
        let bed = from[2] - sim.nozzle_gap().unwrap();
        let plan = g
            .plan_guarded([from[0], from[1], from[2] + 1.0], 1.0, None)
            .unwrap()
            .unwrap();
        let sensor = g.eddy_probe.as_ref().unwrap().cfg.device;
        // Never true: the lift runs to its end.
        let cond = TriggerCondition::EddyProbe {
            eddy_probe: 0,
            above: true,
            threshold: 0x0FFF_FFFF,
            count: 1,
        };
        let mut scan = RowScan::new(sensor);
        let Ok((rep, _)) = g.run_scanned(&plan, sensor, cond, &mut scan) else {
            panic!("the lift failed");
        };
        assert!(matches!(rep.outcome, Outcome::NotTriggered));
        g.place_samples(&plan, &rep, &mut scan).unwrap();
        let cfg = &g.eddy_probe.as_ref().unwrap().cfg;
        let points: Vec<(f64, f64)> = scan
            .samples
            .iter()
            .map(|s| (s.at[2], cfg.freq_of_data(s.reading.value().unwrap())))
            .collect();
        (
            fit_lift(&points, &LiftLimits::default()),
            bed,
            sim.min_nozzle_gap(),
        )
    }

    #[test]
    fn a_lift_off_the_bed_gives_the_contact() {
        let soft = |share, knee_mm| SimNozzleContact { share, knee_mm };
        // Lowest and highest error allowed, um: a soft contact reads low.
        for (contact, lo, hi) in [
            (SimNozzleContact::default(), -4.0, 2.0),
            (soft(0.2, 0.05), -32.0, -18.0),
            (soft(0.5, 0.1), -55.0, -35.0),
        ] {
            let (fit, bed, lowest) = lift(contact, 0.15);
            let fit = fit.unwrap();
            let err = (fit.z - bed) * 1e3;
            println!("{contact:?}: {err:.2} um, {fit:?}");
            assert!((lo..=hi).contains(&err), "{contact:?}: {err} um, {fit:?}");
            // The crash check sees the commanded press.
            assert!((lowest + 0.15).abs() < 0.005, "{lowest}");
        }
    }

    /// The contact trigger stops Z at the bed: a descent at 3 mm/s from 2 mm
    /// above it, planned to end `beyond` mm below it. The outcome, and how
    /// deep the nozzle got (negative: it stayed above).
    fn descend(contact: SimNozzleContact, beyond: f64) -> (Outcome, f64) {
        let (sim, m) = printer(contact);
        let gap = sim.nozzle_gap().unwrap();
        m.force_move([None, None, Some(2.0 - gap)], None).unwrap();
        let mut g = lock(&m.inner);
        let from = g.toolhead().unwrap();
        let (sensor, look_from, drop, rate) = {
            let p = g.eddy_probe.as_ref().unwrap();
            let f = p.map.as_ref().unwrap().freq_at(1.0).unwrap();
            let hz = p.cfg.freq_of_data(1 << 27) / f64::from(1u32 << 27);
            (
                p.cfg.device,
                p.cfg.data_of_freq(f),
                (800.0 / hz).round() as u32,
                1.0 / p.cfg.conversion_s(),
            )
        };
        let plan = g
            .plan_guarded([from[0], from[1], from[2] - 2.0 - beyond], 3.0, None)
            .unwrap()
            .unwrap();
        let cond = kiseki_host::contact::contact_trigger(0, rate, look_from, drop).unwrap();
        let mut scan = RowScan::new(sensor);
        let Ok((rep, _)) = g.run_scanned(&plan, sensor, cond, &mut scan) else {
            panic!("the descent failed");
        };
        (rep.outcome, -sim.min_nozzle_gap())
    }

    #[test]
    fn the_contact_trigger_stops_a_descent_at_the_bed() {
        let soft = |share, knee_mm| SimNozzleContact { share, knee_mm };
        for contact in [SimNozzleContact::default(), soft(0.2, 0.05)] {
            let (outcome, pressed) = descend(contact, 0.4);
            println!("{contact:?}: {outcome:?}, pressed {pressed:.3} mm");
            assert!(matches!(outcome, Outcome::Triggered), "{outcome:?}");
            assert!((0.0..0.25).contains(&pressed), "{contact:?}: {pressed}");
        }
        // It ends above the bed. Coming to rest looks like a contact too, so
        // the trigger may fire then, but not before: the nozzle gets there.
        let (outcome, pressed) = descend(SimNozzleContact::default(), -0.1);
        assert!(
            matches!(outcome, Outcome::NotTriggered | Outcome::Triggered),
            "{outcome:?}"
        );
        assert!((-0.115..-0.09).contains(&pressed), "{pressed}");
    }

    #[test]
    fn a_lift_from_above_the_bed_gives_none() {
        let (fit, _, lowest) = lift(SimNozzleContact::default(), -0.1);
        assert!(fit.is_err(), "{fit:?}");
        assert!(lowest > 0.05, "{lowest}");
    }
}
