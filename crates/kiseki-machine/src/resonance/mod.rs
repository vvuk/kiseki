// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Resonance analysis (pure; no I/O, no clock): from the commanded
//! acceleration of one axis and the accelerometer samples of a sweep, the
//! axis' modes, the remaining vibration of each input shaper, the
//! suggested shaper and its config text.
//!
//! Steps ([`analyse`]):
//!
//! 1. **Timing and data checks**: equal lengths, finite values, strictly
//!    increasing timestamps; the nominal rate is the median interval; a
//!    gap is an interval over 1.5 of it; more than 1 % lost samples is
//!    refused.
//! 2. **Welch spectra** (2048-sample Hann segments, 50 % overlap, mean
//!    removed; segments touching a gap skipped) of the commanded `u`
//!    against the three sensor channels.
//! 3. **Orientation, attachment** over the lowest 3 Hz of the band (5 to
//!    8 Hz for the default sweep): the part of the sensor's spectra that
//!    the commanded motion explains, `C = Σ Re(S_uy^* S_uy^T) / S_uu`
//!    (a 3x3 matrix, phase-free, so a mode near the band does not count
//!    as "not following"); the direction `d` is its principal
//!    eigenvector (sign: in phase with `u`), the gain
//!    `g0 = sqrt(dᵀ C d / Σ S_uu)` (the energy-weighted rms `|H|` along
//!    `d`), the residual `1 - dᵀ C d / tr S_yy` (energy off the
//!    direction or not explained by `u`); refused over 30 % or with
//!    `g0 < 0.5`.
//! 4. **Response** of `y_d = d · y`: `H = S_ud / S_uu` (H1, complex),
//!    coherence `γ² = |S_ud|² / (S_uu S_dd)`; bins with `γ² < 0.6` are not
//!    used.
//! 5. **Modes**: local maxima of `|H|` above 1.5, strongest first (a peak
//!    within ±30 % of a stronger one is not a mode of its own), each
//!    started from the single-mode fit over its ±30 % window, then all
//!    fitted jointly with the composite modal model on the complex H1
//!    over the union of the windows (`modal`). The half-power bandwidth
//!    of each mode's isolated response is the cross-check. A mode of a
//!    good fit that passes it is [`Clarity::Good`]; another is
//!    [`Clarity::Clear`] when the run's glide kept friction out and
//!    independent estimates of its frequency agree ([`clear`]), else
//!    [`Clarity::NotClear`]. The result is `unresolved` when its main
//!    mode, or one that rings enough to matter, is not clear, or when a
//!    merged peak is not explained by the model.
//!    When the sample times are in doubt, or that fit is poor, the model
//!    is fitted to `|H|` alone, which the times hardly touch; such a result
//!    is always `unresolved`, since only the phase shows a sensor that clips
//!    or a mode above the range.
//! 6. **Scale**: `g1 = g0 / g_model`, `g_model` the same rms gain of the
//!    fitted model at unit scale over the same band; refused outside 0.8
//!    to 1.25. Far outside, in `g0` too, the sensor is wrong ([`misread`]);
//!    else the response is bent, which friction does.
//! 7. **Scoring** of `zv`, `mzv`, `zvd` (`score`): the
//!    predicted remaining vibration, the position ringing a shaper leaves
//!    after a corner on the fitted modes (each weighted by its share of the
//!    unshaped ringing) as a fraction of the unshaped ringing, computed
//!    with [`crate::shaping::residual`]; and its worst case with every
//!    mode's frequency moved by a common factor within ±5 % (±10 % when
//!    the result is an `estimate`). The
//!    **suggestion**: the shortest shaper whose nominal and
//!    worst-case values are both at most 10 %; flagged when none is, or
//!    when the modes are unresolved.

mod fft;
mod fit;
mod modal;
mod score;
mod spectrum;
#[cfg(test)]
mod tests;

use fft::Complex;
use score::suggest;

use crate::shaping::impulses;
use kiseki_config::{Axis, ShaperConfig, ShaperKind};

/// The recording of one sweep: three equal-length slices, one entry per
/// accelerometer sample.
#[derive(Debug, Clone, Copy)]
pub struct Recording<'a> {
    /// Sample instants, s (print time), strictly increasing.
    pub times: &'a [f64],
    /// Accelerometer samples in the sensor's frame, mm/s² (gravity
    /// included: it is removed with each segment's mean).
    pub accel: &'a [[f64; 3]],
    /// The commanded acceleration of the measured axis at the same
    /// instants, mm/s² (the analytic excitation waveform, section 3.5).
    pub commanded: &'a [f64],
}

/// Analysis settings: the band of the sweep, the rest fixed at the values
/// of section 3.6 (private: only [`Options::new`] makes one, so no caller
/// can pass a value the checks do not expect).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Lowest frequency of the sweep, Hz.
    f_min: f64,
    /// Highest frequency of the sweep, Hz.
    f_max: f64,
    /// Welch segment length, samples (a power of two).
    segment: usize,
    /// Width of the orientation band above `f_min`, Hz.
    orientation_width: f64,
    /// Bins with coherence below this are not used.
    coherence_min: f64,
    /// A mode's peak `|H|` must exceed this.
    peak_min: f64,
    /// Attachment: least orientation gain `g0`.
    gain_min: f64,
    /// Attachment: largest residual off the fitted direction, fraction of
    /// the band's energy.
    residual_max: f64,
    /// Scale check: accepted range of `g1`.
    scale_range: (f64, f64),
    /// Largest fraction of lost samples.
    lost_max: f64,
    /// The suggestion's target remaining vibration.
    suggest_limit: f64,
    /// Most modes reported.
    max_modes: usize,
    /// Fit the modes to the complex response; else to its magnitude.
    phase: bool,
    /// The run had a glide that kept friction from shifting the modes.
    glided: bool,
}

impl Options {
    /// Section 3.6's values for a sweep from `f_min` to `f_max` Hz
    /// (checked by [`analyse`]).
    pub fn new(f_min: f64, f_max: f64) -> Self {
        Self {
            f_min,
            f_max,
            segment: 2048,
            orientation_width: 3.0,
            coherence_min: 0.6,
            peak_min: 1.5,
            gain_min: 0.5,
            residual_max: 0.3,
            scale_range: (0.8, 1.25),
            lost_max: 0.01,
            suggest_limit: 0.10,
            max_modes: 4,
            phase: true,
            glided: false,
        }
    }

    /// The axis glided fast enough for its shaking
    /// ([`crate::excite::Glide::sure`]): only then can a mode with an
    /// imperfect fit be [`Clarity::Clear`].
    pub fn glided(mut self) -> Self {
        self.glided = true;
        self
    }

    /// Fit by magnitude: for a recording whose sample times cannot be
    /// trusted ([`modal`]).
    pub fn by_magnitude(mut self) -> Self {
        self.phase = false;
        self
    }
}

/// Without a mode, usable bins ending more than this fraction of the band
/// below `f_max` give "no usable response above f" rather than "no
/// resonance found".
pub(crate) const COVERAGE_GAP: f64 = 0.1;

/// A response that stays below this gain has no peak at all.
const WEAK_MIN: f64 = 1.1;

/// See [`friction`]. A measured axis that followed too little had 0.38 at
/// 45 Hz and stayed under 0.6 from 25 to 90 Hz; one with a good peak 0.74.
const FRICTION_GAIN: f64 = 0.6;
/// Hz: a zero between two modes is narrower.
const FRICTION_WIDTH: f64 = 6.0;
/// The gain before the stretch: at most 0.98 on that axis and 1.01 with a
/// friction model, 1.2 and more with a damped mode there.
const FRICTION_RISE: f64 = 1.15;
/// Hz.
const FRICTION_F_MIN: f64 = 10.0;

/// A sensor read at the wrong range or as the wrong chip is off by a factor of
/// 2 or more; its own tolerance and friction by less than this.
const MISREAD: f64 = 1.8;

/// Whether both gains are off by a sensor's error, the same way.
fn misread(a: f64, b: f64) -> bool {
    a.min(b) > MISREAD || a.max(b) < 1.0 / MISREAD
}

