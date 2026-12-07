// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The simulated printer's mechanical plant
//! (`docs/resonance-measurement-proposal.md` section 5): how the toolhead,
//! where the accelerometer sits, follows the position the motors command.
//!
//! Textbook linear dynamics in the time domain, deliberately independent of
//! the resonance analysis (it shares no code with it and is not built from
//! any frequency-response formula): it is the reference the analysis is
//! held against.
//!
//! Each of X and Y is a chain of one or two masses driven through springs
//! and dampers by the commanded position `c(t)` (the motors' emitted
//! microsteps through the kinematics, sampled every step `h`, 50 µs, and
//! linear in between). In coordinates relative to the command, `y = x - c`,
//! the motion inside a step is the free motion of `z' = A z` (the command's
//! acceleration is zero there), so one step is exactly `z(t + h) = exp(A h)
//! z(t)`; at a step boundary only the command's velocity changes, which the
//! relative velocities absorb. The matrix exponential is computed once
//! (scaling and squaring of the Taylor series).
//!
//! * single mode: `x'' = w^2 (c - x) + 2 zeta w (c' - x')`;
//! * two masses: a carriage `m1` on the belt (spring `k1`, damper `c1` to the
//!   command), the toolhead `m2` on the carriage (`k2`, `c2`); the sensor is
//!   on `m2`; its modes are the eigenvalues of `A` (characteristic
//!   polynomial by Faddeev-LeVerrier, roots by Durand-Kerner);
//! * a CoreXY cross-axis term: a fraction of the X toolhead motion appears
//!   at the sensor in Y (frame skew).
//!
//! Z follows its command rigidly.

/// One axis's mechanics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisPlant {
    /// The toolhead is exactly where the motors put it.
    Rigid,
    /// One mode: natural frequency (undamped), Hz, and damping ratio.
    Single {
        /// Undamped natural frequency, Hz.
        f_hz: f64,
        /// Damping ratio.
        zeta: f64,
    },
    /// Two masses in a chain (SI units: kg, N/m, N s/m; only the ratios
    /// matter).
    TwoMass {
        /// Carriage mass.
        m1: f64,
        /// Toolhead mass (the sensor's).
        m2: f64,
        /// Belt stiffness (command to carriage).
        k1: f64,
        /// Belt damping.
        c1: f64,
        /// Toolhead mount stiffness (carriage to toolhead).
        k2: f64,
        /// Toolhead mount damping.
        c2: f64,
    },
}

/// A mode of the plant: undamped natural frequency and damping ratio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mode {
    /// `|lambda| / 2 pi`, Hz.
    pub f_hz: f64,
    /// `-Re(lambda) / |lambda|`.
    pub zeta: f64,
}

impl Mode {
    /// Frequency of the free (damped) oscillation, Hz.
    pub fn damped_hz(&self) -> f64 {
        self.f_hz * (1.0 - self.zeta * self.zeta).max(0.0).sqrt()
    }
}

impl AxisPlant {
    /// Degrees of freedom (0 rigid, 1, 2) and the system matrix in relative
    /// coordinates `z = [y1, y2, y1', y2']` (first `2n` rows and columns).
    fn system(&self) -> (usize, [[f64; 4]; 4]) {
        let mut a = [[0.0; 4]; 4];
        match *self {
            AxisPlant::Rigid => (0, a),
            AxisPlant::Single { f_hz, zeta } => {
                let w = std::f64::consts::TAU * f_hz;
                a[0][1] = 1.0;
                a[1][0] = -w * w;
                a[1][1] = -2.0 * zeta * w;
                (1, a)
            }
            AxisPlant::TwoMass {
                m1,
                m2,
                k1,
                c1,
                k2,
                c2,
            } => {
                // m1 y1'' = -k1 y1 - c1 y1' + k2 (y2 - y1) + c2 (y2' - y1')
                // m2 y2'' = -k2 (y2 - y1) - c2 (y2' - y1')
                a[0][2] = 1.0;
                a[1][3] = 1.0;
                a[2][0] = -(k1 + k2) / m1;
                a[2][1] = k2 / m1;
                a[2][2] = -(c1 + c2) / m1;
                a[2][3] = c2 / m1;
                a[3][0] = k2 / m2;
                a[3][1] = -k2 / m2;
                a[3][2] = c2 / m2;
                a[3][3] = -c2 / m2;
                (2, a)
            }
        }
    }

