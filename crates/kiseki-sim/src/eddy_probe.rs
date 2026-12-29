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
//!
//! The nozzle can be given a bed to stop at ([`SimNozzleContact`]): while it
//! presses, the coil keeps most or all of its height above the bed.

use kiseki_proto::{
    EddyProbeChipId, EddyProbeClock, EddyProbeConfig, EddyProbeError, EddyProbeReading,
};
use std::sync::Arc;

/// Height source: nozzle height above the bed, mm.
pub type HeightFn = Arc<dyn Fn() -> f64 + Send + Sync>;

/// What the coil does while the nozzle presses on the bed: the toolhead
/// goes on down by the commanded travel, the nozzle stays, and the frame in
/// between gives way. The coil follows `share` of the travel past the
/// contact; over the first `knee_mm` of it, its share falls evenly from 1
/// to `share`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SimNozzleContact {
    /// Share of the travel past the contact that the coil follows, 0 to 1
    /// (0: the coil stops with the nozzle, a rigid stop).
    pub share: f64,
    /// Length of the soft first part of the press, mm (0: none).
    pub knee_mm: f64,
}

impl SimNozzleContact {
    /// How far the bed holds the coil above its commanded height with the
    /// nozzle's commanded gap at `nozzle_gap`, mm (negative: pressed).
    pub fn held_mm(&self, nozzle_gap: f64) -> f64 {
        let d = (-nozzle_gap).max(0.0);
        let k = self.knee_mm.max(0.0);
        let soft = if d < k {
            d * d / (2.0 * k)
        } else {
            d - k / 2.0
        };
        (1.0 - self.share.clamp(0.0, 1.0)) * soft
    }
}

/// Frequency model and chip clocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimEddyProbeSpec {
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
    /// The I2C bus the simulated image is "built for" (the firmware's
    /// `i2c-bus`): a configuration naming another bus is refused
    /// [`EddyProbeError::Bus`]. `None`: any bus is accepted (a simulator has no
    /// build; the default, so every printer config simulates).
    pub bus: Option<kiseki_proto::EddyProbeBus>,
    /// Nozzle height above which every conversion carries `STATUS.ERR_AHE`
    /// (amplitude high: the coil far from metal, little damping), mm;
    /// infinite = never. Reported as [`EddyProbeReading::Far`] when the
    /// configuration tolerates it (`far_status`), else as a `Status` error.
    pub ahe_above_mm: f64,
    /// The nozzle stops at the bed ([`SimEddyProbe::nozzle`] says when).
    /// `None` (the default): nothing stops it, and the frequency stays at
    /// its value for height 0 below that height.
    pub contact: Option<SimNozzleContact>,
}

impl Default for SimEddyProbeSpec {
    /// About a BTT-Eddy-like coil: 3.0 MHz far, about 2.5 % rise at the
    /// bed, coil 2.75 mm above the nozzle; 12 MHz CLKIN; ±5 Hz noise;
    /// amplitude-high above 8 mm (so homing from any normal height starts
    /// in the "far" state, as eddy-ng reports for real coils).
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
            bus: None,
            ahe_above_mm: 8.0,
            contact: None,
        }
    }
}

impl SimEddyProbeSpec {
    /// Coil frequency at nozzle height `h` (no noise), Hz. With
    /// [`Self::contact`] a pressed frame takes the coil below its height at
    /// the contact, down to the bed itself.
    pub fn freq(&self, h: f64) -> f64 {
        let lowest = if self.contact.is_some() {
            -self.coil_mm
        } else {
            0.0
        };
        self.f_far + self.delta * (-(h.max(lowest) + self.coil_mm) / self.decay_mm).exp()
    }
}

/// Injected faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimEddyProbeFault {
    /// Working.
    #[default]
    None,
    /// No chip at the address: configuration fails `NoChip`, no samples.
    Missing,
    /// Every transaction fails (bus error / unplugged mid-run).
    Bus,
    /// Conversions report amplitude-low (`STATUS.ERR_ALE`, fatal: a
    /// damped or failing coil).
    Amplitude,
    /// Conversions keep coming with one frozen value (the first after the
    /// fault is set: plausible, then frozen).
    Stuck,
    /// Every conversion reports amplitude-high (far) whatever the height:
    /// the coil lifted away from the bed, or no metal under it.
    Far,
    /// Valid conversions at the free-air frequency `f_far` whatever the
    /// height, never amplitude-high: no metal under the coil on a chip
    /// that does not flag it.
    NoMetal,
    /// The sampling task stops delivering (stale).
    Silent,
}

