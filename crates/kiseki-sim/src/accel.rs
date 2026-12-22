// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated accelerometer, an ADXL345 or a LIS2DW12
//! ([`SimAccelSpec::chip`]), read by the simulated device's accelerometer
//! task as the firmware's reads the chip.
//!
//! The chip's oscillator runs from the configuration at its nominal output
//! data rate times `1 + rate_error`, in world time (it is not the device
//! clock). Sample `k` is the mean acceleration of the attachment over the
//! sample period ending at its instant, from the attachment's velocity
//! history ([`AccelSource`]: `(v(t) - v(t - T)) / T`), seen through the
//! mounting rotation, plus gravity (an accelerometer at rest reads +1 g
//! upwards), plus Gaussian noise, quantised at the chip's scale and
//! clamped at the range's full scale: the ADXL345 in full resolution
//! (right justified, 10 to 13 bits by range), the LIS2DW12 in
//! high-performance mode (14 bits, left justified in the 16-bit word).
//! Samples go into a 32-entry FIFO that keeps the newest (stream mode); a
//! poll that finds it full reports the overflow, as the firmware's task
//! does. The LIS2DW12's first [`LIS2DW12_START_DISCARD`] samples of a
//! stream are read and not pushed, as the firmware's task drops them.
//! Every constant comes from [`kiseki_proto::adxl345`] (datasheet Rev. 0)
//! and [`kiseki_proto::lis2dw12`] (DS11811 Rev 9).
//!
//! A truth log keeps, per sample of the current run, its world instant, the
//! true value in g in the sensor frame before noise, the raw reading and
//! whether it was read; [`SimAccel::pushed`] maps every entry the task
//! pushed (the host's indices) to its sample.

use kiseki_proto::{
    AccelChipId, AccelConfig, AccelConfigResult, AccelError, AccelKind, AccelRange, adxl345,
    lis2dw12,
};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Standard gravity, mm/s² (the plant's unit per g).
pub const G_MM_S2: f64 = 9806.65;

/// Where the sensor's motion comes from: the velocity of its attachment in
/// the world frame (the simulated printer's plant).
pub trait AccelSource: Send + Sync {
    /// Latest world instant the velocity is known up to (`None`: nothing yet).
    fn latest(&self) -> Option<Instant>;
    /// Velocity of the attachment at `t` (world X, Y, Z, mm/s); `None`
    /// outside the kept history.
    fn velocity(&self, t: Instant) -> Option<[f64; 3]>;
}

/// Samples a stream of the LIS2DW12 reads and drops at its start (the
/// firmware's `kiseki_fw_support::lis2dw12::START_DISCARD`: the output
/// settling after power-down, DS11811 Rev 9 Table 13 p. 22, and the first
/// FIFO sample, section 5.3 p. 23).
pub const LIS2DW12_START_DISCARD: u64 = 3;

/// The simulated chip's model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimAccelSpec {
    /// The chip (default the ADXL345). A configuration of another kind is
    /// refused as the firmware refuses it (`WrongChip` with this chip's id),
    /// a rate it lacks with `NoSuchAccel`.
    pub chip: AccelKind,
    /// Real output data rate over nominal, minus one (default +0.7 %: the
    /// host must fit the real rate, not trust the nominal one).
    pub rate_error: f64,
    /// The rate also swings by this part to either side (default 0),
    /// changing at once every [`SimAccelSpec::swing_s`] seconds.
    pub swing: f64,
    /// Seconds between two changes of the swinging rate.
    pub swing_s: f64,
    /// Mounting: sensor axes = `rotation` x world axes (rows are the sensor
    /// X, Y, Z in world coordinates). Default identity.
    pub rotation: [[f64; 3]; 3],
    /// Gravity is felt (default `true`): at rest the sensor reads the world
    /// +Z (1 g) through its rotation.
    pub gravity: bool,
    /// Gaussian noise per axis, g rms (default 0.004).
    pub noise_g: f64,
    /// Noise generator seed.
    pub seed: u64,
    /// Time the task takes per FIFO entry read (one six-byte transaction
    /// plus the chip's 5 µs pop time), µs; the entries of a poll get read
    /// ticks this far apart.
    pub read_us: f64,
    /// From the count of the FIFO's entries to the read of the first, µs
    /// (default 0): the end of the count's transaction and the chip's pause.
    pub count_us: f64,
    /// The task polls every this many nominal sample periods (default 8: a
    /// quarter of the FIFO, so a poll may be late by 24 periods before the
    /// FIFO overflows).
    pub poll_samples: u32,
}