    /// The plant's true modes, lowest first, from the eigenvalues of its
    /// system matrix (each complex pair once; real eigenvalues, overdamped
    /// motion, are left out).
    pub fn modes(&self) -> Vec<Mode> {
        let (n, a) = self.system();
        let d = 2 * n;
        if d == 0 {
            return Vec::new();
        }
        let m: Vec<Vec<f64>> = (0..d).map(|i| a[i][..d].to_vec()).collect();
        let mut out: Vec<Mode> = eigenvalues(&m)
            .into_iter()
            .filter(|l| l.1 > 1e-9 * (l.0.abs() + 1.0))
            .map(|(re, im)| {
                let r = re.hypot(im);
                Mode {
                    f_hz: r / std::f64::consts::TAU,
                    zeta: -re / r,
                }
            })
            .collect();
        out.sort_by(|x, y| x.f_hz.total_cmp(&y.f_hz));
        out
    }
}

/// The plant of a printer: X, Y and the cross term.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimPlantSpec {
    /// X axis mechanics.
    pub x: AxisPlant,
    /// Y axis mechanics.
    pub y: AxisPlant,
    /// Fraction of the X toolhead motion that appears at the sensor in Y
    /// (CoreXY frame skew; 0: none).
    pub cross_xy: f64,
    /// Steps per second (default 20 000).
    pub rate_hz: f64,
    /// Keep every step's toolhead velocity and acceleration
    /// ([`SimPlant::log`]; tests).
    pub record: bool,
}

impl Default for SimPlantSpec {
    /// One mode per axis, X 48 Hz zeta 0.08, Y 37 Hz zeta 0.12 (the
    /// proposal's first test), no cross term, 20 kHz, nothing recorded.
    fn default() -> Self {
        Self {
            x: AxisPlant::Single {
                f_hz: 48.0,
                zeta: 0.08,
            },
            y: AxisPlant::Single {
                f_hz: 37.0,
                zeta: 0.12,
            },
            cross_xy: 0.0,
            rate_hz: 20_000.0,
            record: false,
        }
    }
}

/// One step of the plant, world frame at the sensor (mm/s, mm/s²).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlantStep {
    /// World time, ns.
    pub t_ns: u64,
    /// Velocity at the sensor.
    pub v: [f64; 3],
    /// Acceleration at the sensor just before the step's end (Z: 0).
    pub a: [f64; 3],
    /// The commanded position (toolhead from the motors).
    pub c: [f64; 3],
}

#[derive(Debug, Clone)]
struct AxisState {
    n: usize,
    a: [[f64; 4]; 4],
    e: [[f64; 4]; 4],
    /// Absolute positions and velocities of the masses.
    x: [f64; 2],
    v: [f64; 2],
}

impl AxisState {
    fn new(p: &AxisPlant, h: f64, c0: f64) -> Self {
        let (n, a) = p.system();
        let d = 2 * n;
        let m: Vec<Vec<f64>> = (0..d).map(|i| a[i][..d].to_vec()).collect();
        let em = expm(&m, h);
        let mut e = [[0.0; 4]; 4];
        for i in 0..d {
            for j in 0..d {
                e[i][j] = em[i][j];
            }
        }
        Self {
            n,
            a,
            e,
            x: [c0; 2],
            v: [0.0; 2],
        }
    }

    /// Advance one step from command `c0` to `c1` over `h`; returns the
    /// sensor mass's (velocity, acceleration).
    fn step(&mut self, c0: f64, c1: f64, h: f64) -> (f64, f64) {
        let vc = (c1 - c0) / h;
        if self.n == 0 {
            self.x = [c1; 2];
            self.v = [vc; 2];
            return (vc, 0.0);
        }
        let n = self.n;
        let d = 2 * n;
        let mut z = [0.0; 4];
        for i in 0..n {
            z[i] = self.x[i] - c0;
            z[n + i] = self.v[i] - vc;
        }
        let mut z1 = [0.0; 4];
        for (i, zi) in z1.iter_mut().enumerate().take(d) {
            *zi = (0..d).map(|j| self.e[i][j] * z[j]).sum();
        }
        for i in 0..n {
            self.x[i] = z1[i] + c1;
            self.v[i] = z1[n + i] + vc;
        }
        let s = n - 1;
        let acc: f64 = (0..d).map(|j| self.a[n + s][j] * z1[j]).sum();
        (self.v[s], acc)
    }
}