/// The simulated chip and sampling task.
pub struct SimEddyProbe {
    /// Model and clocks.
    pub spec: SimEddyProbeSpec,
    /// Nozzle height source; `None`: far from any bed (100 mm).
    pub height: Option<HeightFn>,
    /// The nozzle's own commanded gap to the bed (negative: pressed), for
    /// [`SimEddyProbeSpec::contact`]; `None`: the same as `height` (a coil
    /// at the nozzle's X/Y).
    pub nozzle: Option<HeightFn>,
    /// Injected fault.
    pub fault: SimEddyProbeFault,
    /// So many of the next conversions are lost: the poll came too late and
    /// found the one after.
    pub lose: u32,
    cfg: Option<EddyProbeConfig>,
    /// The bus clock and pull-ups in force (the firmware applies the
    /// configuration's mode at run time; power-on default 400 kHz,
    /// external pull-ups).
    mode: kiseki_proto::EddyProbeBusMode,
    /// Seconds (device clock) of the next conversion end.
    next: f64,
    sum_h: f64,
    n_h: u32,
    stuck: Option<u32>,
    rng: u64,
    /// Conversions delivered.
    pub conversions: u64,
    /// Lowest commanded height seen (crash check: below 0 = pressed into
    /// the bed), whatever [`SimEddyProbeSpec::contact`] made of it.
    pub min_height: f64,
}

impl std::fmt::Debug for SimEddyProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimEddyProbe")
            .field("spec", &self.spec)
            .field("fault", &self.fault)
            .field("cfg", &self.cfg)
            .finish()
    }
}

impl SimEddyProbe {
    /// A chip with `spec`.
    pub fn new(spec: SimEddyProbeSpec) -> Self {
        Self {
            spec,
            height: None,
            nozzle: None,
            fault: SimEddyProbeFault::None,
            lose: 0,
            cfg: None,
            mode: kiseki_proto::EddyProbeBusMode::DEFAULT,
            next: 0.0,
            sum_h: 0.0,
            n_h: 0,
            stuck: None,
            rng: 0x2545_F491_4F6C_DD1D,
            conversions: 0,
            min_height: f64::INFINITY,
        }
    }

    fn f_ref(&self, c: &EddyProbeConfig) -> f64 {
        let clk = match c.clock {
            EddyProbeClock::External => self.spec.external_hz,
            EddyProbeClock::Internal => self.spec.internal_hz,
        };
        clk / f64::from((c.clock_dividers & 0x3FF).max(1))
    }

    /// Conversion time of `c` (SNOSCY9A Eq. 7), s.
    pub fn conversion_s(&self, c: &EddyProbeConfig) -> f64 {
        (f64::from(c.rcount) * 16.0 + 4.0) / self.f_ref(c)
    }

    /// The bus clock and pull-ups the simulated firmware drives now.
    pub fn bus_mode(&self) -> kiseki_proto::EddyProbeBusMode {
        self.mode
    }

    /// Poll period of the sampling task at the mode in force, s (a
    /// conversion reaches fw-core half of it after its end).
    pub fn poll_s(&self) -> f64 {
        f64::from(kiseki_proto::eddy_probe_timing::poll_us(self.mode.khz)) * 1e-6
    }

