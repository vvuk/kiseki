// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `eddy probe` node (an LDC1612 eddy-current Z eddy probe, `docs/eddy-probe.md`
//! and `docs/config.md`, "Eddy-current probe"): parsing, resolution against the board
//! file, the chip register values computed from it, and the calibration
//! saved by the calibration run in the config's saved data
//! (`crate::saved_data`, a `calibration` block under the probe guarded by
//! `depends-on` the chip settings): its format, its reading and the
//! frequency to height map ([`FreqMap`]) with its fit.
//!
//! All PROPOSED vocabulary (bean ksk-g84e).

use crate::{Errs, Origin, Ref, parse};
use kiseki_kdl::kdl::KdlNode;
use kiseki_kdl::*;
use std::path::Path;

const EDDY_PROBE_CHILDREN: &str = "chip, reference-clock, fin-divider, fref-divider, drive-current, \
     sample-rate, settle-us, deglitch, trigger-samples, offset, home-trigger-height, \
     safe-start-offset, home-max-approach, calibration-xy, calibration, calibrate, tap, far-flags";
const CALIBRATE_CHILDREN: &str = "height, step, settle-ms, dwell-ms, speed";
const CALIBRATION_CHILDREN: &str =
    "settings, frequency-range, height-range, coefficients, rms, max-residual, point";
/// The children a calibration depends on, as the saved block's
/// `depends-on` records them when the config writes them (the rest of
/// [`EddyProbeConfig::settings`] is compared by the `settings` line).
const CHIP_SETTINGS: &[&str] = &[
    "chip",
    "reference-clock",
    "fin-divider",
    "fref-divider",
    "drive-current",
    "sample-rate",
];

/// Highest homing approach speed with an eddy probe, mm/s (PROPOSED,
/// `docs/eddy-probe.md`, "Latency budget").
pub const EDDY_PROBE_MAX_HOMING_SPEED: f64 = 10.0;
/// Worst-case time from the true threshold crossing to the motors
/// stopping, s (the latency budget's total at `trigger-samples 1` on a
/// 400 kHz bus; [`EddyProbeConfig::stop_latency_s`] for the configured bus).
pub const EDDY_PROBE_STOP_LATENCY_S: f64 = 0.008;
/// Lowest `home-trigger-height`, mm (eddy-ng's minimum).
pub const EDDY_PROBE_LOWEST_TRIGGER_HEIGHT: f64 = 1.0;

/// How far below the highest calibrated height `top` a move toward the bed
/// that waits for the range ends, so that the reading after it is well
/// inside: 1 mm, or halfway to `above`, the height it must stay above.
pub fn range_entry(above: f64, top: f64) -> f64 {
    top - ((top - above) / 2.0).min(1.0)
}
/// With Z homed before an eddy probe home, the approach is never commanded below
/// `trigger height - HOMED_APPROACH_BELOW` of the known Z, mm.
pub const HOMED_APPROACH_BELOW: f64 = 1.5;
/// ... and never below this known Z, mm.
pub const HOMED_APPROACH_FLOOR: f64 = 0.3;

/// The lowest known Z an eddy probe approach may be commanded to when Z was
/// homed before it (a guard against an eddy probe that reads "far" all the way
/// down: the approach then stops above the bed instead of running the full
/// travel bound).
pub fn homed_approach_floor(trigger: f64) -> f64 {
    (trigger - HOMED_APPROACH_BELOW).max(HOMED_APPROACH_FLOOR)
}

/// Calibration fit: degree of the Chebyshev series (PROPOSED; eddy-ng
/// fits degree 9 too: a degree-5 fit of the simulator's exponential model
/// leaves 16 µm RMS, degree 9 under 1 µm).
pub const FIT_DEGREE: usize = 9;
/// Calibration fit: largest RMS residual accepted, mm (eddy-ng's limit).
pub const FIT_MAX_RMS: f64 = 0.05;
/// Calibration: the lowest calibrated height must be at most this, mm.
pub const FIT_MAX_LOW: f64 = 0.65;
/// Calibration: the highest calibrated height must be at least this, mm.
pub const FIT_MIN_HIGH: f64 = 2.5;
/// Calibration: warn below this relative frequency spread.
pub const FIT_MIN_SPREAD: f64 = 0.003;

/// Where the chip's reference clock comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockSource {
    /// An oscillator on CLKIN (coil boards made for printers).
    External,
    /// The chip's internal oscillator (43.4 MHz typical, wide tolerance).
    Internal,
}

/// The I2C bus the chip is on.
#[derive(Clone, Debug, PartialEq)]
pub enum EddyProbeBusConfig {
    /// A board `i2c-bus`: its name and its number among the board's
    /// `i2c-bus` nodes (file order).
    Board {
        /// Bus name (`I2C1-BUS`).
        name: String,
        /// Number among the board's `i2c-bus` nodes.
        index: u8,
        /// SCL and SDA pins.
        scl: String,
        /// SDA pin.
        sda: String,
    },
    /// Two pins (header pins or `@PB8`): the firmware decides whether it
    /// can drive an I2C bus there.
    Pins {
        /// SCL MCU pin (`PB8`).
        scl: String,
        /// SDA MCU pin.
        sda: String,
    },
}

/// Pin code on the wire: `(port << 4) | number` (`PB8` = 0x18).
pub fn pin_code(pin: &str) -> Option<u8> {
    let rest = pin.strip_prefix('P')?;
    let mut ch = rest.chars();
    let port = ch.next()?;
    let n: u8 = ch.as_str().parse().ok()?;
    let p = (port as u32).checked_sub('A' as u32)?;
    (p < 16 && n < 16).then_some((p as u8) << 4 | n)
}

/// The calibration run's settings (`calibrate { ... }`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrateConfig {
    /// Highest calibrated height, mm (default 5).
    pub height: f64,
    /// Step between heights, mm (default 0.1).
    pub step: f64,
    /// Wait after each step before sampling, ms (default 50).
    pub settle_ms: f64,
    /// Sampling time per height, ms (default 100).
    pub dwell_ms: f64,
    /// Speed of the calibration steps, mm/s (default 2).
    pub speed: f64,
}

impl Default for CalibrateConfig {
    fn default() -> Self {
        Self {
            height: 5.0,
            step: 0.1,
            settle_ms: 50.0,
            dwell_ms: 100.0,
            speed: 2.0,
        }
    }
}

/// Why there is no usable calibration.
#[derive(Clone, Debug, PartialEq)]
pub enum CalibrationProblem {
    /// There is none, or it was skipped (its `depends-on` does not hold: a
    /// warning of the load), or an overlay took it away.
    Missing,
    /// It was made with other chip settings.
    Mismatch {
        /// The settings recorded with it.
        saved: String,
        /// The config's.
        config: String,
        /// Where the calibration is written.
        origin: Origin,
    },
}

/// An eddy-current probe (`eddy-probe "<name>" ...`).
#[derive(Clone, Debug)]
pub struct EddyProbeConfig {
    /// Name.
    pub name: String,
    /// Device index.
    pub device: usize,
    /// The I2C bus.
    pub bus: EddyProbeBusConfig,
    /// 7-bit address (0x2A or 0x2B).
    pub address: u8,
    /// Channel 0 or 1.
    pub channel: u8,
    /// Reference clock source.
    pub clock: ClockSource,
    /// Reference clock frequency, Hz (nominal; for `internal` 43.4 MHz).
    pub clock_hz: f64,
    /// FIN_DIVIDER (1..=15).
    pub fin_divider: u16,
    /// FREF_DIVIDER (1..=1023).
    pub fref_divider: u16,
    /// IDRIVE code 0..=31.
    pub drive_current: u8,
    /// Conversions per second asked for (the chip's actual rate follows
    /// from RCOUNT).
    pub sample_rate: f64,
    /// Sensor settle time, µs.
    pub settle_us: f64,
    /// DEGLITCH code (1, 4, 5 or 7).
    pub deglitch: u8,
    /// Consecutive samples past the threshold that trigger (1..=16).
    pub trigger_samples: u8,
    /// Coil position relative to the nozzle, mm (X, Y).
    pub offset: (f64, f64),
    /// Nozzle height at which homing's trigger fires, mm.
    pub trigger_height: f64,
    /// Homing lifts first when the eddy probe reads below
    /// `trigger_height + safe_start`, mm.
    pub safe_start: f64,
    /// `home-max-approach`: an optional tighter bound on the eddy probe
    /// approach with Z unhomed, mm. Unset (the default; user decision
    /// 2026-12-02) the approach may run the whole Z travel plus a margin
    /// (`docs/eddy-probe.md` "Approach bounds"); with Z homed the known-Z
    /// floor bounds it instead.
    pub max_approach: Option<f64>,
    /// The bus clock, kHz (400 or 100): the bus's `speed-khz` (printer
    /// `i2c-bus`, else the board file's, else 400). Sent to the device in
    /// the configuration's bus mode; applied at run time.
    pub i2c_khz: u16,
    /// The MCU's pull-ups on SCL and SDA: the bus's `internal-pull-ups`
    /// (default off).
    pub i2c_internal_pull_ups: bool,
    /// The bus's `scl=` and `sda=` as written (resource part), when the
    /// bus is on pins (the firmware options record them).
    pub pin_refs: Option<(String, String)>,
    /// Coil X/Y for calibration (default the Z homing `xy-position`, which
    /// for eddy probe homing is also where the coil goes; the nozzle goes to
    /// this minus `offset`).
    pub calibration_xy: (f64, f64),
    /// `STATUS` error bits tolerated as "far" ([`kiseki_proto::EddyProbeConfig::far_status`]):
    /// `far-flags`, default amplitude-high (`docs/eddy-probe.md`, "Chip
    /// error flags").
    pub far_status: u16,
    /// The chip settings the config writes for this probe
    /// ([`CHIP_SETTINGS`], one KDL line each as merged): the saved
    /// calibration's `depends-on` values.
    pub chip_settings: Vec<String>,
    /// Calibration run settings.
    pub calibrate: CalibrateConfig,
    /// `tap`: the nozzle may touch the bed to find it.
    pub tap: Option<crate::eddy_tap::TapConfig>,
    /// The calibration from the saved data, if there is one and it
    /// matches.
    pub calibration: Option<FreqMap>,
    /// Why `calibration` is `None`.
    pub calibration_problem: Option<CalibrationProblem>,
    /// Where.
    pub origin: Origin,
}