impl Default for SimAccelSpec {
    fn default() -> Self {
        Self {
            chip: AccelKind::Adxl345,
            rate_error: 0.007,
            swing: 0.0,
            swing_s: 25.0,
            rotation: IDENTITY,
            gravity: true,
            noise_g: 0.004,
            seed: 0x5eed_acce1,
            read_us: 20.0,
            count_us: 0.0,
            poll_samples: 8,
        }
    }
}

/// The identity rotation.
pub const IDENTITY: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

impl SimAccelSpec {
    /// A mounting turned `deg` about the world Z axis, then (with
    /// `upside_down`) flipped about its own X axis.
    pub fn rotation_about_z(deg: f64, upside_down: bool) -> [[f64; 3]; 3] {
        let (s, c) = deg.to_radians().sin_cos();
        // Sensor axes in world coordinates: X' = (c, s, 0), Y' = (-s, c, 0).
        let r = [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]];
        if upside_down {
            [r[0], [-r[1][0], -r[1][1], -r[1][2]], [0.0, 0.0, -1.0]]
        } else {
            r
        }
    }

    /// When sample `k` is ready, s after the configuration.
    fn ready_s(&self, k: u64, period: f64) -> f64 {
        let t = k as f64 * period;
        // Slope 1 and -1 in turn.
        let half = (t / self.swing_s).rem_euclid(2.0);
        t + self.swing * self.swing_s * half.min(2.0 - half)
    }

    /// The newest sample ready `since` s after the configuration.
    fn newest(&self, since: f64, period: f64) -> u64 {
        let mut k = (since / period).floor() as u64;
        while self.swing != 0.0 && k > 0 && self.ready_s(k, period) > since {
            k -= 1;
        }
        while self.swing != 0.0 && self.ready_s(k + 1, period) <= since {
            k += 1;
        }
        k
    }

    /// Nominal-to-real sample period, s, at `cfg`'s rate (the mean of a
    /// swinging one).
    pub fn period_s(&self, cfg: &AccelConfig) -> f64 {
        1.0 / (f64::from(cfg.rate.hz()) * (1.0 + self.rate_error))
    }
}

/// Injected faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimAccelFault {
    /// Working.
    #[default]
    None,
    /// No chip answers: configuration fails `NoChip`.
    Missing,
    /// Another chip answers with this DEVID: configuration fails `WrongChip`.
    WrongId(u8),
    /// Every transaction fails (unplugged, a broken wire): configuration
    /// fails `Bus`, a running stream's next poll reports a bus error.
    Bus,
    /// The chip keeps answering with one frozen reading (the first sample
    /// after the fault is set).
    Stuck,
}

/// One sample of the current run, as it really was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccelTruth {
    /// World instant at the end of its averaging window (when it entered
    /// the FIFO).
    pub at: Instant,
    /// The true value in the sensor frame, g, before noise and
    /// quantisation (gravity included).
    pub g: [f64; 3],
    /// The raw reading (after noise, quantisation and clamp; frozen when
    /// stuck).
    pub raw: [i16; 3],
    /// The FIFO kept it until a read (`false`: overwritten by newer
    /// samples in a full FIFO, or never read).
    pub read: bool,
}

