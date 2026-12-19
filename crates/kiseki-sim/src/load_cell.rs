// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated HX711 load cell and its reader task (`docs/load-cell.md`).
//!
//! The force follows the nozzle's penetration into the bed (given by a
//! function, normally the simulated printer's nozzle gap: negative = the
//! nozzle pressed below the bed surface) through a linear spring:
//! `raw = offset + drift * t + heat + sign * stiffness * max(0, -gap)`,
//! plus uniform noise. Conversions come at the chip's output data rate;
//! each reports the time-averaged penetration over the last
//! [`SimLoadCellSpec::filter_periods`] conversion periods, clamped to the
//! 24-bit range, and reaches fw-core half a reader poll after it
//! completes. The datasheet gives no filter response: the average is a
//! model whose delay (half its length) a test sets apart from the delay
//! the host assumes. After a (re)configuration the first conversion comes after
//! the settling time (p. 3: 50 ms at 80 SPS, 400 ms at 10 SPS). Faults
//! can be injected.

use kiseki_proto::{
    LOAD_CELL_RAW_MAX, LOAD_CELL_RAW_MIN, LoadCellConfig, LoadCellFailure, LoadCellReading,
};
use std::sync::Arc;

/// Gap source: nozzle height above the bed surface, mm (negative =
/// pressed into it).
pub type GapFn = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Spring, noise and chip model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimLoadCellSpec {
    /// Output data rate, samples/s (the RATE pin: 10 or 80).
    pub rate_sps: f64,
    /// Raw reading with no force, counts.
    pub offset: i32,
    /// Counts per mm of penetration (the cell, bed and gantry in series).
    pub stiffness_per_mm: f64,
    /// +1 or -1: the sign of the raw change when the nozzle is pressed.
    pub sign: f64,
    /// Uniform noise, ± counts.
    pub noise: f64,
    /// Offset drift, counts/s.
    pub drift_per_s: f64,
    /// Reader poll period, s (a conversion reaches fw-core half of it after
    /// it completes).
    pub poll_s: f64,
    /// Conversion periods each reading averages the force over (at least
    /// 1): the reading stands for the force `filter_periods / 2` periods
    /// before the conversion ends.
    pub filter_periods: u32,
}

impl Default for SimLoadCellSpec {
    /// About the Sovol SV06 ACE's cell order of magnitude: 80 SPS, about
    /// 34 000 counts per 0.1 mm of penetration (a threshold of 34 000
    /// counts trips 0.1 mm into the bed), ±300 counts of noise, no drift.
    fn default() -> Self {
        Self {
            rate_sps: 80.0,
            offset: -200_000,
            stiffness_per_mm: 340_000.0,
            sign: 1.0,
            noise: 300.0,
            drift_per_s: 0.0,
            poll_s: 0.0005,
            filter_periods: 1,
        }
    }
}

/// Injected faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimLoadCellFault {
    /// Working.
    #[default]
    None,
    /// No chip: DOUT never signals ready (pulled high, or the chip lost
    /// power): the reader reports [`LoadCellFailure::NoDataReady`].
    Missing,
    /// No chip with a pull-down on DOUT: always "ready", all zeros, and
    /// DOUT still low after the last pulse
    /// ([`LoadCellFailure::DoutStuckLow`]).
    PulledDown,
    /// Conversions keep coming with one frozen value.
    Stuck,
    /// The input is above full scale.
    SaturatedHigh,
    /// The input is below full scale.
    SaturatedLow,
    /// The reader task stops delivering anything (stale).
    Silent,
}

/// The simulated chip and reader task.
pub struct SimLoadCell {
    /// Model.
    pub spec: SimLoadCellSpec,
    /// Nozzle gap source; `None`: no contact.
    pub gap: Option<GapFn>,
    /// Injected fault.
    pub fault: SimLoadCellFault,
    /// Extra offset, counts (a hotend heating the cell).
    pub heat_offset: f64,
    cfg: Option<(LoadCellConfig, u32)>,
    /// Seconds (device clock) of the next conversion end.
    next: f64,
    /// Seconds of the last delivered reading (timeout of the reader).
    last_out: f64,
    /// Seconds of the last `advance` (the penetration integral's end).
    last_t: f64,
    /// Integral of the penetration over the current conversion, mm s, and
    /// its length, s.
    acc: f64,
    acc_t: f64,
    /// Mean penetration of the last conversion periods, newest last.
    periods: std::collections::VecDeque<f64>,
    stuck: Option<i32>,
    /// No reading delivered since the reset: the reader's first wait is
    /// longer ([`kiseki_fw_support::hx711::FIRST_READY_TIMEOUTS`]).
    first: bool,
    rng: u64,
    /// Conversions delivered.
    pub conversions: u64,
    /// Deepest penetration seen, mm (crash check).
    pub max_penetration: f64,
}

