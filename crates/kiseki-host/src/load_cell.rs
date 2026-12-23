// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Load-cell maths on the host (`docs/load-cell.md`): device timing from
//! the chip's rate, the tare, and the contact point fitted from the force
//! samples of an approach.
//!
//! The device's trigger only stops the approach; it fires some way past
//! the contact (the threshold's compression plus the filter's and the
//! consecutive count's samples: about 0.1 mm at 3 mm/s). The contact
//! position comes from the streamed samples instead: force against travel
//! is flat in free air and rises once the nozzle touches, so a continuous
//! two-piece line (a hinge) fitted by least squares puts the contact at its
//! knee, between samples. How well that matches the true contact depends
//! on the sample delay ([`config`]), which is measured, not known.

use kiseki_proto::{
    LOAD_CELL_STUCK_SAMPLES, LoadCellConfig, LoadCellFailure, LoadCellGain, LoadCellReading,
    LoadCellSample, Tick, tick_diff,
};

/// The sample delay assumed until it is measured, s: half a conversion
/// period at `rate_sps`. An assumption, not a chip fact: the HX711
/// datasheet (2009-06) gives no filter delay, and its settling time of
/// four periods (p. 3) suggests a digital filter longer than one period.
/// The true value comes from probing at two speeds
/// ([`delay_error_from_two_speeds`]).
pub fn assumed_sample_delay_s(rate_sps: f64) -> f64 {
    0.5 / rate_sps.max(1.0)
}

/// The device timing for an HX711 converting at `rate_sps` on a device
/// ticking at `tick_rate_hz`:
///
/// - `sample_offset_ticks`: `sample_delay_s`, the time from the force a
///   reading stands for to the reader taking it (the chip's filter delay
///   plus the reader's own); a sample's tick is the read tick minus this.
///   [`assumed_sample_delay_s`] until measured;
/// - `ready_timeout_us`: three conversion periods without data-ready;
/// - `stale_ticks`: the sample delay plus four periods plus 10 ms (the
///   reader's own delay). The device measures a sample's age from its
///   back-dated tick, so the delay is added back: the silence tolerated is
///   four periods plus 10 ms whatever the delay.
pub fn config(
    load_cell: u8,
    gain: LoadCellGain,
    rate_sps: f64,
    tick_rate_hz: f64,
    sample_delay_s: f64,
) -> LoadCellConfig {
    let period = 1.0 / rate_sps.max(1.0);
    // NaN converts to 0, the rest is clamped into range.
    let ticks = |s: f64| {
        (s * tick_rate_hz)
            .round()
            .clamp(0.0, f64::from(i32::MAX as u32)) as u32
    };
    LoadCellConfig {
        load_cell,
        gain,
        sample_offset_ticks: ticks(sample_delay_s),
        ready_timeout_us: (3.0 * period * 1e6)
            .round()
            .clamp(1000.0, f64::from(i32::MAX as u32)) as u32,
        stale_ticks: ticks(sample_delay_s.max(0.0) + 4.0 * period + 0.01),
    }
}

/// The longest time, s, from an event at the nozzle to the device's stop
/// for a load-cell trigger with `count` on load cell `c` converting at
/// `rate_sps` (device ticking at `tick_rate_hz`); the travel past the
/// event is this times the probe speed. The largest of:
///
/// - the trigger: the conversion in progress (one period), the sample
///   delay, the median (one period) and `count - 1` more periods;
/// - a frozen value: [`LOAD_CELL_STUCK_SAMPLES`] periods;
/// - a silent reader: `stale_ticks` less the sample delay (the age counts
///   from the back-dated tick);
/// - no data-ready: one period plus `ready_timeout_us`.
///
/// The motion tick and the stop's own deceleration come on top, and the
/// host relay when the motors are on another device (the config's speed
/// check, `kiseki_config::load_cell::check_delay_s`, adds it).
pub fn stop_delay_s(c: &LoadCellConfig, rate_sps: f64, tick_rate_hz: f64, count: u8) -> f64 {
    let period = 1.0 / rate_sps.max(1.0);
    let tick = 1.0 / tick_rate_hz.max(1.0);
    let trigger =
        (1.0 + f64::from(count.max(1))) * period + f64::from(c.sample_offset_ticks) * tick;
    let stuck = f64::from(LOAD_CELL_STUCK_SAMPLES) * period;
    let stale = f64::from(c.stale_ticks.saturating_sub(c.sample_offset_ticks)) * tick;
    let ready = period + f64::from(c.ready_timeout_us) * 1e-6;
    trigger.max(stuck).max(stale).max(ready)
}

/// How much longer the true sample delay is than the one configured, s,
/// from the contacts `c1` and `c2` fitted at probe speeds `v1` and `v2`
/// (same unit of travel per second): a delay error `e` moves a fitted
/// contact by `v e` deeper, so `e = (c1 - c2) / (v1 - v2)`. `None` if the
/// speeds are equal or a value is not finite.
pub fn delay_error_from_two_speeds(c1: f64, v1: f64, c2: f64, v2: f64) -> Option<f64> {
    let e = (c1 - c2) / (v1 - v2);
    (e.is_finite() && v1 != v2).then_some(e)
}

/// Why a tare failed.
#[derive(Debug, Clone, PartialEq)]
pub enum TareError {
    /// Fewer usable samples than asked for.
    TooFew {
        /// Samples there were.
        got: usize,
        /// Samples asked for.
        want: usize,
    },
    /// A sample in the window failed.
    Failed,
    /// The samples spread by more than allowed: the toolhead was not at
    /// rest or the cell is noisy.
    Unsteady {
        /// Largest minus smallest, counts.
        spread: i64,
        /// Allowed, counts.
        max: i64,
    },
}