/// What one poll read: every entry (raw X, Y, Z bytes and the entries left
/// after its read), and whether the FIFO was full (overflow).
pub type Poll = (Vec<([u8; 6], u8)>, bool);

/// Truth entries kept per run at most (about 10 min at 1600 Hz).
const TRUTH_CAP: usize = 1 << 20;

/// The simulated chip.
pub struct SimAccel {
    /// Model.
    pub spec: SimAccelSpec,
    /// Injected fault.
    pub fault: SimAccelFault,
    /// The attachment's motion (`None`: at rest).
    pub source: Option<Arc<dyn AccelSource>>,
    cfg: Option<AccelConfig>,
    /// World instant the oscillator started (at the configuration).
    t_cfg: Option<Instant>,
    /// (sample number, raw).
    fifo: VecDeque<(u64, [i16; 3])>,
    /// Next sample to generate (number since the configuration).
    next_k: u64,
    /// Sample number of the current run's first sample.
    run_k0: u64,
    stuck: Option<[i16; 3]>,
    rng: u64,
    spare: Option<f64>,
    truth: Vec<AccelTruth>,
    pushed: Vec<u64>,
    /// Samples overwritten in a full FIFO (or skipped by a long stall) in
    /// this run.
    pub discarded: u64,
    /// Polls of this run that found the FIFO full.
    pub overflows: u64,
    /// Polls of this run.
    pub polls: u64,
    /// Samples of this run still to be read and dropped (the LIS2DW12's
    /// settling samples).
    discard: u64,
    /// The task does not poll before this world instant (a busy thread).
    pub stall_until: Option<Instant>,
}

impl std::fmt::Debug for SimAccel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimAccel")
            .field("spec", &self.spec)
            .field("fault", &self.fault)
            .field("cfg", &self.cfg)
            .field("fifo", &self.fifo.len())
            .field("truth", &self.truth.len())
            .finish()
    }
}

impl SimAccel {
    /// A chip with no configuration, at rest.
    pub fn new(spec: SimAccelSpec) -> Self {
        Self {
            spec,
            fault: SimAccelFault::None,
            source: None,
            cfg: None,
            t_cfg: None,
            fifo: VecDeque::new(),
            next_k: 0,
            run_k0: 0,
            stuck: None,
            rng: spec.seed | 1,
            spare: None,
            truth: Vec::new(),
            pushed: Vec::new(),
            discarded: 0,
            overflows: 0,
            polls: 0,
            discard: 0,
            stall_until: None,
        }
    }

    /// The configuration job (id check, the kind and rate, range, stream
    /// mode, measure): the oscillator starts at `now`.
    pub fn configure(&mut self, cfg: AccelConfig, now: Instant) -> AccelConfigResult {
        match self.fault {
            SimAccelFault::Missing => return Err(AccelError::NoChip),
            SimAccelFault::WrongId(id) => return Err(AccelError::WrongChip(id)),
            SimAccelFault::Bus => return Err(AccelError::Bus),
            SimAccelFault::None | SimAccelFault::Stuck => {}
        }
        let id = self.spec.chip.chip_id();
        if cfg.kind != self.spec.chip {
            return Err(AccelError::WrongChip(id));
        }
        if !self.spec.chip.has_rate(cfg.rate) {
            return Err(AccelError::NoSuchAccel);
        }
        self.cfg = Some(cfg);
        self.t_cfg = Some(now);
        self.fifo.clear();
        self.next_k = 1;
        Ok(AccelChipId { devid: id })
    }

    /// The raw reading of `g` at `range` (clamped at full scale): the
    /// ADXL345's full-resolution count, the LIS2DW12's 14-bit result left
    /// justified.
    fn quantise(&self, g: f64, range: AccelRange) -> i16 {
        match self.spec.chip {
            AccelKind::Adxl345 => {
                let bits = adxl345::FULL_RES_BITS[range.index()];
                let hi = f64::from((1i32 << (bits - 1)) - 1);
                let lo = -f64::from(1i32 << (bits - 1));
                (g / adxl345::G_PER_LSB).round().clamp(lo, hi) as i16
            }
            AccelKind::Lis2dw12 => {
                let bits = lis2dw12::BITS;
                let hi = f64::from((1i32 << (bits - 1)) - 1);
                let lo = -f64::from(1i32 << (bits - 1));
                let so = lis2dw12::SENSITIVITY_G[range.index()];
                ((g / so).round().clamp(lo, hi) as i16) << (16 - bits)
            }
        }
    }