/// The reading at rest, in g, of a sound sensor: gravity is 1 g, and its own
/// offset (up to about 0.25 g) and scale error stay inside this; a range or
/// chip read wrongly is off by a factor of 2 or more, outside it.
const REST_SOUND: std::ops::RangeInclusive<f64> = 0.7..=1.4;

/// Fewest samples at rest before the sweep to judge the sensor by.
const REST_MIN: usize = 100;

/// Standard gravity, mm/s².
const G_MM_S2: f64 = 9806.65;

/// The total reading of the samples at rest before the sweep, in g; `None`
/// where there are too few.
fn gravity_at_rest(rec: &Recording<'_>) -> Option<f64> {
    let n = rec.commanded.iter().take_while(|u| **u == 0.0).count();
    let rest = rec.accel.get(..n).filter(|r| r.len() >= REST_MIN)?;
    let mean =
        [0, 1, 2].map(|i| rest.iter().map(|s| s[i]).sum::<f64>() / rest.len() as f64 / G_MM_S2);
    Some(mean.iter().map(|v| v * v).sum::<f64>().sqrt()).filter(|g| g.is_finite())
}

/// The highest gain within this many bins of the last usable one: the
/// response is still rising there.
const TOP_BINS: usize = 4;

/// Fewest Welch segments the analysis accepts.
pub(crate) const MIN_SEGMENTS: usize = 4;

/// Below this fitted damping the 0.78 Hz bins cannot resolve it: the
/// damping is reported as "≤ 0.02".
pub(crate) const DAMPING_RESOLUTION: f64 = 0.02;

/// The joint fit is poor (the result unresolved) when the rms of its
/// residual over the union of the mode windows exceeds this fraction of
/// the data's rms there. Fits of the test plants with 4 mg noise stay
/// under 0.03; the poorly fitted cases of the review were over 0.1.
pub(crate) const MISFIT_MAX: f64 = 0.06;

/// Up to this misfit a mode can still be [`Clarity::Clear`]. Two runs of a
/// real axis that agree within 0.5 % had 0.069 and 0.075; two that friction
/// bent 0.18 and 0.23. With a trusted glide the friction plants are within
/// 1.2 % of the frequency even at twice this limit.
pub(crate) const CLEAR_MISFIT_MAX: f64 = 0.10;

/// The estimates of a [`Clarity::Clear`] mode's frequency lie within this
/// fraction of the fit (or one bin, the peak's resolution). The two runs of
/// that axis: at most 1.7 %, the peak, which the noise moves by a bin or two.
/// This does not bound the error: two close modes can fit as one clear mode
/// up to 4.2 % from the nearer one (seen on test plants), within what the
/// suggestion allows for ([`TOLERANCE_ESTIMATE`]).
pub(crate) const CLEAR_AGREE: f64 = 0.03;

/// Modes that are not clear are left out of the scoring when together they
/// have at most this share of the unshaped ringing (amplitude): even a shaper
/// that does nothing for them then stays within the 10 % target there.
pub(crate) const SMALL_SHARE: f64 = 0.1;

/// What a result with [`AxisResult::estimate`] says, everywhere.
pub const ESTIMATE: &str =
    "Resonance frequency is clear, but shape is not ideal: remaining vibration is an estimate.";

/// The same for a fit to `|H|` alone, which leaves less to be off: on the
/// test plants under 0.02 with sample times that wander by 3 ms, 0.039 for a
/// clipped sensor.
const MISFIT_MAX_MAGNITUDE: f64 = 0.035;

fn misfit_max(phase: bool) -> f64 {
    if phase {
        MISFIT_MAX
    } else {
        MISFIT_MAX_MAGNITUDE
    }
}

/// A poor fit to the complex response gives way to the one by magnitude only
/// if that leaves at most this part of the misfit: then the phase was what did
/// not fit (at most 0.21 on the test plants with wandering times; 0.44 for a
/// clipped sensor, whose magnitudes do not fit either).
const PHASE_TO_BLAME: f64 = 0.3;

/// A mode starts from its single-mode fit only when that lies within
/// this fraction of the peak's frequency, plus `ζ²` of the fit (a
/// transmissibility peaks below `f_n` by about `0.8 ζ²`: 7 % at ζ 0.3):
/// a strong neighbour pulls the fit of a weak mode's magnitudes onto
/// itself. Otherwise it starts from the peak.
pub(crate) const START_PULL: f64 = 0.05;

/// A peak merged into a stronger one (within its ±30 %) leaves the result
/// unresolved when `|H|` there exceeds the fitted model by more than this
/// fraction: the model does not explain it.
pub(crate) const MERGED_EXCESS: f64 = 0.1;

/// Why an analysis gives no result. Each message says what to change.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refusal {
    /// Only X and Y carry input shapers.
    #[error("axis {0}: resonance analysis is for X and Y only (input shaping is not applied to Z)")]
    Axis(&'static str),
    /// The band is not usable.
    #[error("frequency range {f_min} to {f_max} Hz is not usable: {why}")]
    Band {
        /// Lowest frequency, Hz.
        f_min: f64,
        /// Highest frequency, Hz.
        f_max: f64,
        /// What is wrong.
        why: String,
    },
    /// The three slices differ in length.
    #[error(
        "recording is inconsistent: {times} times, {accel} accelerometer samples, {commanded} commanded values"
    )]
    Lengths {
        /// Timestamps.
        times: usize,
        /// Accelerometer samples.
        accel: usize,
        /// Commanded values.
        commanded: usize,
    },
    /// Too few samples.
    #[error(
        "recording too short: {samples} samples, at least {needed} needed: measure a longer sweep"
    )]
    TooShort {
        /// Samples given.
        samples: usize,
        /// Samples needed.
        needed: usize,
    },
    /// A value is NaN or infinite.
    #[error(
        "recording has a non-finite {what} at sample {index}: the data are corrupt, measure again"
    )]
    NotFinite {
        /// `time`, `accelerometer value` or `commanded value`.
        what: &'static str,
        /// Index of the sample.
        index: usize,
    },
    /// The timestamps go backwards, repeat or bunch up.
    #[error(
        "sample times are irregular at sample {index} (not increasing, or far closer than the sample interval): the recording is corrupt, measure again"
    )]
    Timestamps {
        /// Index of the sample.
        index: usize,
    },
    /// Too many samples lost.
    #[error(
        "too many lost samples ({percent:.1} %, at most {max:.0} % tolerated): lower the sample-rate or check the link"
    )]
    Lost {
        /// Percentage lost.
        percent: f64,
        /// Percentage tolerated.
        max: f64,
    },
    /// Too few gap-free segments.
    #[error(
        "only {found} gap-free stretches of {segment} samples (at least {needed} needed): measure a longer sweep or check for lost samples"
    )]
    Segments {
        /// Segments found.
        found: usize,
        /// Segments needed.
        needed: usize,
        /// Segment length, samples.
        segment: usize,
    },
    /// Lost samples removed every gap-free stretch where the sweep
    /// covers the orientation band.
    #[error(
        "lost samples ({percent:.2} %) left no gap-free stretch of the sweep between {lo} and {hi} Hz: check the link (lost batches) or lower the sample-rate"
    )]
    LostBand {
        /// Band start, Hz.
        lo: f64,
        /// Band end, Hz.
        hi: f64,
        /// Percentage lost.
        percent: f64,
    },
    /// No commanded motion in the orientation band.
    #[error(
        "the commanded motion has no energy between {lo} and {hi} Hz: the sweep must start at the lowest frequency of the range"
    )]
    NoExcitation {
        /// Band start, Hz.
        lo: f64,
        /// Band end, Hz.
        hi: f64,
    },
    /// The sensor does not follow the commanded motion (section 3.6.6).
    #[error(
        "accelerometer data do not follow the motion (gain g0 {gain:.2}, residual {residual_percent:.0} %): check the mounting and wiring, and that this sensor moves with the axis"
    )]
    NotFollowing {
        /// `g0`.
        gain: f64,
        /// Residual off the fitted direction, percent.
        residual_percent: f64,
    },
    /// The sensor follows along a clear direction, but at too low a gain.
    #[error(
        "accelerometer follows the motion at only {gain:.2} of the commanded acceleration (at least {min} needed): check that the sensor is fixed rigidly to what the axis moves, and that this moves freely"
    )]
    LowGain {
        /// `g0`.
        gain: f64,
        /// Least accepted.
        min: f64,
    },
    /// No coherent bin above the orientation band.
    #[error(
        "no usable response above {above:.1} Hz (the sensor stops following the motion there): check the sensor's mounting and the excitation amplitude"
    )]
    NoUsableResponse {
        /// Highest usable frequency, Hz.
        above: f64,
    },
    /// The head follows the motors much less than it must below any
    /// resonance: friction holds it.
    #[error(
        "the shaking was too weak to overcome friction: at {at:.0} Hz the head moved only {:.0} % as far as the motors",
        .part * 100.0
    )]
    Friction {
        /// Where it followed least, Hz.
        at: f64,
        /// The gain there against the one at the bottom of the band.
        part: f64,
        /// Up to where it followed too little, Hz.
        top: f64,
    },
    /// A clean response without a mode.
    #[error("no resonance found between {f_min} and {f_max} Hz: {}", .why.text(*.f_max))]
    NoResonance {
        /// Lowest frequency, Hz.
        f_min: f64,
        /// Highest frequency, Hz.
        f_max: f64,
        /// What the response looks like.
        why: NoMode,
    },
    /// The sensor's readings are off by a factor that no response explains.
    #[error(
        "the accelerometer reads {scale:.1} times the real acceleration: record it at rest (`ks accel record NAME`), where the axis that points up or down must read 1 g; if it does not, the board file names another chip than the one fitted, or the sensor is faulty"
    )]
    Scale {
        /// `g1`, without a mode `g0`.
        scale: f64,
    },
    /// The sensor does not read gravity at rest.
    #[error(
        "the accelerometer reads {g:.2} g at rest, where gravity is 1 g: the board file names another chip than the one fitted, or the sensor is faulty"
    )]
    Gravity {
        /// The total reading at rest, g.
        g: f64,
    },
    /// There is a peak, and the band starts too close below it to tell the
    /// gain at rest.
    #[error(
        "there is a peak at about {at:.0} Hz, but the sweep starts too close to it, at {f_min:.0} Hz, to pin the resonance down: measure from a lower frequency, best from 5 Hz"
    )]
    TooNarrow {
        /// Where the response is highest, Hz.
        at: f64,
        /// Where the band starts, Hz.
        f_min: f64,
    },
    /// There is a peak, and the response around and below it is not that of
    /// a resonance: friction bends it.
    #[error(
        "there is a peak at about {at:.0} Hz ({gain:.1} times the motors' motion), but friction bends the response, so the resonance could not be pinned down. The peak moves with how hard the axis is shaken: do not set a shaper from it"
    )]
    Bent {
        /// Where the response is highest, Hz.
        at: f64,
        /// `|H|` there.
        gain: f64,
    },
}