impl EddyProbeConfig {
    /// f_REF = f_CLK / FREF_DIVIDER, Hz (SNOSCY9A Table 21).
    pub fn f_ref(&self) -> f64 {
        self.clock_hz / f64::from(self.fref_divider)
    }
    /// RCOUNT for the asked sample rate (Eq. 7 solved for RCOUNT).
    pub fn rcount(&self) -> u16 {
        let r = ((self.f_ref() / self.sample_rate - 4.0) / 16.0).round();
        r.clamp(9.0, 65535.0) as u16
    }
    /// SETTLECOUNT (Eq. 9 solved, rounded up; at least 4).
    pub fn settlecount(&self) -> u16 {
        let s = (self.settle_us * 1e-6 * self.f_ref() / 16.0).ceil();
        s.clamp(4.0, 65535.0) as u16
    }
    /// CLOCK_DIVIDERSx: FIN_DIVIDER in 15:12, FREF_DIVIDER in 9:0.
    pub fn clock_dividers(&self) -> u16 {
        (self.fin_divider << 12) | self.fref_divider
    }
    /// Conversion time (Eq. 7), s.
    pub fn conversion_s(&self) -> f64 {
        (f64::from(self.rcount()) * 16.0 + 4.0) / self.f_ref()
    }
    /// Every how many conversions the host streams one: the device sends at
    /// most one batch of `EDDY_PROBE_BATCH_LEN` samples per
    /// `EDDY_PROBE_BATCH_MIN_MS` (266 samples/s); faster conversion rates
    /// are decimated evenly, so no sample is dropped by that bound.
    pub fn stream_decimate(&self) -> u16 {
        let cap = kiseki_proto::EDDY_PROBE_BATCH_LEN as f64 * 1000.0
            / f64::from(kiseki_proto::EDDY_PROBE_BATCH_MIN_MS);
        ((1.0 / self.conversion_s()) / cap)
            .ceil()
            .clamp(1.0, 1000.0) as u16
    }
    /// Samples per second of the stream at [`Self::stream_decimate`].
    pub fn stream_rate(&self) -> f64 {
        1.0 / (self.conversion_s() * f64::from(self.stream_decimate()))
    }
    /// Sensor frequency of a 28-bit DATA value (Eq. 6, OFFSET 0), Hz.
    pub fn freq_of_data(&self, data: u32) -> f64 {
        f64::from(self.fin_divider) * self.f_ref() * f64::from(data & 0x0FFF_FFFF)
            / f64::from(1u32 << 28)
    }
    /// The DATA value of frequency `f` (Eq. 6 inverted), rounded.
    pub fn data_of_freq(&self, f: f64) -> u32 {
        let d = f * f64::from(1u32 << 28) / (f64::from(self.fin_divider) * self.f_ref());
        d.round().clamp(0.0, f64::from(0x0FFF_FFFFu32)) as u32
    }
    /// Highest sensor frequency the chip measures with these dividers:
    /// f_IN = f_SENSOR / FIN_DIVIDER < f_REF / 4 (Table 43).
    pub fn max_freq(&self) -> f64 {
        f64::from(self.fin_divider) * self.f_ref() / 4.0
    }
    /// The settings a calibration depends on, as recorded with it: a
    /// calibration made with other settings is refused (this covers what
    /// `depends-on` cannot: defaults and a board probe's values).
    pub fn settings(&self) -> String {
        format!(
            "ldc1612 address=0x{:02x} channel={} clock={} hz={} fin-divider={} fref-divider={} drive-current={} rcount={}",
            self.address,
            self.channel,
            match self.clock {
                ClockSource::External => "external",
                ClockSource::Internal => "internal",
            },
            self.clock_hz,
            self.fin_divider,
            self.fref_divider,
            self.drive_current,
            self.rcount()
        )
    }
    /// The bus as the wire carries it.
    pub fn wire_bus(&self) -> kiseki_proto::EddyProbeBus {
        match &self.bus {
            EddyProbeBusConfig::Board { index, .. } => kiseki_proto::EddyProbeBus::Board(*index),
            EddyProbeBusConfig::Pins { scl, sda } => kiseki_proto::EddyProbeBus::Pins {
                scl: pin_code(scl).unwrap_or(0xFF),
                sda: pin_code(sda).unwrap_or(0xFF),
            },
        }
    }
    /// The firmware's poll period on this bus, s
    /// ([`kiseki_proto::eddy_probe_timing::poll_us`]).
    pub fn poll_s(&self) -> f64 {
        f64::from(kiseki_proto::eddy_probe_timing::poll_us(self.i2c_khz)) * 1e-6
    }

    /// Worst-case time from the true threshold crossing to the motors
    /// stopping at `trigger-samples 1`, s: [`EDDY_PROBE_STOP_LATENCY_S`] at
    /// 400 kHz, plus the longer poll period and the three longer reads of
    /// a slower bus (`docs/eddy-probe.md`, "Latency budget"): about
    /// 10.1 ms at 100 kHz.
    pub fn stop_latency_s(&self) -> f64 {
        use kiseki_proto::eddy_probe_timing::{poll_us, read_us};
        let fast = kiseki_proto::EDDY_PROBE_I2C_KHZ_FAST;
        let extra = f64::from(poll_us(self.i2c_khz)) - f64::from(poll_us(fast))
            + 3.0 * (f64::from(read_us(self.i2c_khz)) - f64::from(read_us(fast)));
        EDDY_PROBE_STOP_LATENCY_S + extra.max(0.0) * 1e-6
    }

    /// What the trigger samples after the first add to the stop latency, s:
    /// one conversion each.
    pub fn extra_trigger_s(&self) -> f64 {
        f64::from(self.trigger_samples.saturating_sub(1)) * self.conversion_s()
    }

    /// The homing speed limit of this eddy probe, mm/s: at most
    /// [`EDDY_PROBE_MAX_HOMING_SPEED`] and at most a quarter of the trigger
    /// height per worst-case stop latency (one more conversion per extra
    /// trigger sample).
    pub fn max_homing_speed(&self) -> f64 {
        let lat = self.stop_latency_s() + self.extra_trigger_s();
        EDDY_PROBE_MAX_HOMING_SPEED.min(0.25 * self.trigger_height / lat)
    }
}

// ------------------------------------------------------------------ map

/// An eddy probe reading through the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MapHeight {
    /// Inside the calibrated range, mm.
    Height(f64),
    /// Closer to the bed than the lowest calibrated height (frequency
    /// above the calibrated range).
    BelowRange,
    /// Farther than the highest calibrated height (or no bed in reach).
    AboveRange,
}

/// Frequency to height map: `h = P(u)`, `u` = `1/f` mapped linearly to
/// [-1, 1] over the calibrated frequency range (`f_hi` at -1, `f_lo` at +1),
/// `P` a Chebyshev series (coefficients of T0, T1, ...), strictly
/// increasing on [-1, 1]. Model after eddy-ng's `fmap.py`.
#[derive(Clone, Debug, PartialEq)]
pub struct FreqMap {
    /// Lowest calibrated frequency (at the highest height), Hz.
    pub f_lo: f64,
    /// Highest calibrated frequency (at the lowest height), Hz.
    pub f_hi: f64,
    /// Lowest calibrated height, mm.
    pub h_lo: f64,
    /// Highest calibrated height, mm.
    pub h_hi: f64,
    /// Chebyshev coefficients (T0 first).
    pub coeffs: Vec<f64>,
    /// RMS residual of the fit, mm.
    pub rms: f64,
    /// Largest residual, mm.
    pub max_residual: f64,
    /// The calibration points (height mm, frequency Hz).
    pub points: Vec<(f64, f64)>,
    /// The chip settings it was made with ([`EddyProbeConfig::settings`]).
    pub settings: String,
}