/// A running plant: advanced by [`SimPlant::step`] with the commanded
/// position each step; keeps a short velocity history for the
/// accelerometer and, with [`SimPlantSpec::record`], every step.
#[derive(Debug)]
pub struct SimPlant {
    /// The model.
    pub spec: SimPlantSpec,
    h: f64,
    step_ns: u64,
    x: AxisState,
    y: AxisState,
    last: Option<(u64, [f64; 3])>,
    hist: std::collections::VecDeque<PlantStep>,
    log: Vec<PlantStep>,
}

/// History kept for the sensor, steps (200 ms at 20 kHz).
const HIST: usize = 4000;

impl SimPlant {
    /// A plant at rest at the commanded position `c0` at world time `t_ns`.
    pub fn new(spec: SimPlantSpec, t_ns: u64, c0: [f64; 3]) -> Self {
        let rate = if spec.rate_hz > 0.0 {
            spec.rate_hz
        } else {
            20_000.0
        };
        let step_ns = (1e9 / rate).round().max(1.0) as u64;
        let h = step_ns as f64 * 1e-9;
        let first = PlantStep {
            t_ns,
            v: [0.0; 3],
            a: [0.0; 3],
            c: c0,
        };
        Self {
            spec,
            h,
            step_ns,
            x: AxisState::new(&spec.x, h, c0[0]),
            y: AxisState::new(&spec.y, h, c0[1]),
            last: Some((t_ns, c0)),
            hist: std::iter::once(first).collect(),
            log: if spec.record { vec![first] } else { Vec::new() },
        }
    }

    /// World time between steps, ns.
    pub fn step_ns(&self) -> u64 {
        self.step_ns
    }

    /// One step ending at world time `t_ns` with the command `c` there.
    pub fn step(&mut self, t_ns: u64, c: [f64; 3]) {
        let Some((t0, c0)) = self.last else {
            return;
        };
        let h = self.h;
        let (vx, ax) = self.x.step(c0[0], c[0], h);
        let (vy, ay) = self.y.step(c0[1], c[1], h);
        let k = self.spec.cross_xy;
        let vz = (c[2] - c0[2]) / h;
        let s = PlantStep {
            t_ns: t0.max(t_ns),
            v: [vx, vy + k * vx, vz],
            a: [ax, ay + k * ax, 0.0],
            c,
        };
        self.last = Some((s.t_ns, c));
        if self.hist.len() >= HIST {
            self.hist.pop_front();
        }
        self.hist.push_back(s);
        if self.spec.record {
            self.log.push(s);
        }
    }

    /// World time (ns) of the latest step.
    pub fn latest_ns(&self) -> Option<u64> {
        self.last.map(|l| l.0)
    }

    /// Sensor velocity at `t_ns`, linear between steps; `None` outside the
    /// kept history.
    pub fn velocity_at(&self, t_ns: u64) -> Option<[f64; 3]> {
        interp(self.hist.as_slices(), t_ns)
    }

    /// Every step so far (with [`SimPlantSpec::record`]).
    pub fn log(&self) -> &[PlantStep] {
        &self.log
    }

    /// The true modes of X and Y (from the eigenvalues).
    pub fn modes(&self) -> (Vec<Mode>, Vec<Mode>) {
        (self.spec.x.modes(), self.spec.y.modes())
    }
}

