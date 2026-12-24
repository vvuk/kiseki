// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Synthetic plants driven by the section 3.5 excitation, sampled like
//! the section 5 accelerometer (rotation, gravity, 4 mg rms noise, 3.9 mg
//! quantisation), and the analysis run on them. Deterministic: seeded
//! noise, no clock.
//!
//! The plants are integrated in the time domain (RK4 at five times the
//! sample rate) with the commanded acceleration evaluated exactly; their
//! truth is set (single mode) or computed from the eigenvalues of their
//! matrices (two masses), never from the analysis' fitted model.

use super::fft::Complex;
use super::*;
use crate::excite::{Glide, Schedule};
use crate::shaping::residual;

const G: f64 = 9806.65; // mm/s² per g
const FS: f64 = 1600.0;

/// splitmix64 with a Box-Muller normal.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn uniform(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (a, b) = (self.uniform(), self.uniform());
        (-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
    }
}

/// The section 3.5 waveform: a chirped triangle wave of acceleration,
/// knots at the half periods, `a(f) = min(max(75 f, 1000), a_cap)`,
/// ramped over the first and last three periods.
struct Chirp {
    knots: Vec<(f64, f64)>,
}

impl Chirp {
    fn new(f0: f64, f1: f64, rate: f64, a_cap: f64) -> Self {
        let a_lo = a_cap.min(1000.0);
        let law = |f: f64| (75.0 * f).max(a_lo).min(a_cap);
        let end = (f1 - f0) / rate;
        let mut t = 0.0;
        let mut raw = Vec::new();
        while t < end {
            let f = f0 + rate * t;
            raw.push((t, law(f)));
            t += 1.0 / (2.0 * f);
        }
        let n = raw.len();
        let knots = raw
            .iter()
            .enumerate()
            .map(|(k, &(t, m))| {
                let ramp = (k.min(n - 1 - k) as f64 / 6.0).min(1.0);
                let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                (t, sign * m * ramp)
            })
            .collect();
        Self { knots }
    }

    fn default_sweep() -> Self {
        Self::new(5.0, 130.0, 2.0, 6000.0)
    }

    fn end(&self) -> f64 {
        self.knots.last().map_or(0.0, |k| k.0)
    }

    fn at(&self, t: f64) -> f64 {
        let i = self.knots.partition_point(|k| k.0 <= t);
        if i == 0 || i >= self.knots.len() {
            return 0.0;
        }
        let (t0, a0) = self.knots[i - 1];
        let (t1, a1) = self.knots[i];
        a0 + (a1 - a0) * (t - t0) / (t1 - t0)
    }
}

/// A base-excited plant: the input is the commanded acceleration `u`,
/// the state is relative to the commanded position, the output the
/// absolute acceleration where the sensor sits.
#[derive(Clone, Copy)]
enum Plant {
    /// `x'' = ω² (x_c - x) + 2ζω (x_c' - x')`.
    Single { f: f64, zeta: f64 },
    /// Base -(k1, c1)- carriage m1 -(k2, c2)- toolhead m2 (sensor).
    TwoMass {
        m1: f64,
        m2: f64,
        k1: f64,
        k2: f64,
        c1: f64,
        c2: f64,
    },
    /// The sensor follows the command exactly.
    Rigid,
    /// Modes in parallel at the sensor (modal superposition of a
    /// proportionally damped structure seen at one point): the sensed
    /// acceleration is `u + Σ c_i a_rel,i`, each mode `(f, ζ, c)` a
    /// base-excited single mode; the first `n` entries are used. Its
    /// truth is set, and it is not the series chain [`Plant::TwoMass`].
    Modal {
        modes: [(f64, f64, f64); 3],
        n: usize,
    },
}

type State = [f64; 6];

impl Plant {
    /// The section 5 two-mass plant: modes near 45.8 and 89.7 Hz.
    fn two_mass() -> Self {
        let w = 2.0 * std::f64::consts::PI;
        let (m1, m2) = (1.0, 0.25);
        let k1 = (54.0 * w).powi(2) * m1;
        let k2 = (76.0 * w).powi(2) * m2;
        let c1 = 2.0 * 0.06 * (k1 * m1).sqrt();
        let c2 = 2.0 * 0.06 * (k2 * m2).sqrt();
        Plant::TwoMass {
            m1,
            m2,
            k1,
            k2,
            c1,
            c2,
        }
    }

    /// A modal plant from up to three `(f, ζ, c)`.
    fn modal(m: &[(f64, f64, f64)]) -> Self {
        let mut modes = [(1.0, 0.1, 0.0); 3];
        modes[..m.len()].copy_from_slice(m);
        Plant::Modal { modes, n: m.len() }
    }

    /// The same plant with every natural frequency times `s` and every
    /// damping ratio kept (the two-mass chain: stiffnesses times `s²`,
    /// dampers times `s`).
    fn scaled(&self, s: f64) -> Self {
        match *self {
            Plant::Single { f, zeta } => Plant::Single { f: f * s, zeta },
            Plant::Modal { mut modes, n } => {
                for m in modes.iter_mut() {
                    m.0 *= s;
                }
                Plant::Modal { modes, n }
            }
            Plant::TwoMass {
                m1,
                m2,
                k1,
                k2,
                c1,
                c2,
            } => Plant::TwoMass {
                m1,
                m2,
                k1: k1 * s * s,
                k2: k2 * s * s,
                c1: c1 * s,
                c2: c2 * s,
            },
            Plant::Rigid => Plant::Rigid,
        }
    }

    /// The position of the sensor's point relative to the commanded
    /// position (what a print shows), from the state.
    fn position(&self, s: &State) -> f64 {
        match *self {
            Plant::Single { .. } => s[0],
            Plant::TwoMass { .. } => s[1],
            Plant::Rigid => 0.0,
            Plant::Modal { modes, n } => (0..n).map(|i| modes[i].2 * s[2 * i]).sum(),
        }
    }

    /// `(state', absolute acceleration)` for input `u`.
    fn deriv(&self, s: &State, u: f64) -> (State, f64) {
        match *self {
            Plant::Single { f, zeta } => {
                let w = 2.0 * std::f64::consts::PI * f;
                let acc = -w * w * s[0] - 2.0 * zeta * w * s[1];
                ([s[1], acc - u, 0.0, 0.0, 0.0, 0.0], acc)
            }
            Plant::Modal { modes, n } => {
                let mut d = [0.0; 6];
                let mut y = u;
                for (i, &(f, zeta, c)) in modes.iter().enumerate().take(n) {
                    let w = 2.0 * std::f64::consts::PI * f;
                    let rel = -w * w * s[2 * i] - 2.0 * zeta * w * s[2 * i + 1] - u;
                    d[2 * i] = s[2 * i + 1];
                    d[2 * i + 1] = rel;
                    y += c * rel;
                }
                (d, y)
            }
            Plant::TwoMass {
                m1,
                m2,
                k1,
                k2,
                c1,
                c2,
            } => {
                let (z1, z2, v1, v2) = (s[0], s[1], s[2], s[3]);
                let f2 = k2 * (z2 - z1) + c2 * (v2 - v1);
                let a1 = (-k1 * z1 - c1 * v1 + f2) / m1;
                let a2 = -f2 / m2;
                ([v1, v2, a1 - u, a2 - u, 0.0, 0.0], a2)
            }
            Plant::Rigid => ([0.0; 6], u),
        }
    }

    /// The true modes `(f_n, ζ)`, lowest first: set, or from the
    /// eigenvalues (roots of `det(M s² + C s + K)`, Durand-Kerner).
    fn modes(&self) -> Vec<(f64, f64)> {
        match *self {
            Plant::Single { f, zeta } => vec![(f, zeta)],
            Plant::Rigid => vec![],
            Plant::Modal { modes, n } => {
                let mut m: Vec<(f64, f64)> = modes[..n].iter().map(|m| (m.0, m.1)).collect();
                m.sort_by(|a, b| a.0.total_cmp(&b.0));
                m
            }
            Plant::TwoMass {
                m1,
                m2,
                k1,
                k2,
                c1,
                c2,
            } => {
                let a = [
                    k1 * k2,
                    (c1 + c2) * k2 + (k1 + k2) * c2 - 2.0 * c2 * k2,
                    m1 * k2 + (c1 + c2) * c2 + (k1 + k2) * m2 - c2 * c2,
                    m1 * c2 + (c1 + c2) * m2,
                    m1 * m2,
                ];
                let p = |s: Complex| {
                    let mut v = Complex::new(a[4], 0.0);
                    for c in a[..4].iter().rev() {
                        v = v * s + Complex::new(*c, 0.0);
                    }
                    v.scale(1.0 / a[4])
                };
                let mut r: Vec<Complex> = (0..4)
                    .map(|i| {
                        let b = Complex::new(0.4, 0.9);
                        let mut z = Complex::new(300.0, 0.0);
                        for _ in 0..i {
                            z = z * b;
                        }
                        z
                    })
                    .collect();
                for _ in 0..2000 {
                    for i in 0..4 {
                        let mut den = Complex::new(1.0, 0.0);
                        for j in 0..4 {
                            if j != i {
                                den = den * (r[i] - r[j]);
                            }
                        }
                        r[i] = r[i] - p(r[i]).div(den);
                    }
                }
                let mut m: Vec<(f64, f64)> = r
                    .iter()
                    .filter(|z| z.im > 0.0)
                    .map(|z| {
                        let w = z.abs();
                        (w / (2.0 * std::f64::consts::PI), -z.re / w)
                    })
                    .collect();
                for z in &r {
                    assert!(p(*z).abs() < 1e-6 * a[0] / a[4], "root {z:?}");
                }
                m.sort_by(|a, b| a.0.total_cmp(&b.0));
                m
            }
        }
    }
}

/// Integrate `plant` under the input `u(t)` from rest, RK4 with `sub`
/// steps per output interval `1/rate`; returns the output at
/// `t = i / rate` for `i < count`.
fn simulate(plant: Plant, u: &dyn Fn(f64) -> f64, rate: f64, sub: usize, count: usize) -> Vec<f64> {
    simulate_out(plant, u, rate, sub, count, false)
}

/// [`simulate`], with the output the acceleration or (`position`) the
/// position error of [`Plant::position`].
fn simulate_out(
    plant: Plant,
    u: &dyn Fn(f64) -> f64,
    rate: f64,
    sub: usize,
    count: usize,
    position: bool,
) -> Vec<f64> {
    let h = 1.0 / (rate * sub as f64);
    let mut s: State = [0.0; 6];
    let add = |a: &State, b: &State, k: f64| -> State {
        let mut r = *a;
        for (ri, bi) in r.iter_mut().zip(b) {
            *ri += k * bi;
        }
        r
    };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let t0 = i as f64 / rate;
        out.push(if position {
            plant.position(&s)
        } else {
            plant.deriv(&s, u(t0)).1
        });
        for j in 0..sub {
            let t = t0 + j as f64 * h;
            let (k1, _) = plant.deriv(&s, u(t));
            let (k2, _) = plant.deriv(&add(&s, &k1, h / 2.0), u(t + h / 2.0));
            let (k3, _) = plant.deriv(&add(&s, &k2, h / 2.0), u(t + h / 2.0));
            let (k4, _) = plant.deriv(&add(&s, &k3, h), u(t + h));
            for n in 0..6 {
                s[n] += h / 6.0 * (k1[n] + 2.0 * k2[n] + 2.0 * k3[n] + k4[n]);
            }
        }
    }
    out
}

/// How the sensor sees the axis.
#[derive(Clone, Copy)]
struct Sensor {
    /// Sensor frame from the axis frame (columns: the axis, the other
    /// horizontal axis, up).
    rot: [[f64; 3]; 3],
    /// Gravity on (in the printer's -Z).
    gravity: bool,
    /// rms noise per channel, g.
    noise: f64,
    /// Quantisation step, g (0: none).
    quant: f64,
    /// Scale error.
    scale: f64,
    seed: u64,
}