/// The tare: the mean of the last `n` samples (taken at rest), refused if
/// any failed or they spread by more than `max_spread` counts.
pub fn tare(samples: &[LoadCellSample], n: usize, max_spread: i64) -> Result<i32, TareError> {
    let n = n.max(1);
    if samples.len() < n {
        return Err(TareError::TooFew {
            got: samples.len(),
            want: n,
        });
    }
    let mut v = Vec::with_capacity(n);
    for s in &samples[samples.len() - n..] {
        match s.reading {
            LoadCellReading::Raw(r) => v.push(i64::from(r)),
            LoadCellReading::Failed(_) => return Err(TareError::Failed),
        }
    }
    let (lo, hi) = (
        v.iter().min().copied().unwrap_or(0),
        v.iter().max().copied().unwrap_or(0),
    );
    if hi - lo > max_spread {
        return Err(TareError::Unsteady {
            spread: hi - lo,
            max: max_spread,
        });
    }
    let sum: i64 = v.iter().sum();
    Ok((sum as f64 / v.len() as f64).round() as i32)
}

/// A fitted contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    /// Travel at the contact (the knee), in the points' unit.
    pub position: f64,
    /// Force rise per unit of travel once pressed, counts.
    pub stiffness: f64,
    /// Rise of the pressed line from the knee to the deepest point, counts.
    pub rise: f64,
    /// Residual RMS, counts.
    pub rms: f64,
    /// Points before the knee and its rounding.
    pub free: usize,
    /// Points after that, the ones on the rounding included.
    pub pressed: usize,
}

/// Why no contact could be fitted.
#[derive(Debug, Clone, PartialEq)]
pub enum FitError {
    /// A position or force is not finite.
    BadInput,
    /// No knee gives a finite fit (the positions do not span any travel,
    /// or the forces overflow).
    Degenerate,
    /// Too few points in free air before the knee and its rounding.
    TooFewFree(usize),
    /// Too few points pressed after that.
    TooFewPressed(usize),
    /// The pressed points span too little travel past the knee.
    ShortPress {
        /// Knee to the deepest point, in median sample steps.
        steps: f64,
        /// Needed, median sample steps.
        min: f64,
    },
    /// The force did not rise enough after the knee.
    NoRise {
        /// Fitted rise, counts.
        rise: f64,
        /// Needed, counts.
        min: f64,
    },
    /// The points scatter too much about the fit.
    Noisy {
        /// Residual RMS, counts.
        rms: f64,
        /// Allowed, counts.
        max: f64,
    },
    /// The free-air baseline changes too much over the approach (drift,
    /// a cable dragging, the nozzle touching early).
    Baseline {
        /// Change over the free part, counts.
        change: f64,
        /// Allowed, counts.
        max: f64,
    },
}

/// Least-squares limits of [`fit_contact`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitLimits {
    /// Free-air points needed before the knee and its rounding.
    pub min_free: usize,
    /// Pressed points needed after that.
    pub min_pressed: usize,
    /// Travel needed from the knee to the deepest point, in median sample
    /// steps (the points must press over real travel, not sit at one
    /// depth).
    pub min_pressed_steps: f64,
    /// Force rise needed after the knee, counts (half the trigger
    /// threshold is a good choice).
    pub min_rise: f64,
    /// Largest residual RMS as a fraction of the rise.
    pub max_rms_of_rise: f64,
    /// Largest baseline change over the free part as a fraction of the
    /// rise.
    pub max_baseline_of_rise: f64,
}

impl FitLimits {
    /// Defaults for a trigger `threshold` in counts: 4 free points, 3
    /// pressed over at least 1.5 sample steps past the knee, a rise of
    /// half the threshold, RMS at most 10 % and a baseline change at most
    /// 25 % of the rise.
    pub fn for_threshold(threshold: f64) -> Self {
        Self {
            min_free: 4,
            min_pressed: 3,
            min_pressed_steps: 1.5,
            min_rise: threshold / 2.0,
            max_rms_of_rise: 0.1,
            max_baseline_of_rise: 0.25,
        }
    }
}

/// Longest rounding of the knee [`fit_contact`] looks for, in sample steps:
/// the chip's output settles in four conversions (HX711 datasheet p. 3:
/// 50 ms at 80 SPS, 400 ms at 10 SPS), so its filter is no longer.
pub const MAX_ROUNDING_STEPS: usize = 4;

/// The pressed line's travel `x` past a knee rounded over the length `w`
/// centred on it: `max(0, x)` averaged over `w` (a parabola between the two
/// lines), as a filter that averages the readings over that travel shows it.
fn ramp(x: f64, w: f64) -> f64 {
    if x.abs() < w / 2.0 {
        (x + w / 2.0).powi(2) / (2.0 * w)
    } else {
        x.max(0.0)
    }
}

/// Least squares of `f = a + b p + k ramp(p - c, w)` for a fixed knee `c`
/// and rounding `w`: (a, b, k, sum of squared residuals).
fn hinge(points: &[(f64, f64)], c: f64, w: f64) -> Option<(f64, f64, f64, f64)> {
    // Normal equations of the three regressors, centred on `c` for
    // conditioning.
    let mut m = [[0.0f64; 3]; 3];
    let mut r = [0.0f64; 3];
    for &(p, f) in points {
        let x = [1.0, p - c, ramp(p - c, w)];
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += x[i] * x[j];
            }
            r[i] += x[i] * f;
        }
    }
    let s = solve3(m, r)?;
    let sse = points
        .iter()
        .map(|&(p, f)| {
            let e = f - (s[0] + s[1] * (p - c) + s[2] * ramp(p - c, w));
            e * e
        })
        .sum();
    // Back to `a + b p`: a' = a - b c.
    Some((s[0] - s[1] * c, s[1], s[2], sse))
}