/// Slack on the normalised range when mapping (noise at the range ends).
const U_SLACK: f64 = 0.02;

impl FreqMap {
    fn u(&self, f: f64) -> f64 {
        let (a, b) = (1.0 / self.f_hi, 1.0 / self.f_lo);
        (2.0 * (1.0 / f) - a - b) / (b - a)
    }
    /// The series at `u`; only ever evaluated on [-1, 1] (callers clamp
    /// or refuse outside: no extrapolation beyond the calibrated range).
    fn poly(&self, u: f64) -> f64 {
        let u = u.clamp(-1.0, 1.0);
        cheb(u, self.coeffs.len())
            .iter()
            .zip(&self.coeffs)
            .map(|(t, c)| t * c)
            .sum()
    }
    /// Height of frequency `f`.
    pub fn height(&self, f: f64) -> MapHeight {
        if !(f.is_finite() && f > 0.0) {
            return MapHeight::AboveRange;
        }
        let u = self.u(f);
        if u < -1.0 - U_SLACK {
            MapHeight::BelowRange
        } else if u > 1.0 + U_SLACK {
            MapHeight::AboveRange
        } else {
            MapHeight::Height(self.poly(u.clamp(-1.0, 1.0)))
        }
    }
    /// Frequency at height `h` (bisection on the monotonic map); `None`
    /// outside the calibrated heights.
    pub fn freq_at(&self, h: f64) -> Option<f64> {
        let (mut lo, mut hi) = (-1.0f64, 1.0f64);
        if !(self.poly(lo) <= h && h <= self.poly(hi)) {
            return None;
        }
        for _ in 0..100 {
            let mid = 0.5 * (lo + hi);
            if self.poly(mid) < h {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let u = 0.5 * (lo + hi);
        let (a, b) = (1.0 / self.f_hi, 1.0 / self.f_lo);
        let inv = (u * (b - a) + a + b) / 2.0;
        Some(1.0 / inv)
    }

    /// Fit a map to `points` (height mm, frequency Hz). Refused: too few
    /// points, a range that does not reach [`FIT_MAX_LOW`] and
    /// [`FIT_MIN_HIGH`], RMS above [`FIT_MAX_RMS`], a map that is not
    /// strictly increasing in `1/f` (frequency must fall as the height
    /// rises). Warnings (second value): small frequency spread.
    pub fn fit(points: &[(f64, f64)], settings: String) -> Result<(FreqMap, Vec<String>), String> {
        let n = FIT_DEGREE + 1;
        if points.len() < 3 * n {
            return Err(format!(
                "{} calibration points, at least {} needed",
                points.len(),
                3 * n
            ));
        }
        if points
            .iter()
            .any(|&(h, f)| !(h.is_finite() && f.is_finite() && f > 0.0))
        {
            return Err("a calibration point is not a finite number".into());
        }
        let h_lo = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let h_hi = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let f_lo = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let f_hi = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        if h_lo > FIT_MAX_LOW || h_hi < FIT_MIN_HIGH {
            return Err(format!(
                "calibrated heights {h_lo:.3}..{h_hi:.3} mm: they must reach down to {FIT_MAX_LOW} mm and up to {FIT_MIN_HIGH} mm"
            ));
        }
        if f_hi <= f_lo {
            return Err("the eddy probe frequency did not change over the calibration: is the coil over the bed?".into());
        }
        let mut m = FreqMap {
            f_lo,
            f_hi,
            h_lo,
            h_hi,
            coeffs: vec![0.0; n],
            rms: 0.0,
            max_residual: 0.0,
            points: points.to_vec(),
            settings,
        };
        // Least squares by Householder QR of the Chebyshev design matrix
        // (u in [-1, 1]); no normal equations, so the condition number is
        // not squared. Refused if R is near singular.
        m.coeffs = lstsq_qr(
            points.iter().map(|&(_, f)| cheb(m.u(f), n)).collect(),
            points.iter().map(|&(h, _)| h).collect(),
        )?;
        let mut ss = 0.0;
        let mut worst = 0.0f64;
        for &(h, f) in points {
            let r = m.poly(m.u(f)) - h;
            ss += r * r;
            worst = worst.max(r.abs());
        }
        m.rms = (ss / points.len() as f64).sqrt();
        m.max_residual = worst;
        if m.rms.is_nan() || m.rms > FIT_MAX_RMS {
            return Err(format!(
                "fit RMS residual {:.4} mm is above {FIT_MAX_RMS} mm (largest {:.4} mm): noisy readings, a coil not over the bed, or motion during sampling",
                m.rms, m.max_residual
            ));
        }
        // Strictly increasing in u: the derivative P'(u) positive on a fine
        // grid (20 000 intervals) and the values strictly increasing. A
        // degree-9 derivative changes sign at most 8 times, each sign
        // change between two grid points would need a root pair closer
        // than 1e-4 in u, which a fit of points 0.1 mm apart does not make.
        let grid = 20_000;
        let dc = cheb_derivative(&m.coeffs);
        let mut prev = m.poly(-1.0);
        for i in 0..=grid {
            let u = -1.0 + 2.0 * f64::from(i) / f64::from(grid);
            let v = m.poly(u);
            let slope: f64 = cheb(u, dc.len()).iter().zip(&dc).map(|(t, c)| t * c).sum();
            if v.is_nan() || (i > 0 && v <= prev) || slope.is_nan() || slope <= 0.0 {
                return Err(format!(
                    "the fitted map is not monotonic (height must fall as the frequency rises) near {:.0} Hz: re-run the calibration",
                    1.0 / ((u * (1.0 / f_lo - 1.0 / f_hi) + 1.0 / f_hi + 1.0 / f_lo) / 2.0)
                ));
            }
            prev = v;
        }
        let mut warn = Vec::new();
        let spread = (f_hi - f_lo) / f_lo;
        if spread < FIT_MIN_SPREAD {
            warn.push(format!(
                "frequency spread {:.3} % is below {:.1} %: the coil may be too high or the drive current wrong",
                spread * 100.0,
                FIT_MIN_SPREAD * 100.0
            ));
        }
        Ok((m, warn))
    }

    /// The saved data block of this calibration for `probe`
    /// (`crate::saved_data::save`): the probe's node, guarded by
    /// `depends-on` it with the chip settings the config writes, holding
    /// the `calibration` block.
    pub fn saved_block(&self, probe: &EddyProbeConfig) -> String {
        use std::fmt::Write as _;
        let mut node = KdlNode::new("eddy-probe");
        node.push(kiseki_kdl::kdl::KdlEntry::new(probe.name.clone()));
        let id = kiseki_kdl::effective::plain(&node);
        let mut s = format!("{id} {{\n    depends-on {id}");
        if probe.chip_settings.is_empty() {
            s.push('\n');
        } else {
            s.push_str(" {\n");
            for c in &probe.chip_settings {
                let _ = writeln!(s, "        {c}");
            }
            s.push_str("    }\n");
        }
        s.push_str("    calibration {\n");
        let mut settings = KdlNode::new("settings");
        settings.push(kiseki_kdl::kdl::KdlEntry::new(self.settings.clone()));
        let _ = writeln!(s, "        {}", kiseki_kdl::effective::plain(&settings));
        let _ = writeln!(s, "        frequency-range {:?} {:?}", self.f_lo, self.f_hi);
        let _ = writeln!(s, "        height-range {:?} {:?}", self.h_lo, self.h_hi);
        s.push_str("        coefficients");
        for c in &self.coeffs {
            let _ = write!(s, " {c:?}");
        }
        s.push('\n');
        let _ = writeln!(s, "        rms {:?}", self.rms);
        let _ = writeln!(s, "        max-residual {:?}", self.max_residual);
        for (h, f) in &self.points {
            let _ = writeln!(s, "        point {h:?} {f:?}");
        }
        s.push_str("    }\n}\n");
        s
    }
}

/// T0(u)..T(n-1)(u).
/// Least squares `min |A c - y|` by Householder QR (`a`: rows of the
/// design matrix). Refused when R's diagonal spans more than 1e10 (the
/// points do not determine the fit).
#[allow(clippy::needless_range_loop)] // column-wise Householder updates
fn lstsq_qr(mut a: Vec<Vec<f64>>, mut y: Vec<f64>) -> Result<Vec<f64>, String> {
    let rows = a.len();
    let n = a.first().map_or(0, Vec::len);
    if rows < n || n == 0 {
        return Err("the calibration points do not determine a fit".into());
    }
    for k in 0..n {
        let norm = (k..rows).map(|i| a[i][k] * a[i][k]).sum::<f64>().sqrt();
        if norm.is_nan() || norm <= 0.0 {
            return Err("the calibration points do not determine a fit".into());
        }
        let alpha = if a[k][k] > 0.0 { -norm } else { norm };
        let mut v: Vec<f64> = (k..rows).map(|i| a[i][k]).collect();
        v[0] -= alpha;
        let vv: f64 = v.iter().map(|x| x * x).sum();
        if vv > 0.0 {
            for j in k..n {
                let d: f64 = (k..rows).map(|i| v[i - k] * a[i][j]).sum::<f64>() * 2.0 / vv;
                for i in k..rows {
                    a[i][j] -= d * v[i - k];
                }
            }
            let d: f64 = (k..rows).map(|i| v[i - k] * y[i]).sum::<f64>() * 2.0 / vv;
            for i in k..rows {
                y[i] -= d * v[i - k];
            }
        }
    }
    let diag: Vec<f64> = (0..n).map(|i| a[i][i].abs()).collect();
    let (lo, hi) = diag
        .iter()
        .fold((f64::INFINITY, 0.0f64), |(l, h), &d| (l.min(d), h.max(d)));
    if !(lo > 0.0 && hi / lo < 1e10) {
        return Err(format!(
            "the calibration points do not determine a fit (ill-conditioned, R diagonal ratio {:.1e})",
            hi / lo
        ));
    }
    let mut c = vec![0.0; n];
    for i in (0..n).rev() {
        let s: f64 = (i + 1..n).map(|j| a[i][j] * c[j]).sum();
        c[i] = (y[i] - s) / a[i][i];
    }
    Ok(c)
}

/// Chebyshev coefficients of the derivative of the series `c`.
fn cheb_derivative(c: &[f64]) -> Vec<f64> {
    let n = c.len();
    if n < 2 {
        return vec![0.0];
    }
    // D_{n-1} = D_n = 0, D_{k-1} = D_{k+1} + 2 k c_k, then D_0 halved.
    let mut e = vec![0.0; n + 1];
    for k in (1..n).rev() {
        e[k - 1] = e[k + 1] + 2.0 * k as f64 * c[k];
    }
    e[0] *= 0.5;
    e.truncate(n - 1);
    e
}

fn cheb(u: f64, n: usize) -> Vec<f64> {
    let mut t = vec![1.0f64; n];
    if n > 1 {
        t[1] = u;
    }
    for i in 2..n {
        t[i] = 2.0 * u * t[i - 1] - t[i - 2];
    }
    t
}

fn nums(ctx: &mut Ctx<'_>, c: &KdlNode, n: Option<usize>) -> Option<Vec<f64>> {
    shape(ctx, c, usize::MAX, &[], false);
    let v: Vec<f64> = args(c).filter_map(|e| v_finite(ctx, e)).collect();
    if v.len() != args(c).count() || n.is_some_and(|n| n != v.len()) {
        ctx.err(
            c.span().offset(),
            format!("`{}`: wrong values", c.name().value()),
        );
        return None;
    }
    Some(v)
}

/// A probe's `calibration` block (saved data, written by the calibration
/// run): the map, `Some(None)` without a block (not calibrated, whatever
/// a lower layer has), or `None` after an error.
fn calibration_node(ctx: &mut Ctx<'_>, node: &KdlNode) -> Option<Option<FreqMap>> {
    if node.entries().iter().any(|e| e.name().is_none()) {
        ctx.err_help(
            node.span().offset(),
            "`calibration \"<file>\"` was removed: the eddy probe calibration is saved in the config's saved data (`<printer>.saved-data.kdl`)",
            Some("delete this line and calibrate again (`ks eddy start`)"),
        );
        return None;
    }
    shape(ctx, node, 0, &[], true);
    if node.children().is_none() {
        return Some(None);
    }
    let mut settings = None;
    let (mut fr, mut hr, mut co, mut rms, mut mr) = (None, None, None, None, None);
    let mut pts = Vec::new();
    let mut seen = Vec::new();
    for c in children(node) {
        if c.name().value() == "point" {
            if let Some(x) = nums(ctx, c, Some(2)) {
                pts.push((x[0], x[1]));
            }
            continue;
        }
        if !once(ctx, &mut seen, c) {
            continue;
        }
        match c.name().value() {
            "settings" => settings = child_str(ctx, c),
            "frequency-range" => fr = nums(ctx, c, Some(2)),
            "height-range" => hr = nums(ctx, c, Some(2)),
            "coefficients" => co = nums(ctx, c, Some(FIT_DEGREE + 1)),
            "rms" => rms = nums(ctx, c, Some(1)),
            "max-residual" => mr = nums(ctx, c, Some(1)),
            _ => unknown_child(ctx, "calibration", c, CALIBRATION_CHILDREN),
        }
    }
    let (Some(settings), Some(fr), Some(hr), Some(co), Some(rms), Some(mr)) =
        (settings, fr, hr, co, rms, mr)
    else {
        ctx.err_help(
            node.span().offset(),
            "incomplete eddy probe calibration (it needs settings, frequency-range, height-range, coefficients, rms, max-residual)",
            Some("delete the block and calibrate again (`ks eddy start`)"),
        );
        return None;
    };
    if !(fr[0] > 0.0 && fr[1] > fr[0] && hr[1] > hr[0]) {
        ctx.err(node.span().offset(), "bad frequency or height range");
        return None;
    }
    let m = FreqMap {
        f_lo: fr[0],
        f_hi: fr[1],
        h_lo: hr[0],
        h_hi: hr[1],
        coeffs: co,
        rms: rms[0],
        max_residual: mr[0],
        points: pts,
        settings,
    };
    // The same monotonic check as the fit: a damaged block is refused.
    let mut prev = m.poly(-1.0);
    for i in 1..=2000 {
        let v = m.poly(-1.0 + f64::from(i) / 1000.0);
        if v.is_nan() || v <= prev {
            ctx.err_help(
                node.span().offset(),
                "the saved eddy probe map is not monotonic",
                Some("delete the block and calibrate again (`ks eddy start`)"),
            );
            return None;
        }
        prev = v;
    }
    Some(Some(m))
}

// ------------------------------------------------------------------ raw

/// `eddy probe` as written.
#[derive(Clone, Debug)]
pub(crate) struct RawEddyProbe {
    name: String,
    /// The board `i2c-bus` the probe is on, from a board probe (`from=`,
    /// merged at resolve).
    board_bus: Option<Ref>,
    /// `bus="<printer i2c-bus>"`.
    bus: Option<(String, Origin)>,
    /// `from="<device>:<board probe>"`: the board's eddy-probe node gives the
    /// bus and its children (merged at resolve, [`merge_board_probe`]).
    from: Option<Ref>,
    /// Children the printer node wrote (they replace the board's).
    given: Vec<String>,
    chip: Option<(u8, u8)>,
    clock: Option<(ClockSource, Option<f64>)>,
    far_status: u16,
    fin_divider: u16,
    fref_divider: u16,
    drive_current: u8,
    sample_rate: f64,
    settle_us: f64,
    deglitch: u8,
    trigger_samples: u8,
    offset: (f64, f64),
    trigger_height: f64,
    safe_start: f64,
    tap: Option<crate::eddy_tap::TapConfig>,
    max_approach: Option<f64>,
    calibration_xy: Option<(f64, f64)>,
    /// The calibration (`calibration { ... }`, from the saved data or an
    /// overlay), and where it is written.
    calibration: Option<(FreqMap, Origin)>,
    /// The chip settings as written ([`EddyProbeConfig::chip_settings`]).
    chip_settings: Vec<String>,
    calibrate: CalibrateConfig,
    pub(crate) origin: Origin,
    /// Where each value of the printer node was written (checks after the
    /// parse report there; a board probe's own values are at the node).
    spots: kiseki_kdl::Spots,
}

pub(crate) fn int_child(ctx: &mut Ctx<'_>, c: &KdlNode, lo: i128, hi: i128) -> Option<i128> {
    shape(ctx, c, 1, &[], false);
    let v = arg(ctx, c, 0, "an integer").and_then(|e| v_int::<i128>(ctx, e))?;
    if !(lo..=hi).contains(&v) {
        ctx.err(
            c.span().offset(),
            format!("`{}` {v} is outside {lo}..={hi}", c.name().value()),
        );
        return None;
    }
    Some(v)
}

impl RawEddyProbe {
    /// A probe with nothing set but its name: the defaults of every child.
    fn empty(name: String, origin: Origin) -> RawEddyProbe {
        RawEddyProbe {
            name,
            board_bus: None,
            bus: None,
            from: None,
            given: Vec::new(),
            chip: None,
            clock: None,
            far_status: kiseki_proto::EDDY_PROBE_STATUS_AHE,
            fin_divider: 2,
            fref_divider: 1,
            drive_current: 15,
            sample_rate: 250.0,
            settle_us: 1000.0,
            deglitch: 5,
            trigger_samples: 1,
            offset: (0.0, 0.0),
            trigger_height: 2.0,
            safe_start: 1.0,
            max_approach: None,
            calibration_xy: None,
            calibration: None,
            chip_settings: Vec::new(),
            calibrate: CalibrateConfig::default(),
            tap: None,
            origin,
            spots: kiseki_kdl::Spots::default(),
        }
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

/// The node as a firmware build reads it: the I2C bus (`bus=` or the
/// board probe's by `from=`), nothing else. Every other child
/// is skipped unread (the whole config is not needed to build the image, and
/// the measured values may still be PLACEHOLDERs), so this is not a check of
/// the node: the full load is.
pub(crate) fn eddy_probe_bus_only(
    ctx: &mut Ctx<'_>,
    node: &KdlNode,
    name: String,
) -> Option<RawEddyProbe> {
    eddy_probe_node(ctx, node, name, true)
}

pub(crate) fn eddy_probe(ctx: &mut Ctx<'_>, node: &KdlNode, name: String) -> Option<RawEddyProbe> {
    eddy_probe_node(ctx, node, name, false)
}

fn eddy_probe_node(
    ctx: &mut Ctx<'_>,
    node: &KdlNode,
    name: String,
    bus_only: bool,
) -> Option<RawEddyProbe> {
    let from = prop(node, "from").and_then(|e| parse::reference(ctx, e));
    let bus = prop(node, "bus").and_then(|e| {
        let o = ctx.origin(e.span().offset());
        v_str(ctx, e).map(|s| (s, o))
    });
    let off = node.span().offset();
    let mut ok = true;
    // The bus used to be given on the probe (ksk-i5di, PROPOSED: one way
    // per thing): `sensor=`, `scl=`/`sda=` are refused with the new form.
    let old: Vec<&str> = ["sensor", "scl", "sda"]
        .into_iter()
        .filter(|k| prop(node, k).is_some())
        .collect();
    if !old.is_empty() {
        // The help spells out the declaration from what the node says.
        let given = |k: &str| {
            prop(node, k)
                .and_then(|e| e.value().as_string())
                .map(str::to_owned)
        };
        let help = if let Some(from) = given("from") {
            let dev = from.split(':').next().unwrap_or("<device>");
            format!(
                "drop them: declare the board probe's bus, `i2c-bus \"{name}\" from=\"{dev}:<board i2c-bus>\"`, and write `eddy-probe \"{name}\" from=\"{from}\" bus=\"{name}\"`"
            )
        } else if let Some(sensor) = given("sensor") {
            format!(
                "declare the board bus and name it: `i2c-bus \"{name}\" from=\"{sensor}\"` and `eddy-probe \"{name}\" bus=\"{name}\"` (`from=` there takes a board i2c-bus; a board's own probe is `eddy-probe ... from=` with `bus=` naming its declared bus)"
            )
        } else {
            let pin = |k| given(k).unwrap_or_else(|| "<device>:<pin>".into());
            format!(
                "declare the bus on its pins and name it: `i2c-bus \"{name}\" scl=\"{}\" sda=\"{}\"` and `eddy-probe \"{name}\" bus=\"{name}\"` (`speed-khz` and `internal-pull-ups` go in the `i2c-bus`)",
                pin("scl"),
                pin("sda")
            )
        };
        ctx.err_help(
            off,
            format!(
                "eddy probe `{name}`: {} moved to an `i2c-bus` node",
                old.iter()
                    .map(|k| format!("`{k}=`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
            Some(&help),
        );
        ok = false;
    } else {
        // The bus is always a declared `i2c-bus` (user decision 2026-12-08),
        // a board probe's (`from=`) too: without `bus=` a board probe's
        // bus is named in the error at resolve (`merge_board_probe`), where
        // the board is known.
        if prop(node, "from").is_none() && prop(node, "bus").is_none() {
            ctx.err_help(
                off,
                format!("eddy probe `{name}` needs its I2C bus: `bus=\"<printer i2c-bus>\"`"),
                Some("declare the bus and name it: e.g. `i2c-bus \"probe\" scl=\"main:EXP1.8\" sda=\"main:EXP1.6\"` with `eddy-probe \"eddy\" bus=\"probe\"`; a board's own probe (board mode: the one the board file declares) is `from=\"main:LDC\"` with `bus=` naming its declared bus (`i2c-bus \"ldc-i2c\" from=\"main:LDC-I2C-BUS\"`), which a `--config-node` eddy-probe of the same name needs to override its children (board mode drops the generated probe when you write one)"),
            );
            ok = false;
        }
    }
    let mut p = RawEddyProbe::empty(name, ctx.origin(off));
    p.spots = kiseki_kdl::Spots::new(ctx, node);
    p.from = from;
    p.bus = bus;
    let mut seen = Vec::new();
    for c in children(node) {
        if !once(ctx, &mut seen, c) {
            continue;
        }
        p.given.push(c.name().value().to_string());
        // The saved calibration: the printer node's own (a board probe has
        // none, `apply_child` refuses it there).
        if c.name().value() == "calibration" {
            if !bus_only {
                match calibration_node(ctx, c) {
                    Some(m) => {
                        p.calibration = m.map(|m| (m, ctx.origin(c.span().offset())));
                    }
                    None => ok = false,
                }
            }
            continue;
        }
        if CHIP_SETTINGS.contains(&c.name().value()) {
            p.chip_settings.push(kiseki_kdl::effective::plain(c));
        }
        ok &= apply_child(ctx, c, &mut p, bus_only);
    }
    if p.chip.is_none() && !bus_only && p.from.is_none() {
        ctx.err_help(
            ctx.missing_at(node, "chip"),
            format!("eddy probe `{}` needs `chip`", p.name),
            Some("add `chip \"ldc1612\" address=0x2a`"),
        );
        ok = false;
    }
    ok.then_some(p)
}

/// One child of an eddy-probe node into `p`. With `bus_only` (a firmware
/// build: the bus is all it needs, and that is on the node line), every
/// child is checked by name only. False on a
/// problem (reported in `ctx`).
fn apply_child(ctx: &mut Ctx<'_>, c: &KdlNode, p: &mut RawEddyProbe, bus_only: bool) -> bool {
    if matches!(c.name().value(), "i2c-khz" | "i2c-internal-pull-ups") {
        let new = if c.name().value() == "i2c-khz" {
            "speed-khz"
        } else {
            "internal-pull-ups"
        };
        ctx.err_help(
            c.name().span().offset(),
            format!("`{}` moved to the bus", c.name().value()),
            Some(format!(
                "write `{new}` on the probe's `i2c-bus` node (a board's bus is overridden with `i2c-bus \"<bus>\" from=\"<device>:<board i2c-bus>\" {{ {new} ... }}`)"
            )),
        );
        return false;
    }
    if bus_only {
        // Values stay unread (they may be PLACEHOLDERs), but the NAME is
        // checked against the node's full set, so `i2c-khtz` is refused.
        if !EDDY_PROBE_CHILDREN
            .split(", ")
            .any(|k| k == c.name().value())
        {
            unknown_child(ctx, "eddy-probe", c, EDDY_PROBE_CHILDREN);
            return false;
        }
        return true;
    }
    let r: Option<()> = (|| {
        match c.name().value() {
            "chip" => {
                shape(ctx, c, 1, &["address", "channel"], false);
                if let Some(e) = c.entries().iter().find(|e| e.name().is_none()) {
                    recorder::enumeration(ctx, e, vec!["ldc1612".into()]);
                }
                let kind = str_arg(ctx, c, 0, "the chip (\"ldc1612\")")?;
                if kind != "ldc1612" {
                    ctx.err(
                        c.span().offset(),
                        format!("chip `{kind}`: only \"ldc1612\" is supported"),
                    );
                    return None;
                }
                let address = match prop(c, "address") {
                    None => 0x2A,
                    Some(e) => v_int::<u8>(ctx, e)?,
                };
                if address != 0x2A && address != 0x2B {
                    ctx.err(c.span().offset(), format!("address 0x{address:02x}: the LDC1612 answers at 0x2a (ADDR low) or 0x2b (ADDR high)"));
                    return None;
                }
                let channel = match prop(c, "channel") {
                    None => 0,
                    Some(e) => v_int::<u8>(ctx, e)?,
                };
                if channel > 1 {
                    ctx.err(c.span().offset(), "channel 0 or 1");
                    return None;
                }
                p.chip = Some((address, channel));
            }
            "reference-clock" => {
                shape(ctx, c, 1, &["hz"], false);
                let e = arg(ctx, c, 0, "\"external\" or \"internal\"")?;
                let src = v_enum(
                    ctx,
                    e,
                    &[
                        ("external", ClockSource::External),
                        ("internal", ClockSource::Internal),
                    ],
                )?;
                let hz = match prop(c, "hz") {
                    None => None,
                    Some(e) => Some(v_finite(ctx, e)?),
                };
                p.clock = Some((src, hz));
            }
            "far-flags" => {
                shape(ctx, c, usize::MAX, &[], false);
                let mut m = 0u16;
                for (i, e) in c.entries().iter().enumerate() {
                    recorder::enumeration(ctx, e, vec!["amplitude-high".into()]);
                    let name = str_arg(ctx, c, i, "a chip flag name")?;
                    match name.as_str() {
                        "amplitude-high" => m |= kiseki_proto::EDDY_PROBE_STATUS_AHE,
                        "under-range" | "over-range" | "watchdog" | "amplitude-low"
                        | "zero-count" => {
                            ctx.err_help(
                                c.span().offset(),
                                format!("far-flags `{name}`: this flag stays fatal (it invalidates the conversion or means the coil is damped, not far)"),
                                Some("only \"amplitude-high\" may be tolerated as far (docs/eddy-probe.md, \"Chip error flags\")"),
                            );
                            return None;
                        }
                        _ => {
                            ctx.err(
                                c.span().offset(),
                                format!("far-flags `{name}`: unknown flag (only \"amplitude-high\" may be tolerated)"),
                            );
                            return None;
                        }
                    }
                }
                p.far_status = m;
            }
            "fin-divider" => p.fin_divider = int_child(ctx, c, 1, 15)? as u16,
            "fref-divider" => p.fref_divider = int_child(ctx, c, 1, 1023)? as u16,
            "drive-current" => p.drive_current = int_child(ctx, c, 0, 31)? as u8,
            "sample-rate" => p.sample_rate = ranged(ctx, c, 10.0, 2000.0)?,
            "settle-us" => p.settle_us = ranged(ctx, c, 1.0, 100_000.0)?,
            "deglitch" => {
                shape(ctx, c, 1, &[], false);
                let e = arg(ctx, c, 0, "the deglitch filter")?;
                p.deglitch = v_enum(
                    ctx,
                    e,
                    &[("1mhz", 1u8), ("3.3mhz", 4), ("10mhz", 5), ("33mhz", 7)],
                )?;
            }
            "trigger-samples" => {
                p.trigger_samples =
                    int_child(ctx, c, 1, i128::from(kiseki_proto::EDDY_PROBE_MAX_COUNT))? as u8;
            }
            "offset" => {
                shape(ctx, c, 0, &["x", "y"], false);
                let x = prop(c, "x").map_or(Some(0.0), |e| v_finite(ctx, e))?;
                let y = prop(c, "y").map_or(Some(0.0), |e| v_finite(ctx, e))?;
                p.offset = (x, y);
            }
            "home-trigger-height" => {
                p.trigger_height = ranged(ctx, c, EDDY_PROBE_LOWEST_TRIGGER_HEIGHT, 10.0)?;
            }
            "safe-start-offset" => p.safe_start = ranged(ctx, c, 0.1, 10.0)?,
            "home-max-approach" => p.max_approach = Some(ranged(ctx, c, 1.0, 1000.0)?),
            "calibration-xy" => {
                shape(ctx, c, 2, &[], false);
                let x = arg(ctx, c, 0, "X").and_then(|e| v_finite(ctx, e))?;
                let y = arg(ctx, c, 1, "Y").and_then(|e| v_finite(ctx, e))?;
                p.calibration_xy = Some((x, y));
            }
            "calibrate" => {
                shape(ctx, c, 0, &[], true);
                let mut seen2 = Vec::new();
                let mut good = true;
                for k in children(c) {
                    if !once(ctx, &mut seen2, k) {
                        continue;
                    }
                    let v = match k.name().value() {
                        "height" => ranged(ctx, k, FIT_MIN_HIGH, 20.0),
                        "step" => ranged(ctx, k, 0.01, 1.0),
                        "settle-ms" => ranged(ctx, k, 0.0, 5000.0),
                        "dwell-ms" => ranged(ctx, k, 20.0, 5000.0),
                        "speed" => ranged(ctx, k, 0.1, 5.0),
                        "max-descent" => {
                            ctx.err(
                                k.span().offset(),
                                "`max-descent` was removed in 2026-12 with force-move (ksk-nbu7); delete this line",
                            );
                            None
                        }
                        _ => {
                            unknown_child(ctx, "calibrate", k, CALIBRATE_CHILDREN);
                            None
                        }
                    };
                    let Some(v) = v else {
                        good = false;
                        continue;
                    };
                    let cc = &mut p.calibrate;
                    match k.name().value() {
                        "height" => cc.height = v,
                        "step" => cc.step = v,
                        "settle-ms" => cc.settle_ms = v,
                        "dwell-ms" => cc.dwell_ms = v,
                        _ => cc.speed = v,
                    }
                }
                if !good {
                    return None;
                }
            }
            "tap" => p.tap = Some(crate::eddy_tap::parse(ctx, c)?),
            _ => {
                unknown_child(ctx, "eddy-probe", c, EDDY_PROBE_CHILDREN);
                return None;
            }
        }
        Some(())
    })();
    r.is_some()
}

/// `from="<device>:<board probe>"`: the board's eddy-probe node merged into
/// the printer's (decided 2026-12-02): the probe's `bus=` must be the
/// printer `i2c-bus` declared on the board probe's bus (checked in
/// [`resolve_bus`]; no `bus=` is an error here naming the declaration),
/// and every board child the
/// printer node did not write is read by the same parser, its diagnostics
/// at the board file's line. A printer child replaces the board child of
/// the same name whole. With `bus_only`, the children are checked by name
/// only. Without `from=`, nothing happens. False on a problem (in `e`).
pub(crate) fn merge_board_probe(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    r: &mut RawEddyProbe,
    bus_only: bool,
    e: &mut Errs,
) -> bool {
    let Some(from) = r.from.clone() else {
        return true;
    };
    let Some(d) = find_dev(e, &from) else {
        return false;
    };
    let b = &devices[d].board;
    let Some(bp) = b.eddy_probes.iter().find(|p| p.name == from.resource) else {
        let names: Vec<&str> = b.eddy_probes.iter().map(|p| p.name.as_str()).collect();
        e.at(
            &from.origin,
            format!(
                "eddy probe `{}`: board `{}` has no eddy-probe `{}`{}",
                r.name, b.id, from.resource, b.found(&from.resource)
            ),
            Some(if names.is_empty() {
                format!(
                    "board `{}` declares no eddy probe; wire one on a printer bus: `i2c-bus \"<bus>\" from=\"{}:<board i2c-bus>\"` (or `scl=`/`sda=` pins) and `eddy-probe \"<name>\" bus=\"<bus>\"`",
                    b.id, from.device
                )
            } else {
                format!(
                    "{}board eddy probes: {}",
                    did_you_mean(&from.resource, names.iter().copied()),
                    names.join(", ")
                )
            }),
        );
        return false;
    };
    r.board_bus = Some(Ref {
        device: from.device.clone(),
        resource: bp.bus.clone(),
        origin: from.origin.clone(),
    });
    let mut ctx = Ctx::with_map(bp.source.map.clone());
    let mut ok = true;
    for c in children(&bp.source.node) {
        let name = c.name().value();
        if r.given.iter().any(|g| g == name)
            || kiseki_board::model::BOARD_EDDY_PROBE_WIRING.contains(&name)
        {
            continue;
        }
        ok &= apply_child(&mut ctx, c, r, bus_only);
    }
    e.0.append(&mut ctx.errors);
    if ok && !bus_only && r.chip.is_none() {
        e.at(
            &r.origin,
            format!(
                "eddy probe `{}` needs `chip` (neither the printer node nor board `{}`'s eddy-probe `{}` gives it)",
                r.name, b.id, bp.name
            ),
            Some("add `chip \"ldc1612\" address=0x2a`".into()),
        );
        ok = false;
    }
    if r.bus.is_none() {
        // Naming a board bus through the board probe is not a declaration:
        // the device opens a bus only when the config declares it (user
        // decision 2026-12-08).
        // The suggested printer-config name: the board's, lower case,
        // without the board files' `-BUS` suffix (`LDC-I2C-BUS` -> `ldc-i2c`;
        // a name that is only the suffix stays whole).
        let bus = bp.bus.to_ascii_lowercase();
        let bus = match bus.strip_suffix("-bus") {
            Some(b) if !b.is_empty() => b,
            _ => &bus,
        };
        e.at(
            &r.origin,
            format!(
                "eddy probe `{}`: board `{}`'s eddy-probe `{}` is on board i2c-bus `{}`, which the config does not declare: the device opens an I2C bus only when the config declares it",
                r.name, b.id, bp.name, bp.bus
            ),
            Some(format!(
                "declare the bus and name it on the probe: `i2c-bus \"{bus}\" from=\"{}:{}\"` and `eddy-probe \"{}\" from=\"{}:{}\" bus=\"{bus}\"`",
                from.device, bp.bus, r.name, from.device, bp.name
            )),
        );
        ok = false;
    }
    ok
}

/// The reference `board`'s MCU puts out for an eddy probe on `bus`: the
/// `clock-out` of the board's eddy probe, unless the probe is on another bus
/// of the board.
fn board_clock_out<'a>(
    board: &'a kiseki_board::Board,
    bus: &EddyProbeBusConfig,
) -> Option<&'a kiseki_board::model::ClockOut> {
    let p = board.eddy_probes.first()?;
    match bus {
        EddyProbeBusConfig::Board { name, .. } if *name != p.bus => None,
        _ => p.clock_out.as_ref(),
    }
}

/// Reads a board's eddy-probe nodes with the printer config's parser,
/// merged with nothing (`ks-device board check`): a bad value in a board
/// file is found without a printer config. Problems as diagnostics at the
/// board file's lines; empty when every probe reads.
pub fn check_board_probes(board: &kiseki_board::Board) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for bp in &board.eddy_probes {
        let mut ctx = Ctx::with_map(bp.source.map.clone());
        let mut p =
            RawEddyProbe::empty(bp.name.clone(), ctx.origin(bp.source.node.span().offset()));
        let wiring = kiseki_board::model::BOARD_EDDY_PROBE_WIRING;
        for c in children(&bp.source.node) {
            if !wiring.contains(&c.name().value()) {
                apply_child(&mut ctx, c, &mut p, false);
            }
        }
        if let (Some(out), Some((ClockSource::External, Some(hz)))) = (&bp.clock_out, p.clock)
            && hz != f64::from(out.hz)
        {
            ctx.err(
                bp.source.node.span().offset(),
                format!(
                    "eddy-probe `{}`: `reference-clock` is {hz} Hz, its `clock-out` {} Hz",
                    bp.name, out.hz
                ),
            );
        }
        out.append(&mut ctx.errors);
    }
    out
}

// ------------------------------------------------------------------ resolve

/// The I2C bus an eddy probe is on, against the devices and the printer's
/// resolved `i2c-bus` nodes: its device index, the wiring, the clock and
/// pull-ups and the pins as written (a bus on pins). Claims the two MCU
/// pins for the probe. Shared by the full resolve and by a firmware build,
/// which needs nothing else of the node.
pub(crate) fn resolve_bus(
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    buses: &[crate::i2c_bus::I2cBus],
    r: &RawEddyProbe,
    e: &mut Errs,
) -> Option<ProbeBus> {
    let user = format!("eddy probe `{}`", r.name);
    let (name, origin) = r.bus.as_ref()?;
    let Some(b) = buses.iter().find(|b| b.name == *name) else {
        let names: Vec<&str> = buses.iter().map(|b| b.name.as_str()).collect();
        e.at(
            origin,
            format!("eddy probe `{}`: no i2c-bus `{name}` in the printer config{}", r.name, e.found(name, "i2c-bus")),
            Some(format!(
                "{}define it: `i2c-bus \"{name}\" scl=\"<device>:<pin>\" sda=\"<device>:<pin>\"` or `i2c-bus \"{name}\" from=\"<device>:<board i2c-bus>\"`{}",
                did_you_mean(name, names.iter().copied()),
                if names.is_empty() {
                    String::new()
                } else {
                    format!(" (printer i2c buses: {})", names.join(", "))
                }
            )),
        );
        return None;
    };
    // A board probe (`from=`) is wired to its board bus: the declared bus
    // must be that one.
    if let Some(s) = &r.board_bus {
        let d = find_dev(e, s)?;
        if b.board_bus.as_ref() != Some(&(d, s.resource.clone())) {
            e.at(
                origin,
                format!(
                    "eddy probe `{}`: i2c-bus `{name}` is not the bus the board's probe is on (board i2c-bus `{}` of device `{}`)",
                    r.name, s.resource, s.device
                ),
                Some(format!(
                    "declare that bus: `i2c-bus \"{name}\" from=\"{}:{}\"`",
                    s.device, s.resource
                )),
            );
            return None;
        }
    }
    let pb = ProbeBus {
        device: b.device,
        bus: b.bus.clone(),
        i2c_khz: b.speed_khz,
        internal_pull_ups: b.internal_pull_ups,
        pin_refs: b.pin_refs.clone(),
    };
    let (scl, sda) = match &pb.bus {
        EddyProbeBusConfig::Board { scl, sda, .. } | EddyProbeBusConfig::Pins { scl, sda } => {
            (scl.clone(), sda.clone())
        }
    };
    claim(e, origin, pb.device, &scl, format!("{user} scl"));
    claim(e, origin, pb.device, &sda, format!("{user} sda"));
    Some(pb)
}

/// What [`resolve_bus`] gives.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProbeBus {
    pub device: usize,
    pub bus: EddyProbeBusConfig,
    pub i2c_khz: u16,
    pub internal_pull_ups: bool,
    pub pin_refs: Option<(String, String)>,
}

/// Resolve the eddy probe (at most one) against the devices; checks the
/// derived register values; takes the saved calibration.
#[allow(clippy::too_many_arguments)] // the resolver context, as for the other nodes, plus the buses
pub(crate) fn resolve(
    devices: &[crate::DeviceConfig],
    find_dev: &mut dyn FnMut(&mut Errs, &Ref) -> Option<usize>,
    claim: &mut dyn FnMut(&mut Errs, &Origin, usize, &str, String),
    buses: &[crate::i2c_bus::I2cBus],
    raw: Vec<RawEddyProbe>,
    config_file: &Path,
    saved_data: &Path,
    e: &mut Errs,
    warnings: &mut Vec<Diagnostic>,
) -> Option<EddyProbeConfig> {
    let mut out = None;
    for (i, mut r) in raw.into_iter().enumerate() {
        if i > 0 {
            e.at(&r.origin, "only one `eddy probe` is supported", None);
            continue;
        }
        if !merge_board_probe(devices, find_dev, &mut r, false, e) {
            continue;
        }
        let Some(pb) = resolve_bus(find_dev, claim, buses, &r, e) else {
            continue;
        };
        let (device, bus) = (pb.device, pb.bus.clone());
        let (address, channel) = r.chip.unwrap_or((0x2A, 0));
        let Some(clock) = r.clock else {
            // No default: coil boards differ (12 MHz, 40 MHz, none), and a
            // wrong clock silently breaks the f_IN < f_REF / 4 check.
            e.at(
                r.spots.at(&["reference-clock"]),
                format!("eddy probe `{}` needs `reference-clock`", r.name),
                Some("`reference-clock \"external\" hz=<the coil board's CLKIN oscillator>` or `reference-clock \"internal\"` (VERIFY on your board)".into()),
            );
            continue;
        };
        let clock_hz = match clock {
            (ClockSource::External, Some(hz)) => hz,
            (ClockSource::External, None) => {
                e.at(
                    r.spots.at(&["reference-clock"]),
                    format!("eddy probe `{}`: `reference-clock \"external\"` needs `hz=`", r.name),
                    Some("the oscillator on the coil board, e.g. `hz=12_000_000` (VERIFY on your board)".into()),
                );
                continue;
            }
            (ClockSource::Internal, None) => 43.4e6,
            (ClockSource::Internal, Some(hz)) => hz,
        };
        // f_CLKIN 2..40 MHz (SNOSCY9A Rev. A, 6.5 Electrical Characteristics, p. 6).
        if !(2.0e6..=40.0e6).contains(&clock_hz) && clock.0 == ClockSource::External {
            e.at(
                r.spots.at(&["reference-clock"]),
                format!(
                    "eddy probe `{}`: reference clock {clock_hz} Hz is outside 2..40 MHz (SNOSCY9A p. 6)",
                    r.name
                ),
                None,
            );
            continue;
        }
        // A reference the MCU makes: every height scales with it, so the
        // config cannot state another one.
        if let Some(out) = board_clock_out(&devices[device].board, &bus)
            && clock.0 == ClockSource::External
            && clock_hz != f64::from(out.hz)
        {
            e.at(
                r.spots.at(&["reference-clock"]),
                format!(
                    "eddy probe `{}`: `reference-clock` is {clock_hz} Hz, but board `{}` clocks the chip at {} Hz (its `clock-out` on {})",
                    r.name, devices[device].board.id, out.hz, out.pin
                ),
                Some(format!(
                    "remove `reference-clock` from the printer config, or write `reference-clock \"external\" hz={}`",
                    out.hz
                )),
            );
            continue;
        }
        let mut p = EddyProbeConfig {
            name: r.name.clone(),
            device,
            bus,
            address,
            channel,
            clock: clock.0,
            clock_hz,
            far_status: r.far_status,
            fin_divider: r.fin_divider,
            fref_divider: r.fref_divider,
            drive_current: r.drive_current,
            sample_rate: r.sample_rate,
            settle_us: r.settle_us,
            deglitch: r.deglitch,
            trigger_samples: r.trigger_samples,
            offset: r.offset,
            trigger_height: r.trigger_height,
            safe_start: r.safe_start,
            max_approach: r.max_approach,
            i2c_khz: pb.i2c_khz,
            i2c_internal_pull_ups: pb.internal_pull_ups,
            pin_refs: pb.pin_refs.clone(),
            calibration_xy: r.calibration_xy.unwrap_or((f64::NAN, f64::NAN)),
            chip_settings: r.chip_settings.clone(),
            calibrate: r.calibrate,
            tap: r.tap,
            calibration: None,
            calibration_problem: Some(CalibrationProblem::Missing),
            origin: r.origin.clone(),
        };
        if p.f_ref() > 35.0e6 {
            e.at(
                r.spots.at(&["fref-divider", "reference-clock"]),
                format!("eddy probe `{}`: f_REF {} Hz is above 35 MHz (single channel, SNOSCY9A Table 43): raise `fref-divider`", r.name, p.f_ref()),
                None,
            );
            continue;
        }
        let rc = ((p.f_ref() / p.sample_rate - 4.0) / 16.0).round();
        if !(9.0..=65535.0).contains(&rc) {
            e.at(
                r.spots.at(&["sample-rate", "fref-divider", "reference-clock"]),
                format!("eddy probe `{}`: sample-rate {} needs RCOUNT {rc}, outside 9..=65535 at f_REF {} Hz", r.name, p.sample_rate, p.f_ref()),
                None,
            );
            continue;
        }
        if p.trigger_height + p.safe_start > p.calibrate.height {
            e.at(
                r.spots.at(&[
                    "home-trigger-height",
                    "safe-start-offset",
                    "calibrate/height",
                ]),
                format!(
                    "eddy probe `{}`: home-trigger-height {} + safe-start-offset {} is above the calibrated height {} (`calibrate {{ height }}`)",
                    r.name, p.trigger_height, p.safe_start, p.calibrate.height
                ),
                None,
            );
            continue;
        }
        if let Some(max) = p.max_approach
            && max <= p.trigger_height
        {
            e.at(
                r.spots.at(&["home-max-approach", "home-trigger-height"]),
                format!(
                    "eddy probe `{}`: home-max-approach {} is not above home-trigger-height {}",
                    r.name, max, p.trigger_height
                ),
                None,
            );
            continue;
        }
        if p.calibration_xy.0.is_nan() {
            // Filled from the Z homing `xy-position` by the caller.
        }
        take_calibration(&mut p, r.calibration.take(), warnings);
        old_calibration_file(&p, config_file, saved_data, warnings);
        out = Some(p);
    }
    out
}

/// The calibration `m`, with its place, into `p` when it was made with `p`'s chip
/// settings; else a warning, and Z homing is refused until it is re-run.
fn take_calibration(
    p: &mut EddyProbeConfig,
    m: Option<(FreqMap, Origin)>,
    warnings: &mut Vec<Diagnostic>,
) {
    let Some((m, origin)) = m else {
        return;
    };
    if m.settings != p.settings() {
        warnings.push(origin.diag(
            format!(
                "eddy probe `{}`: the calibration at {origin} was made with other chip settings; Z homing is refused until it is re-run",
                p.name
            ),
            Some(format!("saved: {}\nconfig: {}", m.settings, p.settings())),
        ));
        p.calibration_problem = Some(CalibrationProblem::Mismatch {
            saved: m.settings,
            config: p.settings(),
            origin,
        });
    } else {
        p.calibration = Some(m);
        p.calibration_problem = None;
    }
}

/// A `<stem>.eddy-probe.kdl` beside the config (the calibration file
/// before K-864) is no longer read: a warning says so.
fn old_calibration_file(
    p: &EddyProbeConfig,
    config_file: &Path,
    saved_data: &Path,
    warnings: &mut Vec<Diagnostic>,
) {
    let stem = config_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("printer");
    let old = config_file.with_file_name(format!("{stem}.eddy-probe.kdl"));
    if old.exists() {
        warnings.push(p.origin.diag(
            format!(
                "eddy probe `{}`: {} is no longer read: the calibration is now saved in {}",
                p.name,
                old.display(),
                saved_data.display()
            ),
            Some("calibrate the probe again (`ks eddy start`), then delete the old file".into()),
        ));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn model(h: f64) -> f64 {
        3.0e6 + 3.0e5 * (-(h + 2.75) / 2.0).exp()
    }

    #[test]
    fn fit_round_trips_and_inverts() {
        let pts: Vec<(f64, f64)> = (0..=50)
            .map(|i| {
                let h = f64::from(i) * 0.1;
                (h, model(h))
            })
            .collect();
        let (m, w) = FreqMap::fit(&pts, "s".into()).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(m.rms < 1e-3, "{}", m.rms);
        for h in [0.2, 1.0, 2.0, 3.3, 4.9] {
            let MapHeight::Height(g) = m.height(model(h)) else {
                panic!()
            };
            assert!((g - h).abs() < 2e-3, "{h} {g}");
            let f = m.freq_at(h).unwrap();
            let MapHeight::Height(back) = m.height(f) else {
                panic!()
            };
            assert!((back - h).abs() < 1e-6, "{f} {back}");
        }
        assert_eq!(m.height(model(-1.0)), MapHeight::BelowRange);
        assert_eq!(m.height(model(20.0)), MapHeight::AboveRange);
    }

    #[test]
    fn fit_refuses_noise_and_reversal() {
        let noisy: Vec<(f64, f64)> = (0..=50)
            .map(|i| {
                let h = f64::from(i) * 0.1;
                (h + if i % 2 == 0 { 0.3 } else { -0.3 }, model(h))
            })
            .collect();
        assert!(
            FreqMap::fit(&noisy, "s".into())
                .unwrap_err()
                .contains("RMS")
        );
        let rev: Vec<(f64, f64)> = (0..=50)
            .map(|i| {
                let h = f64::from(i) * 0.1;
                (h, model(5.0 - h))
            })
            .collect();
        assert!(
            FreqMap::fit(&rev, "s".into())
                .unwrap_err()
                .contains("monotonic")
        );
        let short: Vec<(f64, f64)> = (0..=20)
            .map(|i| (f64::from(i) * 0.1, model(f64::from(i) * 0.1)))
            .collect();
        assert!(FreqMap::fit(&short, "s".into()).is_err());
    }

    #[test]
    fn derivative_and_qr() {
        // P = T0 + 2 T1 + 3 T2 + 4 T3: P' = (2 - 12) ... check numerically.
        let c = [1.0, 2.0, 3.0, 4.0];
        let d = cheb_derivative(&c);
        for u in [-0.9, -0.3, 0.0, 0.4, 0.95] {
            let p = |u: f64| cheb(u, 4).iter().zip(&c).map(|(t, k)| t * k).sum::<f64>();
            let num = (p(u + 1e-6) - p(u - 1e-6)) / 2e-6;
            let got: f64 = cheb(u, d.len()).iter().zip(&d).map(|(t, k)| t * k).sum();
            assert!((num - got).abs() < 1e-6, "{u}: {num} vs {got}");
        }
        // QR recovers an exact series and refuses a rank-deficient design.
        let rows: Vec<Vec<f64>> = (0..30).map(|i| cheb(-1.0 + i as f64 / 14.5, 4)).collect();
        let y: Vec<f64> = rows
            .iter()
            .map(|r| r.iter().zip(&c).map(|(t, k)| t * k).sum())
            .collect();
        let got = lstsq_qr(rows, y).unwrap();
        for (g, w) in got.iter().zip(&c) {
            assert!((g - w).abs() < 1e-9, "{got:?}");
        }
        let flat: Vec<Vec<f64>> = (0..30).map(|_| cheb(0.5, 4)).collect();
        assert!(lstsq_qr(flat, vec![1.0; 30]).is_err());
    }

    #[test]
    fn no_evaluation_outside_the_calibrated_range() {
        let pts: Vec<(f64, f64)> = (0..51)
            .map(|i| {
                let h = i as f64 * 0.1;
                (h, model(h))
            })
            .collect();
        let (m, _) = FreqMap::fit(&pts, String::new()).unwrap();
        assert_eq!(m.height(model(-2.0)), MapHeight::BelowRange);
        assert_eq!(m.height(model(20.0)), MapHeight::AboveRange);
        assert_eq!(m.freq_at(-0.01), None);
        assert_eq!(m.freq_at(5.01), None);
    }

    #[test]
    fn pin_codes() {
        assert_eq!(pin_code("PB8"), Some(0x18));
        assert_eq!(pin_code("PA0"), Some(0x00));
        assert_eq!(pin_code("PC15"), Some(0x2F));
        assert_eq!(pin_code("X"), None);
    }
}