impl Default for Sensor {
    fn default() -> Self {
        Self {
            rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            gravity: true,
            noise: 0.004,
            quant: 0.0039,
            scale: 1.0,
            seed: 1,
        }
    }
}

struct Rec {
    times: Vec<f64>,
    accel: Vec<[f64; 3]>,
    commanded: Vec<f64>,
}

impl Rec {
    fn rec(&self) -> Recording<'_> {
        Recording {
            times: &self.times,
            accel: &self.accel,
            commanded: &self.commanded,
        }
    }

    /// Remove `len` samples at each of `at`.
    fn drop_bursts(&mut self, at: &[usize], len: usize) {
        let mut keep = vec![true; self.times.len()];
        for &a in at {
            for k in keep.iter_mut().skip(a).take(len) {
                *k = false;
            }
        }
        let mut i = 0;
        self.times.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        let mut i = 0;
        self.accel.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        let mut i = 0;
        self.commanded.retain(|_| {
            i += 1;
            keep[i - 1]
        });
    }
}

/// The plant's sensed acceleration along the axis through the sensor.
fn sense(axis_acc: &[f64], sensor: &Sensor) -> Vec<[f64; 3]> {
    let mut rng = Rng(sensor.seed);
    axis_acc
        .iter()
        .map(|a| {
            let world = [*a, 0.0, if sensor.gravity { G } else { 0.0 }];
            let mut v = [0.0; 3];
            for (i, vi) in v.iter_mut().enumerate() {
                *vi = (0..3).map(|j| sensor.rot[i][j] * world[j]).sum::<f64>() * sensor.scale;
                *vi += sensor.noise * G * rng.normal();
                if sensor.quant > 0.0 {
                    let q = sensor.quant * G;
                    *vi = (*vi / q).round() * q;
                }
            }
            v
        })
        .collect()
}

/// A sweep recorded through `sensor` on `plant` (0.5 s of rest after it).
fn record(plant: Plant, chirp: &Chirp, sensor: &Sensor) -> Rec {
    let count = ((chirp.end() + 0.5) * FS) as usize;
    let u = |t: f64| chirp.at(t);
    let y = simulate(plant, &u, FS, 5, count);
    let times: Vec<f64> = (0..count).map(|i| i as f64 / FS).collect();
    let commanded = times.iter().map(|t| chirp.at(*t)).collect();
    Rec {
        accel: sense(&y, sensor),
        times,
        commanded,
    }
}

fn opts() -> Options {
    Options::new(5.0, 130.0)
}

fn run(axis: Axis, plant: Plant, sensor: &Sensor) -> Result<AxisResult, Refusal> {
    let r = record(plant, &Chirp::default_sweep(), sensor);
    analyse(axis, &r.rec(), &opts())
}

fn show(r: &AxisResult) {
    println!(
        "g0 {:.3} residual {:.4} g1 {:.3} dir {:?}",
        r.orientation.gain, r.orientation.residual, r.orientation.scale, r.orientation.direction
    );
    for m in &r.modes {
        println!(
            "mode {:.2} Hz zeta {:.4} peak {:.2} hp {:?} {:?}",
            m.frequency, m.damping, m.peak_gain, m.damping_half_power, m.clarity
        );
    }
    for c in &r.candidates {
        println!(
            "{} {:.1} Hz z {:.2} V {:.4} len {:.4}",
            c.shaper.kind.name(),
            c.shaper.frequency,
            c.shaper.damping,
            c.remaining,
            c.length
        );
    }
    println!("{}", r.config_text(None));
}

fn rel(a: f64, b: f64) -> f64 {
    (a / b - 1.0).abs()
}

// ---------------------------------------------------------------- recovery

/// Section 5 `measure_finds_two_axis_modes` on synthetic data: X 48 Hz
/// ζ 0.08 and Y 37 Hz ζ 0.12, with gravity, 4 mg noise and 3.9 mg
/// quantisation. Tolerances are section 5's: `f_n` within 2 % (2.6
/// bins at 48 Hz: the Hann smear moves the peak far less), ζ within
/// 0.03 absolute (the smear widens a peak of half-power width 7.7 Hz
/// by under a bin), `g1` within 0.95 to 1.05 (the scale check's margin
/// for a correct sensor; review F6).
#[test]
fn finds_single_modes_on_x_and_y() {
    for (axis, f, zeta) in [(Axis::X, 48.0, 0.08), (Axis::Y, 37.0, 0.12)] {
        let r = run(axis, Plant::Single { f, zeta }, &Sensor::default()).unwrap();
        show(&r);
        let m = r.modes[0];
        assert!(rel(m.frequency, f) < 0.02, "{axis:?}: f_n {}", m.frequency);
        assert!(
            (m.damping - zeta).abs() < 0.03,
            "{axis:?}: zeta {}",
            m.damping
        );
        assert!(
            (0.95..=1.05).contains(&r.orientation.scale),
            "{}",
            r.orientation.scale
        );
        assert_eq!(r.modes.len(), 1, "one mode only: {:?}", r.modes);
        assert!(!r.flagged);
        assert!(
            r.config_text(None)
                .starts_with(&format!("axis \"{}\" {{ input-shaper", axis.name()))
        );
    }
}

/// H1 against the analytic response of the plant: at every used bin from
/// 10 to 120 Hz, `|H|` within 6 % of the model (the Hann window smears
/// the 48 Hz, ζ 0.08 peak, of half-power width 7.7 Hz, by about 2.5 % at
/// its top; the rest is noise averaged over about 95 segments), and the
/// used bins cover at least 90 % of that range.
#[test]
fn h1_matches_the_analytic_response() {
    let (f, zeta) = (48.0, 0.08);
    let r = run(Axis::X, Plant::Single { f, zeta }, &Sensor::default()).unwrap();
    let p = &r.plot;
    let mut worst: f64 = 0.0;
    let (mut used, mut total) = (0, 0);
    for i in 0..p.frequency.len() {
        let fi = p.frequency[i];
        if !(10.0..=120.0).contains(&fi) {
            continue;
        }
        total += 1;
        if p.used[i] {
            used += 1;
            let truth = fit::model_sqr(fi, f, zeta).sqrt();
            worst = worst.max(rel(p.gain[i], truth));
        }
    }
    println!("worst H1 error {worst:.4}, used {used}/{total}");
    assert!(worst < 0.06, "{worst}");
    assert!(used * 10 >= total * 9, "{used}/{total}");
}

/// Section 5 `measure_two_mass_plant`: a two-mass plant (not of the fit's
/// family; review F19) whose true modes come from its eigenvalues: both
/// found within 3 % of `f_n` (section 5), the stronger (lower) first.
/// The additive modal model fits the series chain too (its damping is not
/// proportional, so the model is close rather than exact): `f_n` errors
/// seen 0.04 % and 0.27 %, damping within 0.01 absolute (tighter than
/// section 5's 0.03 for single modes, five times the error seen, 0.0021),
/// both good.
#[test]
fn finds_both_modes_of_a_two_mass_plant() {
    let plant = Plant::two_mass();
    let truth = plant.modes();
    println!("truth {truth:?}");
    assert_eq!(truth.len(), 2);
    assert!(rel(truth[0].0, 45.8) < 0.01 && rel(truth[1].0, 89.7) < 0.01);
    let r = run(Axis::X, plant, &Sensor::default()).unwrap();
    show(&r);
    assert!(r.modes.len() >= 2, "{:?}", r.modes);
    assert!(rel(r.modes[0].frequency, truth[0].0) < 0.03);
    assert!(rel(r.modes[1].frequency, truth[1].0) < 0.03);
    assert!(r.modes[0].peak_gain > r.modes[1].peak_gain);
    for (m, t) in r.modes.iter().zip(&truth) {
        assert!((m.damping - t.1).abs() < 0.01, "{m:?} vs {t:?}");
        assert!(m.clarity == Clarity::Good);
    }
    assert!(
        (0.95..=1.05).contains(&r.orientation.scale),
        "{}",
        r.orientation.scale
    );
}

/// Section 5 `measure_low_damping`: 48 Hz, ζ 0.03: `f_n` within 1 %, ζ
/// within +0.02 / -0.01 of the truth (the window and the sweep can only
/// widen a sharp peak, so the error is allowed to be larger upward).
#[test]
fn low_damping() {
    let (f, zeta) = (48.0, 0.03);
    let r = run(Axis::X, Plant::Single { f, zeta }, &Sensor::default()).unwrap();
    show(&r);
    let m = r.modes[0];
    assert!(rel(m.frequency, f) < 0.01, "{}", m.frequency);
    assert!(
        m.damping - zeta < 0.02 && zeta - m.damping < 0.01,
        "{}",
        m.damping
    );
}

/// Section 5 `measure_low_mode` and review F6: a 25 Hz, ζ 0.1 mode found
/// within 2 % and the attachment and scale checks pass (`g0` is about
/// 1.07 over 5 to 8 Hz, `g1` within 0.95 to 1.05).
#[test]
fn low_mode_passes_the_gain_checks() {
    let (f, zeta) = (25.0, 0.1);
    let r = run(Axis::X, Plant::Single { f, zeta }, &Sensor::default()).unwrap();
    show(&r);
    assert!(rel(r.modes[0].frequency, f) < 0.02);
    assert!(
        (r.orientation.gain - 1.074).abs() < 0.03,
        "{}",
        r.orientation.gain
    );
    assert!((0.95..=1.05).contains(&r.orientation.scale));
}

/// Sensor rotated 30° about Z and upside down (180° about X), gravity
/// on: the direction is found (within 0.01 of each component: the noise
/// over the orientation band is about 0.1 % of the signal there) and the
/// mode within 2 %.
#[test]
fn rotated_sensor_with_gravity() {
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    // R = Rx(180°) · Rz(30°)
    let rz = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
    let rx = [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
    let mut rot = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            rot[i][j] = (0..3).map(|k| rx[i][k] * rz[k][j]).sum();
        }
    }
    let sensor = Sensor {
        rot,
        seed: 7,
        ..Sensor::default()
    };
    let r = run(
        Axis::X,
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &sensor,
    )
    .unwrap();
    show(&r);
    let d = r.orientation.direction;
    for i in 0..3 {
        assert!(
            (d[i] - rot[i][0]).abs() < 0.01,
            "{d:?} vs column {:?}",
            [rot[0][0], rot[1][0], rot[2][0]]
        );
    }
    assert!(rel(r.modes[0].frequency, 48.0) < 0.02);
}

/// A scale error of 8 (a wrong range setting) is refused by the scale
/// check, 1/8 by the attachment gain; 1.1 (inside the accepted range) is
/// accepted.
#[test]
fn scale_errors_are_refused() {
    let plant = Plant::Single {
        f: 48.0,
        zeta: 0.08,
    };
    let big = run(
        Axis::X,
        plant,
        &Sensor {
            scale: 8.0,
            ..Sensor::default()
        },
    )
    .unwrap_err();
    println!("{big}");
    assert!(
        matches!(big, Refusal::Scale { scale } if scale > 7.0 && scale < 9.0),
        "{big:?}"
    );
    let small = run(
        Axis::X,
        plant,
        &Sensor {
            scale: 0.125,
            ..Sensor::default()
        },
    )
    .unwrap_err();
    println!("{small}");
    assert!(
        matches!(small, Refusal::LowGain { gain, .. } if gain < 0.15),
        "{small:?}"
    );
    let ok = run(
        Axis::X,
        plant,
        &Sensor {
            scale: 1.1,
            ..Sensor::default()
        },
    )
    .unwrap();
    assert!((ok.orientation.scale - 1.1).abs() < 0.05);
}