/// Gaussian elimination with partial pivoting; `None` if singular.
fn solve3(mut m: [[f64; 3]; 3], mut r: [f64; 3]) -> Option<[f64; 3]> {
    // Singular relative to the matrix's own scale.
    let scale = m.iter().flatten().fold(0.0f64, |a, v| a.max(v.abs()));
    if !scale.is_finite() || scale == 0.0 {
        return None;
    }
    for col in 0..3 {
        let piv = (col..3).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[piv][col].abs() <= 1e-12 * scale {
            return None;
        }
        m.swap(col, piv);
        r.swap(col, piv);
        for row in col + 1..3 {
            let f = m[row][col] / m[col][col];
            for k in col..3 {
                m[row][k] -= f * m[col][k];
            }
            r[row] -= f * r[col];
        }
    }
    let mut x = [0.0; 3];
    for i in (0..3).rev() {
        let s: f64 = (i + 1..3).map(|k| m[i][k] * x[k]).sum();
        x[i] = (r[i] - s) / m[i][i];
    }
    Some(x)
}

/// The samples of an approach the contact fit may use: the good readings
/// read before the device began its stop at `stop_tick`, as (sample tick,
/// raw value), oldest first. A sample is read at its tick plus
/// `sample_offset_ticks`; its conversion averages the force over the time
/// before that, so a sample read after the stop began mixes travel at speed
/// with the stop and the rest after it, and its force does not belong to
/// the position at its tick. Failed readings are left out too.
pub fn read_before_stop(
    samples: &[LoadCellSample],
    sample_offset_ticks: u32,
    stop_tick: Tick,
) -> Vec<(Tick, i32)> {
    samples
        .iter()
        .filter_map(|s| match s.reading {
            LoadCellReading::Raw(v)
                if tick_diff(stop_tick, s.tick.wrapping_add(sample_offset_ticks)) > 0 =>
            {
                Some((s.tick, v))
            }
            _ => None,
        })
        .collect()
}

/// The points taken while the axis advanced: in time order, each kept
/// point lies further along than the previous kept one by more than a
/// quarter of the median advance between points. Samples at rest (before
/// the approach, after the stop) all sit at one position and would let one
/// depth pass for several pressed points; samples going back (a retract)
/// are not part of the approach: the run starts at the shallowest point
/// before the deepest one, so a retract or an earlier move at the start of
/// the window is skipped, not taken as the approach. Also returns the
/// median advance.
fn advancing(points: &[(f64, f64)]) -> (Vec<(f64, f64)>, f64) {
    let deepest = points
        .iter()
        .enumerate()
        .fold(None::<(usize, f64)>, |b, (i, p)| match b {
            Some((_, t)) if p.0 <= t => b,
            _ => Some((i, p.0)),
        })
        .map_or(0, |(i, _)| i);
    let start = points
        .get(..=deepest)
        .unwrap_or_default()
        .iter()
        .enumerate()
        .fold(None::<(usize, f64)>, |b, (i, p)| match b {
            Some((_, t)) if p.0 > t => b,
            _ => Some((i, p.0)),
        })
        .map_or(0, |(i, _)| i);
    let points = points.get(start..).unwrap_or_default();
    let mut steps: Vec<f64> = points
        .windows(2)
        .map(|w| w[1].0 - w[0].0)
        .filter(|d| *d > 0.0)
        .collect();
    steps.sort_by(f64::total_cmp);
    let median = steps.get(steps.len() / 2).copied().unwrap_or(0.0);
    let mut kept: Vec<(f64, f64)> = Vec::with_capacity(points.len());
    for &p in points {
        match kept.last() {
            Some(last) if p.0 <= last.0 + median / 4.0 => {}
            _ => kept.push(p),
        }
    }
    (kept, median)
}

/// The knee that fits `pts` (travel strictly increasing) best at the
/// rounding `w`, with its sum of squared residuals: coarse over the inner
/// points, then golden-section refinement between the best one's
/// neighbours. `None` when no knee can be fitted.
fn best_knee(pts: &[(f64, f64)], w: f64) -> Option<(f64, f64)> {
    let sse = |c: f64| hinge(pts, c, w).map_or(f64::INFINITY, |h| h.3);
    let (mut lo, mut hi, best) = pts
        .windows(3)
        .map(|p| (p[0].0, p[2].0, sse(p[1].0)))
        .min_by(|a, b| a.2.total_cmp(&b.2))?;
    if !best.is_finite() {
        return None;
    }
    let g = (5f64.sqrt() - 1.0) / 2.0;
    let (mut x1, mut x2) = (hi - g * (hi - lo), lo + g * (hi - lo));
    let (mut f1, mut f2) = (sse(x1), sse(x2));
    for _ in 0..60 {
        if f1 < f2 {
            hi = x2;
            x2 = x1;
            f2 = f1;
            x1 = hi - g * (hi - lo);
            f1 = sse(x1);
        } else {
            lo = x1;
            x1 = x2;
            f1 = f2;
            x2 = lo + g * (hi - lo);
            f2 = sse(x2);
        }
    }
    let c = (lo + hi) / 2.0;
    Some((c, sse(c)))
}