/// What a response without a mode looks like: the highest gain and where, Hz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoMode {
    /// It is highest at the top of the range.
    Rising {
        /// Hz.
        at: f64,
        /// |H|.
        gain: f64,
        /// The data above `at` are unusable: the top of the usable ones.
        cut: bool,
    },
    /// It is highest at the bottom of the range.
    Falling {
        /// Hz.
        at: f64,
        /// |H|.
        gain: f64,
    },
    /// A peak too low to count as a resonance.
    Weak {
        /// Hz.
        at: f64,
        /// |H|.
        gain: f64,
    },
    /// A peak high enough, which no resonance fits.
    NoFit {
        /// Hz.
        at: f64,
        /// |H|.
        gain: f64,
        /// The sample times were in doubt, which can cause it.
        late: bool,
    },
    /// No peak.
    Flat {
        /// |H|.
        gain: f64,
    },
}

/// Below its lowest mode a linear axis follows the motors at least fully. A
/// stretch of [`FRICTION_WIDTH`] or more that stays under [`FRICTION_GAIN`] of
/// the gain `g0` at the bottom of the band (so that a scale error does not
/// matter) shows friction, unless a mode lies below it: the head overshoots
/// at a mode, however damped, and never by friction ([`FRICTION_RISE`]). Only
/// for a band from [`FRICTION_F_MIN`] or lower: one that starts above a mode
/// falls without friction too.
fn friction(used: &[Point], opts: &Options, g0: f64) -> Option<Refusal> {
    if opts.f_min > FRICTION_F_MIN {
        return None;
    }
    let low = |p: &Point| p.gain < FRICTION_GAIN * g0;
    let long = |r: &&[Point]| match r {
        [a, .., b] => low(a) && b.f - a.f >= FRICTION_WIDTH,
        _ => false,
    };
    let start = used.chunk_by(|a, b| low(a) == low(b)).find(long)?[0].k;
    let (below, stuck) = used.split_at(used.iter().position(|p| p.k == start)?);
    if below.iter().any(|p| p.gain > FRICTION_RISE) {
        return None;
    }
    // Up to where the head follows again: a fall above that is no friction.
    let end = stuck.iter().position(|p| p.gain >= g0);
    let stuck = &stuck[..end.unwrap_or(stuck.len())];
    let least = stuck.iter().min_by(|a, b| a.gain.total_cmp(&b.gain))?;
    Some(Refusal::Friction {
        at: least.f,
        part: least.gain / g0,
        top: stuck.iter().rfind(|p| low(p))?.f,
    })
}

impl NoMode {
    fn of(used: &[Point], opts: &Options, f_max: f64) -> Self {
        let Some(p) = used.iter().max_by(|a, b| a.gain.total_cmp(&b.gain)) else {
            return Self::Flat { gain: 0.0 };
        };
        let (at, gain) = (p.f, p.gain);
        let (first, last) = (used.first().unwrap_or(p), used.last().unwrap_or(p));
        if gain < WEAK_MIN {
            Self::Flat { gain }
        } else if p.k + TOP_BINS > last.k {
            let bin = last.f / last.k.max(1) as f64;
            let cut = last.f + TOP_BINS as f64 * bin < f_max;
            Self::Rising { at, gain, cut }
        } else if p.k < first.k + TOP_BINS {
            Self::Falling { at, gain }
        } else if gain > opts.peak_min {
            Self::NoFit {
                at,
                gain,
                late: !opts.phase,
            }
        } else {
            Self::Weak { at, gain }
        }
    }

    fn text(&self, f_max: f64) -> String {
        let top = kiseki_config::accelerometer::RESONANCE_F_MAX;
        let widen = if f_max < top {
            format!("widen the range, at most to {top} Hz")
        } else {
            "a sweep goes no higher".into()
        };
        match self {
            Self::Rising {
                at,
                gain,
                cut: true,
            } => format!(
                "the response is still rising at {at:.0} Hz (gain {gain:.1}) and the data above that are unusable, so the axis resonates there or higher; check the sensor's mounting and measure again"
            ),
            Self::Falling { at, gain } => format!(
                "the response is highest at the bottom of the range, {at:.0} Hz (gain {gain:.1}), so the axis resonates there or lower; check that the machine stands firm and its belts are tight"
            ),
            Self::Rising { at, gain, .. } => format!(
                "the response is still rising at {at:.0} Hz (gain {gain:.1}), so the axis resonates above the range; {widen}"
            ),
            Self::Weak { at, gain } => format!(
                "only a weak peak, gain {gain:.2} at {at:.0} Hz (a resonance counts from 1.5); an input shaper would change little"
            ),
            Self::NoFit { at, gain, late } => format!(
                "the peak at {at:.0} Hz (gain {gain:.1}) does not have the shape of a resonance; {}look at the response, and check for loose parts and the sensor's mounting",
                if *late {
                    "the sample times, which were in doubt, may have caused that: measure again; if it stays, "
                } else {
                    ""
                }
            ),
            Self::Flat { gain } => format!(
                "the response is flat (gain at most {gain:.2}), so the axis is stiff over this range; {widen}"
            ),
        }
    }
}

/// Orientation and scale (steps 3 and 6).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orientation {
    /// Unit vector of the axis in the sensor's frame.
    pub direction: [f64; 3],
    /// `g0`: the energy-weighted rms `|H|` along `direction` over the
    /// orientation band.
    pub gain: f64,
    /// The fraction of the band's sensor energy off `direction` or not
    /// explained by the commanded motion.
    pub residual: f64,
    /// `g1 = g0 / g_model`.
    pub scale: f64,
}