/// Lost samples: 0.5 % in four bursts (a FIFO overflow each) changes the
/// mode by under 1 %; 3 % is refused with the count.
#[test]
fn lost_samples() {
    let plant = Plant::Single {
        f: 48.0,
        zeta: 0.08,
    };
    let mut r = record(plant, &Chirp::default_sweep(), &Sensor::default());
    let n = r.times.len();
    let burst = n / 200 / 4;
    r.drop_bursts(&[n / 5, 2 * n / 5, 3 * n / 5, 4 * n / 5], burst);
    let a = analyse(Axis::X, &r.rec(), &opts()).unwrap();
    show(&a);
    assert!(a.lost > 0.004 && a.lost < 0.006, "{}", a.lost);
    assert!(rel(a.modes[0].frequency, 48.0) < 0.01);
    let mut r = record(plant, &Chirp::default_sweep(), &Sensor::default());
    let at: Vec<usize> = (1..30).map(|i| i * n / 31).collect();
    r.drop_bursts(&at, n * 3 / 100 / 29 + 1);
    let e = analyse(Axis::X, &r.rec(), &opts()).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, Refusal::Lost { percent, .. } if (2.9..3.2).contains(&percent)),
        "{e:?}"
    );
}

// ---------------------------------------------------------------- refusals

fn assert_refused(e: Result<AxisResult, Refusal>, check: impl Fn(&Refusal) -> bool) {
    match e {
        Ok(r) => panic!("not refused: {:?}", r.modes),
        Err(e) => {
            println!("{e}");
            assert!(check(&e), "{e:?}");
            assert!(!e.to_string().is_empty());
        }
    }
}

/// Every malformed input gives its refusal, never a panic.
#[test]
fn malformed_inputs_are_refused() {
    let o = opts();
    let empty = Recording {
        times: &[],
        accel: &[],
        commanded: &[],
    };
    assert_refused(analyse(Axis::X, &empty, &o), |e| {
        matches!(e, Refusal::TooShort { samples: 0, .. })
    });
    let good = record(
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &Chirp::new(5.0, 20.0, 4.0, 6000.0),
        &Sensor::default(),
    );
    let short = Recording {
        times: &good.times[..1000],
        accel: &good.accel[..1000],
        commanded: &good.commanded[..1000],
    };
    assert_refused(analyse(Axis::X, &short, &o), |e| {
        matches!(
            e,
            Refusal::TooShort {
                samples: 1000,
                needed: 5120
            }
        )
    });
    let mism = Recording {
        accel: &good.accel[..good.accel.len() - 1],
        ..good.rec()
    };
    assert_refused(analyse(Axis::X, &mism, &o), |e| {
        matches!(e, Refusal::Lengths { .. })
    });
    assert_refused(analyse(Axis::Z, &good.rec(), &o), |e| {
        matches!(e, Refusal::Axis("Z"))
    });
    for (lo, hi) in [
        (130.0, 5.0),
        (f64::NAN, 130.0),
        (0.0, 130.0),
        (5.0, 7.0),
        (5.0, 500.0),
    ] {
        assert_refused(analyse(Axis::X, &good.rec(), &Options::new(lo, hi)), |e| {
            matches!(e, Refusal::Band { .. })
        });
    }
    let mut bad_seg = o;
    bad_seg.segment = 1000;
    assert_refused(analyse(Axis::X, &good.rec(), &bad_seg), |e| {
        matches!(e, Refusal::Band { .. })
    });

    for (what, v) in [
        ("nan", f64::NAN),
        ("inf", f64::INFINITY),
        ("-inf", f64::NEG_INFINITY),
    ] {
        let mut t = good.times.clone();
        t[100] = v;
        let r = Recording {
            times: &t,
            ..good.rec()
        };
        assert_refused(analyse(Axis::X, &r, &o), |e| {
            matches!(
                e,
                Refusal::NotFinite {
                    what: "time",
                    index: 100
                }
            )
        });
        let mut a = good.accel.clone();
        a[200][1] = v;
        let r = Recording {
            accel: &a,
            ..good.rec()
        };
        assert_refused(analyse(Axis::X, &r, &o), |e| {
            matches!(
                e,
                Refusal::NotFinite {
                    what: "accelerometer value",
                    index: 200
                }
            )
        });
        let mut c = good.commanded.clone();
        c[300] = v;
        let r = Recording {
            commanded: &c,
            ..good.rec()
        };
        assert_refused(analyse(Axis::X, &r, &o), |e| {
            matches!(
                e,
                Refusal::NotFinite {
                    what: "commanded value",
                    index: 300
                }
            )
        });
        let _ = what;
    }
    // timestamps going back, repeating, or bunching
    for (i, v) in [(500usize, -1.0), (500, 0.0), (500, 0.2)] {
        let mut t = good.times.clone();
        t[500] = t[499] + v / FS;
        let r = Recording {
            times: &t,
            ..good.rec()
        };
        assert_refused(
            analyse(Axis::X, &r, &o),
            |e| matches!(e, Refusal::Timestamps { index } if *index == i),
        );
    }
    // finite but overflowing values, and everything zero
    let huge: Vec<[f64; 3]> = good
        .accel
        .iter()
        .map(|v| [v[0] * 1e300, v[1] * 1e300, v[2]])
        .collect();
    let r = Recording {
        accel: &huge,
        ..good.rec()
    };
    assert_refused(analyse(Axis::X, &r, &o), |e| {
        matches!(e, Refusal::NotFollowing { .. })
    });
    let hugec: Vec<f64> = good.commanded.iter().map(|v| v * 1e300).collect();
    let r = Recording {
        commanded: &hugec,
        ..good.rec()
    };
    assert_refused(analyse(Axis::X, &r, &o), |_| true);
    let zeros = vec![[0.0; 3]; good.times.len()];
    let zc = vec![0.0; good.times.len()];
    let r = Recording {
        accel: &zeros,
        commanded: &zc,
        ..good.rec()
    };
    assert_refused(analyse(Axis::X, &r, &o), |e| {
        matches!(e, Refusal::NoExcitation { .. })
    });
    // nonsense options never panic
    let mut odd = o;
    odd.coherence_min = f64::NAN;
    odd.peak_min = f64::NAN;
    odd.max_modes = 0;
    odd.segment = 1 << 40;
    assert_refused(analyse(Axis::X, &good.rec(), &odd), |e| {
        matches!(e, Refusal::TooShort { .. })
    });
    odd.segment = 2048;
    assert_refused(analyse(Axis::X, &good.rec(), &odd), |_| true);
    // NaN limits fail closed (review finding 7; `Options` fields are
    // private, so only a test can set them)
    let mut nan = o;
    nan.lost_max = f64::NAN;
    nan.gain_min = f64::NAN;
    nan.residual_max = f64::NAN;
    let mut lossy = Rec {
        times: good.times.clone(),
        accel: good.accel.clone(),
        commanded: good.commanded.clone(),
    };
    let len = lossy.times.len();
    lossy.drop_bursts(&[len / 3], len / 10);
    assert_refused(analyse(Axis::X, &lossy.rec(), &nan), |e| {
        matches!(e, Refusal::Lost { .. })
    });
    let small: Vec<[f64; 3]> = good
        .accel
        .iter()
        .map(|v| [v[0] / 8.0, v[1] / 8.0, v[2]])
        .collect();
    let mut nan = o;
    nan.gain_min = f64::NAN;
    assert_refused(
        analyse(
            Axis::X,
            &Recording {
                accel: &small,
                ..good.rec()
            },
            &nan,
        ),
        |e| matches!(e, Refusal::LowGain { .. }),
    );
    let mut nan = o;
    nan.residual_max = f64::NAN;
    assert_refused(analyse(Axis::X, &good.rec(), &nan), |e| {
        matches!(e, Refusal::NotFollowing { .. })
    });
    // gaps that leave too few whole segments (each under the 1 % budget
    // in total, but every 1500 samples)
    let mut g = record(
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &Chirp::new(5.0, 20.0, 4.0, 6000.0),
        &Sensor::default(),
    );
    let n = g.times.len();
    let at: Vec<usize> = (1..n / 1500).map(|i| i * 1500).collect();
    g.drop_bursts(&at, 1);
    assert_refused(analyse(Axis::X, &g.rec(), &Options::new(5.0, 20.0)), |e| {
        matches!(e, Refusal::Segments { .. })
    });
}

/// Garbage data (section 3.6.6, review F20): a message, not a wrong
/// answer.
#[test]
fn garbage_data_gives_a_message() {
    let chirp = Chirp::default_sweep();
    let good = record(
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &chirp,
        &Sensor::default(),
    );
    let o = opts();
    // commanded all zero
    let zero = vec![0.0; good.times.len()];
    let r = Recording {
        commanded: &zero,
        ..good.rec()
    };
    assert_refused(analyse(Axis::X, &r, &o), |e| {
        matches!(e, Refusal::NoExcitation { .. })
    });
    // stuck sensor (and a saturated one: stuck at full scale)
    for v in [[12.0, -3.0, G], [16.0 * G, 16.0 * G, 16.0 * G]] {
        let stuck = vec![v; good.times.len()];
        let r = Recording {
            accel: &stuck,
            ..good.rec()
        };
        assert_refused(analyse(Axis::X, &r, &o), |e| {
            matches!(e, Refusal::NotFollowing { .. })
        });
    }
    // random data, and the bed-slinger case: Y asked from a toolhead
    // sensor that does not move in Y (gravity and noise only)
    let mut rng = Rng(99);
    let random: Vec<[f64; 3]> = (0..good.times.len())
        .map(|_| {
            [
                rng.normal() * 2.0 * G,
                rng.normal() * 2.0 * G,
                rng.normal() * 2.0 * G,
            ]
        })
        .collect();
    let r = Recording {
        accel: &random,
        ..good.rec()
    };
    assert_refused(analyse(Axis::X, &r, &o), |e| {
        matches!(e, Refusal::NotFollowing { .. })
    });
    let still = sense(&vec![0.0; good.times.len()], &Sensor::default());
    let r = Recording {
        accel: &still,
        ..good.rec()
    };
    assert_refused(
        analyse(Axis::Y, &r, &o),
        |e| matches!(e, Refusal::NotFollowing { residual_percent, .. } if *residual_percent > 90.0),
    );
    // follows at low frequency, then the sensor stops (noise only after
    // 3 s, about 11 Hz into the sweep)
    let mut dies = good.accel.clone();
    let mut rng = Rng(5);
    for (i, v) in dies.iter_mut().enumerate() {
        if good.times[i] > 3.0 {
            *v = [
                rng.normal() * 0.004 * G,
                rng.normal() * 0.004 * G,
                G + rng.normal() * 0.004 * G,
            ];
        }
    }
    let r = Recording {
        accel: &dies,
        ..good.rec()
    };
    assert_refused(
        analyse(Axis::X, &r, &o),
        |e| matches!(e, Refusal::NoUsableResponse { above } if *above < 20.0),
    );
    // a rigid axis: clean, no peak
    assert_refused(run(Axis::X, Plant::Rigid, &Sensor::default()), |e| {
        matches!(e, Refusal::NoResonance { .. })
    });
    // a mode above the band
    assert_refused(
        run(
            Axis::X,
            Plant::Single {
                f: 200.0,
                zeta: 0.08,
            },
            &Sensor::default(),
        ),
        |e| matches!(e, Refusal::NoResonance { .. }),
    );
}

// ---------------------------------------------------------------- scoring