/// The contact point from an approach's `points` in time order (travel
/// towards the bed at the sample's tick, force in the pressing direction
/// relative to the tare, counts), by the hinge fit: a free-air line and a
/// pressed line meeting at the knee, which the chip's filter rounds over up
/// to [`MAX_ROUNDING_STEPS`] (fitted too: a sharp knee fitted to a rounded
/// one lies too shallow, by more at a higher speed). Only the points taken
/// while the axis advanced count (samples at rest after the stop are
/// dropped). Refused rather than returning a doubtful number: input that is
/// not finite, too few points on either side, pressed points over too little
/// travel, too little rise, too much scatter or a moving baseline. Never
/// panics.
pub fn fit_contact(points: &[(f64, f64)], lim: &FitLimits) -> Result<Contact, FitError> {
    if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return Err(FitError::BadInput);
    }
    let (kept, step) = advancing(points);
    if kept.len() < 3 {
        return Err(FitError::TooFewFree(kept.len()));
    }
    // Normalised travel (0 to 1 over the approach) for conditioning
    // whatever the unit; only `position` and `stiffness` are scaled back.
    let p0 = kept.first().map_or(0.0, |p| p.0);
    let span = kept.last().map_or(0.0, |p| p.0) - p0;
    if !span.is_finite() || span <= 0.0 {
        return Err(FitError::Degenerate);
    }
    let pts: Vec<(f64, f64)> = kept.iter().map(|&(p, f)| ((p - p0) / span, f)).collect();
    // Strictly increasing by construction.
    let ps: Vec<f64> = pts.iter().map(|p| p.0).collect();
    // The best knee for each rounding, in half sample steps.
    let mut best = None::<(f64, f64, f64)>;
    for j in 0..=2 * MAX_ROUNDING_STEPS {
        let w = j as f64 / 2.0 * step / span;
        if let Some((c, sse)) = best_knee(&pts, w)
            && best.is_none_or(|b| sse < b.2)
        {
            best = Some((c, w, sse));
        }
    }
    let Some((c, w, _)) = best else {
        return Err(FitError::Degenerate);
    };
    let Some((_, b, k, sse_c)) = hinge(&pts, c, w) else {
        return Err(FitError::Degenerate);
    };
    // The points on the rounding carry force: pressed, not free.
    let touch = c - w / 2.0;
    let free = ps.iter().filter(|&&p| p < touch).count();
    let pressed = ps.iter().filter(|&&p| p > touch).count();
    if free < lim.min_free {
        return Err(FitError::TooFewFree(free));
    }
    if pressed < lim.min_pressed {
        return Err(FitError::TooFewPressed(pressed));
    }
    let deepest = ps.last().copied().unwrap_or(c);
    let steps = (deepest - c) * span / step;
    if steps.is_nan() || steps < lim.min_pressed_steps {
        return Err(FitError::ShortPress {
            steps,
            min: lim.min_pressed_steps,
        });
    }
    let rise = k * (deepest - c);
    if rise.is_nan() || rise < lim.min_rise {
        return Err(FitError::NoRise {
            rise,
            min: lim.min_rise,
        });
    }
    let rms = (sse_c / pts.len() as f64).sqrt();
    let max_rms = lim.max_rms_of_rise * rise;
    if rms.is_nan() || max_rms.is_nan() || rms > max_rms {
        return Err(FitError::Noisy { rms, max: max_rms });
    }
    let change = (b * c).abs();
    let max_change = lim.max_baseline_of_rise * rise;
    if change.is_nan() || max_change.is_nan() || change > max_change {
        return Err(FitError::Baseline {
            change,
            max: max_change,
        });
    }
    Ok(Contact {
        position: p0 + c * span,
        stiffness: (k + b) / span,
        rise,
        rms,
        free,
        pressed,
    })
}

/// What a stretch of raw readings at rest says about a load cell
/// ([`summarise`]): its rate, noise, drift and failed readings.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadSummary {
    /// Readings, good and failed.
    pub count: usize,
    /// Time from the first reading to the last, s.
    pub span_s: f64,
    /// Mean, shortest and longest time between consecutive good readings,
    /// s (`None` with fewer than two good readings or none apart in time).
    /// Failed readings do not count: the reader reports a missing
    /// data-ready once per ready timeout, so a chip slower than configured
    /// gives failed readings between its good ones. The mean is the
    /// conversion period: 12.5 ms at 80 SPS, 100 ms at 10 SPS.
    pub interval_s: Option<(f64, f64, f64)>,
    /// The good readings' statistics, counts (`None` without any).
    pub raw: Option<RawStats>,
    /// Failed readings per kind, in [`LoadCellFailure::code`] order
    /// (index `code - 1`).
    pub failed: [usize; 5],
}

/// Statistics of good raw readings, counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawStats {
    /// Good readings.
    pub count: usize,
    /// Mean.
    pub mean: f64,
    /// Standard deviation about the mean (population).
    pub std_dev: f64,
    /// Smallest.
    pub min: i32,
    /// Largest.
    pub max: i32,
    /// Slope of a least-squares line through the readings against time,
    /// counts per minute (`None` with fewer than two readings or no time
    /// between them).
    pub drift_per_min: Option<f64>,
}

impl ReadSummary {
    /// Failed readings of every kind.
    pub fn failed_total(&self) -> usize {
        self.failed.iter().sum()
    }
}