/// How well a mode's frequency is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clarity {
    /// The fit is good and the half-power damping agrees with it.
    Good,
    /// The response is not that of an ideal resonance, but its frequency is
    /// clear ([`clear`]).
    Clear,
    /// The frequency may be wrong.
    NotClear,
}

/// One fitted mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    /// Natural frequency, Hz.
    pub frequency: f64,
    /// Damping ratio (fitted).
    pub damping: f64,
    /// `|H|` at the peak.
    pub peak_gain: f64,
    /// Damping from the half-power bandwidth, when both points are usable.
    pub damping_half_power: Option<f64>,
    /// How well the frequency is known. Not [`Clarity::Good`] when the
    /// half-power damping of the mode's isolated response disagrees with the
    /// fitted damping by over 30 %, or the joint fit is poor.
    pub clarity: Clarity,
    /// Participation `c_i / a0` in the modal model.
    pub(crate) participation: f64,
}

impl Mode {
    /// The fitted damping is below what the bins resolve: report it as
    /// "≤ 0.02".
    pub fn damping_unresolved(&self) -> bool {
        self.damping < DAMPING_RESOLUTION
    }
}

/// One scored shaper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    /// The shaper as the config text writes it (frequency to 0.1 Hz,
    /// damping to 0.01).
    pub shaper: ShaperConfig,
    /// Predicted remaining vibration (0 to 1): the fraction of the
    /// unshaped ringing after a corner that this shaper leaves on the
    /// fitted modes.
    pub remaining: f64,
    /// The worst predicted remaining vibration with the modes' frequencies
    /// moved together by up to [`AxisResult::tolerance`].
    pub worst: f64,
    /// Both `remaining` and `worst` are at most the 10 % target.
    pub passes: bool,
    /// Shaper length (last impulse time), s.
    pub length: f64,
}

impl Candidate {
    /// The corner cut, mm: the 90° junction speed (`square-corner-velocity`,
    /// mm/s) times the shaper length.
    pub fn corner_cut(&self, square_corner_velocity: f64) -> f64 {
        square_corner_velocity * self.length
    }
}

/// Plot data over the band: one entry per bin.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plot {
    /// Bin frequency, Hz.
    pub frequency: Vec<f64>,
    /// `|H|`.
    pub gain: Vec<f64>,
    /// Coherence `γ²`.
    pub coherence: Vec<f64>,
    /// The bin is used (coherence high enough).
    pub used: Vec<bool>,
    /// `|H| R` per candidate, in the order of [`AxisResult::candidates`].
    pub shaped: Vec<Vec<f64>>,
}

/// The result for one axis.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisResult {
    /// The axis.
    pub axis: Axis,
    /// The band analysed, Hz.
    pub band: (f64, f64),
    /// Nominal sample rate, Hz.
    pub sample_rate: f64,
    /// Fraction of samples lost.
    pub lost: f64,
    /// Welch segments averaged.
    pub segments: usize,
    /// Orientation and scale.
    pub orientation: Orientation,
    /// Modes, strongest (highest peak) first.
    pub modes: Vec<Mode>,
    /// `zv`, `mzv`, `zvd`, in that order.
    pub candidates: Vec<Candidate>,
    /// Index of the suggested candidate in `candidates`.
    pub suggested: usize,
    /// The suggested candidate.
    pub suggestion: Candidate,
    /// The frequency tolerance the candidates' `worst` holds within, as a
    /// fraction (0.05: ±5 %, the value is PROPOSED; 0.1 for an `estimate`,
    /// so that the suggestion forgives a frequency that is a little off).
    pub tolerance: f64,
    /// The suggestion is not backed by the target: no candidate passes
    /// (the suggestion is the one of least worst case), or the
    /// modes are `unresolved`.
    pub flagged: bool,
    /// The frequency is not clear: the main mode's is not, or that of
    /// another that rings enough to matter ([`SMALL_SHARE`]), or a merged
    /// peak is not explained by the model. No shaper is to be set from it
    /// (the config text says so instead of giving a number).
    pub unresolved: bool,
    /// The frequency is clear but the response is not that of an ideal
    /// resonance: the shaper can be used, the remaining vibration is an
    /// estimate ([`AxisResult::warning`]). Never with `unresolved`.
    pub estimate: bool,
    /// The modes were fitted to `|H|` alone: the sample times were in doubt,
    /// or the phase did not fit. Then `unresolved` is set too: a sensor that
    /// clips, or a mode above the range, would go unnoticed.
    pub by_magnitude: bool,
    /// The run's glide was too slow for its shaking
    /// ([`crate::excite::GLIDE_SPEED_SURE`]): friction may have shifted the
    /// modes, so `unresolved` and `flagged` are set.
    pub slow_glide: bool,
    /// Plot data.
    pub plot: Plot,
}

impl AxisResult {
    /// The suggested line, as it goes inside the axis block:
    /// `input-shaper "mzv" frequency=48.6 damping=0.07`.
    pub fn config_line(&self) -> String {
        shaper_line(&self.suggestion.shaper)
    }

    /// What to say with an `estimate`: [`ESTIMATE`], and which peak it is
    /// about when a small one is not clear.
    pub fn warning(&self) -> Option<String> {
        if !self.estimate {
            return None;
        }
        let small: Vec<String> = self.not_clear().map(|m| hz(m.frequency)).collect();
        Some(match self.modes.first() {
            Some(main) if !small.is_empty() => format!(
                "{ESTIMATE} This is about the main peak at {}. The small peak near {} is uncertain and is not counted.",
                hz(main.frequency),
                small.join(" and ")
            ),
            _ => ESTIMATE.to_string(),
        })
    }

    /// Why the frequency of an `unresolved` result is not clear, for people:
    /// what was found, without what to do next.
    pub fn why_not_clear(&self) -> String {
        const NOT: &str = "the resonance frequency is not clear";
        let Some(main) = self.modes.first() else {
            return NOT.into();
        };
        let at = hz(main.frequency);
        let others: Vec<String> = self.not_clear().map(|m| hz(m.frequency)).collect();
        if main.clarity != Clarity::NotClear && !others.is_empty() {
            // A small one is left out after a trusted glide only.
            let why = if small_enough(&self.modes) {
                ""
            } else {
                "is too strong to leave out and "
            };
            format!(
                "{NOT}: the main peak at {at} is, but another near {} {why}could not be pinned down",
                others.join(" and ")
            )
        } else {
            format!(
                "{NOT}: the strongest peak is near {at}, but the response around it does not fit a resonance there, so the real frequency may be another"
            )
        }
    }

    fn not_clear(&self) -> impl Iterator<Item = &Mode> {
        self.modes.iter().filter(|m| m.clarity == Clarity::NotClear)
    }

    /// The config text of section 3.6: the axis block with the line and a
    /// comment with the predicted remaining vibration and its worst case
    /// within the tolerance; `note` (a date, say) goes into the comment.
    /// When the modes are unresolved the comment says so in place of
    /// numbers.
    pub fn config_text(&self, note: Option<&str>) -> String {
        let c = &self.suggestion;
        let when = note.map(|n| format!(" {n}")).unwrap_or_default();
        let what = if self.by_magnitude {
            "; found from the height of the response alone, the remaining vibration is not certain: check with a test print".to_string()
        } else if self.slow_glide {
            "; the glide was too slow for this shaking, so friction may have shifted the result: measure again".to_string()
        } else if self.unresolved {
            "; the resonance frequency is not clear, so this shaper may be wrong: check with a test print".to_string()
        } else if self.estimate {
            format!(
                "; {}, probably under {}: check with a test print",
                ESTIMATE.trim_end_matches('.'),
                under(c.worst)
            )
        } else {
            let above = if self.flagged {
                "; above the 10 % target"
            } else {
                ""
            };
            format!(
                ", remaining vibration {}, at most {} if the resonances are up to {:.0} % off{above}",
                percent(c.remaining),
                percent(c.worst),
                self.tolerance * 100.0
            )
        };
        format!(
            "axis \"{}\" {{ {} }}   // measured{when}{what}",
            self.axis.name(),
            self.config_line()
        )
    }
}