/// The suggested shaper, applied with the shaping code's impulses to a
/// corner on the plant (one acceleration edge; position error rms over
/// 1 s, shaped from its last impulse: the reference of
/// `shaping::residual`'s normalisation), cuts the ringing to at most 0.2
/// of unshaped (section 5: at least 5 times lower) and is backed by the
/// score ([`assert_ringing_backed`]). On a single mode the measured ratio
/// is `residual` at the true mode, also 5 % off (within 0.002 + 5 %: the
/// 50 µs integration step quantises the impulse times, seen 0.0011 where
/// `residual` is 0, and the rms of a decaying sinusoid over a finite
/// window depends a little on its starting phase, seen 3.5 %), so the time-domain reference and the score agree by
/// construction there; the two-mass chain is not of the fit's family.
#[test]
fn suggestion_reduces_ringing() {
    for plant in [
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        Plant::Single {
            f: 37.0,
            zeta: 0.12,
        },
        Plant::two_mass(),
    ] {
        let r = analysed(plant);
        show(&r);
        let c = r.suggestion;
        let ratio = ringing(plant, &c.shaper, Move::Edge);
        println!("ringing ratio {ratio:.4}, predicted {:.4}", c.remaining);
        assert!(ratio <= 0.2, "ratio {ratio}");
        assert_ringing_backed(&r, plant);
        if let Plant::Single { f, zeta } = plant {
            for s in [0.95, 1.0, 1.05] {
                let exact = residual(&crate::shaping::impulses(&c.shaper), f * s, zeta);
                let real = ringing(plant.scaled(s), &c.shaper, Move::Edge);
                assert!(
                    (real - exact).abs() < 0.002 + 0.05 * exact,
                    "{s}: {real} vs {exact}"
                );
            }
        }
    }
}

/// The suggestion follows the suggestion rule with its target on real
/// results, and prefers a shorter shaper that passes to a longer one that
/// leaves less (review finding 3: on the 48 Hz, ζ 0.08 plant `zv` really
/// leaves 0.1 %, and at most 7 % with the mode 5 % off, so it passes and
/// is suggested; as built before, the band average gave it 14 % and
/// `mzv` was suggested). Every candidate's text is in the config's
/// ranges; the config comment gives both numbers and the tolerance.
#[test]
fn suggestion_is_the_shortest_that_passes() {
    let r = run(
        Axis::X,
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &Sensor::default(),
    )
    .unwrap();
    let shortest = (0..3)
        .filter(|i| r.candidates[*i].passes)
        .min_by(|a, b| r.candidates[*a].length.total_cmp(&r.candidates[*b].length));
    assert_eq!(Some(r.suggested), shortest);
    let c = r.suggestion;
    assert_eq!(c.shaper.kind, ShaperKind::Zv);
    assert!(c.passes && !r.flagged && c.worst > c.remaining);
    let zvd = r.candidates[2];
    assert!(zvd.worst < c.worst && zvd.length > c.length);
    let text = r.config_text(None);
    println!("{text}");
    assert!(
        text.ends_with(&format!(
            "remaining vibration under 1 %, at most {:.0} % if the resonances are up to 5 % off",
            c.worst * 100.0
        )),
        "{text}"
    );
    for c in &r.candidates {
        assert_eq!(c.passes, c.remaining <= 0.1 && c.worst <= 0.1);
        c.shaper.check().unwrap();
        assert!(c.corner_cut(5.0) > 0.0);
    }
    assert_eq!(r.plot.shaped.len(), 3);
    assert!(r.plot.frequency.len() > 150 && r.plot.frequency.len() < 170);
}