/// The failure kinds in [`LoadCellFailure::code`] order.
pub const FAILURES: [LoadCellFailure; 5] = [
    LoadCellFailure::NoDataReady,
    LoadCellFailure::DoutStuckLow,
    LoadCellFailure::SaturatedHigh,
    LoadCellFailure::SaturatedLow,
    LoadCellFailure::Stuck,
];

/// Summarise readings `(time s, reading)` in time order: count; interval,
/// mean, standard deviation, range and drift of the good ones; failed ones
/// by kind.
pub fn summarise(readings: &[(f64, LoadCellReading)]) -> ReadSummary {
    let mut failed = [0usize; 5];
    let mut good: Vec<(f64, f64)> = Vec::with_capacity(readings.len());
    let (mut min, mut max) = (i32::MAX, i32::MIN);
    for &(t, r) in readings {
        match r {
            LoadCellReading::Raw(v) => {
                good.push((t, f64::from(v)));
                min = min.min(v);
                max = max.max(v);
            }
            LoadCellReading::Failed(f) => {
                // In `FAILURES` order; a new kind does not compile here.
                let i = match f {
                    LoadCellFailure::NoDataReady => 0,
                    LoadCellFailure::DoutStuckLow => 1,
                    LoadCellFailure::SaturatedHigh => 2,
                    LoadCellFailure::SaturatedLow => 3,
                    LoadCellFailure::Stuck => 4,
                };
                failed[i] += 1;
            }
        }
    }
    let span_s = match (readings.first(), readings.last()) {
        (Some(a), Some(b)) => b.0 - a.0,
        _ => 0.0,
    };
    let good_span = match (good.first(), good.last()) {
        (Some(a), Some(b)) => b.0 - a.0,
        _ => 0.0,
    };
    let interval_s = (good.len() >= 2 && good_span > 0.0).then(|| {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for w in good.windows(2) {
            let d = w[1].0 - w[0].0;
            lo = lo.min(d);
            hi = hi.max(d);
        }
        (good_span / (good.len() - 1) as f64, lo, hi)
    });
    let raw = (!good.is_empty()).then(|| {
        let n = good.len() as f64;
        let mean = good.iter().map(|g| g.1).sum::<f64>() / n;
        let var = good.iter().map(|g| (g.1 - mean).powi(2)).sum::<f64>() / n;
        let tm = good.iter().map(|g| g.0).sum::<f64>() / n;
        let stt = good.iter().map(|g| (g.0 - tm).powi(2)).sum::<f64>();
        let sty = good.iter().map(|g| (g.0 - tm) * (g.1 - mean)).sum::<f64>();
        let slope = sty / stt;
        RawStats {
            count: good.len(),
            mean,
            std_dev: var.sqrt(),
            min,
            max,
            drift_per_min: (good.len() >= 2 && stt > 0.0 && slope.is_finite())
                .then_some(slope * 60.0),
        }
    });
    ReadSummary {
        count: readings.len(),
        span_s,
        interval_s,
        raw,
        failed,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kiseki_proto::LoadCellFailure;

    /// An approach at `step` mm per sample over a contact at `c` mm, with
    /// stiffness `k` counts/mm, deterministic noise of about `noise`, and
    /// `rest` samples at the stop depth.
    fn approach(c: f64, k: f64, step: f64, n: usize, noise: f64, rest: usize) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        let mut p = 0.0;
        for i in 0..n + rest {
            if i < n {
                p = i as f64 * step;
            }
            let e = noise * (((i * 7919) % 13) as f64 / 6.0 - 1.0);
            out.push((p, k * (p - c).max(0.0) + e));
        }
        out
    }

    #[test]
    fn the_knee_is_found_between_samples() {
        // 37.5 µm per sample (3 mm/s at 80 SPS), contact between samples.
        let pts = approach(1.013, 340_000.0, 0.0375, 32, 300.0, 5);
        let f = fit_contact(&pts, &FitLimits::for_threshold(34_000.0)).unwrap();
        assert!((f.position - 1.013).abs() < 0.002, "{f:?}");
        assert!((f.stiffness - 340_000.0).abs() < 5_000.0, "{f:?}");
    }

    #[test]
    fn a_knee_rounded_by_the_chips_filter_does_not_move_the_contact() {
        // The filter as moving averages over these numbers of conversions,
        // one after the other, each centred: none delays the readings, so
        // the contact is the true one wherever the samples fall.
        let filters: [&[f64]; 6] = [&[], &[1.0], &[2.0], &[4.0], &[2.0, 2.0], &[1.0; 4]];
        fn force(x: f64, filter: &[f64]) -> f64 {
            match filter.split_first() {
                None => x.max(0.0),
                Some((l, rest)) => {
                    let n = 16;
                    (0..n)
                        .map(|i| force(x + l * ((f64::from(i) + 0.5) / f64::from(n) - 0.5), rest))
                        .sum::<f64>()
                        / f64::from(n)
                }
            }
        }
        // Few pressed samples (a stiff cell) and more (a soft one).
        for pressed in [4, 7] {
            for filter in filters {
                for phase in 0..8 {
                    let c = 40.0 + f64::from(phase) / 8.0;
                    let pts: Vec<(f64, f64)> = (0..=40 + pressed)
                        .map(|i| (f64::from(i), 40_000.0 * force(f64::from(i) - c, filter)))
                        .collect();
                    let r = fit_contact(&pts, &FitLimits::for_threshold(34_000.0)).unwrap();
                    assert!(
                        (r.position - c).abs() < 0.1,
                        "{filter:?}, {pressed} pressed: {} for {c}",
                        r.position
                    );
                }
            }
        }
    }

    #[test]
    fn a_retract_at_the_start_of_the_window_is_skipped() {
        // A retract from 1.0 back to 0.1, then the approach from 0: the
        // approach is the run from the shallowest point before the deepest.
        let mut pts: Vec<(f64, f64)> = (0..10).map(|i| (1.0 - 0.1 * i as f64, 0.0)).collect();
        pts.extend(approach(1.013, 340_000.0, 0.0375, 32, 300.0, 5));
        let f = fit_contact(&pts, &FitLimits::for_threshold(34_000.0)).unwrap();
        assert!((f.position - 1.013).abs() < 0.002, "{f:?}");
    }

    #[test]
    fn doubtful_approaches_are_refused() {
        let lim = FitLimits::for_threshold(34_000.0);
        // Contact right at the start: no free air.
        let pts = approach(0.03, 340_000.0, 0.0375, 10, 300.0, 0);
        assert!(matches!(
            fit_contact(&pts, &lim),
            Err(FitError::TooFewFree(_))
        ));
        // Never pressed hard.
        let pts = approach(1.0, 10_000.0, 0.0375, 32, 300.0, 0);
        assert!(matches!(
            fit_contact(&pts, &lim),
            Err(FitError::NoRise { .. })
        ));
        // Scatter as large as the rise.
        let pts = approach(1.0, 340_000.0, 0.0375, 32, 60_000.0, 0);
        assert!(matches!(
            fit_contact(&pts, &lim),
            Err(FitError::Noisy { .. } | FitError::NoRise { .. } | FitError::Baseline { .. })
        ));
        // Contact at the last sample: too few pressed.
        let pts = approach(1.1, 340_000.0, 0.0375, 31, 0.0, 0);
        assert!(matches!(
            fit_contact(&pts, &lim),
            Err(FitError::TooFewPressed(_))
        ));
        // A baseline that climbs over the approach (a cable dragging).
        let pts: Vec<(f64, f64)> = approach(1.0, 340_000.0, 0.0375, 32, 0.0, 0)
            .into_iter()
            .map(|(p, f)| (p, f + 20_000.0 * p))
            .collect();
        assert!(matches!(
            fit_contact(&pts, &lim),
            Err(FitError::Baseline { .. })
        ));
    }

    #[test]
    fn tare_is_a_checked_mean() {
        let s = |r| LoadCellSample {
            tick: 0,
            reading: LoadCellReading::Raw(r),
        };
        let v = [s(5), s(100), s(102), s(98), s(100)];
        assert_eq!(tare(&v, 4, 10), Ok(100));
        assert_eq!(
            tare(&v, 5, 10),
            Err(TareError::Unsteady {
                spread: 97,
                max: 10
            })
        );
        assert_eq!(tare(&v, 6, 10), Err(TareError::TooFew { got: 5, want: 6 }));
        let f = LoadCellSample {
            tick: 0,
            reading: LoadCellReading::Failed(LoadCellFailure::Stuck),
        };
        assert_eq!(tare(&[s(1), f], 2, 10), Err(TareError::Failed));
    }

    #[test]
    fn timing_follows_the_rate() {
        let c = config(
            0,
            LoadCellGain::A128,
            80.0,
            10e6,
            assumed_sample_delay_s(80.0),
        );
        assert_eq!(c.sample_offset_ticks, 62_500);
        assert_eq!(c.ready_timeout_us, 37_500);
        assert_eq!(c.stale_ticks, 662_500);
        // The sample delay is the caller's: a measured one goes through,
        // and the stale bound grows with it, so a long measured delay
        // (here four periods) still tolerates four periods plus 10 ms of
        // silence after the last read.
        let c = config(0, LoadCellGain::A128, 80.0, 10e6, 0.05);
        assert_eq!(c.sample_offset_ticks, 500_000);
        assert_eq!(c.stale_ticks - c.sample_offset_ticks, 600_000);
        // Nonsense does not panic.
        let c = config(0, LoadCellGain::A128, f64::NAN, f64::INFINITY, f64::NAN);
        assert_eq!(c.sample_offset_ticks, 0);
    }

    #[test]
    fn the_stop_delay_bounds_the_probe_speed() {
        // 80 SPS, count 2: the trigger takes 3 periods plus the sample
        // delay (43.75 ms), the stale bound 60 ms; a frozen value
        // (LOAD_CELL_STUCK_SAMPLES = 6 periods, 75 ms) is the longest.
        let c = config(0, LoadCellGain::A128, 80.0, 10e6, 0.00625);
        let d = stop_delay_s(&c, 80.0, 10e6, 2);
        assert!((d - 0.075).abs() < 1e-9, "{d}");
        // 10 SPS: everything is eight times longer; the frozen value
        // (LOAD_CELL_STUCK_SAMPLES periods) or the stale bound decides.
        let c10 = config(0, LoadCellGain::A128, 10.0, 10e6, 0.05);
        let d10 = stop_delay_s(&c10, 10.0, 10e6, 2);
        assert!(d10 > 0.4 && d10 > 6.0 * d, "{d10}");
        // At 3 mm/s that is 0.225 mm at 80 SPS and 1.8 mm at 10.
        assert!((d10 - 0.6).abs() < 1e-9, "{d10}");
        assert!(3.0 * d < 0.25 && 3.0 * d10 > 1.5);
    }

    #[test]
    fn the_delay_error_comes_from_two_speeds() {
        // True delay 1.5 periods (18.75 ms at 80 SPS) longer than assumed:
        // 3 mm/s puts the contact 56.25 µm deep, 6 mm/s 112.5 µm.
        let e = 0.01875;
        let c1 = 1.0 + 3.0 * e;
        let c2 = 1.0 + 6.0 * e;
        let got = delay_error_from_two_speeds(c1, 3.0, c2, 6.0).unwrap();
        assert!((got - e).abs() < 1e-12, "{got}");
        assert_eq!(delay_error_from_two_speeds(c1, 3.0, c2, 3.0), None);
        assert_eq!(delay_error_from_two_speeds(f64::NAN, 3.0, c2, 6.0), None);
    }

    #[test]
    fn only_samples_read_before_the_stop_are_fitted() {
        let s = |tick: Tick, r| LoadCellSample { tick, reading: r };
        let v = [
            s(u32::MAX - 10, LoadCellReading::Raw(1)),
            s(
                u32::MAX - 5,
                LoadCellReading::Failed(LoadCellFailure::Stuck),
            ),
            s(0, LoadCellReading::Raw(2)),
            // Read at 10, the stop at 10: left out.
            s(5, LoadCellReading::Raw(3)),
            s(9, LoadCellReading::Raw(4)),
        ];
        assert_eq!(
            read_before_stop(&v, 5, 10),
            vec![(u32::MAX - 10, 1), (0, 2)]
        );
    }

    #[test]
    fn input_that_is_not_finite_is_refused() {
        let lim = FitLimits::for_threshold(34_000.0);
        let base = approach(1.013, 340_000.0, 0.0375, 32, 300.0, 5);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut pts = base.clone();
            pts[3].1 = bad;
            assert_eq!(fit_contact(&pts, &lim), Err(FitError::BadInput));
            let mut pts = base.clone();
            pts[3].0 = bad;
            assert_eq!(fit_contact(&pts, &lim), Err(FitError::BadInput));
        }
        // Forces that overflow the sums: no finite fit.
        let pts: Vec<(f64, f64)> = base.iter().map(|&(p, f)| (p, f * 1e300)).collect();
        assert!(fit_contact(&pts, &lim).is_err());
    }

    #[test]
    fn the_unit_of_travel_does_not_matter() {
        let lim = FitLimits::for_threshold(34_000.0);
        let base = approach(1.013, 340_000.0, 0.0375, 32, 300.0, 5);
        let mm = fit_contact(&base, &lim).unwrap();
        for scale in [1e-9, 1e-6, 1e-3, 1e3, 1e6] {
            let pts: Vec<(f64, f64)> = base.iter().map(|&(p, f)| (p * scale, f)).collect();
            let f = fit_contact(&pts, &lim).unwrap();
            assert!(
                (f.position / scale - mm.position).abs() < 1e-6,
                "scale {scale}: {f:?} against {mm:?}"
            );
            assert!((f.stiffness * scale - mm.stiffness).abs() < 1e-3 * mm.stiffness);
        }
    }

    #[test]
    fn degenerate_input_never_panics() {
        let lim = FitLimits::for_threshold(34_000.0);
        assert!(fit_contact(&[], &lim).is_err());
        assert!(fit_contact(&[(1.0, 0.0)], &lim).is_err());
        // All at one position, or going backwards only.
        assert!(fit_contact(&[(1.0, 0.0); 20], &lim).is_err());
        let back: Vec<(f64, f64)> = (0..20).map(|i| (-f64::from(i), 0.0)).collect();
        assert!(fit_contact(&back, &lim).is_err());
        // Deterministic junk: whatever the result, no panic.
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        for n in 0..200 {
            let mut pts = Vec::new();
            for _ in 0..(n % 40) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let p = (x % 1000) as f64 * 1e-3 * if x & (1 << 40) != 0 { 1e-9 } else { 1.0 };
                let f = ((x >> 20) % 100_000) as f64 - 50_000.0;
                pts.push((p, f));
            }
            let _ = fit_contact(&pts, &lim);
        }
    }

    #[test]
    fn samples_at_rest_after_the_stop_do_not_count_as_pressed() {
        let lim = FitLimits::for_threshold(34_000.0);
        // 10 SPS at 3 mm/s: 0.3 mm per sample; the stop comes at the first
        // sample past the contact, followed by five samples at rest there.
        // One pressed depth cannot place the knee: refused (contact 1.2:
        // nothing pressed at all).
        for c in [1.05, 1.1, 1.15, 1.2] {
            let mut pts: Vec<(f64, f64)> = (-1..=4)
                .map(|i| {
                    let p = f64::from(i) * 0.3;
                    (p, 340_000.0 * (p - c).max(0.0))
                })
                .collect();
            let last = pts[pts.len() - 1];
            pts.extend([last; 5]);
            let r = fit_contact(&pts, &lim);
            assert!(r.is_err(), "contact {c}: {r:?}");
        }
        // 80 SPS: the contact between the last two travels, the pressed
        // points being the last travel and two samples at rest.
        for c in [1.0885, 1.0925, 1.1025, 1.1105] {
            let pts: Vec<(f64, f64)> = approach(c, 340_000.0, 0.0375, 31, 0.0, 2);
            let r = fit_contact(&pts, &FitLimits::for_threshold(1000.0));
            assert!(
                matches!(
                    r,
                    Err(FitError::TooFewPressed(_) | FitError::ShortPress { .. })
                ),
                "{c}: {r:?}"
            );
        }
    }

    #[test]
    fn pressed_points_must_span_real_travel() {
        // Three pressed points, but the last two crowded at the stop (a
        // short deceleration): too little travel past the knee for the
        // stricter limit, enough for the default.
        let mut pts = approach(0.97, 340_000.0, 0.0375, 28, 0.0, 0);
        let last = pts[pts.len() - 1].0;
        for d in [0.012, 0.022] {
            let p = last + d;
            pts.push((p, 340_000.0 * (p - 0.97)));
        }
        let strict = FitLimits {
            min_pressed_steps: 3.0,
            ..FitLimits::for_threshold(1000.0)
        };
        assert!(matches!(
            fit_contact(&pts, &strict),
            Err(FitError::ShortPress { .. })
        ));
        let f = fit_contact(&pts, &FitLimits::for_threshold(1000.0)).unwrap();
        assert!((f.position - 0.97).abs() < 0.002, "{f:?}");
    }

    #[test]
    fn a_summary_gives_rate_noise_drift_and_failures() {
        // 80 SPS for 10 s, a drift of 120 counts per minute, alternating
        // ±100 counts, one missing conversion and two failed readings.
        let mut r: Vec<(f64, LoadCellReading)> = (0..800)
            .filter(|i| *i != 400)
            .map(|i| {
                let t = f64::from(i) / 80.0;
                let v = -200_000.0 + 2.0 * t + if i % 2 == 0 { 100.0 } else { -100.0 };
                (t, LoadCellReading::Raw(v.round() as i32))
            })
            .collect();
        r.push((10.0, LoadCellReading::Failed(LoadCellFailure::Stuck)));
        r.push((
            10.0125,
            LoadCellReading::Failed(LoadCellFailure::NoDataReady),
        ));
        let s = summarise(&r);
        assert_eq!(s.count, 801);
        assert_eq!(s.failed, [1, 0, 0, 0, 1]);
        assert_eq!(s.failed_total(), 2);
        // Between good readings only: 798 gaps over 9.9875 s.
        let (mean, lo, hi) = s.interval_s.unwrap();
        assert!((mean - 9.9875 / 798.0).abs() < 1e-9, "{mean}");
        assert!((lo - 0.0125).abs() < 1e-9 && (hi - 0.025).abs() < 1e-9);
        let raw = s.raw.unwrap();
        assert_eq!(raw.count, 799);
        assert!(
            (raw.mean - (-200_000.0 + 2.0 * 4.99)).abs() < 1.0,
            "{raw:?}"
        );
        assert!((raw.std_dev - 100.0).abs() < 1.0, "{raw:?}");
        assert_eq!((raw.min, raw.max), (-200_100, -199_880));
        // The alternating pattern alone tilts the line by about -4.5 counts/min.
        assert!((raw.drift_per_min.unwrap() - 120.0).abs() < 6.0, "{raw:?}");
        // Nothing, one reading, failures only.
        let e = summarise(&[]);
        assert_eq!((e.count, e.interval_s, e.raw), (0, None, None));
        let one = summarise(&[(1.0, LoadCellReading::Raw(5))]);
        assert_eq!(one.raw.unwrap().drift_per_min, None);
        let f = summarise(&[
            (0.0, LoadCellReading::Failed(LoadCellFailure::SaturatedHigh)),
            (0.1, LoadCellReading::Failed(LoadCellFailure::SaturatedLow)),
        ]);
        assert_eq!((f.raw, f.interval_s), (None, None));
        assert_eq!(f.failed, [0, 0, 1, 1, 0]);
        // Good readings all at one instant: no interval.
        let same = summarise(&[(0.0, LoadCellReading::Raw(1)); 3]);
        assert_eq!(same.interval_s, None);
    }

    /// The board says 80 SPS (ready timeout 37.5 ms) but the chip runs at
    /// 10 (its RATE pin low): the reader reports a missing data-ready each
    /// time 37.5 ms pass without a conversion and waits again, so each
    /// 100 ms bring one good reading and two failed ones. The interval of
    /// the good readings is still the chip's period.
    #[test]
    fn a_chip_slower_than_configured_shows_its_own_interval() {
        let c = config(
            0,
            LoadCellGain::A128,
            80.0,
            10e6,
            assumed_sample_delay_s(80.0),
        );
        let timeout = f64::from(c.ready_timeout_us) * 1e-6;
        // The reader's timing at its 0.5 ms poll (`fw-support` `hx711.rs`),
        // in whole polls so the arithmetic is exact.
        let (poll_us, timeout_us) = (500u32, (timeout * 1e6).round() as u32);
        let mut r = Vec::new();
        let (mut since, mut next_ready) = (0u32, 0u32);
        for t in (0..10_000_000u32).step_by(poll_us as usize) {
            if t >= next_ready {
                r.push((f64::from(t) * 1e-6, LoadCellReading::Raw(-200_000)));
                since = t;
                next_ready += 100_000;
            } else if t - since > timeout_us {
                r.push((
                    f64::from(t) * 1e-6,
                    LoadCellReading::Failed(LoadCellFailure::NoDataReady),
                ));
                since = t;
            }
        }
        let s = summarise(&r);
        assert_eq!(s.raw.unwrap().count, 100);
        assert_eq!(s.failed, [200, 0, 0, 0, 0]);
        let (mean, lo, hi) = s.interval_s.unwrap();
        assert!((mean - 0.1).abs() < 1e-9, "{mean}");
        assert!((1.0 / mean - 10.0).abs() < 1e-6);
        assert!(
            (lo - 0.1).abs() < 1e-9 && (hi - 0.1).abs() < 1e-9,
            "{lo} {hi}"
        );
    }
}