fn hz(f: f64) -> String {
    format!("{f:.1} Hz")
}

/// The bound of an estimated fraction, to say "probably under" with: whole
/// percent, rounded up, at least 1 %. Give it the worst case
/// ([`Candidate::worst`]): the nominal figure is the ideal one.
pub fn under(x: f64) -> String {
    format!("{:.0} %", (x * 100.0 - 1e-9).ceil().max(1.0))
}

/// A fraction as whole percent; under 0.5 % reads "under 1 %" (not 0 %).
fn percent(x: f64) -> String {
    if x * 100.0 < 0.5 {
        "under 1 %".to_string()
    } else {
        format!("{:.0} %", x * 100.0)
    }
}

/// `input-shaper "<type>" frequency=<f> damping=<z>` with the precision
/// the candidates carry.
pub fn shaper_line(s: &ShaperConfig) -> String {
    format!(
        "input-shaper \"{}\" frequency={:.1} damping={:.2}",
        s.kind.name(),
        s.frequency,
        s.damping
    )
}

/// `a > b`, false when either is NaN (so `!above(..)` refuses NaN).
pub(crate) fn above(a: f64, b: f64) -> bool {
    a > b
}

/// `a <= b`, false when either is NaN (so `!at_most(..)` refuses NaN).
pub(crate) fn at_most(a: f64, b: f64) -> bool {
    a <= b
}

/// Analyse one axis' sweep. Never panics; every unusable input gives a
/// [`Refusal`].
pub fn analyse(axis: Axis, rec: &Recording<'_>, opts: &Options) -> Result<AxisResult, Refusal> {
    analyse_keeping(axis, rec, opts, &mut None)
}

/// [`analyse`], leaving the measured response (no shaped curves) in `response`
/// as soon as there is one: a refusal after that still has it to show.
pub fn analyse_keeping(
    axis: Axis,
    rec: &Recording<'_>,
    opts: &Options,
    response: &mut Option<Plot>,
) -> Result<AxisResult, Refusal> {
    let rest = gravity_at_rest(rec);
    let sound = rest.map(|g| REST_SOUND.contains(&g));
    analyse_sensor(axis, rec, opts, response, sound == Some(true)).map_err(|e| match (e, rest) {
        // A sensor that does not read gravity is to blame for what the
        // response looks like.
        (
            Refusal::NotFollowing { .. }
            | Refusal::LowGain { .. }
            | Refusal::Scale { .. }
            | Refusal::Friction { .. }
            | Refusal::Bent { .. }
            | Refusal::TooNarrow { .. }
            | Refusal::NoResonance { .. }
            | Refusal::NoUsableResponse { .. },
            Some(g),
        ) if sound == Some(false) => Refusal::Gravity { g },
        (e, _) => e,
    })
}