    /// Apply a configuration job at device time `now_s`.
    pub fn configure(
        &mut self,
        c: EddyProbeConfig,
        now_s: f64,
    ) -> Result<EddyProbeChipId, EddyProbeError> {
        self.cfg = None;
        match self.fault {
            SimEddyProbeFault::Missing => return Err(EddyProbeError::NoChip),
            SimEddyProbeFault::Bus => return Err(EddyProbeError::Bus),
            _ => {}
        }
        // The pins are the image's; the clock and pull-ups are applied at
        // run time (an undefined mode byte is refused, as the firmware does).
        let Some(mode) = kiseki_proto::EddyProbeBusMode::from_code(c.bus_mode) else {
            return Err(EddyProbeError::Bus);
        };
        if self.spec.bus.is_some_and(|b| b != c.bus) {
            return Err(EddyProbeError::Bus);
        }
        self.mode = mode;
        if c.address != self.spec.address {
            return Err(EddyProbeError::NoChip);
        }
        // Wake-up 16384 / f_INT (§7.4.2) and the settle time (Eq. 9),
        // then conversions back to back.
        let settle = f64::from(c.settlecount) * 16.0 / self.f_ref(&c);
        self.next = now_s + 16384.0 / self.spec.internal_hz + settle + self.conversion_s(&c);
        self.cfg = Some(c);
        self.sum_h = 0.0;
        self.n_h = 0;
        self.stuck = None;
        Ok(EddyProbeChipId {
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
    pub fn advance(&mut self, now_s: f64) -> Vec<(f64, EddyProbeReading)> {
        let mut out = Vec::new();
        let Some(c) = self.cfg else {
            return out;
        };
        let h = self.height.as_ref().map_or(100.0, |f| f());
        self.min_height = self.min_height.min(h);
        // The bed holds the nozzle, not the coil: the nozzle's gap says how
        // far, the coil's own gap where the coil is.
        let h = match &self.spec.contact {
            Some(c) => h + c.held_mm(self.nozzle.as_ref().map_or(h, |f| f())),
            None => h,
        };
        self.sum_h += h;
        self.n_h += 1;
        let t_c = self.conversion_s(&c);
        let delay = self.poll_s() / 2.0;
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
                SimEddyProbeFault::Silent | SimEddyProbeFault::Missing => continue,
                SimEddyProbeFault::Bus => EddyProbeReading::Bus,
                fault => {
                    let f = if fault == SimEddyProbeFault::NoMetal {
                        self.spec.f_far
                    } else {
                        self.spec.freq(mean)
                    } + self.spec.noise_hz * self.noise();
                    let fin = f64::from((c.clock_dividers >> 12).max(1));
                    let data = (f / fin / self.f_ref(&c) * (1u64 << 28) as f64)
                        .round()
                        .clamp(0.0, f64::from(0x0FFF_FFFFu32))
                        as u32;
                    let data = if fault == SimEddyProbeFault::Stuck {
                        *self.stuck.get_or_insert(data)
                    } else {
                        data
                    };
                    const AHE: u16 = kiseki_proto::EDDY_PROBE_STATUS_AHE;
                    if fault == SimEddyProbeFault::Amplitude {
                        // STATUS ERR_ALE with UNREADCONV0.
                        EddyProbeReading::Status(0x0208)
                    } else if fault == SimEddyProbeFault::Far
                        || (fault != SimEddyProbeFault::NoMetal && mean > self.spec.ahe_above_mm)
                    {
                        if c.far_status & AHE != 0 {
                            EddyProbeReading::Far(AHE)
                        } else {
                            EddyProbeReading::Status(AHE | 0x0008)
                        }
                    } else {
                        EddyProbeReading::Data(data)
                    }
                }
            };
            if self.lose > 0 {
                self.lose -= 1;
                continue;
            }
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn cfg() -> EddyProbeConfig {
        EddyProbeConfig {
            eddy_probe: 0,
            bus: kiseki_proto::EddyProbeBus::Board(0),
            bus_mode: 0,
            address: 0x2A,
            channel: 0,
            rcount: 2999,
            settlecount: 750,
            clock_dividers: 0x2001,
            idrive: 15,
            clock: EddyProbeClock::External,
            deglitch: 5,
            sample_offset_ticks: 0,
            stale_ticks: 1000,
            far_status: kiseki_proto::EDDY_PROBE_STATUS_AHE,
        }
    }

    #[test]
    fn conversions_follow_eq7_and_eq6() {
        let mut p = SimEddyProbe::new(SimEddyProbeSpec::default());
        p.height = Some(Arc::new(|| 2.0));
        assert!((p.conversion_s(&cfg()) - 0.003_999).abs() < 1e-6);
        p.configure(cfg(), 0.0).unwrap();
        let mut got = Vec::new();
        let mut t = 0.0;
        while t < 1.0 {
            t += 0.000_05;
            got.extend(p.advance(t));
        }
        // 1 s minus the wake-up and settle time, one per 4 ms.
        assert!((248..=250).contains(&got.len()), "{}", got.len());
        let spec = SimEddyProbeSpec::default();
        for (_, r) in got {
            let d = r.value().unwrap();
            // Eq. 6 with FIN_DIVIDER 2, f_REF 12 MHz.
            let f = 2.0 * 12.0e6 * f64::from(d) / (1u64 << 28) as f64;
            assert!((f - spec.freq(2.0)).abs() <= spec.noise_hz + 0.2, "{f}");
        }
    }

    #[test]
    fn a_bus_the_image_was_not_built_for_is_refused_and_the_mode_is_applied() {
        use kiseki_proto::EddyProbeBus;
        let pins = EddyProbeBus::Pins {
            scl: 0x18,
            sda: 0x19,
        };
        let mut p = SimEddyProbe::new(SimEddyProbeSpec {
            bus: Some(pins),
            ..SimEddyProbeSpec::default()
        });
        assert_eq!(p.configure(cfg(), 0.0), Err(EddyProbeError::Bus));
        assert!(
            p.configure(EddyProbeConfig { bus: pins, ..cfg() }, 0.0)
                .is_ok()
        );
        // The right pins at any defined clock and pull-up setting: applied.
        let slow = kiseki_proto::EDDY_PROBE_BUS_STANDARD_MODE
            | kiseki_proto::EDDY_PROBE_BUS_INTERNAL_PULL_UPS;
        assert_eq!(p.bus_mode(), kiseki_proto::EddyProbeBusMode::DEFAULT);
        assert!(
            p.configure(
                EddyProbeConfig {
                    bus: pins,
                    bus_mode: slow,
                    ..cfg()
                },
                0.0
            )
            .is_ok()
        );
        assert_eq!(p.bus_mode().code(), slow);
        assert!((p.poll_s() - 0.002).abs() < 1e-12);
        // An undefined mode byte is refused; the mode in force stays.
        assert_eq!(
            p.configure(
                EddyProbeConfig {
                    bus: pins,
                    bus_mode: 0x10,
                    ..cfg()
                },
                0.0
            ),
            Err(EddyProbeError::Bus)
        );
        assert_eq!(p.bus_mode().code(), slow);
        assert!(
            p.configure(EddyProbeConfig { bus: pins, ..cfg() }, 0.0)
                .is_ok()
        );
        assert_eq!(p.bus_mode(), kiseki_proto::EddyProbeBusMode::DEFAULT);
        // No built bus: anything goes.
        let mut any = SimEddyProbe::new(SimEddyProbeSpec::default());
        assert!(
            any.configure(EddyProbeConfig { bus: pins, ..cfg() }, 0.0)
                .is_ok()
        );
    }

    #[test]
    fn the_bed_holds_the_coil_by_the_share_and_the_knee() {
        let rigid = SimNozzleContact::default();
        assert_eq!(rigid.held_mm(0.5), 0.0);
        assert_eq!(rigid.held_mm(-0.1), 0.1);
        let soft = SimNozzleContact {
            share: 0.2,
            knee_mm: 0.05,
        };
        // Travel followed: all of it at first, a fifth past the knee.
        let followed = |d: f64| d - soft.held_mm(-d);
        assert!((followed(1e-6) / 1e-6 - 1.0).abs() < 1e-3);
        assert!((followed(0.15) - followed(0.10) - 0.2 * 0.05).abs() < 1e-12);
        // No step and no kink at the end of the knee.
        let slope = |d: f64| (followed(d + 1e-6) - followed(d)) / 1e-6;
        assert!((slope(0.05 - 2e-6) - slope(0.05)).abs() < 1e-3);
    }

    #[test]
    fn a_pressed_nozzle_holds_the_coil_and_not_the_crash_check() {
        // The mean frequency with the coil at `coil` and the nozzle at
        // `nozzle` (commanded), and the lowest height recorded.
        let read = |contact, coil: f64, nozzle: f64| {
            let mut p = SimEddyProbe::new(SimEddyProbeSpec {
                noise_hz: 0.0,
                contact,
                ..SimEddyProbeSpec::default()
            });
            p.height = Some(Arc::new(move || coil));
            p.nozzle = Some(Arc::new(move || nozzle));
            p.configure(cfg(), 0.0).unwrap();
            let r = p.advance(0.05);
            let d = r.last().unwrap().1.value().unwrap();
            (
                2.0 * 12.0e6 * f64::from(d) / (1u64 << 28) as f64,
                p.min_height,
            )
        };
        let model = |h: f64| {
            SimEddyProbeSpec {
                contact: Some(SimNozzleContact::default()),
                ..SimEddyProbeSpec::default()
            }
            .freq(h)
        };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 0.2, "{a} vs {b}");
        let rigid = Some(SimNozzleContact::default());
        // The coil's bed is 0.3 mm lower than the nozzle's: the coil stays
        // at its own height there, however deep the press.
        for press in [0.0, 0.05, 0.15] {
            let (f, low) = read(rigid, 0.3 - press, -press);
            near(f, model(0.3));
            assert_eq!(low, 0.3 - press);
        }
        // The coil's bed is higher: below the nozzle's height, no contact.
        near(read(rigid, -0.1, 0.1).0, model(-0.1));
        assert!(model(-0.1) > model(0.0));
        let soft = Some(SimNozzleContact {
            share: 0.5,
            knee_mm: 0.0,
        });
        near(read(soft, -0.2, -0.2).0, model(-0.1));
        // Without contact the frequency stays at height 0.
        near(read(None, -0.2, -0.2).0, model(0.0));
    }

    #[test]
    fn injected_faults() {
        let mut p = SimEddyProbe::new(SimEddyProbeSpec::default());
        p.fault = SimEddyProbeFault::Missing;
        assert_eq!(p.configure(cfg(), 0.0), Err(EddyProbeError::NoChip));
        p.fault = SimEddyProbeFault::None;
        assert_eq!(
            p.configure(
                EddyProbeConfig {
                    address: 0x2B,
                    ..cfg()
                },
                0.0
            ),
            Err(EddyProbeError::NoChip)
        );
        p.configure(cfg(), 0.0).unwrap();
        // Far from the bed (no height source: 100 mm): amplitude-high,
        // tolerated as Far, or an error when not tolerated.
        let r = p.advance(0.05);
        assert!(!r.is_empty() && r.iter().all(|(_, r)| matches!(r, EddyProbeReading::Far(_))));
        p.configure(
            EddyProbeConfig {
                far_status: 0,
                ..cfg()
            },
            0.05,
        )
        .unwrap();
        let r = p.advance(0.1);
        assert!(
            !r.is_empty()
                && r.iter()
                    .all(|(_, r)| matches!(r, EddyProbeReading::Status(_)))
        );
        p.height = Some(Arc::new(|| 2.0));
        p.fault = SimEddyProbeFault::Amplitude;
        let r = p.advance(0.15);
        assert!(!r.is_empty() && r.iter().all(|(_, r)| r.value().is_none()));
        p.fault = SimEddyProbeFault::Bus;
        assert!(
            p.advance(0.2)
                .iter()
                .all(|(_, r)| *r == EddyProbeReading::Bus)
        );
        p.fault = SimEddyProbeFault::Silent;
        assert!(p.advance(0.3).is_empty());
        p.fault = SimEddyProbeFault::Stuck;
        let r = p.advance(0.4);
        assert!(r.len() > 2 && r.iter().all(|(_, x)| *x == r[0].1));
        // At 2 mm (in reach of the bed) a lifted coil reads amplitude-high
        // (an error here: this configuration does not tolerate it) ...
        p.fault = SimEddyProbeFault::Far;
        let r = p.advance(0.5);
        assert!(!r.is_empty());
        assert!(r.iter().all(
            |(_, r)| matches!(r, EddyProbeReading::Status(w) if w & kiseki_proto::EDDY_PROBE_STATUS_AHE != 0)
        ));
        // ... and a coil over no metal reads the free-air frequency.
        p.fault = SimEddyProbeFault::NoMetal;
        let r = p.advance(0.6);
        let free = (p.spec.f_far / 2.0 / 12.0e6 * (1u64 << 28) as f64) as u32;
        assert!(!r.is_empty());
        for (_, x) in r {
            let v = x.value().unwrap();
            assert!(v.abs_diff(free) < 100, "{v} vs {free}");
        }
    }
}