    /// The configuration in force.
    pub fn config(&self) -> Option<AccelConfig> {
        self.cfg
    }

    /// A stream starts (the task saw a new run): the FIFO is emptied at
    /// `now` and the truth log starts again. The oscillator keeps its phase.
    pub fn start_run(&mut self, now: Instant) {
        let (Some(cfg), Some(t0)) = (self.cfg, self.t_cfg) else {
            return;
        };
        let period = self.spec.period_s(&cfg);
        let since = now.saturating_duration_since(t0).as_secs_f64();
        self.next_k = self.spec.newest(since, period).saturating_add(1);
        self.run_k0 = self.next_k;
        self.fifo.clear();
        self.truth.clear();
        self.pushed.clear();
        self.discarded = 0;
        self.overflows = 0;
        self.polls = 0;
        self.discard = match self.spec.chip {
            AccelKind::Adxl345 => 0,
            AccelKind::Lis2dw12 => LIS2DW12_START_DISCARD,
        };
    }

    fn instant_of(&self, k: u64, period: f64) -> Option<Instant> {
        let t0 = self.t_cfg?;
        Some(t0 + Duration::from_secs_f64(self.spec.ready_s(k, period)))
    }

    fn gauss(&mut self) -> f64 {
        if let Some(s) = self.spare.take() {
            return s;
        }
        let mut u = || {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            ((self.rng >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        let (u1, u2) = (u(), u());
        let r = (-2.0 * u1.ln()).sqrt();
        let a = std::f64::consts::TAU * u2;
        self.spare = Some(r * a.sin());
        r * a.cos()
    }

    /// The true value of a sample whose window ends at `t`, sensor frame, g.
    fn true_g(&self, t: Instant, period: f64) -> [f64; 3] {
        let mut w = [0.0; 3];
        if let Some(src) = &self.source {
            let t1 = t.checked_sub(Duration::from_secs_f64(period)).unwrap_or(t);
            if let (Some(v1), Some(v0)) = (src.velocity(t), src.velocity(t1)) {
                for i in 0..3 {
                    w[i] = (v1[i] - v0[i]) / period / G_MM_S2;
                }
            }
        }
        // Specific force: the acceleration minus gravity (-1 g on world Z).
        if self.spec.gravity {
            w[2] += 1.0;
        }
        let r = &self.spec.rotation;
        [0, 1, 2].map(|i| r[i][0] * w[0] + r[i][1] * w[1] + r[i][2] * w[2])
    }

    /// Fill the FIFO with every sample due by `now` (and known to the
    /// source). Samples a long stall made unreadable are only counted.
    pub fn advance(&mut self, now: Instant) {
        let (Some(cfg), Some(t0)) = (self.cfg, self.t_cfg) else {
            return;
        };
        let period = self.spec.period_s(&cfg);
        let mut until = now;
        if let Some(src) = &self.source {
            match src.latest() {
                Some(l) if l < until => until = l,
                Some(_) => {}
                None => return,
            }
        }
        let since = until.saturating_duration_since(t0).as_secs_f64();
        let last = self.spec.newest(since, period);
        if last < self.next_k {
            return;
        }
        // Only the newest FIFO-depth samples can still be read.
        let depth = u64::from(self.spec.chip.fifo_depth());
        let first = self.next_k.max(last.saturating_sub(depth));
        let skipped = first - self.next_k;
        if skipped > 0 {
            // What the FIFO held is overwritten by the newer samples too.
            self.discarded += skipped + self.fifo.len() as u64;
            self.fifo.clear();
        }
        for k in first..=last {
            let Some(t) = self.instant_of(k, period) else {
                return;
            };
            let g = self.true_g(t, period);
            let mut raw = [0i16; 3];
            for (i, r) in raw.iter_mut().enumerate() {
                let n = self.gauss() * self.spec.noise_g;
                *r = self.quantise(g[i] + n, cfg.range);
            }
            if self.fault == SimAccelFault::Stuck {
                raw = *self.stuck.get_or_insert(raw);
            } else {
                self.stuck = None;
            }
            if self.truth.len() < TRUTH_CAP && k >= self.run_k0 {
                // Skipped samples keep their place with an empty entry.
                while (self.truth.len() as u64) < k - self.run_k0 {
                    let kk = self.run_k0 + self.truth.len() as u64;
                    let at = self.instant_of(kk, period).unwrap_or(t);
                    self.truth.push(AccelTruth {
                        at,
                        g: [f64::NAN; 3],
                        raw: [0; 3],
                        read: false,
                    });
                }
                self.truth.push(AccelTruth {
                    at: t,
                    g,
                    raw,
                    read: false,
                });
            }
            self.fifo.push_back((k, raw));
            if self.fifo.len() > usize::from(self.spec.chip.fifo_depth()) {
                self.fifo.pop_front();
                self.discarded += 1;
            }
        }
        self.next_k = last + 1;
    }

    /// One poll at `now`: every FIFO entry, oldest first, with the entries
    /// left after its read; `overflow` when the poll found the FIFO full
    /// (the chip's Overrun bit). `Err` on a bus fault.
    pub fn poll(&mut self, now: Instant) -> Result<Poll, AccelError> {
        if self.fault == SimAccelFault::Bus {
            return Err(AccelError::Bus);
        }
        self.advance(now);
        self.polls += 1;
        let n = self.fifo.len();
        let overflow = n >= usize::from(self.spec.chip.fifo_depth());
        if overflow {
            self.overflows += 1;
        }
        let mut out = Vec::with_capacity(n);
        let fifo = std::mem::take(&mut self.fifo);
        for (i, (k, raw)) in fifo.into_iter().enumerate() {
            if self.discard > 0 {
                // Read and dropped, as the firmware's task drops it.
                self.discard -= 1;
                continue;
            }
            let mut b = [0u8; 6];
            for (a, v) in raw.iter().enumerate() {
                b[2 * a..2 * a + 2].copy_from_slice(&v.to_le_bytes());
            }
            out.push((b, (n - 1 - i) as u8));
            if let Some(t) = k
                .checked_sub(self.run_k0)
                .and_then(|j| self.truth.get_mut(j as usize))
            {
                t.read = true;
            }
            self.pushed.push(k.saturating_sub(self.run_k0));
        }
        Ok((out, overflow))
    }

    /// The current run's samples, in order (index = sample number since
    /// the run started).
    pub fn truth(&self) -> &[AccelTruth] {
        &self.truth
    }

    /// For every entry the task pushed in this run (the host's sample
    /// indices, in order), its sample number in [`SimAccel::truth`].
    pub fn pushed(&self) -> &[u64] {
        &self.pushed
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::disallowed_methods)]
mod tests {
    use super::*;
    use kiseki_proto::{AccelKind, AccelRange, AccelRate};

    fn cfg(range: AccelRange) -> AccelConfig {
        AccelConfig {
            accel: 0,
            kind: AccelKind::Adxl345,
            rate: AccelRate::Hz1600,
            range,
        }
    }

    /// A constant acceleration `a` (mm/s²) along world X.
    struct Ramp(Instant, f64);
    impl AccelSource for Ramp {
        fn latest(&self) -> Option<Instant> {
            Some(self.0 + Duration::from_secs(100))
        }
        fn velocity(&self, t: Instant) -> Option<[f64; 3]> {
            Some([
                t.saturating_duration_since(self.0).as_secs_f64() * self.1,
                0.0,
                0.0,
            ])
        }
    }

    #[test]
    fn rest_reads_gravity_through_the_rotation_and_the_noise_is_as_stated() {
        let t0 = Instant::now();
        let mut s = SimAccel::new(SimAccelSpec {
            rotation: SimAccelSpec::rotation_about_z(30.0, true),
            ..Default::default()
        });
        assert_eq!(s.configure(cfg(AccelRange::G16), t0).unwrap().devid, 0xE5);
        s.start_run(t0);
        let mut zs = Vec::new();
        let mut t = t0;
        for _ in 0..400 {
            t += Duration::from_millis(5);
            let (e, ov) = s.poll(t).unwrap();
            assert!(!ov);
            assert!((7..=9).contains(&e.len()), "{}", e.len());
            assert_eq!(e.last().unwrap().1, 0, "the last read empties the FIFO");
            for (b, _) in e {
                zs.push(i16::from_le_bytes([b[4], b[5]]));
            }
        }
        // Upside down: Z reads -1 g; noise 4 mg rms = about 1 LSB.
        let n = zs.len() as f64;
        let mean = zs.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
        let sd = (zs
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / n)
            .sqrt();
        assert!((mean * adxl345::G_PER_LSB + 1.0).abs() < 0.002, "{mean}");
        let want = (0.004f64.powi(2) / adxl345::G_PER_LSB.powi(2) + 1.0 / 12.0).sqrt();
        assert!((sd / want - 1.0).abs() < 0.1, "{sd} vs {want}");
        // The rate: 1600 x 1.007 samples per second.
        let rate = n / 2.0;
        assert!((rate / (1600.0 * 1.007) - 1.0).abs() < 0.002, "{rate}");
        assert_eq!(s.pushed().len(), zs.len());
        assert!(s.truth().iter().all(|t| t.read));
    }

    #[test]
    fn acceleration_is_the_window_mean_and_saturates_at_full_scale() {
        let t0 = Instant::now();
        let mut s = SimAccel::new(SimAccelSpec {
            noise_g: 0.0,
            gravity: false,
            ..Default::default()
        });
        s.source = Some(Arc::new(Ramp(t0, 0.5 * G_MM_S2)));
        s.configure(cfg(AccelRange::G2), t0).unwrap();
        s.start_run(t0);
        let (e, _) = s.poll(t0 + Duration::from_millis(5)).unwrap();
        for (b, _) in &e {
            let x = i16::from_le_bytes([b[0], b[1]]);
            assert_eq!(x, (0.5 / adxl345::G_PER_LSB).round() as i16);
        }
        // 3 g on a ±2 g range: clamped at the 10-bit full scale.
        s.source = Some(Arc::new(Ramp(t0, 3.0 * G_MM_S2)));
        let (e, _) = s.poll(t0 + Duration::from_millis(10)).unwrap();
        let x = i16::from_le_bytes([e[3].0[0], e[3].0[1]]);
        assert_eq!(x, 511);
        s.source = Some(Arc::new(Ramp(t0, -9.0 * G_MM_S2)));
        let (e, _) = s.poll(t0 + Duration::from_millis(15)).unwrap();
        let x = i16::from_le_bytes([e[3].0[0], e[3].0[1]]);
        assert_eq!(x, -512);
    }

    #[test]
    fn a_late_poll_overflows_and_faults_answer_as_the_chip() {
        let t0 = Instant::now();
        let mut s = SimAccel::new(SimAccelSpec::default());
        s.configure(cfg(AccelRange::G16), t0).unwrap();
        s.start_run(t0);
        // 50 ms late: 80 samples, the newest 32 kept, overflow flagged.
        let (e, ov) = s.poll(t0 + Duration::from_millis(50)).unwrap();
        assert!(ov);
        assert_eq!(e.len(), 32);
        assert_eq!(e[0].1, 31);
        let made = s.truth().len() as u64;
        assert_eq!(s.discarded, made - 32);
        assert_eq!(s.truth().iter().filter(|t| t.read).count(), 32);
        assert_eq!(*s.pushed().first().unwrap(), made - 32);
        s.fault = SimAccelFault::Stuck;
        let (e, _) = s.poll(t0 + Duration::from_millis(55)).unwrap();
        assert!(e.windows(2).all(|w| w[0].0 == w[1].0), "frozen");
        s.fault = SimAccelFault::Bus;
        assert_eq!(s.poll(t0 + Duration::from_millis(60)), Err(AccelError::Bus));
        assert_eq!(s.configure(cfg(AccelRange::G16), t0), Err(AccelError::Bus));
        s.fault = SimAccelFault::Missing;
        assert_eq!(
            s.configure(cfg(AccelRange::G16), t0),
            Err(AccelError::NoChip)
        );
        s.fault = SimAccelFault::WrongId(0x00);
        assert_eq!(
            s.configure(cfg(AccelRange::G16), t0),
            Err(AccelError::WrongChip(0))
        );
    }

    fn lis(rate: AccelRate, range: AccelRange) -> AccelConfig {
        AccelConfig {
            accel: 0,
            kind: AccelKind::Lis2dw12,
            rate,
            range,
        }
    }

    #[test]
    fn a_lis2dw12_reads_14_bits_left_justified_and_drops_its_first_samples() {
        let t0 = Instant::now();
        let mut s = SimAccel::new(SimAccelSpec {
            chip: AccelKind::Lis2dw12,
            noise_g: 0.0,
            gravity: false,
            ..Default::default()
        });
        // The kind and the rate are checked as the firmware checks them.
        assert_eq!(
            s.configure(cfg(AccelRange::G16), t0),
            Err(AccelError::WrongChip(0x44))
        );
        assert_eq!(
            s.configure(lis(AccelRate::Hz3200, AccelRange::G16), t0),
            Err(AccelError::NoSuchAccel)
        );
        let c = lis(AccelRate::Hz1600, AccelRange::G16);
        assert_eq!(s.configure(c, t0).unwrap().devid, 0x44);
        s.source = Some(Arc::new(Ramp(t0, 0.5 * G_MM_S2)));
        s.start_run(t0);
        let (e, _) = s.poll(t0 + Duration::from_millis(5)).unwrap();
        // 8 samples made, the first 3 dropped.
        assert_eq!(e.len(), 8 - 3);
        assert_eq!(s.pushed()[0], LIS2DW12_START_DISCARD);
        for (b, _) in &e {
            let x = i16::from_le_bytes([b[0], b[1]]);
            // 0.5 g / 1.952 mg = 256 digits, left justified: 1024.
            assert_eq!(x, 256 << 2);
            assert_eq!(x & 3, 0);
            let g = f64::from(x) * AccelKind::Lis2dw12.g_per_lsb(AccelRange::G16);
            assert!((g - 0.5).abs() < 0.001, "{g}");
        }
        // ±2 g saturates at the 14-bit full scale.
        s.configure(lis(AccelRate::Hz1600, AccelRange::G2), t0)
            .unwrap();
        s.source = Some(Arc::new(Ramp(t0, 3.0 * G_MM_S2)));
        s.start_run(t0 + Duration::from_millis(10));
        let (e, _) = s.poll(t0 + Duration::from_millis(20)).unwrap();
        let x = i16::from_le_bytes([e[0].0[0], e[0].0[1]]);
        assert_eq!(x, 8191 << 2);
        s.source = Some(Arc::new(Ramp(t0, -9.0 * G_MM_S2)));
        let (e, _) = s.poll(t0 + Duration::from_millis(30)).unwrap();
        let x = i16::from_le_bytes([e[3].0[0], e[3].0[1]]);
        assert_eq!(x, i16::MIN);
    }
}