/// The suggested line pasted into the axis block of a real printer config
/// loads with `kiseki-config` and gives the same shaper bit for bit.
#[test]
fn config_text_round_trips_through_the_loader() {
    let r = run(
        Axis::X,
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &Sensor::default(),
    )
    .unwrap();
    let line = r.config_line();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let src =
        std::fs::read_to_string(root.join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
            .unwrap();
    let marker = "    // input-shaper \"mzv\" frequency=40 damping=0.1\n";
    assert!(src.contains(marker));
    let text = src.replacen(marker, &format!("    {line}\n"), 1);
    let dir = std::env::temp_dir().join(format!("kiseki-resonance-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("printer.kdl");
    std::fs::write(&file, text).unwrap();
    let opts = kiseki_config::LoadOptions {
        board_dirs: vec![root.join("configs/boards")],
        include_dirs: vec![],
        ..Default::default()
    };
    let cfg = kiseki_config::PrinterConfig::load(&file, &opts);
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = cfg.unwrap();
    assert_eq!(cfg.axes[0].input_shaper, Some(r.suggestion.shaper));
    println!("{line}");
}

/// The half-power cross-check: an exact single-mode response is not
/// flagged; the same response with its top flattened (as two close modes
/// or a peak smeared by the sweep would look) is not clear.
#[test]
fn half_power_cross_check_flags_a_bad_peak() {
    let (f, zeta) = (48.0, 0.05);
    let df = 1600.0 / 2048.0;
    let mk = |flatten: bool| -> Vec<Point> {
        (7..=166)
            .map(|k| {
                let fk = k as f64 * df;
                let mut h = fit::model(fk, f, zeta);
                if flatten && h.abs() > 5.0 {
                    h = h.scale(5.0 / h.abs());
                }
                Point {
                    k,
                    f: fk,
                    gain: h.abs(),
                    h,
                }
            })
            .collect()
    };
    let o = opts();
    let clean = find_modes(&mk(false), &o, 8.0);
    println!("{clean:?}");
    assert_eq!(clean.modes.len(), 1);
    assert!(clean.modes[0].clarity == Clarity::Good && !clean.merged);
    let flat = find_modes(&mk(true), &o, 8.0);
    println!("{flat:?}");
    assert!(
        flat.modes.len() == 1 && flat.modes[0].clarity == Clarity::NotClear,
        "{flat:?}"
    );
}

// ---------------------------------------------------------------- ringing

/// The reference move for the ringing a shaper leaves.
#[derive(Clone, Copy, Debug)]
enum Move {
    /// One acceleration edge (3000 mm/s² from then on): a corner, the
    /// reference of the score. The ringing is the position
    /// error's rms over 1 s with the steady deflection removed.
    Edge,
}

/// Ringing ratio of `s` on `plant` for `mv`: shaped over unshaped rms
/// (the shaped one from its last impulse, the reference of
/// `shaping::residual`'s normalisation). The review's other moves (30 ms
/// acceleration doublets measured in acceleration, 10 to 100 ms steps
/// released again) are discussed in proposal section 12: their ratio
/// depends on the move's timing and on the metric, not only on the shaper.
fn ringing(plant: Plant, s: &ShaperConfig, mv: Move) -> f64 {
    let Move::Edge = mv;
    let imp = crate::shaping::impulses(s);
    let len = imp.iter().map(|i| i.1).fold(0.0, f64::max);
    let a = 3000.0;
    let base = move |t: f64| if t >= 0.0 { a } else { 0.0 };
    let shaped = |t: f64| imp.iter().map(|(ai, ti)| ai * base(t - ti)).sum::<f64>();
    let rate = 20_000.0;
    let count = (rate * (len + 2.5)) as usize;
    let y0 = simulate_out(plant, &base, rate, 1, count, true);
    let y1 = simulate_out(plant, &shaped, rate, 1, count, true);
    // the steady deflection of the held acceleration (decayed by the end)
    let rms = |y: &[f64], from: f64| {
        let y_inf = y.last().copied().unwrap_or(0.0);
        let i0 = (from * rate) as usize;
        let i1 = i0 + rate as usize;
        (y[i0..i1].iter().map(|v| (v - y_inf).powi(2)).sum::<f64>() / (i1 - i0) as f64).sqrt()
    };
    rms(&y1, len) / rms(&y0, 0.0)
}

/// The suggestion's real ringing exceeds its predicted value by at most
/// this (review finding 9). The score uses the fitted modes, whose ζ is
/// off by up to 0.01 on these plants: a mistuned damping of 0.01 leaves
/// about `π/2 · 0.01 ≈ 0.016` of a `zv` at its mode. Seen at most 0.010
/// nominal (15 Hz, fitted ζ 0.109 for 0.1) and 0.005 at ±5 %.
const MARGIN: f64 = 0.02;

/// Record `plant` with the default sweep and sensor and analyse it.
fn analysed(plant: Plant) -> AxisResult {
    run(Axis::X, plant, &Sensor::default()).unwrap()
}

/// Every true mode found: the count, `f_n` within `f_tol` relative and
/// ζ within `z_tol`; the result not unresolved.
fn assert_modes(r: &AxisResult, plant: Plant, f_tol: f64, z_tol: f64) {
    show(r);
    let truth = plant.modes();
    assert_eq!(r.modes.len(), truth.len(), "{:?}", r.modes);
    let mut found: Vec<Mode> = r.modes.clone();
    found.sort_by(|a, b| a.frequency.total_cmp(&b.frequency));
    for (m, t) in found.iter().zip(&truth) {
        assert!(rel(m.frequency, t.0) < f_tol, "{m:?} vs {t:?}");
        assert!((m.damping - t.1).abs() < z_tol, "{m:?} vs {t:?}");
        assert!(m.clarity == Clarity::Good, "{m:?}");
    }
    assert_eq!(r.unresolved, r.by_magnitude);
}

/// The suggestion's real ringing after a corner (review finding 9):
/// on the plant at most the predicted value plus [`MARGIN`],
/// and with every plant frequency moved by -5 % and +5 % at most the
/// worst case plus [`MARGIN`]. For a resolved suggestion that passes, the
/// real ringing is then within 10 % + [`MARGIN`].
fn assert_ringing_backed(r: &AxisResult, plant: Plant) {
    let c = r.suggestion;
    let real = ringing(plant, &c.shaper, Move::Edge);
    println!("real ringing {real:.4}, predicted {:.4}", c.remaining);
    assert!(
        real <= c.remaining + MARGIN,
        "real {real} vs {}",
        c.remaining
    );
    for s in [1.0 - r.tolerance, 1.0 + r.tolerance] {
        let moved = ringing(plant.scaled(s), &c.shaper, Move::Edge);
        println!("  plant x{s}: {moved:.4}, worst {:.4}", c.worst);
        assert!(moved <= c.worst + MARGIN, "x{s}: {moved} vs {}", c.worst);
    }
}

// ------------------------------------------------------- modal-sum plants
//
// Review finding 1: plants whose modes add at the sensor (`Plant::Modal`),
// the general response of a proportionally damped structure at one
// point. The joint fit finds every mode with `f_n` within 1 % (section 5
// asks 3 %; the errors seen are at most 0.05 %: the fit on the complex H1
// interpolates between the 0.78 Hz bins) and ζ within 0.01 (seen at most
// 0.003: the Hann window widens a peak slightly; tighter than section 5's
// 0.03 for single modes, as the two-mass test).

/// Two close modes, 40 (0.6) and 56 Hz (0.4), ζ 0.06 (as built before:
/// 38.89 ζ 0.222 and 61.83 ζ 0.179).
#[test]
fn modal_close_modes() {
    let plant = Plant::modal(&[(40.0, 0.06, 0.6), (56.0, 0.06, 0.4)]);
    let r = analysed(plant);
    assert_modes(&r, plant, 0.01, 0.01);
    assert_ringing_backed(&r, plant);
}

/// 40 (0.6) and 50 Hz (0.4): the 50 Hz peak lies within ±30 % of the
/// stronger one, so it is not started from; the model does not explain
/// it, so it is tried as an added mode and kept.
#[test]
fn modal_merged_peak_is_added() {
    let plant = Plant::modal(&[(40.0, 0.06, 0.6), (50.0, 0.06, 0.4)]);
    let r = analysed(plant);
    assert_modes(&r, plant, 0.01, 0.01);
    assert_ringing_backed(&r, plant);
}

/// Two far modes, 35 (0.6) and 90 Hz (0.4) (as built before: 90 Hz at
/// ζ 0.027).
#[test]
fn modal_far_modes() {
    let plant = Plant::modal(&[(35.0, 0.06, 0.6), (90.0, 0.06, 0.4)]);
    let r = analysed(plant);
    assert_modes(&r, plant, 0.01, 0.01);
    assert_ringing_backed(&r, plant);
}

/// Three modes, 38 (0.5), 55 (0.3), 85 Hz (0.2). As built first: 35.1 Hz
/// ζ 0.39, an unflagged `mzv` at 25.6 Hz with "remaining 10 %" that really
/// leaves 26 to 56 %. Now every mode is found and the suggestion (`mzv`
/// at the main mode: the upper modes carry little of the position
/// ringing) passes, backed by the plant.
#[test]
fn modal_three_modes() {
    let plant = Plant::modal(&[(38.0, 0.06, 0.5), (55.0, 0.05, 0.3), (85.0, 0.05, 0.2)]);
    let r = analysed(plant);
    assert_modes(&r, plant, 0.01, 0.01);
    assert_ringing_backed(&r, plant);
    assert!(!r.flagged && r.suggestion.passes);
}

/// When no shaper passes, the suggestion is the one of least worst case,
/// flagged, with its numbers and "above the 10 % target": the three-mode
/// plant against a 2 % target (set in the test; no candidate holds it).
#[test]
fn nothing_passes_is_flagged() {
    let plant = Plant::modal(&[(38.0, 0.06, 0.5), (55.0, 0.05, 0.3), (85.0, 0.05, 0.2)]);
    let rec = record(plant, &Chirp::default_sweep(), &Sensor::default());
    let mut o = opts();
    o.suggest_limit = 0.02;
    let r = analyse(Axis::X, &rec.rec(), &o).unwrap();
    show(&r);
    assert!(r.flagged && !r.unresolved && !r.suggestion.passes);
    let least = (0..3)
        .min_by(|a, b| r.candidates[*a].worst.total_cmp(&r.candidates[*b].worst))
        .unwrap();
    assert_eq!(r.suggested, least);
    assert!(r.config_text(None).ends_with("; above the 10 % target"));
}

/// An antiresonance: 40 (1.3) and 60 Hz (-0.3), ζ 0.05 (as built before:
/// 58.94 ζ 0.196 for the second).
#[test]
fn modal_antiresonance() {
    let plant = Plant::modal(&[(40.0, 0.05, 1.3), (60.0, 0.05, -0.3)]);
    let r = analysed(plant);
    assert_modes(&r, plant, 0.01, 0.01);
    assert!(r.modes[1].participation < 0.0, "{:?}", r.modes);
    assert_ringing_backed(&r, plant);
}

/// Three close modes, 38 (0.6), 50 (0.3), 62 Hz (0.1): all found, and
/// the suggestion backed (as built before, the band average gave 0.092
/// against a real 0.133).
#[test]
fn modal_three_close_modes() {
    let plant = Plant::modal(&[(38.0, 0.06, 0.6), (50.0, 0.05, 0.3), (62.0, 0.05, 0.1)]);
    let r = analysed(plant);
    assert_modes(&r, plant, 0.01, 0.01);
    assert_ringing_backed(&r, plant);
}

/// Broad single modes, 48 Hz at ζ 0.3 and 0.45 (the peak lies well below
/// `f_n` and the window holds no half-power point): `f_n` within 1 %, ζ
/// within 0.02 (seen 0.0015).
#[test]
fn broad_modes() {
    for zeta in [0.3, 0.45] {
        let plant = Plant::Single { f: 48.0, zeta };
        let r = analysed(plant);
        assert_modes(&r, plant, 0.01, 0.02);
        assert_ringing_backed(&r, plant);
    }
}

/// Review finding 2: what the model cannot resolve is said, not given a
/// number: two modes 10 % apart (40 and 44 Hz, ζ 0.05, half-power bands
/// overlapping) and a sensor clipped at 1.2 g (a flattened peak) are
/// unresolved, the suggestion flagged, and the config text names no
/// remaining vibration.
#[test]
fn unresolved_results_say_so() {
    let overlap = Plant::modal(&[(40.0, 0.05, 0.5), (44.0, 0.05, 0.5)]);
    let mut clipped = record(
        Plant::Single {
            f: 48.0,
            zeta: 0.08,
        },
        &Chirp::default_sweep(),
        &Sensor::default(),
    );
    for a in clipped.accel.iter_mut() {
        a[0] = a[0].clamp(-1.2 * G, 1.2 * G);
    }
    for r in [
        analysed(overlap),
        analyse(Axis::X, &clipped.rec(), &opts()).unwrap(),
    ] {
        show(&r);
        assert!(r.unresolved && r.flagged);
        let text = r.config_text(Some("2026-12-06"));
        assert!(!text.contains('%'), "{text}");
        assert!(
            text.contains("frequency is not clear") && text.contains("test print"),
            "{text}"
        );
        assert!(text.contains("measured 2026-12-06;"), "{text}");
    }
}

/// The phase is used, so a delay between the commanded and the sensed
/// signal (sensor filter, timestamp offset) is part of the model: the
/// sensor 3 samples late (1.9 ms, 32° at 48 Hz) gives the same mode
/// (`f_n` within 0.5 %, ζ within 0.005 of the undelayed result), resolved.
#[test]
fn sensor_delay_is_modelled() {
    let plant = Plant::Single {
        f: 48.0,
        zeta: 0.08,
    };
    let mut rec = record(plant, &Chirp::default_sweep(), &Sensor::default());
    let first = rec.accel[0];
    rec.accel.rotate_right(3);
    rec.accel[..3].fill(first);
    let r = analyse(Axis::X, &rec.rec(), &opts()).unwrap();
    show(&r);
    let base = analysed(plant);
    assert!(rel(r.modes[0].frequency, base.modes[0].frequency) < 0.005);
    assert!((r.modes[0].damping - base.modes[0].damping).abs() < 0.005);
    assert!(!r.unresolved && r.modes.len() == 1);
}

/// Review finding 6: two starts on one mode collapse onto it; the weaker
/// is dropped and the result says so (exact single-mode data).
#[test]
fn collapsed_modes_are_merged() {
    let df = 1600.0 / 2048.0;
    let used: Vec<Point> = (7..=166)
        .map(|k| {
            let f = k as f64 * df;
            let h = fit::model(f, 48.0, 0.08);
            Point {
                k,
                f,
                gain: h.abs(),
                h,
            }
        })
        .collect();
    let init = |i: usize, f: f64| {
        (
            i,
            modal::Init {
                f,
                zeta: 0.08,
                lo: 0.7 * f,
                hi: 1.3 * f,
            },
        )
    };
    let peak = (48.0 / df) as usize - 7;
    let a = attempt(
        &used,
        8.0,
        true,
        vec![init(peak, 47.0), init(peak + 3, 50.0)],
    )
    .unwrap();
    println!("{:?}", a.joint);
    assert_eq!(a.joint.modes.len(), 1);
    assert!(a.collapsed);
    assert!(rel(a.joint.modes[0].f, 48.0) < 1e-4);
}

/// Review finding 4: a mode near the orientation band no longer reads as
/// "not following": `f_min` 20 with a 24 Hz mode (as built before:
/// refused, residual 42 %), and 9, 12 and 15 Hz modes with the default
/// sweep. Each found within 2 % (section 5), `g1` within 0.95 to 1.05,
/// the residual under 10 % (seen 0.074 at 9 Hz, under 0.02 for the rest;
/// as built before 0.232 at 9 Hz).
#[test]
fn orientation_band_near_a_mode() {
    for (f, f_min) in [(24.0, 20.0), (9.0, 5.0), (12.0, 5.0), (15.0, 5.0)] {
        let plant = Plant::Single { f, zeta: 0.1 };
        let rec = record(plant, &Chirp::default_sweep(), &Sensor::default());
        let r = analyse(Axis::X, &rec.rec(), &Options::new(f_min, 130.0)).unwrap();
        show(&r);
        assert!(rel(r.modes[0].frequency, f) < 0.02, "{f}");
        assert!((0.95..=1.05).contains(&r.orientation.scale), "{f}");
        assert!(r.orientation.residual < 0.1, "{f}");
        assert!(r.orientation.direction[0] > 0.999, "{f}");
    }
}

/// Review finding 5: lost CAN batches (8 samples each, at random over the
/// sweep). 0.5 % lost still gives the mode within 1 %; at 0.9 % every
/// stretch covering 5 to 8 Hz is gone, and the refusal names the losses,
/// not the sweep.
#[test]
fn lost_batches_name_the_losses() {
    let plant = Plant::Single {
        f: 48.0,
        zeta: 0.08,
    };
    let base = record(plant, &Chirp::default_sweep(), &Sensor::default());
    for (frac, ok) in [(0.005, true), (0.009, false)] {
        let mut r = Rec {
            times: base.times.clone(),
            accel: base.accel.clone(),
            commanded: base.commanded.clone(),
        };
        let n = r.times.len();
        let batches = ((n as f64 * frac) / 8.0).round() as usize;
        let mut rng = Rng(42);
        let at: Vec<usize> = (0..batches)
            .map(|_| (rng.uniform() * (n - 16) as f64) as usize)
            .collect();
        r.drop_bursts(&at, 8);
        let a = analyse(Axis::X, &r.rec(), &opts());
        match a {
            Ok(a) if ok => {
                println!("{frac}: {} segments", a.segments);
                assert!(rel(a.modes[0].frequency, 48.0) < 0.01);
            }
            Err(e) if !ok => {
                println!("{e}");
                assert!(matches!(e, Refusal::LostBand { .. }), "{e:?}");
                assert!(e.to_string().contains("lost samples"));
            }
            other => panic!("{frac}: {other:?}"),
        }
    }
}

/// A chirp's recording whose sample times are off by `late(t)` against the
/// motion.
fn record_late(plant: Plant, late: &dyn Fn(f64) -> f64) -> Rec {
    let chirp = Chirp::default_sweep();
    let mut r = record(plant, &chirp, &Sensor::default());
    for (c, t) in r.commanded.iter_mut().zip(&r.times) {
        *c = chirp.at(t + late(*t));
    }
    r
}

/// Sample times that wander by up to 3 ms while the sweep runs through the
/// mode leave the fit by magnitude as good as with perfect times (`f_n`
/// within 1 %, ζ within 0.01), for one mode and for two. A
/// smaller wander within a sweep whose times are trusted ends there by
/// itself, the phase not fitting; but not next to a peak so sharp that the
/// segments' length blurs it, whose magnitudes do not fit much better: that
/// stays not clear.
#[test]
fn wandering_sample_times_leave_the_magnitude_fit() {
    use std::f64::consts::TAU;
    let wander = |ms: f64| move |t: f64| ms * 1e-3 * (TAU * t / 20.0).sin();
    for (plant, cases) in [
        (
            Plant::Single {
                f: 48.0,
                zeta: 0.08,
            },
            4,
        ),
        (Plant::Single { f: 95.0, zeta: 0.1 }, 4),
        (Plant::Single { f: 95.0, zeta: 0.3 }, 4),
        (Plant::modal(&[(80.0, 0.08, 0.3), (110.0, 0.08, 0.3)]), 4),
        (Plant::modal(&[(40.0, 0.06, 0.6), (60.0, 0.05, 0.4)]), 4),
        (Plant::modal(&[(40.0, 0.05, 1.3), (60.0, 0.05, -0.3)]), 2),
    ] {
        for (ms, opts) in [
            (0.0, opts().by_magnitude()),
            (3.0, opts().by_magnitude()),
            (0.5, opts()),
            (1.0, opts()),
        ]
        .into_iter()
        .take(cases)
        {
            let r = analyse(Axis::X, &record_late(plant, &wander(ms)).rec(), &opts).unwrap();
            println!("{ms} ms, by magnitude {}:", r.by_magnitude);
            show(&r);
            assert!(r.by_magnitude && r.unresolved && r.flagged);
            assert_modes(&r, plant, 0.01, 0.01);
        }
    }
}

/// Data that `|H|` alone passes as a clean damped mode are never given as
/// resolved, with perfect sample times, whether the phase is used or not: a
/// sensor that clips or saturates, and a second mode above the range.
#[test]
fn what_only_the_phase_shows_is_not_resolved() {
    let bad = |what: &str, r: &Rec| {
        for o in [opts(), opts().by_magnitude()] {
            match analyse(Axis::X, &r.rec(), &o) {
                Ok(a) => {
                    println!("{what}: by magnitude {}", a.by_magnitude);
                    show(&a);
                    assert!(a.unresolved && a.flagged, "{what}");
                }
                Err(e) => println!("{what}: {e}"),
            }
        }
    };
    let clip = |to: f64| move |x: f64| x.clamp(-to, to);
    let soft = |x: f64| (1.5 * x).tanh() / 1.5;
    type Bend<'a> = &'a dyn Fn(f64) -> f64;
    let cases: [(f64, f64, Bend); 6] = [
        (48.0, 0.15, &clip(0.5)),
        (70.0, 0.08, &clip(0.4)),
        (95.0, 0.2, &clip(0.4)),
        (95.0, 0.2, &clip(0.5)),
        (48.0, 0.08, &soft),
        (48.0, 0.15, &soft),
    ];
    for (f, zeta, bend) in cases {
        let plant = Plant::Single { f, zeta };
        let mut r = record(plant, &Chirp::default_sweep(), &Sensor::default());
        let peak = r.accel.iter().map(|a| a[0].abs()).fold(0.0, f64::max);
        for a in &mut r.accel {
            a[0] = peak * bend(a[0] / peak);
        }
        bad(&format!("{f} Hz, {zeta}"), &r);
    }
    for modes in [
        [(100.0, 0.08, 0.6), (150.0, 0.05, 0.4)],
        [(95.0, 0.1, 0.5), (160.0, 0.06, 0.5)],
    ] {
        let r = record(
            Plant::modal(&modes),
            &Chirp::default_sweep(),
            &Sensor::default(),
        );
        bad(&format!("{modes:?}"), &r);
    }
}

/// Why there is no resonance: the four shapes, and the response is left for
/// the caller to show.
#[test]
fn no_resonance_says_what_the_response_looks_like() {
    for (plant, want) in [
        (
            Plant::Single {
                f: 150.0,
                zeta: 0.1,
            },
            "still rising at 130 Hz",
        ),
        (
            Plant::modal(&[(95.0, 0.1, 0.15)]),
            "only a weak peak, gain 1.4",
        ),
        (Plant::Rigid, "the response is flat"),
    ] {
        let rec = record(plant, &Chirp::default_sweep(), &Sensor::default());
        let mut plot = None;
        let e = analyse_keeping(Axis::X, &rec.rec(), &opts(), &mut plot).unwrap_err();
        println!("{e}");
        assert!(e.to_string().contains(want), "{e}");
        let plot = plot.unwrap();
        assert!(plot.gain.len() > 100 && plot.gain.len() == plot.frequency.len());
        assert!(plot.shaped.is_empty());
    }
    for late in [false, true] {
        let text = NoMode::NoFit {
            at: 91.0,
            gain: 2.3,
            late,
        }
        .text(150.0);
        assert!(text.contains("shape of a resonance"));
        assert_eq!(text.contains("sample times"), late);
    }
    // The highest usable bin, by where it is and where the data end.
    let of = |peak: usize, last: usize| {
        let used: Vec<Point> = (5..=last)
            .map(|k| Point {
                k,
                f: k as f64,
                gain: if k == peak { 5.6 } else { 1.0 },
                h: Complex::default(),
            })
            .collect();
        NoMode::of(&used, &opts(), 130.0).text(130.0)
    };
    assert!(of(130, 130).contains("above the range; widen"));
    assert!(of(120, 120).contains("the data above that are unusable"));
    assert!(of(5, 130).contains("highest at the bottom of the range, 5 Hz"));
    assert!(of(60, 130).contains("shape of a resonance"));
    let why = NoMode::Rising {
        at: 149.0,
        gain: 2.3,
        cut: false,
    };
    assert!(why.text(150.0).contains("goes no higher"));
}

/// A head of one mode that friction holds: `fc` mm/s² of it, reached over a
/// short elastic stretch. `slip`: the part of the belt's stiffness that gives
/// way, and at what acceleration of the head: the mode's frequency then falls
/// as it is shaken harder.
#[derive(Debug, Clone, Copy)]
struct Sticky {
    f: f64,
    zeta: f64,
    fc: f64,
    slip: Option<(f64, f64)>,
}

impl Sticky {
    /// Its response to the commanded acceleration `u`, for `end` s.
    fn record(&self, u: &dyn Fn(f64) -> f64, end: f64) -> Rec {
        const OVER: usize = 16;
        let count = ((end + 0.5) * FS) as usize;
        let w = std::f64::consts::TAU * self.f;
        let (k, c, h) = (w * w, 2.0 * self.zeta * w, 1.0 / (FS * OVER as f64));
        let stretch = self.fc / (1.6 * k);
        let (part, most) = self.slip.unwrap_or((0.0, 0.0));
        let give = if part > 0.0 { most / (part * k) } else { 0.0 };
        let (mut xm, mut vm, mut x, mut v) = (0.0, 0.0, 0.0, 0.0);
        let (mut q, mut s) = (0.0f64, 0.0f64);
        let mut y = Vec::with_capacity(count);
        for i in 0..count {
            let mut a = 0.0;
            for j in 0..OVER {
                let u = u((i as f64 + j as f64 / OVER as f64) / FS);
                xm += vm * h + u * h * h / 2.0;
                vm += u * h;
                s = (s + (vm - v) * h).clamp(-give, give);
                a = (1.0 - part) * k * (xm - x) + part * k * s + c * (vm - v) - 1.6 * k * q;
                v += a * h;
                x += v * h;
                q = (q + v * h).clamp(-stretch, stretch);
            }
            y.push(a);
        }
        let times: Vec<f64> = (0..count).map(|i| i as f64 / FS).collect();
        Rec {
            accel: sense(&y, &Sensor::default()),
            commanded: times.iter().map(|t| u(*t)).collect(),
            times,
        }
    }

    /// On the schedule a run really has: `slope` mm/s² per Hz, with a glide
    /// of `(distance, accel)`.
    fn sweep(&self, band: (f64, f64), slope: f64, glide: Option<(f64, f64)>) -> Rec {
        let cap = 21_000.0;
        let s = match glide {
            Some((distance, accel)) => Schedule::gliding(
                band,
                cap,
                slope,
                &Glide {
                    distance,
                    accel,
                    centred: true,
                },
            ),
            None => Schedule::sweep(band, cap, slope),
        }
        .unwrap();
        self.record(&|t| s.accel_at(t), s.duration())
    }
}

fn record_with_friction(f: f64, zeta: f64, fc: f64, gain: f64) -> Rec {
    let chirp = Chirp::default_sweep();
    let head = Sticky {
        f,
        zeta,
        fc,
        slip: None,
    };
    head.record(&|t| gain * chirp.at(t), chirp.end())
}

/// The frequency range of the friction tests.
const WIDE: (f64, f64) = (5.0, 150.0);

fn wide(r: &Rec) -> Result<AxisResult, Refusal> {
    analyse(Axis::X, &r.rec(), &Options::new(WIDE.0, WIDE.1))
}

const DEFAULT_GLIDE: Option<(f64, f64)> = Some((
    kiseki_config::accelerometer::RESONANCE_GLIDE_DISTANCE,
    kiseki_config::accelerometer::RESONANCE_GLIDE_ACCEL,
));

/// The run that is refused for friction gives the mode once the axis glides,
/// on the schedule a run has and at the same strength: within 1 % of its
/// frequency, with the scale and the low-frequency gain of a free axis.
#[test]
fn the_default_glide_finds_the_mode_that_friction_hid() {
    let head = Sticky {
        f: 68.0,
        zeta: 0.05,
        fc: 5400.0,
        slip: None,
    };
    let e = wide(&head.sweep(WIDE, 75.0, None)).unwrap_err();
    assert!(matches!(e, Refusal::Friction { .. }), "{e}");
    for (f, zeta, fc) in [
        (68.0, 0.05, 2000.0),
        (68.0, 0.05, 5400.0),
        (68.0, 0.05, 15_000.0),
        (68.0, 0.1, 5400.0),
        (40.0, 0.05, 9000.0),
        (130.0, 0.05, 5400.0),
    ] {
        let head = Sticky {
            f,
            zeta,
            fc,
            slip: None,
        };
        let a = wide(&head.sweep(WIDE, 75.0, DEFAULT_GLIDE)).unwrap();
        show(&a);
        let m = a.modes[0];
        assert!(
            rel(m.frequency, f) < 0.01 && !a.unresolved,
            "{head:?}: {m:?}"
        );
        // Friction still takes a little of the peak.
        assert!(
            m.damping >= zeta && m.damping < zeta + 0.025,
            "{head:?}: {m:?}"
        );
        assert!((a.orientation.scale - 1.0).abs() < 0.02, "{head:?}");
        assert!(a.orientation.residual < 0.15, "{:?}", a.orientation);
    }
}

/// A belt that gives way as it is shaken harder: the glide frees the head,
/// and the frequency found is the one this strength gives on a head without
/// friction, lower for a stronger run, as it is without friction.
#[test]
fn a_mode_that_falls_with_strength_is_measured_at_that_strength() {
    let head = |fc: f64| Sticky {
        f: 72.0,
        zeta: 0.05,
        fc,
        slip: Some((0.4, 6000.0)),
    };
    let e = wide(&head(5400.0).sweep(WIDE, 75.0, None)).unwrap_err();
    assert!(matches!(e, Refusal::Friction { .. }), "{e}");
    let mut last = f64::INFINITY;
    for slope in [75.0, 150.0, 225.0] {
        let at = |fc: f64| {
            let a = wide(&head(fc).sweep(WIDE, slope, DEFAULT_GLIDE)).unwrap();
            show(&a);
            a.modes[0].frequency
        };
        let (free, stuck) = (at(1e-3), at(5400.0));
        // Above 107 mm/s² per Hz this glide is too slow to be trusted
        // (`GLIDE_SPEED_SURE`): the head sticks for longer at each turn, and
        // where the turns fall against the mode moves the result.
        let most = if slope > 107.0 { 0.08 } else { 0.05 };
        assert!(rel(stuck, free) < most, "{slope}: {stuck} for {free}");
        assert!(stuck < last - 2.0, "{slope}: {stuck}");
        last = stuck;
    }
}

/// The glide leaves the analysis of a free axis alone: orientation, scale,
/// coherence and mode as without it, over the whole range and a short one.
#[test]
fn a_glide_does_not_disturb_the_analysis() {
    let plant = Plant::Single {
        f: 48.0,
        zeta: 0.08,
    };
    for band in [WIDE, (30.0, 60.0)] {
        let run = |s: Schedule| {
            let count = ((s.duration() + 0.5) * FS) as usize;
            let times: Vec<f64> = (0..count).map(|i| i as f64 / FS).collect();
            let r = Rec {
                accel: sense(
                    &simulate(plant, &|t| s.accel_at(t), FS, 5, count),
                    &Sensor::default(),
                ),
                commanded: times.iter().map(|t| s.accel_at(*t)).collect(),
                times,
            };
            analyse(Axis::X, &r.rec(), &Options::new(band.0, band.1)).unwrap()
        };
        let still = run(Schedule::sweep(band, 6000.0, 75.0).unwrap());
        for distance in [40.0, -40.0] {
            let g = Glide {
                distance,
                accel: 400.0,
                centred: true,
            };
            let a = run(Schedule::gliding(band, 6000.0, 75.0, &g).unwrap());
            let (m, n) = (a.modes[0], still.modes[0]);
            println!("{band:?}: {m:?} {:?}", a.orientation);
            assert!(!a.unresolved && rel(m.frequency, n.frequency) < 0.002);
            assert!((m.damping - n.damping).abs() < 0.002, "{m:?} {n:?}");
            assert!(rel(a.orientation.scale, still.orientation.scale) < 0.01);
            assert!(a.orientation.residual < 0.02, "{:?}", a.orientation);
            let least = a.plot.coherence.iter().fold(1.0, |m: f64, c| m.min(*c));
            assert!(least > 0.9, "{least}");
        }
    }
}

/// An axis held by friction is not called stiff, nor is a mode read from it:
/// the reason is the friction, with and without the phase. Shaken harder, the
/// same axis gives its mode.
#[test]
fn friction_is_told_from_a_stiff_axis() {
    for o in [opts(), opts().by_magnitude()] {
        let mut plot = None;
        let r = record_with_friction(100.0, 0.08, 9000.0, 1.0);
        let e = analyse_keeping(Axis::X, &r.rec(), &o, &mut plot).unwrap_err();
        println!("{e} {e:?}");
        let Refusal::Friction { at, part, top } = e else {
            panic!("{e}");
        };
        assert!(at < 100.0 && part < FRICTION_GAIN && top >= at, "{e:?}");
        assert!(!plot.unwrap().gain.is_empty());
    }
    let r = record_with_friction(100.0, 0.08, 9000.0, 6.0);
    let a = analyse(Axis::X, &r.rec(), &opts()).unwrap();
    show(&a);
    assert!(rel(a.modes[0].frequency, 100.0) < 0.05);
}

/// A damped low mode under the main one, and one damped mode alone: the dip
/// or fall above them is not friction.
#[test]
fn a_fall_above_a_damped_mode_is_not_friction() {
    let wide = Options::new(5.0, 150.0);
    let chirp = Chirp::new(5.0, 150.0, 2.0, 10_000.0);
    for low in [(9.0, 0.3, 0.3), (12.0, 0.2, 0.3), (25.0, 0.3, 0.5)] {
        let plant = Plant::modal(&[low, (100.0, 0.05, 1.0 - low.2)]);
        let r = record(plant, &chirp, &Sensor::default());
        let a = analyse(Axis::X, &r.rec(), &wide).unwrap();
        show(&a);
        assert!(rel(a.modes[0].frequency, 100.0) < 0.01 && !a.unresolved);
    }
    for (f, zeta) in [(20.0, 0.5), (40.0, 0.6), (60.0, 0.5)] {
        let r = record(Plant::Single { f, zeta }, &chirp, &Sensor::default());
        let e = analyse(Axis::X, &r.rec(), &wide).err();
        println!("{f} Hz: {e:?}");
        assert!(!matches!(e, Some(Refusal::Friction { .. })));
    }
}

/// The shape of a measured axis: it sticks from 25 to 90 Hz with a bump at
/// 57, follows again to a weak peak at 110 and falls above it. The friction
/// ends at 90. No friction: a short dip (a zero between modes), and a fall
/// in a band that starts high.
#[test]
fn friction_ends_where_the_head_follows_again() {
    let of = |gain: &dyn Fn(usize) -> f64, from: usize| {
        let used: Vec<Point> = (from..=150)
            .map(|k| Point {
                k,
                f: k as f64,
                gain: gain(k),
                h: Complex::default(),
            })
            .collect();
        friction(&used, &Options::new(from as f64, 150.0), 0.9)
    };
    let shape = |k: usize| match k {
        45 => 0.35,
        57 => 0.6,
        25..=90 => 0.45,
        91..=110 => 1.2,
        140.. => 0.3,
        _ => 0.9,
    };
    let Some(Refusal::Friction { at, part, top }) = of(&shape, 5) else {
        panic!()
    };
    assert_eq!((at, top), (45.0, 90.0));
    assert!(rel(part, 0.35 / 0.9) < 1e-9);
    assert_eq!(
        of(&|k| if (40..46).contains(&k) { 0.1 } else { 1.0 }, 5),
        None
    );
    assert_eq!(of(&shape, 11), None);
    // Nor above a good peak.
    assert_eq!(
        of(
            &|k| if k == 50 {
                6.0
            } else if k > 60 {
                0.2
            } else {
                1.0
            },
            5
        ),
        None
    );
}

/// Shaken hard enough to break free only near its mode, a head shows a peak
/// that is no resonance's, and the scale is off by less than a sensor's
/// error. That is friction, with where the peak is, and no word on the
/// sensor. A sensor that reads eight times too high still is one.
#[test]
fn a_response_bent_by_friction_does_not_blame_the_sensor() {
    let head = Sticky {
        f: 68.0,
        zeta: 0.015,
        fc: 5400.0,
        slip: None,
    };
    let mut r = head.sweep(WIDE, 175.0, None);
    let e = wide(&r).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, Refusal::Bent { at, gain } if rel(at, 68.0) < 0.03 && gain > 3.0),
        "{e:?}"
    );
    assert!(!e.to_string().contains("accelerometer"), "{e}");
    for s in &mut r.accel {
        *s = s.map(|v| v * 8.0);
    }
    let e = wide(&r).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, Refusal::Scale { scale } if scale > 4.0),
        "{e:?}"
    );
}