/// [`analyse_keeping`]; `sound`: the sensor read gravity at rest, so it is
/// not blamed for the response.
fn analyse_sensor(
    axis: Axis,
    rec: &Recording<'_>,
    opts: &Options,
    response: &mut Option<Plot>,
    sound: bool,
) -> Result<AxisResult, Refusal> {
    if axis == Axis::Z {
        return Err(Refusal::Axis("Z"));
    }
    let (f_min, f_max) = (opts.f_min, opts.f_max);
    let band_err = |why: &str| Refusal::Band {
        f_min,
        f_max,
        why: why.to_string(),
    };
    if !(f_min.is_finite() && f_max.is_finite() && f_min > 0.0 && f_max > f_min) {
        return Err(band_err("needs 0 < f_min < f_max"));
    }
    if !above(opts.orientation_width, 0.0) || f_min + opts.orientation_width >= f_max {
        return Err(band_err("narrower than the orientation band"));
    }
    let n = rec.times.len();
    if rec.accel.len() != n || rec.commanded.len() != n {
        return Err(Refusal::Lengths {
            times: n,
            accel: rec.accel.len(),
            commanded: rec.commanded.len(),
        });
    }
    let seg = opts.segment;
    if !seg.is_power_of_two() || seg < 16 {
        return Err(band_err(
            "the segment length is not a power of two of at least 16",
        ));
    }
    let needed = seg.saturating_mul(MIN_SEGMENTS + 1) / 2;
    if n < needed {
        return Err(Refusal::TooShort { samples: n, needed });
    }
    if let Some(index) = rec.times.iter().position(|v| !v.is_finite()) {
        return Err(Refusal::NotFinite {
            what: "time",
            index,
        });
    }
    if let Some(index) = rec
        .accel
        .iter()
        .position(|v| v.iter().any(|x| !x.is_finite()))
    {
        return Err(Refusal::NotFinite {
            what: "accelerometer value",
            index,
        });
    }
    if let Some(index) = rec.commanded.iter().position(|v| !v.is_finite()) {
        return Err(Refusal::NotFinite {
            what: "commanded value",
            index,
        });
    }
    let timing = spectrum::timing(rec.times).map_err(|e| match e {
        spectrum::TimingError::Irregular { index } => Refusal::Timestamps { index },
    })?;
    let lost = timing.missing as f64 / (n as f64 + timing.missing as f64);
    if !at_most(lost, opts.lost_max) {
        return Err(Refusal::Lost {
            percent: lost * 100.0,
            max: opts.lost_max * 100.0,
        });
    }
    let fs = 1.0 / timing.dt;
    if f_max > fs / 4.0 {
        return Err(band_err(&format!(
            "f_max must be at most a quarter of the sample rate ({:.0} Hz)",
            fs / 4.0
        )));
    }
    let sp = spectrum::welch(seg, timing.dt, &timing.runs, rec.commanded, rec.accel)
        .ok_or_else(|| band_err("the segment length is not usable"))?;
    if sp.segments < MIN_SEGMENTS {
        return Err(Refusal::Segments {
            found: sp.segments,
            needed: MIN_SEGMENTS,
            segment: seg,
        });
    }

    // Step 3: orientation and attachment.
    let o_hi = f_min + opts.orientation_width;
    let in_band = |k: usize, lo: f64, hi: f64| {
        let f = sp.freq(k);
        f >= lo - 1e-9 && f <= hi + 1e-9
    };
    let o_bins: Vec<usize> = (0..sp.bins())
        .filter(|k| in_band(*k, f_min, o_hi))
        .collect();
    let band_bins: Vec<usize> = (0..sp.bins())
        .filter(|k| in_band(*k, f_min, f_max))
        .collect();
    if o_bins.is_empty() {
        return Err(band_err("the orientation band holds no frequency bin"));
    }
    let band_energy = |uu: &[f64]| -> (f64, f64) {
        (
            o_bins.iter().map(|k| uu[*k]).sum(),
            band_bins.iter().map(|k| uu[*k]).sum(),
        )
    };
    let (su, su_all) = band_energy(&sp.uu);
    if !above(su, 1e-6 * su_all) || !above(su, 0.0) {
        // Lost samples, not the sweep, when the commanded motion over the
        // whole recording (gaps ignored) does reach the band.
        let reaches = timing.missing > 0
            && spectrum::welch(seg, timing.dt, &[(0, n)], rec.commanded, rec.accel).is_some_and(
                |w| {
                    let (a, b) = band_energy(&w.uu);
                    above(a, 1e-6 * b) && above(a, 0.0)
                },
            );
        return Err(if reaches {
            Refusal::LostBand {
                lo: f_min,
                hi: o_hi,
                percent: lost * 100.0,
            }
        } else {
            Refusal::NoExcitation {
                lo: f_min,
                hi: o_hi,
            }
        });
    }
    // The sensor energy the commanded motion explains, as a 3x3 matrix
    // (phase-free: near a mode the response lags, it still follows).
    let mut cm = [[0.0; 3]; 3];
    for &k in &o_bins {
        let uu = sp.uu[k];
        if uu > 0.0 {
            for (i, row) in cm.iter_mut().enumerate() {
                for (j, v) in row.iter_mut().enumerate() {
                    *v += (sp.uy[i][k].conj() * sp.uy[j][k]).re / uu;
                }
            }
        }
    }
    let eyy: f64 = o_bins
        .iter()
        .map(|k| (0..3).map(|j| sp.yy[j][j][*k].re).sum::<f64>())
        .sum();
    // Stuck data leave (almost) nothing after the segment means; values
    // so large that the energies overflow count as not following.
    let not_following = Refusal::NotFollowing {
        gain: 0.0,
        residual_percent: 100.0,
    };
    if !above(eyy, 1e-12 * su) || !eyy.is_finite() {
        return Err(not_following);
    }
    let Some((mut d, explained)) = principal_axis(&cm) else {
        return Err(not_following);
    };
    let g0 = (explained / su).sqrt();
    if !above(g0, 0.0) || !g0.is_finite() {
        return Err(not_following);
    }
    let residual = (1.0 - explained / eyy).clamp(0.0, 1.0);
    let residual = if residual.is_finite() { residual } else { 1.0 };
    if !at_most(residual, opts.residual_max) {
        return Err(Refusal::NotFollowing {
            gain: g0,
            residual_percent: residual * 100.0,
        });
    }
    if !at_most(opts.gain_min, g0) {
        return Err(Refusal::LowGain {
            gain: g0,
            min: opts.gain_min,
        });
    }
    // The sign: in phase with the commanded motion over the band.
    if o_bins.iter().map(|k| sp.ud(d, *k).re).sum::<f64>() < 0.0 {
        d = d.map(|v| -v);
    }

    // Step 4: response of the projection.
    let mut plot = Plot::default();
    let mut used: Vec<Point> = Vec::new();
    for &k in &band_bins {
        let uu = sp.uu[k];
        let ud = sp.ud(d, k);
        let dd = sp.dd(d, k);
        let h = if uu > 0.0 {
            ud.scale(1.0 / uu)
        } else {
            Complex::default()
        };
        let coh = if uu > 0.0 && dd > 0.0 {
            (ud.norm_sqr() / (uu * dd)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let gain = h.abs();
        let ok = uu > 0.0 && coh >= opts.coherence_min && gain.is_finite();
        plot.frequency.push(sp.freq(k));
        plot.gain.push(gain);
        plot.coherence.push(coh);
        plot.used.push(ok);
        if ok {
            used.push(Point {
                k,
                f: sp.freq(k),
                gain,
                h,
            });
        }
    }
    *response = Some(plot.clone());
    if !used.iter().any(|u| u.f > o_hi + 1e-9) {
        let above = used.iter().map(|u| u.f).fold(f_min, f64::max);
        return Err(Refusal::NoUsableResponse { above });
    }

    // Step 5: modes.
    if let Some(r) = friction(&used, opts, g0) {
        return Err(r);
    }
    let found = find_modes(&used, opts, o_hi);
    let modes = found.modes;
    let (s_lo, s_hi) = opts.scale_range;
    let (Some(main), Some(joint)) = (modes.first().copied(), found.joint) else {
        // No mode: a gain far off at low frequency says why. A mode just
        // above the band raises it, but by no more than one at its top
        // would; one below the band can do anything, and then the response
        // does not rise to the top. Below 1 the head did not follow the motors, which it does
        // below any mode, so friction held it (not in a band that starts
        // high, perhaps above one). Usable bins that stop early say the
        // sensor stopped following; otherwise the response is clean and has
        // no peak.
        let above = used.iter().map(|u| u.f).fold(f_min, f64::max);
        let rise = 1.0 / (1.0 - (o_hi / f_max).min(0.9).powi(2));
        let why = NoMode::of(&used, opts, f_max);
        let low = f_min <= FRICTION_F_MIN;
        let below = g0 > 1.0 && matches!(why, NoMode::Rising { .. });
        return Err(if !sound && misread(g0, g0 / rise) && (low || below) {
            Refusal::Scale { scale: g0 }
        } else if g0 < s_lo && low {
            Refusal::Friction {
                at: (f_min + o_hi) / 2.0,
                part: g0,
                top: o_hi,
            }
        } else if above < f_max - COVERAGE_GAP * (f_max - f_min) {
            Refusal::NoUsableResponse { above }
        } else {
            Refusal::NoResonance { f_min, f_max, why }
        });
    };

    // Step 6: scale: the same rms gain of the model at unit scale.
    let g_model = (o_bins
        .iter()
        .map(|k| joint.unit(sp.freq(*k)).norm_sqr() * sp.uu[*k])
        .sum::<f64>()
        / su)
        .sqrt();
    let g1 = g0 / g_model;
    if !(g1 >= s_lo && g1 <= s_hi) {
        let top = used.iter().filter(|u| u.f > o_hi);
        return Err(match top.max_by(|a, b| a.gain.total_cmp(&b.gain)) {
            // So near the mode a small misfit is a large scale.
            Some(p) if f_min > FRICTION_F_MIN && p.f < 2.0 * f_min => {
                Refusal::TooNarrow { at: p.f, f_min }
            }
            Some(p) if sound || !misread(g0, g1) => Refusal::Bent {
                at: p.f,
                gain: p.gain,
            },
            _ => Refusal::Scale { scale: g1 },
        });
    }

    // Step 7: scoring and suggestion.
    let Verdict {
        unresolved,
        estimate,
        counted,
    } = verdict(&modes, found.merged || !joint.phase, opts.glided);
    let tolerance = if estimate {
        score::TOLERANCE_ESTIMATE
    } else {
        score::TOLERANCE
    };
    let weighted = score::weighted(&counted);
    let damping = score::shaper_damping(main.damping);
    let candidates: Vec<Candidate> = ShaperKind::ALL
        .iter()
        .map(|(kind, _)| {
            let (shaper, remaining, worst) =
                score::best_of(*kind, main.frequency, damping, &weighted, tolerance);
            let length = impulses(&shaper).iter().map(|i| i.1).fold(0.0, f64::max);
            Candidate {
                shaper,
                remaining,
                worst,
                passes: score::passes(remaining, worst, opts.suggest_limit),
                length,
            }
        })
        .collect();
    let vs: Vec<(f64, f64, f64)> = candidates
        .iter()
        .map(|c| (c.remaining, c.worst, c.length))
        .collect();
    let (suggested, above_target) = suggest(&vs, opts.suggest_limit).unwrap_or((0, true));
    let flagged = above_target || unresolved;
    let Some(suggestion) = candidates.get(suggested).copied() else {
        return Err(Refusal::NoResonance {
            f_min,
            f_max,
            why: NoMode::of(&used, opts, f_max),
        });
    };
    plot.shaped = candidates
        .iter()
        .map(|c| {
            let imp = impulses(&c.shaper);
            plot.frequency
                .iter()
                .zip(&plot.gain)
                .map(|(f, h)| {
                    h * crate::shaping::residual(&imp, *f, score::nearest_zeta(&modes, *f))
                })
                .collect()
        })
        .collect();

    Ok(AxisResult {
        axis,
        band: (f_min, f_max),
        sample_rate: fs,
        lost,
        segments: sp.segments,
        orientation: Orientation {
            direction: d,
            gain: g0,
            residual,
            scale: g1,
        },
        modes,
        candidates,
        suggested,
        suggestion,
        tolerance,
        flagged,
        unresolved,
        estimate,
        by_magnitude: !joint.phase,
        slow_glide: false,
        plot,
    })
}

/// Whether the modes that are not clear are small enough to leave out
/// ([`SMALL_SHARE`]).
fn small_enough(modes: &[Mode]) -> bool {
    let clear: Vec<Mode> = modes
        .iter()
        .filter(|m| m.clarity != Clarity::NotClear)
        .copied()
        .collect();
    let energy = |m: &[Mode]| score::weighted(m).iter().map(|w| w.w).sum::<f64>();
    at_most(
        1.0 - energy(&clear) / energy(modes),
        SMALL_SHARE * SMALL_SHARE,
    )
}

/// What the modes' clarity makes of a result.
struct Verdict {
    /// See [`AxisResult::unresolved`].
    unresolved: bool,
    /// See [`AxisResult::estimate`].
    estimate: bool,
    /// The modes the shapers are scored on.
    counted: Vec<Mode>,
}

/// A mode that is not clear is left out when it rings too little to matter
/// ([`SMALL_SHARE`]) and is not the main one, the first; otherwise nothing is
/// clear. `doubt`: something else keeps the result from being clear, a merged
/// peak or a fit by magnitude (`|H|` alone cannot tell a sensor that clips or
/// saturates, or a mode above the range, from a clean damped mode). `glided`:
/// see [`Options::glided`]; without it no mode is left out.
fn verdict(modes: &[Mode], doubt: bool, glided: bool) -> Verdict {
    let clear: Vec<Mode> = modes
        .iter()
        .filter(|m| m.clarity != Clarity::NotClear)
        .copied()
        .collect();
    let main = modes
        .first()
        .is_some_and(|m| m.clarity != Clarity::NotClear);
    let small = if glided {
        small_enough(modes)
    } else {
        clear.len() == modes.len()
    };
    if doubt || !main || !small {
        return Verdict {
            unresolved: true,
            estimate: false,
            counted: modes.to_vec(),
        };
    }
    Verdict {
        unresolved: false,
        estimate: modes.iter().any(|m| m.clarity != Clarity::Good),
        counted: clear,
    }
}

/// The principal eigenvector (unit) and eigenvalue of a symmetric
/// positive semi-definite 3x3 matrix, by power iteration from its largest
/// column (the explained matrix is close to rank 1, so it converges in a
/// few steps); `None` for a zero or non-finite matrix.
fn principal_axis(c: &[[f64; 3]; 3]) -> Option<([f64; 3], f64)> {
    if c.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let mul = |v: [f64; 3]| -> [f64; 3] {
        let mut w = [0.0; 3];
        for (i, wi) in w.iter_mut().enumerate() {
            *wi = (0..3).map(|j| c[i][j] * v[j]).sum();
        }
        w
    };
    let norm = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let i0 = (0..3).max_by(|a, b| c[*a][*a].total_cmp(&c[*b][*b]))?;
    let mut v = c[i0];
    for _ in 0..200 {
        let n = norm(v);
        if !above(n, 0.0) || !n.is_finite() {
            return None;
        }
        let u = v.map(|x| x / n);
        let w = mul(u);
        let done = norm([w[0] - u[0] * n, w[1] - u[1] * n, w[2] - u[2] * n]) <= 1e-13 * norm(w);
        v = w;
        if done {
            break;
        }
    }
    let n = norm(v);
    if !above(n, 0.0) || !n.is_finite() {
        return None;
    }
    let u = v.map(|x| x / n);
    let w = mul(u);
    let lambda = u[0] * w[0] + u[1] * w[1] + u[2] * w[2];
    (lambda.is_finite() && lambda > 0.0).then_some((u, lambda))
}

/// One usable bin of the response.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    /// Bin index.
    pub k: usize,
    /// Frequency, Hz.
    pub f: f64,
    /// `|H|`.
    pub gain: f64,
    /// `H` (H1, complex).
    pub h: Complex,
}

/// The modes and the model they come from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    /// Strongest (highest measured peak) first.
    pub modes: Vec<Mode>,
    /// The joint fit (`None` exactly when there is no mode).
    pub joint: Option<modal::Joint>,
    /// Two modes collapsed onto one, or a merged peak not explained by the
    /// model.
    pub merged: bool,
    /// The same, but a peak above the model for a bin or so does not count:
    /// that is noise, a mode is wider.
    pub merged_wide: bool,
    /// The joint fit is poor, or there is none.
    pub poor_fit: bool,
}