/// Velocity at `t` from steps in time order (two slices of a ring).
fn interp((a, b): (&[PlantStep], &[PlantStep]), t: u64) -> Option<[f64; 3]> {
    let n = a.len() + b.len();
    let get = |i: usize| if i < a.len() { &a[i] } else { &b[i - a.len()] };
    if n == 0 || t < get(0).t_ns || t > get(n - 1).t_ns {
        return None;
    }
    // First index with t_ns >= t.
    let (mut lo, mut hi) = (0, n - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if get(mid).t_ns < t {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let s1 = get(lo);
    if lo == 0 || s1.t_ns == t {
        return Some(s1.v);
    }
    let s0 = get(lo - 1);
    let f = (t - s0.t_ns) as f64 / (s1.t_ns - s0.t_ns) as f64;
    Some([0, 1, 2].map(|i| s0.v[i] + f * (s1.v[i] - s0.v[i])))
}

/// Sensor velocity at `t_ns` from a recorded log ([`SimPlant::log`]).
pub fn log_velocity(log: &[PlantStep], t_ns: u64) -> Option<[f64; 3]> {
    interp((log, &[]), t_ns)
}

/// `exp(m h)` by scaling and squaring of the Taylor series.
fn expm(m: &[Vec<f64>], h: f64) -> Vec<Vec<f64>> {
    let d = m.len();
    let norm = m
        .iter()
        .map(|r| r.iter().map(|v| v.abs()).sum::<f64>())
        .fold(0.0, f64::max)
        * h;
    let mut s = 0;
    while norm / f64::from(1u32 << s.min(30)) > 0.5 && s < 30 {
        s += 1;
    }
    let k = h / f64::from(1u32 << s);
    let a: Vec<Vec<f64>> = m
        .iter()
        .map(|r| r.iter().map(|v| v * k).collect())
        .collect();
    let id = |i: usize, j: usize| if i == j { 1.0 } else { 0.0 };
    let mut sum: Vec<Vec<f64>> = (0..d).map(|i| (0..d).map(|j| id(i, j)).collect()).collect();
    let mut term = sum.clone();
    for n in 1..=18 {
        term = matmul(&term, &a);
        for r in term.iter_mut() {
            for v in r.iter_mut() {
                *v /= f64::from(n);
            }
        }
        for i in 0..d {
            for j in 0..d {
                sum[i][j] += term[i][j];
            }
        }
    }
    for _ in 0..s {
        sum = matmul(&sum, &sum);
    }
    sum
}

fn matmul(a: &[Vec<f64>], b: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let d = a.len();
    (0..d)
        .map(|i| {
            (0..d)
                .map(|j| (0..d).map(|k| a[i][k] * b[k][j]).sum())
                .collect()
        })
        .collect()
}

/// Eigenvalues of a small real matrix as (re, im): the characteristic
/// polynomial by Faddeev-LeVerrier, its roots by Durand-Kerner.
fn eigenvalues(m: &[Vec<f64>]) -> Vec<(f64, f64)> {
    let d = m.len();
    // p(x) = x^d + c[1] x^(d-1) + ... + c[d].
    let mut c = vec![0.0; d + 1];
    c[0] = 1.0;
    let mut mk: Vec<Vec<f64>> = vec![vec![0.0; d]; d];
    for k in 1..=d {
        // M_k = A M_{k-1} + c_{k-1} I; c_k = -tr(A M_k) / k.
        let mut next = matmul(m, &mk);
        for (i, r) in next.iter_mut().enumerate() {
            r[i] += c[k - 1];
        }
        mk = next;
        let am = matmul(m, &mk);
        let tr: f64 = (0..d).map(|i| am[i][i]).sum();
        c[k] = -tr / k as f64;
    }
    // Durand-Kerner on the monic polynomial.
    type C = (f64, f64);
    let mul = |a: C, b: C| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
    let sub = |a: C, b: C| (a.0 - b.0, a.1 - b.1);
    let div = |a: C, b: C| {
        let n = b.0 * b.0 + b.1 * b.1;
        ((a.0 * b.0 + a.1 * b.1) / n, (a.1 * b.0 - a.0 * b.1) / n)
    };
    let eval = |x: C| {
        c.iter()
            .fold((0.0, 0.0), |acc, &ci| sub(mul(acc, x), (-ci, 0.0)))
    };
    // Starting points on a circle of the roots' size (Cauchy bound).
    let r = 1.0 + c[1..].iter().map(|v| v.abs()).fold(0.0, f64::max);
    let mut z: Vec<C> = (0..d)
        .map(|i| {
            let a = 0.4 + std::f64::consts::TAU * i as f64 / d as f64;
            (r * a.cos(), r * a.sin())
        })
        .collect();
    for _ in 0..500 {
        let mut moved = 0.0f64;
        for i in 0..d {
            let mut den = (1.0, 0.0);
            for j in 0..d {
                if i != j {
                    den = mul(den, sub(z[i], z[j]));
                }
            }
            let dz = div(eval(z[i]), den);
            z[i] = sub(z[i], dz);
            moved = moved.max(dz.0.hypot(dz.1) / (1.0 + z[i].0.hypot(z[i].1)));
        }
        if moved < 1e-15 {
            break;
        }
    }
    z
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn single_mode_eigenvalues_are_its_parameters() {
        let p = AxisPlant::Single {
            f_hz: 48.0,
            zeta: 0.08,
        };
        let m = p.modes();
        assert_eq!(m.len(), 1);
        assert!((m[0].f_hz - 48.0).abs() < 1e-9, "{m:?}");
        assert!((m[0].zeta - 0.08).abs() < 1e-12, "{m:?}");
        assert!(AxisPlant::Rigid.modes().is_empty());
    }

    #[test]
    fn two_equal_masses_have_the_textbook_modes() {
        // m1 = m2 = m, k1 = k2 = k, no damping: w^2 = (k/m) (3 -+ sqrt 5) / 2.
        let (m, k) = (0.5, 1.0e5);
        let p = AxisPlant::TwoMass {
            m1: m,
            m2: m,
            k1: k,
            c1: 0.0,
            k2: k,
            c2: 0.0,
        };
        let got = p.modes();
        assert_eq!(got.len(), 2);
        for (g, sign) in got.iter().zip([-1.0, 1.0]) {
            let w2: f64 = k / m * (3.0 + sign * 5f64.sqrt()) / 2.0;
            let f = w2.sqrt() / std::f64::consts::TAU;
            assert!((g.f_hz / f - 1.0).abs() < 1e-9, "{g:?} vs {f}");
            assert!(g.zeta.abs() < 1e-9);
        }
    }

    /// Free decay from a displaced start: one step of exp(A h) repeated
    /// matches the closed form of a damped oscillator.
    #[test]
    fn the_per_step_solution_is_exact_for_a_single_mode() {
        let (f, zeta) = (40.0, 0.1);
        let spec = SimPlantSpec {
            x: AxisPlant::Single { f_hz: f, zeta },
            ..Default::default()
        };
        let mut p = SimPlant::new(spec, 0, [0.0; 3]);
        p.x.x = [1.0, 1.0];
        let w = std::f64::consts::TAU * f;
        let wd = w * (1.0 - zeta * zeta).sqrt();
        let mut t_ns = 0;
        for _ in 0..4000 {
            t_ns += p.step_ns();
            p.step(t_ns, [0.0; 3]);
            let t = t_ns as f64 * 1e-9;
            // x(0) = 1, x'(0) = 0.
            let want = (-zeta * w * t).exp() * ((wd * t).cos() + zeta * w / wd * (wd * t).sin());
            assert!(
                (p.x.x[0] - want).abs() < 1e-9,
                "{t}: {} vs {want}",
                p.x.x[0]
            );
        }
    }

    /// A constant-velocity command is followed with no oscillation; a
    /// command ramp's start rings at the damped frequency.
    #[test]
    fn a_ramp_start_rings_at_the_damped_frequency() {
        let (f, zeta) = (50.0, 0.05);
        let spec = SimPlantSpec {
            x: AxisPlant::Single { f_hz: f, zeta },
            record: true,
            ..Default::default()
        };
        let mut p = SimPlant::new(spec, 0, [0.0; 3]);
        let mut t_ns = 0;
        for i in 1..=20_000u64 {
            t_ns += p.step_ns();
            p.step(t_ns, [100.0 * i as f64 * 5e-5, 0.0, 0.0]);
        }
        let a: Vec<f64> = p.log().iter().map(|s| s.a[0]).collect();
        let ups: Vec<usize> = (1..a.len())
            .filter(|&i| a[i - 1] < 0.0 && a[i] >= 0.0)
            .collect();
        let n = ups.len() - 1;
        let per = (ups[n] - ups[0]) as f64 * 5e-5 / n as f64;
        let fd = f * (1.0 - zeta * zeta).sqrt();
        assert!((1.0 / per / fd - 1.0).abs() < 1e-3, "{} vs {fd}", 1.0 / per);
        let m = p.modes().0;
        assert!((m[0].damped_hz() - fd).abs() < 1e-9);
        // The velocity converges to the command's.
        assert!((p.log().last().unwrap().v[0] - 100.0).abs() < 1e-3);
    }
}