/// A recording whose sensor follows the sweep with the gain `h(f)`, no phase.
fn shaped(h: &dyn Fn(f64) -> f64, band: (f64, f64)) -> Result<AxisResult, Refusal> {
    let s = Schedule::sweep(band, 21_000.0, 75.0).unwrap();
    let count = ((s.duration() + 0.5) * FS) as usize;
    let times: Vec<f64> = (0..count).map(|i| i as f64 / FS).collect();
    let y: Vec<f64> = times
        .iter()
        .map(|t| s.accel_at(*t) * h(s.frequency_at(*t)))
        .collect();
    let r = Rec {
        accel: sense(&y, &Sensor::default()),
        commanded: times.iter().map(|t| s.accel_at(*t)).collect(),
        times,
    };
    analyse(Axis::X, &r.rec(), &Options::new(band.0, band.1))
}

/// A band below the mode raises the gain at its bottom: no sensor's error,
/// but a mode above the range. A head that does not follow there is held.
#[test]
fn a_band_below_the_mode_does_not_blame_the_sensor() {
    let chirp = |a: f64, b: f64| Chirp::new(a, b, 2.0, 6000.0);
    for (a, b, f) in [(20.0, 40.0, 48.0), (20.0, 40.0, 43.0), (35.0, 45.0, 48.0)] {
        let plant = Plant::Single { f, zeta: 0.08 };
        let r = record(plant, &chirp(a, b), &Sensor::default());
        let e = analyse(Axis::X, &r.rec(), &Options::new(a, b)).unwrap_err();
        println!("{a} to {b}, mode {f}: {e}");
        assert!(
            matches!(
                e,
                Refusal::NoResonance {
                    why: NoMode::Rising { .. },
                    ..
                }
            ),
            "{e:?}"
        );
        let far = Sensor {
            scale: 8.0,
            ..Sensor::default()
        };
        let e = analyse(
            Axis::X,
            &record(plant, &chirp(a, b), &far).rec(),
            &Options::new(a, b),
        );
        assert!(matches!(e, Err(Refusal::Scale { .. })), "{e:?}");
    }
    let e = shaped(&|_| 0.7, WIDE).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, Refusal::Friction { part, .. } if rel(part, 0.7) < 0.03),
        "{e:?}"
    );
}