impl std::fmt::Debug for SimLoadCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimLoadCell")
            .field("spec", &self.spec)
            .field("fault", &self.fault)
            .field("cfg", &self.cfg)
            .finish()
    }
}

impl SimLoadCell {
    /// A chip with `spec`.
    pub fn new(spec: SimLoadCellSpec) -> Self {
        Self {
            spec,
            gap: None,
            fault: SimLoadCellFault::None,
            heat_offset: 0.0,
            cfg: None,
            next: 0.0,
            last_out: 0.0,
            last_t: 0.0,
            acc: 0.0,
            acc_t: 0.0,
            periods: std::collections::VecDeque::new(),
            stuck: None,
            first: true,
            rng: 0x9E37_79B9_7F4A_7C15,
            conversions: 0,
            max_penetration: 0.0,
        }
    }

    /// Conversion period, s.
    pub fn period_s(&self) -> f64 {
        1.0 / self.spec.rate_sps.max(1.0)
    }

    /// Settling time after a reset (HX711 datasheet p. 3), s.
    pub fn settle_s(&self) -> f64 {
        if self.spec.rate_sps > 40.0 { 0.05 } else { 0.4 }
    }

    /// The raw reading for penetration `p` mm at time `t` s (no noise).
    pub fn raw_at(&self, p: f64, t: f64) -> f64 {
        f64::from(self.spec.offset)
            + self.spec.drift_per_s * t
            + self.heat_offset
            + self.spec.sign * self.spec.stiffness_per_mm * p.max(0.0)
    }