/// Local maxima of `|H|` above the threshold (each the highest usable bin
/// within ±2 bins), strongest first; a peak within ±30 % of a stronger
/// one is the same mode's ripple or a merged mode and is not started
/// from. Each accepted peak starts from the single-mode fit over its
/// ±30 % window; then all are fitted jointly ([`attempt`]). A skipped
/// peak the model does not explain is tried as an added mode.
fn find_modes_by(used: &[Point], opts: &Options, low: f64, phase: bool) -> Found {
    let mut peaks: Vec<usize> = (0..used.len())
        .filter(|&i| {
            let p = used[i];
            p.gain > opts.peak_min
                && used
                    .iter()
                    .filter(|u| u.k != p.k && u.k.abs_diff(p.k) <= 2)
                    .all(|u| u.gain <= p.gain)
                // not the first or last usable bin: a maximum at the edge of
                // what was measured is not a located peak
                && i > 0
                && i + 1 < used.len()
        })
        .collect();
    peaks.sort_by(|a, b| used[*b].gain.total_cmp(&used[*a].gain));
    let near = |a: f64, b: f64| (a - b).abs() <= fit::WINDOW * a.max(b);
    let mut accepted: Vec<usize> = Vec::new();
    let mut skipped: Vec<usize> = Vec::new();
    for i in peaks {
        if accepted.iter().any(|a| near(used[*a].f, used[i].f)) {
            skipped.push(i);
            continue;
        }
        if accepted.len() >= opts.max_modes {
            break;
        }
        accepted.push(i);
    }
    let start = |i: usize| -> (usize, modal::Init) {
        let fp = used[i].f;
        let (lo, hi) = (fp * (1.0 - fit::WINDOW), fp * (1.0 + fit::WINDOW));
        let pts: Vec<(f64, f64)> = used
            .iter()
            .filter(|u| u.f >= lo && u.f <= hi)
            .map(|u| (u.f, u.gain))
            .collect();
        // The single-mode fit of the magnitudes, unless a neighbour pulled
        // it off the peak (then its damping is no better: half power).
        let (f, zeta) = fit::fit(&pts, fp)
            .filter(|(f, z)| (f / fp - 1.0).abs() <= START_PULL + z * z)
            .unwrap_or_else(|| {
                let ip = pts
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
                    .map_or(0, |(i, _)| i);
                let z = fit::half_power(&pts, ip, fp).unwrap_or(0.05);
                (fp, z.clamp(0.01, 0.3))
            });
        (i, modal::Init { f, zeta, lo, hi })
    };
    let mut fitted = attempt(
        used,
        low,
        phase,
        accepted.iter().map(|i| start(*i)).collect(),
    );
    // A merged peak that the model does not explain is a mode it lacks:
    // each is tried once as an added mode, kept if the fit keeps it and
    // improves.
    let excess =
        |j: &modal::Joint, s: usize| used[s].gain > (1.0 + MERGED_EXCESS) * j.model(used[s].f);
    let mut tried = vec![false; skipped.len()];
    for _ in 0..skipped.len() {
        let Some(cur) = &fitted else {
            break;
        };
        if cur.inits.len() >= opts.max_modes {
            break;
        }
        let Some(t) = (0..skipped.len()).find(|t| !tried[*t] && excess(&cur.joint, skipped[*t]))
        else {
            break;
        };
        tried[t] = true;
        let mut next = cur.inits.clone();
        next.push(start(skipped[t]));
        if let Some(n) = attempt(used, low, phase, next)
            && n.inits.len() > cur.inits.len()
            && n.joint.misfit < cur.joint.misfit
        {
            fitted = Some(n);
        }
    }
    let Some(Attempt {
        joint: j,
        inits,
        collapsed,
    }) = fitted
    else {
        return Found {
            modes: Vec::new(),
            joint: None,
            merged: false,
            merged_wide: false,
            poor_fit: true,
        };
    };
    let poor_fit = !at_most(j.misfit, misfit_max(phase));
    let modes: Vec<Mode> = j
        .modes
        .iter()
        .zip(&inits)
        .enumerate()
        .map(|(i, (m, (peak, ini)))| {
            // the half-power cross-check on the mode's own response
            let pts: Vec<(f64, f64)> = used
                .iter()
                .filter(|u| u.f >= ini.lo && u.f <= ini.hi)
                .filter_map(|u| j.isolated(i, u.f, u.h).map(|h| (u.f, h.abs())))
                .collect();
            let ip = pts
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
                .map_or(0, |(i, _)| i);
            let hp_z = fit::half_power(&pts, ip, m.f);
            Mode {
                frequency: m.f,
                damping: m.zeta,
                peak_gain: used[*peak].gain,
                damping_half_power: hp_z,
                clarity: if poor_fit || hp_z.is_some_and(|z| (z - m.zeta).abs() > 0.3 * m.zeta) {
                    Clarity::NotClear
                } else {
                    Clarity::Good
                },
                participation: if j.a0 != 0.0 { m.c / j.a0 } else { 0.0 },
            }
        })
        .collect();
    // A merged peak the model still does not explain.
    let merged = collapsed || skipped.iter().any(|s| excess(&j, *s));
    // The mean over the five bins a peak is the highest of: near a mode the
    // noise puts single bins 16 % above a fit that is right (seen), and a mode
    // cannot be narrower than the segments resolve, about three bins.
    let wide = |s: usize| {
        let (mut sum, mut n) = (0.0, 0.0);
        for u in used.iter().filter(|u| u.k.abs_diff(used[s].k) <= 2) {
            sum += u.gain / j.model(u.f);
            n += 1.0;
        }
        !at_most(sum / n, 1.0 + MERGED_EXCESS)
    };
    let merged_wide = collapsed || skipped.iter().any(|s| wide(*s));
    let mut modes = modes;
    modes.sort_by(|a, b| b.peak_gain.total_cmp(&a.peak_gain));
    Found {
        modes,
        joint: Some(j),
        merged,
        merged_wide,
        poor_fit,
    }
}