/// A band that starts at the mode or above it cannot tell the scale: that is
/// the band's fault, not friction's or the sensor's.
#[test]
fn a_band_that_starts_at_or_above_the_mode_does_not_blame_the_sensor() {
    let run = |a: f64, b: f64| {
        let plant = Plant::Single {
            f: 48.0,
            zeta: 0.08,
        };
        let r = record(plant, &Chirp::new(a, b, 2.0, 6000.0), &Sensor::default());
        analyse(Axis::X, &r.rec(), &Options::new(a, b))
    };
    let e = run(45.0, 57.0).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, Refusal::TooNarrow { at, .. } if rel(at, 48.0) < 0.05),
        "{e:?}"
    );
    for (a, b) in [
        (46.0, 60.0),
        (49.0, 80.0),
        (55.0, 90.0),
        (75.0, 130.0),
        (100.0, 150.0),
    ] {
        match run(a, b) {
            Ok(m) => println!("{a} to {b}: {:?}", m.modes[0]),
            Err(e) => {
                println!("{a} to {b}: {e}");
                assert!(!matches!(e, Refusal::Scale { .. }), "{a} to {b}: {e:?}");
            }
        }
    }
}

/// Where the glide is trusted ([`Glide::sure`]), no resolved result of a head
/// with friction is far off; stronger shaking with the same glide gives
/// resolved results that are, which is why they are not trusted.
#[test]
fn a_trusted_glide_gives_no_far_off_result() {
    let worst = |slope: f64| {
        let mut worst = 0.0f64;
        for f in [22.0, 30.0, 40.0] {
            for fc in [5400.0, 12_000.0] {
                let head = Sticky {
                    f,
                    zeta: 0.06,
                    fc,
                    slip: None,
                };
                if let Ok(a) = wide(&head.sweep(WIDE, slope, DEFAULT_GLIDE))
                    && !a.unresolved
                {
                    worst = worst.max(rel(a.modes[0].frequency, f));
                }
            }
        }
        worst
    };
    let (distance, accel) = DEFAULT_GLIDE.unwrap();
    let glide = Glide {
        distance,
        accel,
        centred: true,
    };
    for slope in [75.0, 107.0] {
        assert!(glide.sure(slope));
        let w = worst(slope);
        println!("{slope}: {w}");
        assert!(w < 0.03, "{slope}: {w}");
    }
    let w = worst(300.0);
    println!("300: {w}");
    assert!(!glide.sure(300.0) && w > 0.05, "{w}");
}

/// The samples at rest before the sweep say whether the sensor is to blame:
/// one that reads gravity is not, whatever the response; one that does not is.
#[test]
fn the_sensor_at_rest_decides_who_is_to_blame() {
    let resting = |mut r: Rec, scale: f64| {
        let rest = sense(&[0.0; 320], &Sensor::default());
        r.accel.splice(0..0, rest);
        r.commanded.splice(0..0, [0.0; 320]);
        r.times.splice(0..0, (-320..0).map(|i| f64::from(i) / FS));
        for a in &mut r.accel {
            *a = a.map(|v| v * scale);
        }
        r
    };
    // A head that follows by 0.4 everywhere: read as a sensor's error without
    // the rest, not with it.
    let s = Schedule::sweep(WIDE, 21_000.0, 75.0).unwrap();
    let low = || {
        let u = |t: f64| s.accel_at(t);
        let times: Vec<f64> = (0..((s.duration() * FS) as usize))
            .map(|i| i as f64 / FS)
            .collect();
        let y: Vec<f64> = times.iter().map(|t| 0.4 * u(*t)).collect();
        Rec {
            accel: sense(&y, &Sensor::default()),
            commanded: times.iter().map(|t| u(*t)).collect(),
            times,
        }
    };
    // Below the lowest gain accepted, then within it.
    let e = wide(&low()).unwrap_err();
    assert!(matches!(e, Refusal::LowGain { .. }), "{e:?}");
    let e = wide(&resting(low(), 1.0)).unwrap_err();
    assert!(matches!(e, Refusal::LowGain { .. }), "{e:?}");
    let e = shaped(&|_| 0.52, WIDE).unwrap_err();
    assert!(matches!(e, Refusal::Scale { .. }), "{e:?}");
    let y = |t: f64| 0.52 * s.accel_at(t);
    let times: Vec<f64> = (0..((s.duration() * FS) as usize))
        .map(|i| i as f64 / FS)
        .collect();
    let r = Rec {
        accel: sense(
            &times.iter().map(|t| y(*t)).collect::<Vec<_>>(),
            &Sensor::default(),
        ),
        commanded: times.iter().map(|t| s.accel_at(*t)).collect(),
        times,
    };
    let e = wide(&resting(r, 1.0)).unwrap_err();
    println!("{e}");
    assert!(matches!(e, Refusal::Friction { .. }), "{e:?}");
    // A sensor that reads an eighth is one, whatever else the data look like.
    let head = Sticky {
        f: 48.0,
        zeta: 0.08,
        fc: 0.001,
        slip: None,
    };
    for scale in [0.125, 2.0, 8.0] {
        let e = wide(&resting(head.sweep(WIDE, 75.0, None), scale)).unwrap_err();
        println!("{e}");
        assert!(
            matches!(e, Refusal::Gravity { g } if rel(g, scale) < 0.02),
            "{e:?}"
        );
    }
    wide(&resting(head.sweep(WIDE, 75.0, None), 1.0)).unwrap();
}

