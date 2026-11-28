// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated LDC1612 eddy-current probe (`docs/eddy-probe.md`).
//!
//! The coil's resonant frequency follows the simulated nozzle height
//! (given by a function, normally the simulated printer's toolhead Z)
//! through a smooth model: `f(h) = f_far + delta * exp(-(h + coil) /
//! decay)` (frequency rises as the coil nears the metal bed), with uniform
//! noise. Conversions take the chip's conversion time (SNOSCY9A Eq. 7)
//! from the configured RCOUNT and reference clock; each one reports the
//! mean height over its window, the 28-bit DATA as Eq. 6 defines it, and
//! reaches fw-core half a poll period after its end (as the firmware's
//! poll). Faults can be injected.

use kiseki_proto::{ProbeChipId, ProbeClock, ProbeConfig, ProbeError, ProbeReading};
use std::sync::Arc;

/// Height source: nozzle height above the bed, mm.
pub type HeightFn = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Frequency model and chip clocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimProbeSpec {
    /// Coil frequency far from the bed, Hz.
    pub f_far: f64,
    /// Frequency rise scale, Hz.
    pub delta: f64,
    /// Coil height above the nozzle tip, mm.
    pub coil_mm: f64,
    /// Decay length, mm.
    pub decay_mm: f64,
    /// Uniform noise, ± Hz.
    pub noise_hz: f64,
    /// Actual frequency of the external clock (CLKIN), Hz.
    pub external_hz: f64,
    /// Actual frequency of the internal oscillator, Hz.
    pub internal_hz: f64,
    /// I2C address the chip answers at.
    pub address: u8,
    /// Poll period of the sampling task, s (a conversion reaches fw-core
    /// half of it after its end).
    pub poll_s: f64,
}

impl Default for SimProbeSpec {
    /// About a BTT-Eddy-like coil: 3.0 MHz far, about 2.5 % rise at the
    /// bed, coil 2.75 mm above the nozzle; 12 MHz CLKIN; ±5 Hz noise.
    fn default() -> Self {
        Self {
            f_far: 3.0e6,
            delta: 3.0e5,
            coil_mm: 2.75,
            decay_mm: 2.0,
            noise_hz: 5.0,
            external_hz: 12.0e6,
            internal_hz: 43.4e6,
            address: 0x2A,
            poll_s: 0.001,
        }
    }
}

impl SimProbeSpec {
    /// Coil frequency at nozzle height `h` (no noise), Hz.
    pub fn freq(&self, h: f64) -> f64 {
        self.f_far + self.delta * (-(h.max(0.0) + self.coil_mm) / self.decay_mm).exp()
    }
}

/// Injected faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimProbeFault {
    /// Working.
    #[default]
    None,
    /// No chip at the address: configuration fails `NoChip`, no samples.
    Missing,
    /// Every transaction fails (bus error / unplugged mid-run).
    Bus,
    /// Conversions carry the amplitude error flag (ERR_AE).
    Amplitude,
    /// Conversions keep coming with one frozen value.
    Stuck,
    /// The sampling task stops delivering (stale).
    Silent,
}

/// The simulated chip and sampling task.
pub struct SimProbe {
    /// Model and clocks.
    pub spec: SimProbeSpec,
    /// Nozzle height source; `None`: far from any bed (100 mm).
    pub height: Option<HeightFn>,
    /// Injected fault.
    pub fault: SimProbeFault,
    cfg: Option<ProbeConfig>,
    /// Seconds (device clock) of the next conversion end.
    next: f64,
    sum_h: f64,
    n_h: u32,
    stuck: Option<u32>,
    rng: u64,
    /// Conversions delivered.
    pub conversions: u64,
    /// Lowest nozzle height seen (crash check: below 0 = pressed into the
    /// bed).
    pub min_height: f64,
}

impl std::fmt::Debug for SimProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimProbe")
            .field("spec", &self.spec)
            .field("fault", &self.fault)
            .field("cfg", &self.cfg)
            .finish()
    }
}