    fn noise(&mut self) -> f64 {
        // xorshift64*, uniform in [-1, 1).
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let v = self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        (v as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    }

    /// Advance to device time `now_s` with fw-core's configuration `cfg`
    /// (and its generation): a new generation resets the chip. The readings
    /// due by then, each with its delivery time (s).
    pub fn advance(
        &mut self,
        now_s: f64,
        cfg: Option<(LoadCellConfig, u32)>,
    ) -> Vec<(f64, LoadCellReading)> {
        let mut out = Vec::new();
        if cfg.map(|c| c.1) != self.cfg.map(|c| c.1) {
            // Reset: clock high for a power-down, low again, then the
            // settling time before the first conversion (p. 5, p. 3).
            self.cfg = cfg;
            self.next = now_s + self.settle_s();
            self.last_out = now_s;
            self.last_t = now_s;
            self.acc = 0.0;
            self.acc_t = 0.0;
            self.periods.clear();
            self.stuck = None;
            self.first = true;
        }
        let Some((c, _)) = self.cfg else {
            return out;
        };
        let p = self.gap.as_ref().map_or(0.0, |f| -f()).max(0.0);
        self.max_penetration = self.max_penetration.max(p);
        let timeout = f64::from(c.ready_timeout_us) * 1e-6;
        match self.fault {
            SimLoadCellFault::Silent => return out,
            SimLoadCellFault::Missing => {
                if now_s - self.last_out >= timeout {
                    self.last_out = now_s;
                    out.push((now_s, LoadCellReading::Failed(LoadCellFailure::NoDataReady)));
                }
                return out;
            }
            SimLoadCellFault::PulledDown => {
                // Always "ready": the reader reads at its poll rate.
                if now_s - self.last_out >= self.spec.poll_s {
                    self.last_out = now_s;
                    out.push((
                        now_s,
                        LoadCellReading::Failed(LoadCellFailure::DoutStuckLow),
                    ));
                }
                return out;
            }
            _ => {}
        }
        let t_c = self.period_s();
        let delay = self.spec.poll_s / 2.0;
        // The penetration since the last call is taken as `p` throughout
        // (calls come every reader poll); it is integrated in time, split
        // at conversion ends.
        let n = self.spec.filter_periods.max(1) as usize;
        let mut t = self.last_t;
        while now_s >= self.next + delay {
            // Only the conversion's own period counts (not the settling).
            let from = t.max(self.next - t_c);
            let dt = (self.next - from).max(0.0);
            self.acc += p * dt;
            self.acc_t += dt;
            t = t.max(self.next);
            let mean = if self.acc_t > 0.0 {
                self.acc / self.acc_t
            } else {
                p
            };
            self.acc = 0.0;
            self.acc_t = 0.0;
            self.periods.push_back(mean);
            while self.periods.len() > n {
                self.periods.pop_front();
            }
            let avg = self.periods.iter().sum::<f64>() / self.periods.len() as f64;
            let raw = (self.raw_at(avg, self.next) + self.spec.noise * self.noise()).round();
            let raw = raw.clamp(f64::from(LOAD_CELL_RAW_MIN), f64::from(LOAD_CELL_RAW_MAX)) as i32;
            let raw = match self.fault {
                SimLoadCellFault::Stuck => *self.stuck.get_or_insert(raw),
                SimLoadCellFault::SaturatedHigh => LOAD_CELL_RAW_MAX,
                SimLoadCellFault::SaturatedLow => LOAD_CELL_RAW_MIN,
                _ => raw,
            };
            out.push((self.next + delay, LoadCellReading::Raw(raw)));
            self.last_out = self.next + delay;
            self.first = false;
            self.next += t_c;
            self.conversions += 1;
            if out.len() > 64 {
                // Fell far behind (a long stall): skip ahead.
                self.next = now_s;
                t = now_s;
                break;
            }
        }
        // The reader reports a missing data-ready each time the ready
        // timeout passes without a conversion and waits again: a chip
        // slower than configured (or still settling) gives these between
        // its readings.
        let wait = if self.first {
            timeout * f64::from(kiseki_fw_support::hx711::FIRST_READY_TIMEOUTS)
        } else {
            timeout
        };
        if timeout > 0.0 && now_s - self.last_out > wait {
            out.push((now_s, LoadCellReading::Failed(LoadCellFailure::NoDataReady)));
            self.last_out = now_s;
            self.first = false;
        }
        let from = t.max(self.next - t_c);
        let dt = (now_s - from).max(0.0);
        self.acc += p * dt;
        self.acc_t += dt;
        self.last_t = now_s;
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn cfg() -> LoadCellConfig {
        LoadCellConfig {
            load_cell: 0,
            gain: kiseki_proto::LoadCellGain::A128,
            sample_offset_ticks: 0,
            ready_timeout_us: 40_000,
            stale_ticks: 1000,
        }
    }

    fn values(r: &[(f64, LoadCellReading)]) -> Vec<i32> {
        r.iter()
            .map(|(_, r)| match r {
                LoadCellReading::Raw(v) => *v,
                r => panic!("{r:?}"),
            })
            .collect()
    }

    #[test]
    fn settles_then_converts_at_the_rate_and_follows_the_spring() {
        let mut c = SimLoadCell::new(SimLoadCellSpec {
            noise: 0.0,
            ..SimLoadCellSpec::default()
        });
        assert!(c.advance(0.0, Some((cfg(), 1))).is_empty());
        // 50 ms settling, then one conversion per 12.5 ms.
        let mut got = Vec::new();
        let mut t = 0.0;
        while t < 0.1 {
            t += 0.001;
            got.extend(c.advance(t, Some((cfg(), 1))));
        }
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(values(&got).iter().all(|&v| v == -200_000));
        // Pressed 0.1 mm: +34 000 counts.
        let gap: GapFn = Arc::new(|| -0.1);
        c.gap = Some(gap);
        let mut got = Vec::new();
        while t < 0.2 {
            t += 0.001;
            got.extend(c.advance(t, Some((cfg(), 1))));
        }
        assert_eq!(*values(&got).last().unwrap(), -166_000);
        assert!((c.max_penetration - 0.1).abs() < 1e-12);
    }

    #[test]
    fn the_reading_is_a_time_average_over_filter_periods() {
        use std::sync::atomic::{AtomicU64, Ordering};
        // Penetration 0.1 mm from t = 0.1 s (a conversion end at 80 SPS
        // after the 50 ms settling), calls at uneven intervals.
        let pen = Arc::new(AtomicU64::new(0f64.to_bits()));
        let pen2 = pen.clone();
        let gap: GapFn = Arc::new(move || -f64::from_bits(pen2.load(Ordering::Relaxed)));
        for (periods, want) in [
            (1u32, vec![34_000, 34_000]),
            (4, vec![8_500, 17_000, 25_500, 34_000, 34_000]),
        ] {
            let mut c = SimLoadCell::new(SimLoadCellSpec {
                noise: 0.0,
                offset: 0,
                poll_s: 0.0,
                filter_periods: periods,
                ..SimLoadCellSpec::default()
            });
            c.gap = Some(gap.clone());
            pen.store(0f64.to_bits(), Ordering::Relaxed);
            let mut got = Vec::new();
            let mut t_us = 0u32;
            let mut i = 0;
            c.advance(0.0, Some((cfg(), 1)));
            while got.len() < want.len() {
                // 0.1, 0.7 and 1.2 ms in turn (a call lands on 0.1 s): a
                // plain mean of the calls would weight them wrongly.
                let prev = t_us;
                t_us += [100, 700, 1200][i % 3];
                i += 1;
                // The value of a call holds since the previous one.
                let p = if prev >= 100_000 { 0.1 } else { 0.0 };
                pen.store(f64::to_bits(p), Ordering::Relaxed);
                let r = c.advance(f64::from(t_us) * 1e-6, Some((cfg(), 1)));
                got.extend(r.into_iter().filter(|(t, _)| *t > 0.1 + 1e-9));
            }
            let v = values(&got);
            for (g, w) in v.iter().zip(&want) {
                assert!((g - w).abs() <= 1, "{periods} periods: {v:?}");
            }
        }
    }

    #[test]
    fn faults() {
        let mut c = SimLoadCell::new(SimLoadCellSpec::default());
        c.fault = SimLoadCellFault::Missing;
        let mut got = Vec::new();
        let mut t = 0.0;
        while t < 0.1 {
            t += 0.001;
            got.extend(c.advance(t, Some((cfg(), 1))));
        }
        assert_eq!(got.len(), 2);
        assert!(
            got.iter()
                .all(|(_, r)| *r == LoadCellReading::Failed(LoadCellFailure::NoDataReady))
        );
        c.fault = SimLoadCellFault::SaturatedLow;
        got.clear();
        while t < 0.2 {
            t += 0.001;
            got.extend(c.advance(t, Some((cfg(), 1))));
        }
        assert!(values(&got).iter().all(|&v| v == LOAD_CELL_RAW_MIN));
    }

    /// A 10 SPS chip on an 80 SPS configuration (ready timeout 37.5 ms):
    /// two missing data-ready between readings 100 ms apart.
    #[test]
    fn a_slow_chip_times_out_between_conversions() {
        let mut c = SimLoadCell::new(SimLoadCellSpec {
            rate_sps: 10.0,
            ..SimLoadCellSpec::default()
        });
        let cfg = LoadCellConfig {
            ready_timeout_us: 37_500,
            ..cfg()
        };
        let mut got = Vec::new();
        let mut t_us = 0u32;
        while t_us < 3_000_000 {
            t_us += 500;
            got.extend(c.advance(f64::from(t_us) * 1e-6, Some((cfg, 1))));
        }
        // After the 0.4 s settling.
        let late: Vec<_> = got.into_iter().filter(|(t, _)| *t > 1.0).collect();
        let good: Vec<f64> = late
            .iter()
            .filter(|(_, r)| matches!(r, LoadCellReading::Raw(_)))
            .map(|(t, _)| *t)
            .collect();
        let failed = late.len() - good.len();
        assert!((19..=21).contains(&good.len()), "{late:?}");
        assert!(
            failed >= 2 * good.len() - 2 && failed <= 2 * good.len() + 2,
            "{late:?}"
        );
        assert!(good.windows(2).all(|w| (w[1] - w[0] - 0.1).abs() < 1e-9));
    }
}