/// The modes ([`find_modes_by`]): by the complex response, unless the options
/// say by magnitude. Where the complex fit is poor or finds nothing, the
/// sample times may have wandered by a fraction of a period during the
/// sweep, which bends the phase only: then the fit by magnitude is taken, if
/// it is a good one and the phase is to blame ([`PHASE_TO_BLAME`]). A mode of
/// the complex fit that is not good is then looked at once more ([`clear`]).
pub(crate) fn find_modes(used: &[Point], opts: &Options, low: f64) -> Found {
    if !opts.phase {
        return find_modes_by(used, opts, low, false);
    }
    let mut found = find_modes_by(used, opts, low, true);
    let good = |f: &Found| !f.merged && f.modes.iter().all(|m| m.clarity == Clarity::Good);
    if good(&found) {
        return found;
    }
    let misfit = |f: &Found| f.joint.as_ref().map_or(f64::INFINITY, |j| j.misfit);
    let other = find_modes_by(used, opts, low, false);
    if found.poor_fit
        && !other.modes.is_empty()
        && good(&other)
        && misfit(&other) <= PHASE_TO_BLAME * misfit(&found)
    {
        return other;
    }
    if opts.glided
        && !found.merged_wide
        && let Some(j) = &found.joint
        && at_most(j.misfit, CLEAR_MISFIT_MAX)
    {
        let height: Vec<f64> = other.modes.iter().map(|m| m.frequency).collect();
        for m in &mut found.modes {
            if m.clarity == Clarity::NotClear || found.merged {
                let i = j.modes.iter().position(|f| f.f == m.frequency);
                m.clarity = if i.is_some_and(|i| clear(used, j, i, &height)) {
                    Clarity::Clear
                } else {
                    Clarity::NotClear
                };
            }
        }
        found.merged = false;
    }
    found
}

/// Whether the frequency of mode `i` of the complex fit `j` is clear although
/// its shape is not ideal: three more estimates of it lie within
/// [`CLEAR_AGREE`]. They are the fit to the height alone (`height`: its modes),
/// the highest measured point against the highest of the model, and where the
/// mode's own part of the response passes -90 degrees.
///
/// Without a glide they prove nothing: on the friction plants all of them
/// agree on a frequency that friction shifted by 20 %, so [`find_modes`] asks
/// only after a trusted one.
fn clear(used: &[Point], j: &modal::Joint, i: usize, height: &[f64]) -> bool {
    let f = j.modes[i].f;
    // A tenth to each side holds the peak up to a damping of 0.35.
    let near: Vec<&Point> = used.iter().filter(|u| (u.f - f).abs() <= 0.1 * f).collect();
    let bin = near
        .windows(2)
        .map(|w| w[1].f - w[0].f)
        .fold(f64::INFINITY, f64::min);
    let agrees = |a: f64, b: f64, least: f64| (a - b).abs() <= (CLEAR_AGREE * f).max(least);
    let top = |gain: &dyn Fn(&Point) -> f64| {
        let k = (0..near.len()).max_by(|a, b| gain(near[*a]).total_cmp(&gain(near[*b])))?;
        // One at the edge is a neighbour's flank.
        (k > 0 && k + 1 < near.len()).then(|| near[k].f)
    };
    let peak = top(&|u| u.gain)
        .zip(top(&|u| j.model(u.f)))
        .is_some_and(|(a, b)| agrees(a, b, 1.01 * bin));
    let own: Vec<(f64, f64)> = near
        .iter()
        .filter_map(|u| Some((u.f, j.isolated(i, u.f, u.h)?.re - 1.0)))
        .collect();
    let phase = own.windows(2).any(|w| {
        let ((f0, a), (f1, b)) = (w[0], w[1]);
        a > 0.0 && b <= 0.0 && agrees(f0 + (f1 - f0) * a / (a - b), f, 0.0)
    });
    peak && phase && height.iter().any(|h| agrees(*h, f, 0.0))
}

/// The joint fit from the given starts and, when that is poor, from the
/// same frequencies and from the peaks' (the windows' centres), each with
/// every damping at 0.03, 0.1 and 0.3: at most seven starts against a
/// local minimum; the lowest misfit wins.
fn fit_starts(pts: &[(f64, Complex)], ini: &[modal::Init], phase: bool) -> Option<modal::Joint> {
    let mut best = modal::fit(pts, ini, phase);
    if best.as_ref().is_some_and(|j| j.misfit <= misfit_max(phase)) {
        return best;
    }
    for at_peak in [false, true] {
        for z in [0.03, 0.1, 0.3] {
            let alt: Vec<modal::Init> = ini
                .iter()
                .map(|m| modal::Init {
                    zeta: z,
                    f: if at_peak { 0.5 * (m.lo + m.hi) } else { m.f },
                    ..*m
                })
                .collect();
            if let Some(j) = modal::fit(pts, &alt, phase)
                && best.as_ref().is_none_or(|b| j.misfit < b.misfit)
            {
                best = Some(j);
            }
        }
    }
    best
}

/// A joint fit and the modes' starts it kept.
struct Attempt {
    joint: modal::Joint,
    /// `(peak index in used, start)`, in the order of `joint.modes`.
    inits: Vec<(usize, modal::Init)>,
    /// Two modes collapsed onto one and the weaker was dropped.
    collapsed: bool,
}

/// The joint fit over the union of the modes' windows and the
/// orientation band (`f <= low`: it pins the constant term, the scale).
/// A mode the fit puts on a bound of its window or of the damping (no
/// mode of the family there) is dropped, as is the weaker of two modes
/// whose half-power bands overlap (collapsed onto one: review finding
/// 6), and the rest refitted; each pass removes one mode, so it ends.
fn attempt(
    used: &[Point],
    low: f64,
    phase: bool,
    mut inits: Vec<(usize, modal::Init)>,
) -> Option<Attempt> {
    // strongest first, so the weakest offender goes
    inits.sort_by(|a, b| used[b.0].gain.total_cmp(&used[a.0].gain));
    let mut collapsed = false;
    for _ in 0..=inits.len() {
        if inits.is_empty() {
            return None;
        }
        let pts: Vec<(f64, Complex)> = used
            .iter()
            .filter(|u| u.f <= low || inits.iter().any(|(_, m)| u.f >= m.lo && u.f <= m.hi))
            .map(|u| (u.f, u.h))
            .collect();
        let ini: Vec<modal::Init> = inits.iter().map(|(_, m)| *m).collect();
        let Some(j) = fit_starts(&pts, &ini, phase) else {
            inits.pop();
            continue;
        };
        if let Some(i) = (0..j.modes.len())
            .rev()
            .find(|i| j.modes[*i].f_on_bound || j.modes[*i].zeta_on_bound)
        {
            inits.remove(i);
            continue;
        }
        let overlap =
            |a: &modal::Fitted, b: &modal::Fitted| (a.f - b.f).abs() <= a.zeta * a.f + b.zeta * b.f;
        if let Some(i) = (1..j.modes.len())
            .rev()
            .find(|&i| (0..i).any(|s| overlap(&j.modes[s], &j.modes[i])))
        {
            inits.remove(i);
            collapsed = true;
            continue;
        }
        return Some(Attempt {
            joint: j,
            inits,
            collapsed,
        });
    }
    None
}