/// [`wide`] of a run whose glide is trusted.
fn wide_glided(r: &Rec) -> Result<AxisResult, Refusal> {
    analyse(Axis::X, &r.rec(), &Options::new(WIDE.0, WIDE.1).glided())
}

/// With a trusted glide a clear result is right: within 3 % of the same plant
/// without friction, with a belt that gives way and without, at the default
/// strength and at the strongest the default glide serves. The same recordings
/// are never clear when the analysis is not told of the glide.
#[test]
fn a_clear_frequency_is_right_after_a_trusted_glide() {
    let mut clear = 0;
    // A grid, and two plants of other damping and friction.
    let mut plants = Vec::new();
    for slope in [75.0, 107.0] {
        for f in [30.0, 62.0, 120.0] {
            for slip in [None, Some((0.2, 3000.0))] {
                plants.push((slope, f, 0.03, 5400.0, slip));
            }
        }
    }
    plants.push((107.0, 50.0, 0.02, 3000.0, None));
    plants.push((75.0, 105.0, 0.12, 9000.0, Some((0.5, 8000.0))));
    for (slope, f, zeta, friction, slip) in plants {
        let head = |fc: f64| Sticky { f, zeta, fc, slip };
        let r = head(friction).sweep(WIDE, slope, DEFAULT_GLIDE);
        let a = wide_glided(&r).unwrap();
        let untold = wide(&r).unwrap();
        assert!(!untold.estimate && (untold.unresolved || !a.estimate));
        if a.unresolved {
            continue;
        }
        let truth = match slip {
            None => f,
            Some(_) => {
                let free = head(1e-3).sweep(WIDE, slope, DEFAULT_GLIDE);
                wide(&free).unwrap().modes[0].frequency
            }
        };
        let off = rel(a.modes[0].frequency, truth);
        println!("{slope} {f} {slip:?}: {:?} {off:.4}", a.modes[0].clarity);
        assert!(off < 0.03, "{slope} {f} {slip:?}: {off}");
        clear += u32::from(a.estimate);
    }
    assert!(clear >= 3, "{clear}");
}

/// Why a glide is asked for: without one every estimate agrees on a frequency
/// that friction moved by over 15 %. Told that this run had a trusted glide,
/// the analysis would call it clear.
#[test]
fn without_a_glide_agreement_proves_nothing() {
    let head = |fc: f64| Sticky {
        f: 90.0,
        zeta: 0.03,
        fc,
        slip: Some((0.4, 6000.0)),
    };
    let free = wide(&head(1e-3).sweep(WIDE, 150.0, None)).unwrap();
    let r = head(5400.0).sweep(WIDE, 150.0, None);
    let a = wide(&r).unwrap();
    show(&a);
    assert!(rel(a.modes[0].frequency, free.modes[0].frequency) > 0.15);
    assert!(a.unresolved && !a.estimate && a.warning().is_none());
    assert!(wide_glided(&r).unwrap().estimate);
}

/// What is wrong with a recording besides friction: two close modes, a sensor
/// that clips and sample times that wander. A clear result names a real mode
/// within 3 %, the stronger of two, and its shaper really leaves less than a
/// quarter of the ringing of both.
#[test]
fn a_clear_frequency_is_right_on_imperfect_recordings() {
    let mut clear = [0; 3];
    let mut check = |kind: usize, what: String, plant: &[(f64, f64, f64)], r: &Rec| {
        let Ok(a) = analyse(Axis::X, &r.rec(), &opts().glided()) else {
            return;
        };
        if !a.estimate {
            return;
        }
        clear[kind] += 1;
        let strong = plant
            .iter()
            .max_by(|a, b| (a.2 / a.1).total_cmp(&(b.2 / b.1)))
            .unwrap();
        let truth: Vec<score::Weighted> = plant
            .iter()
            .map(|&(f, zeta, c)| score::Weighted {
                f,
                zeta,
                w: (c / (f * f)).powi(2) / (zeta * f),
            })
            .collect();
        let left = score::predicted(&impulses(&a.suggestion.shaper), &truth, 1.0);
        let off = rel(a.modes[0].frequency, strong.0);
        println!("{what}: {off:.4}, really left {left:.3}");
        assert!(off < 0.03, "{what}: {off}");
        assert!(left < 0.25, "{what}: {left}");
    };
    for second in [55.0, 57.5, 65.0] {
        for (c1, c2) in [(0.7, 0.3), (0.3, 0.7), (0.8, 0.15)] {
            for zeta in [0.06, 0.1] {
                let modes = [(50.0, zeta, c1), (second, zeta, c2)];
                let r = record(
                    Plant::modal(&modes),
                    &Chirp::default_sweep(),
                    &Sensor::default(),
                );
                check(0, format!("{modes:?}"), &modes, &r);
            }
        }
    }
    for f in [48.0, 95.0] {
        for zeta in [0.03, 0.08] {
            let plant = Plant::Single { f, zeta };
            let modes = [(f, zeta, 1.0)];
            for part in [0.5, 0.7] {
                let mut r = record(plant, &Chirp::default_sweep(), &Sensor::default());
                let peak = r.accel.iter().map(|a| a[0].abs()).fold(0.0, f64::max);
                for a in &mut r.accel {
                    a[0] = a[0].clamp(-part * peak, part * peak);
                }
                check(1, format!("{f} {zeta} clipped at {part}"), &modes, &r);
            }
            for ms in [0.5, 1.0] {
                let late = |t: f64| ms * 1e-3 * (std::f64::consts::TAU * t / 20.0).sin();
                let r = record_late(plant, &late);
                check(2, format!("{f} {zeta} late by {ms} ms"), &modes, &r);
            }
        }
    }
    println!("{clear:?}");
    assert!(clear.iter().all(|n| *n > 0), "{clear:?}");
}

/// Noise puts single bins well above a fit that is right; that is not a second
/// mode, and a trusted glide's result stays clear. A bump as wide as a mode is
/// one, and never clear.
#[test]
fn a_noisy_bin_is_not_a_merged_mode() {
    let df = 1600.0 / 2048.0;
    let mk = |seed: u64, bump: &dyn Fn(usize) -> f64| -> Vec<Point> {
        let mut rng = Rng(seed);
        (7..=166)
            .map(|k| {
                let f = k as f64 * df;
                let off = 1.0 + bump(k) + 0.06 * rng.normal();
                let h = fit::model(f, 62.0, 0.1).scale(off);
                Point {
                    k,
                    f,
                    gain: h.abs(),
                    h,
                }
            })
            .collect()
    };
    let told = opts().glided();
    let mut only_noise = 0;
    for seed in 1..=40 {
        let noisy = mk(seed, &|_| 0.0);
        let (before, a) = (
            find_modes(&noisy, &opts(), 8.0),
            find_modes(&noisy, &told, 8.0),
        );
        let clear = !a.merged && a.modes[0].clarity == Clarity::Clear;
        if clear {
            assert!(
                rel(a.modes[0].frequency, 62.0) < 0.03,
                "{seed}: {:?}",
                a.modes
            );
        }
        only_noise += u32::from(clear && before.merged);
        // Bin 68 is 53 Hz, on the flank.
        let wide = mk(seed, &|k| if k.abs_diff(68) <= 4 { 0.35 } else { 0.0 });
        let b = find_modes(&wide, &told, 8.0);
        assert!(
            b.merged || b.modes.iter().any(|m| m.clarity == Clarity::NotClear),
            "{seed}: {:?}",
            b.modes
        );
    }
    println!("{only_noise}");
    assert!(only_noise >= 3, "{only_noise}");
}

/// Two modes: a small one that is not clear is left out and named; one that
/// rings enough to matter, or the main one, keeps the result from being clear.
#[test]
fn one_mode_that_is_not_clear() {
    use Clarity::{Clear, Good, NotClear};
    let mode = |frequency: f64, participation: f64, clarity: Clarity| Mode {
        frequency,
        damping: 0.06,
        peak_gain: participation / 0.12,
        damping_half_power: None,
        clarity,
        participation,
    };
    let main = |c| mode(47.0, 1.0, c);
    let of = |modes: &[Mode]| {
        let v = verdict(modes, false, true);
        (v.unresolved, v.estimate, v.counted.len())
    };
    assert_eq!(of(&[main(Good), mode(70.0, 0.4, Good)]), (false, false, 2));
    assert_eq!(of(&[main(Clear), mode(70.0, 0.4, Clear)]), (false, true, 2));
    assert_eq!(
        of(&[main(Clear), mode(70.0, 0.1, NotClear)]),
        (false, true, 1)
    );
    assert_eq!(
        of(&[main(Good), mode(70.0, 0.1, NotClear)]),
        (false, true, 1)
    );
    assert_eq!(
        of(&[main(Clear), mode(70.0, 0.4, NotClear)]),
        (true, false, 2)
    );
    assert_eq!(
        of(&[main(NotClear), mode(70.0, 0.1, Clear)]),
        (true, false, 2)
    );
    assert!(verdict(&[main(Good)], true, true).unresolved);
    assert!(verdict(&[], false, true).unresolved);
    // Without a trusted glide a small one counts too.
    assert!(verdict(&[main(Good), mode(70.0, 0.1, NotClear)], false, false).unresolved);
    assert!(!verdict(&[main(Good)], false, false).unresolved);

    let mut a = analysed(Plant::modal(&[(47.0, 0.06, 0.7), (70.0, 0.05, 0.3)]));
    assert_eq!(a.warning(), None);
    a.estimate = true;
    assert_eq!(a.warning().unwrap(), ESTIMATE);
    a.modes[1].clarity = NotClear;
    let w = a.warning().unwrap();
    assert!(
        w.starts_with(ESTIMATE)
            && w.contains("the main peak at 47.0 Hz")
            && w.contains("The small peak near 70.")
            && w.ends_with("is uncertain and is not counted."),
        "{w}"
    );
    (a.estimate, a.unresolved) = (false, true);
    let w = a.why_not_clear();
    assert!(
        w.contains("the main peak at 47.0 Hz is, but another near 70."),
        "{w}"
    );
    // A small one (without a trusted glide it still counts) is not "too
    // strong to leave out".
    assert!(w.contains("too strong to leave out"), "{w}");
    a.modes[1].participation = 0.01;
    let w = a.why_not_clear();
    assert!(
        w.ends_with("could not be pinned down") && !w.contains("too strong"),
        "{w}"
    );
    a.modes[0].clarity = NotClear;
    let w = a.why_not_clear();
    assert!(w.contains("the strongest peak is near 47.0 Hz"), "{w}");
}

/// An estimate suggests a shaper that forgives a frequency 10 % off, not
/// `zv`, and its config text names no more than is known.
#[test]
fn an_estimate_suggests_a_tolerant_shaper() {
    let head = Sticky {
        f: 50.0,
        zeta: 0.02,
        fc: 3000.0,
        slip: None,
    };
    let a = wide_glided(&head.sweep(WIDE, 107.0, DEFAULT_GLIDE)).unwrap();
    show(&a);
    assert!(a.estimate && !a.unresolved && !a.flagged);
    assert_eq!(a.tolerance, 0.10);
    assert_eq!(a.suggestion.shaper.kind, ShaperKind::Mzv);
    assert!(!a.candidates[0].passes && a.suggestion.worst <= 0.10);
    let text = a.config_text(None);
    assert!(
        text.contains("Resonance frequency is clear, but shape is not ideal: remaining vibration is an estimate, probably under ")
            && text.ends_with("%: check with a test print"),
        "{text}"
    );
    let n = under(a.suggestion.worst);
    assert!(
        text.ends_with(&format!("probably under {n}: check with a test print")),
        "{text}"
    );
    assert_eq!(
        (under(0.0), under(0.07), under(0.071)),
        ("1 %".into(), "7 %".into(), "8 %".into())
    );
}