impl SimProbe {
    /// A chip with `spec`.
    pub fn new(spec: SimProbeSpec) -> Self {
        Self {
            spec,
            height: None,
            fault: SimProbeFault::None,
            cfg: None,
            next: 0.0,
            sum_h: 0.0,
            n_h: 0,
            stuck: None,
            rng: 0x2545_F491_4F6C_DD1D,
            conversions: 0,
            min_height: f64::INFINITY,
        }
    }

    fn f_ref(&self, c: &ProbeConfig) -> f64 {
        let clk = match c.clock {
            ProbeClock::External => self.spec.external_hz,
            ProbeClock::Internal => self.spec.internal_hz,
        };
        clk / f64::from((c.clock_dividers & 0x3FF).max(1))
    }

    /// Conversion time of `c` (SNOSCY9A Eq. 7), s.
    pub fn conversion_s(&self, c: &ProbeConfig) -> f64 {
        (f64::from(c.rcount) * 16.0 + 4.0) / self.f_ref(c)
    }

    /// Apply a configuration job at device time `now_s`.
    pub fn configure(&mut self, c: ProbeConfig, now_s: f64) -> Result<ProbeChipId, ProbeError> {
        self.cfg = None;
        match self.fault {
            SimProbeFault::Missing => return Err(ProbeError::NoChip),
            SimProbeFault::Bus => return Err(ProbeError::Bus),
            _ => {}
        }
        if c.address != self.spec.address {
            return Err(ProbeError::NoChip);
        }
        // Wake-up 16384 / f_INT (§7.4.2) and the settle time (Eq. 9),
        // then conversions back to back.
        let settle = f64::from(c.settlecount) * 16.0 / self.f_ref(&c);
        self.next = now_s + 16384.0 / self.spec.internal_hz + settle + self.conversion_s(&c);
        self.cfg = Some(c);
        self.sum_h = 0.0;
        self.n_h = 0;
        self.stuck = None;
        Ok(ProbeChipId {
            manufacturer: 0x5449,
            device: 0x3055,
        })
    }

    fn noise(&mut self) -> f64 {
        // xorshift64*, uniform in [-1, 1).
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let v = self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        (v as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    }

    /// Advance to device time `now_s`; the readings due by then, each with
    /// its delivery time (s).
    pub fn advance(&mut self, now_s: f64) -> Vec<(f64, ProbeReading)> {
        let mut out = Vec::new();
        let Some(c) = self.cfg else {
            return out;
        };
        let h = self.height.as_ref().map_or(100.0, |f| f());
        self.min_height = self.min_height.min(h);
        self.sum_h += h;
        self.n_h += 1;
        let t_c = self.conversion_s(&c);
        let delay = self.spec.poll_s / 2.0;
        while now_s >= self.next + delay {
            let mean = if self.n_h > 0 {
                self.sum_h / f64::from(self.n_h)
            } else {
                h
            };
            self.sum_h = 0.0;
            self.n_h = 0;
            self.next += t_c;
            let reading = match self.fault {
                SimProbeFault::Silent | SimProbeFault::Missing => continue,
                SimProbeFault::Bus => ProbeReading::Bus,
                fault => {
                    let f = self.spec.freq(mean) + self.spec.noise_hz * self.noise();
                    let fin = f64::from((c.clock_dividers >> 12).max(1));
                    let data = (f / fin / self.f_ref(&c) * (1u64 << 28) as f64)
                        .round()
                        .clamp(0.0, f64::from(0x0FFF_FFFFu32)) as u32;
                    let data = if fault == SimProbeFault::Stuck {
                        *self.stuck.get_or_insert(data)
                    } else {
                        data
                    };
                    if fault == SimProbeFault::Amplitude {
                        ProbeReading::Data(data | 0x1000_0000)
                    } else {
                        ProbeReading::Data(data)
                    }
                }
            };
            self.conversions += 1;
            out.push((self.next - t_c + delay, reading));
            if out.len() > 64 {
                // Fell far behind (a long stall): skip ahead.
                self.next = now_s;
                break;
            }
        }
        out
    }
}
