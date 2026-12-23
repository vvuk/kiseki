// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The composite modal model and its joint fit on the complex H1
//! (section 3.6 step 3 as built after review: "As built: slice 2").
//!
//! Modal superposition (any vibration text on modal analysis): a
//! proportionally damped structure, base-excited by the commanded
//! acceleration, answers at one point with
//!
//! `H(f) = a0 + Σ c_i (H_i(f) - 1)`, `H_i - 1 = r_i² / (1 - r_i² + j 2ζ_i r_i)`,
//!
//! `H_i` the single-mode transmissibility of [`super::fit::model`],
//! `c_i` real participations (`a0 = 1` for a perfect sensor, `Σ c_i = 1`
//! for a point that stands still at high frequency). `a0` is left free so
//! a sensor scale error is absorbed (the scale check judges it), and a
//! pure delay `e^{-j 2π f τ}` between the commanded and the sensed
//! signal (sensor filter, timestamp offset) multiplies the whole: the
//! phase is used, so a delay must be modelled, not ignored.
//!
//! The fit is a separable least squares (variable projection, Golub and
//! Pereyra 1973): for given frequencies, dampings and delay the real
//! linear coefficients `a0, c_i` are solved exactly; the nonlinear ones
//! are found by Levenberg-Marquardt with a finite-difference Jacobian,
//! bounded (each frequency within its window, damping 0.002 to 0.5,
//! delay within ±10 ms) and capped at [`MAX_ITER`] iterations. Every
//! step is accepted only if it lowers the cost, so the result is never
//! worse than the start (the single-mode fits).
//!
//! **By magnitude** (`phase` false): the same model on `|H|` alone, for a
//! recording whose sample times cannot be trusted. An error of the times
//! that changes during the sweep bends the phase and hardly touches `|H|`.
//! The model then has no delay, and `a0, c_i` are fitted with the rest
//! (`|H|` is not linear in them).

use super::above;
use super::fft::Complex;
use super::fit::{ZETA_FIT_MAX, ZETA_FIT_MIN};
use std::f64::consts::PI;

/// Largest delay the fit searches, s.
pub(crate) const TAU_MAX: f64 = 0.01;
/// Levenberg-Marquardt iteration cap.
pub(crate) const MAX_ITER: usize = 100;

/// The starting point and bounds of one mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Init {
    /// Starting natural frequency, Hz.
    pub f: f64,
    /// Starting damping ratio.
    pub zeta: f64,
    /// Frequency bounds, Hz.
    pub lo: f64,
    /// Upper frequency bound, Hz.
    pub hi: f64,
}

/// One fitted mode of the composite model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Fitted {
    /// Natural frequency, Hz.
    pub f: f64,
    /// Damping ratio.
    pub zeta: f64,
    /// Participation `c_i`.
    pub c: f64,
    /// The frequency sits on a bound of its window.
    pub f_on_bound: bool,
    /// The damping sits on the upper bound: no mode of the family.
    pub zeta_on_bound: bool,
}

/// The result of the joint fit.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Joint {
    /// The modes, in the order of the inits.
    pub modes: Vec<Fitted>,
    /// The constant term (the sensor's scale).
    pub a0: f64,
    /// The delay, s (0 in a fit by magnitude).
    pub tau: f64,
    /// Fitted to the complex H1; else to its magnitude.
    pub phase: bool,
    /// rms of the residual over rms of the data, over the fitted points.
    pub misfit: f64,
    /// The same for the starting point (the single-mode fits, with the
    /// best delay and linear coefficients).
    pub misfit_start: f64,
}

impl Joint {
    /// The model without delay and at unit scale: `1 + Σ (c_i/a0) g_i`.
    pub fn unit(&self, f: f64) -> Complex {
        let mut h = Complex::new(1.0, 0.0);
        if self.a0 != 0.0 && self.a0.is_finite() {
            for m in &self.modes {
                h = h + g(f, m.f, m.zeta).scale(m.c / self.a0);
            }
        }
        h
    }

    /// `|a0 + Σ c_i g_i|`: the fitted `|H|` (the delay does not change it).
    pub fn model(&self, f: f64) -> f64 {
        self.response(f).abs()
    }

    /// `a0 + Σ c_i g_i`.
    fn response(&self, f: f64) -> Complex {
        let mut h = Complex::new(self.a0, 0.0);
        for m in &self.modes {
            h = h + g(f, m.f, m.zeta).scale(m.c);
        }
        h
    }

    /// The data at `f` with the delay removed, the other modes and the
    /// constant subtracted and divided by mode `i`'s participation, plus
    /// 1: mode `i`'s own transmissibility, as the data show it. In a fit by
    /// magnitude the data's phase is the model's.
    pub fn isolated(&self, i: usize, f: f64, h: Complex) -> Option<Complex> {
        let m = self.modes.get(i)?;
        if m.c == 0.0 || !m.c.is_finite() {
            return None;
        }
        let h = if self.phase {
            h * rot(f, self.tau)
        } else {
            let r = self.response(f);
            r.scale(h.abs() / r.abs().max(f64::MIN_POSITIVE))
        };
        let mut d = h - Complex::new(self.a0, 0.0);
        for (j, o) in self.modes.iter().enumerate() {
            if j != i {
                d = d - g(f, o.f, o.zeta).scale(o.c);
            }
        }
        Some(d.scale(1.0 / m.c) + Complex::new(1.0, 0.0))
    }
}

/// `H_i - 1` of one mode.
pub(crate) fn g(f: f64, f_n: f64, zeta: f64) -> Complex {
    let r = f / f_n;
    Complex::new(r * r, 0.0).div(Complex::new(1.0 - r * r, 2.0 * zeta * r))
}

/// `e^{+j 2π f τ}`: removes the delay from the data.
fn rot(f: f64, tau: f64) -> Complex {
    let a = 2.0 * PI * f * tau;
    Complex::new(a.cos(), a.sin())
}

/// Solve `a x = b` (small, dense) by Gaussian elimination with partial
/// pivoting; `None` when singular or not finite.
pub(crate) fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    let scale = (0..n).map(|i| a[i][i].abs()).fold(0.0, f64::max);
    if !above(scale, 0.0) || !scale.is_finite() {
        return None;
    }
    for col in 0..n {
        let piv = (col..n).max_by(|x, y| a[*x][col].abs().total_cmp(&a[*y][col].abs()))?;
        if !above(a[piv][col].abs(), 1e-13 * scale) {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for row in col + 1..n {
            let k = a[row][col] / a[col][col];
            let pivot = a[col].clone();
            for (x, p) in a[row][col..].iter_mut().zip(&pivot[col..]) {
                *x -= k * p;
            }
            b[row] -= k * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for row in (0..n).rev() {
        let s: f64 = (row + 1..n).map(|c2| a[row][c2] * x[c2]).sum();
        x[row] = (b[row] - s) / a[row][row];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// The nonlinear parameters: `[f_1, ln ζ_1, ..., f_m, ln ζ_m, τ]`, or by
/// magnitude `[f_1, ln ζ_1, ..., f_m, ln ζ_m, a0, c_1, ..., c_m]`.
struct Problem<'a> {
    points: &'a [(f64, Complex)],
    phase: bool,
    lo: Vec<f64>,
    hi: Vec<f64>,
}

impl Problem<'_> {
    fn modes(&self) -> usize {
        (self.lo.len() - 1) / if self.phase { 2 } else { 3 }
    }

    /// The finite difference of parameter `k` at the value `v`.
    fn step(&self, k: usize, v: f64) -> f64 {
        if k >= 2 * self.modes() {
            1e-6
        } else if k.is_multiple_of(2) {
            1e-5 * v.abs().max(1.0)
        } else {
            1e-4
        }
    }

    fn clamp(&self, p: &mut [f64]) {
        for (i, v) in p.iter_mut().enumerate() {
            *v = if v.is_finite() {
                v.clamp(self.lo[i], self.hi[i])
            } else {
                self.lo[i]
            };
        }
    }

    /// The coefficients `[a0, c_1, ..]` and the residual vector (re and im
    /// of each point, or by magnitude one value).
    fn residual(&self, p: &[f64]) -> Option<(Vec<f64>, Vec<f64>)> {
        let m = self.modes();
        if !self.phase {
            let x = &p[2 * m..];
            let r: Vec<f64> = self
                .points
                .iter()
                .map(|&(f, h)| {
                    let mut e = Complex::new(x[0], 0.0);
                    for i in 0..m {
                        e = e + g(f, p[2 * i], p[2 * i + 1].exp()).scale(x[i + 1]);
                    }
                    e.abs() - h.abs()
                })
                .collect();
            return r.iter().all(|v| v.is_finite()).then(|| (x.to_vec(), r));
        }
        let tau = p[2 * m];
        let basis = |f: f64| -> Vec<Complex> {
            let mut b = Vec::with_capacity(m + 1);
            b.push(Complex::new(1.0, 0.0));
            for i in 0..m {
                b.push(g(f, p[2 * i], p[2 * i + 1].exp()));
            }
            b
        };
        let mut a = vec![vec![0.0; m + 1]; m + 1];
        let mut rhs = vec![0.0; m + 1];
        for &(f, h) in self.points {
            let d = h * rot(f, tau);
            let b = basis(f);
            for j in 0..=m {
                for l in 0..=m {
                    a[j][l] += (b[j].conj() * b[l]).re;
                }
                rhs[j] += (b[j].conj() * d).re;
            }
        }
        let x = solve(a, rhs)?;
        let mut r = Vec::with_capacity(2 * self.points.len());
        for &(f, h) in self.points {
            let d = h * rot(f, tau);
            let mut e = d;
            for (bj, xj) in basis(f).iter().zip(&x) {
                e = e - bj.scale(*xj);
            }
            r.push(e.re);
            r.push(e.im);
        }
        r.iter().all(|v| v.is_finite()).then_some((x, r))
    }

    fn cost(&self, p: &[f64]) -> f64 {
        self.residual(p)
            .map_or(f64::INFINITY, |(_, r)| r.iter().map(|v| v * v).sum())
    }

    /// Levenberg-Marquardt from `p`: where it ends and the cost there,
    /// never above the start's.
    fn descend(&self, mut p: Vec<f64>) -> (Vec<f64>, f64) {
        let mut cost = self.cost(&p);
        let np = p.len();
        let mut lambda = 1e-3;
        for _ in 0..MAX_ITER {
            let Some((_, r0)) = self.residual(&p) else {
                break;
            };
            // Jacobian by forward differences (backward at an upper bound).
            let mut jac = vec![vec![0.0; r0.len()]; np];
            for (k, col) in jac.iter_mut().enumerate() {
                let step = self.step(k, p[k]);
                let h = if p[k] + step > self.hi[k] {
                    -step
                } else {
                    step
                };
                let mut q = p.clone();
                q[k] += h;
                if let Some((_, r1)) = self.residual(&q) {
                    for (c, (a, b)) in col.iter_mut().zip(r1.iter().zip(&r0)) {
                        *c = (a - b) / h;
                    }
                }
            }
            let mut jtj = vec![vec![0.0; np]; np];
            let mut jtr = vec![0.0; np];
            for a in 0..np {
                for b in 0..np {
                    jtj[a][b] = jac[a].iter().zip(&jac[b]).map(|(x, y)| x * y).sum();
                }
                jtr[a] = jac[a].iter().zip(&r0).map(|(x, y)| x * y).sum();
            }
            let mut improved = false;
            for _ in 0..12 {
                let mut aa = jtj.clone();
                for (k, row) in aa.iter_mut().enumerate() {
                    row[k] += lambda * jtj[k][k].max(1e-30);
                }
                let rhs: Vec<f64> = jtr.iter().map(|v| -v).collect();
                let Some(delta) = solve(aa, rhs) else {
                    lambda *= 4.0;
                    continue;
                };
                let mut q: Vec<f64> = p.iter().zip(&delta).map(|(a, b)| a + b).collect();
                self.clamp(&mut q);
                let c = self.cost(&q);
                if c < cost {
                    let gain = cost - c;
                    p = q;
                    cost = c;
                    lambda = (lambda / 3.0).max(1e-12);
                    improved = gain > 1e-12 * cost;
                    break;
                }
                lambda *= 4.0;
            }
            if !improved {
                break;
            }
        }
        (p, cost)
    }
}

/// Fit the composite model to `points` (`(f, H1)`, the usable bins of the
/// union of the modes' windows) from `inits`; `phase` false: to `|H|` alone.
/// `None` with too few points for the parameters, or when no finite fit
/// exists.
pub(crate) fn fit(points: &[(f64, Complex)], inits: &[Init], phase: bool) -> Option<Joint> {
    let m = inits.len();
    // two real equations per point; 3 nonlinear and 1 linear per mode,
    // plus the delay and a0
    // (by magnitude one equation, and no delay)
    let equations = if phase { 2 } else { 1 } * points.len();
    if m == 0 || equations < 4 * m + 2 + 4 {
        return None;
    }
    let energy: f64 = points.iter().map(|(_, h)| h.norm_sqr()).sum();
    if !(energy > 0.0 && energy.is_finite()) {
        return None;
    }
    let (lz_lo, lz_hi) = (ZETA_FIT_MIN.ln(), ZETA_FIT_MAX.ln());
    let mut lo = Vec::with_capacity(2 * m + 1);
    let mut hi = Vec::with_capacity(2 * m + 1);
    let mut p = Vec::with_capacity(2 * m + 1);
    for i in inits {
        if !(i.lo > 0.0 && i.hi > i.lo && i.hi.is_finite()) {
            return None;
        }
        lo.extend([i.lo, lz_lo]);
        hi.extend([i.hi, lz_hi]);
        p.extend([i.f, i.zeta.max(ZETA_FIT_MIN).ln()]);
    }
    lo.push(-TAU_MAX);
    hi.push(TAU_MAX);
    p.push(0.0);
    let mut pr = Problem {
        points,
        phase: true,
        lo,
        hi,
    };
    pr.clamp(&mut p);
    // The delay first, on a grid with the single-mode fits held.
    let steps = 400;
    let mut best = (f64::INFINITY, 0.0);
    for s in 0..=steps {
        let tau = -TAU_MAX + 2.0 * TAU_MAX * s as f64 / steps as f64;
        p[2 * m] = tau;
        let c = pr.cost(&p);
        if c < best.0 {
            best = (c, tau);
        }
    }
    p[2 * m] = best.1;
    let (p, start, cost) = if phase {
        let start = pr.cost(&p);
        let (p, cost) = pr.descend(p);
        (p, start, cost)
    } else {
        // From the coefficients that the phase gives, though it is not
        // trusted, from modes that share the motion evenly, and from one of
        // several against the others.
        let by_phase = pr.residual(&p).map(|(x, _)| x);
        let mut even = vec![1.0 / m as f64; m + 1];
        even[0] = 1.0;
        let against = (0..if m > 1 { m } else { 0 }).map(|i| {
            let mut x = vec![1.3 / (m - 1) as f64; m + 1];
            x[0] = 1.0;
            x[i + 1] = -0.3;
            x
        });
        pr.phase = false;
        pr.lo.truncate(2 * m);
        pr.hi.truncate(2 * m);
        pr.lo.resize(3 * m + 1, f64::NEG_INFINITY);
        pr.hi.resize(3 * m + 1, f64::INFINITY);
        by_phase
            .into_iter()
            .chain([even])
            .chain(against)
            .map(|x| {
                let mut q = p[..2 * m].to_vec();
                q.extend(x);
                let start = pr.cost(&q);
                let (mut q, cost) = pr.descend(q);
                // |H| does not tell a model from its negative.
                if q[2 * m] < 0.0 {
                    q[2 * m..].iter_mut().for_each(|v| *v = -*v);
                }
                (q, start, cost)
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))?
    };
    let (x, _) = pr.residual(&p)?;
    let on =
        |v: f64, l: f64, h: f64| (v - l).abs() <= 1e-6 * h.abs() || (h - v).abs() <= 1e-6 * h.abs();
    let modes = (0..m)
        .map(|i| Fitted {
            f: p[2 * i],
            zeta: p[2 * i + 1].exp(),
            c: x[i + 1],
            f_on_bound: on(p[2 * i], pr.lo[2 * i], pr.hi[2 * i]),
            zeta_on_bound: (pr.hi[2 * i + 1] - p[2 * i + 1]).abs() < 1e-3,
        })
        .collect();
    Some(Joint {
        modes,
        a0: x[0],
        tau: if phase { p[2 * m] } else { 0.0 },
        phase,
        misfit: (cost / energy).sqrt(),
        misfit_start: (start / energy).sqrt(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(modes: &[(f64, f64, f64)], a0: f64, tau: f64) -> Vec<(f64, Complex)> {
        (20..=170)
            .map(|k| {
                let f = k as f64 * 0.78125;
                let mut h = Complex::new(a0, 0.0);
                for &(fm, z, c) in modes {
                    h = h + g(f, fm, z).scale(c);
                }
                let a = -2.0 * PI * f * tau;
                (f, h * Complex::new(a.cos(), a.sin()))
            })
            .collect()
    }

    fn init(f: f64, zeta: f64) -> Init {
        Init {
            f,
            zeta,
            lo: 0.7 * f,
            hi: 1.3 * f,
        }
    }

    /// Exact composite data (two modes, a scale of 1.1 and a 2 ms delay)
    /// from starts 4 % and 40 % off: the truth to 1e-5 relative (the
    /// stop rule's 1e-12 of the cost), and a misfit near zero.
    #[test]
    fn recovers_an_exact_composite() {
        let truth = [(40.0, 0.06, 0.6), (60.0, 0.05, 0.4)];
        let d = data(&truth, 1.1, 0.002);
        let j = fit(&d, &[init(41.6, 0.084), init(58.0, 0.03)], true).unwrap();
        println!("{j:?}");
        assert!(j.misfit < 1e-6, "{}", j.misfit);
        assert!(j.misfit <= j.misfit_start);
        for (m, t) in j.modes.iter().zip(&truth) {
            assert!((m.f / t.0 - 1.0).abs() < 1e-5, "{m:?}");
            assert!((m.zeta / t.1 - 1.0).abs() < 1e-4, "{m:?}");
            assert!((m.c / t.2 - 1.0).abs() < 1e-4, "{m:?}");
        }
        assert!((j.a0 - 1.1).abs() < 1e-6 && (j.tau - 0.002).abs() < 1e-7);
        // the isolated response of a mode is its transmissibility
        let (f, h) = d[50];
        let iso = j.isolated(1, f, h).unwrap();
        let exact = super::super::fit::model(f, 60.0, 0.05);
        assert!((iso - exact).abs() < 1e-4, "{iso:?} {exact:?}");
    }

    /// By magnitude: the same truth from the same starts, whatever the
    /// phase is (here it runs backwards), and its sign (an antiresonance).
    #[test]
    fn magnitudes_alone_recover_the_composite() {
        for truth in [
            [(40.0, 0.06, 0.6), (60.0, 0.05, 0.4)],
            [(40.0, 0.05, 1.3), (60.0, 0.05, -0.3)],
        ] {
            let mut d = data(&truth, 1.1, 0.002);
            for (_, h) in &mut d {
                *h = h.conj();
            }
            let j = fit(&d, &[init(41.6, 0.084), init(58.0, 0.03)], false).unwrap();
            println!("{j:?}");
            assert!(j.misfit < 1e-5 && !j.phase && j.tau == 0.0);
            for (m, t) in j.modes.iter().zip(&truth) {
                assert!((m.f / t.0 - 1.0).abs() < 1e-4, "{m:?}");
                assert!((m.zeta / t.1 - 1.0).abs() < 1e-3, "{m:?}");
                assert!((m.c / t.2 - 1.0).abs() < 1e-3, "{m:?}");
            }
            let (f, h) = d[50];
            let iso = j.isolated(1, f, h).unwrap();
            let exact = super::super::fit::model(f, 60.0, 0.05);
            assert!((iso - exact).abs() < 1e-3, "{iso:?} {exact:?}");
        }
    }

    /// Never a panic or a NaN: empty, short, zero, NaN and infinite data,
    /// and inits with bad bounds give `None` or finite numbers.
    #[test]
    fn bad_input_gives_none_or_finite() {
        let d = data(&[(48.0, 0.08, 1.0)], 1.0, 0.0);
        assert!(fit(&[], &[init(48.0, 0.1)], true).is_none());
        assert!(fit(&d[..3], &[init(48.0, 0.1)], true).is_none());
        assert!(fit(&d, &[], true).is_none());
        let zero: Vec<(f64, Complex)> = d.iter().map(|(f, _)| (*f, Complex::default())).collect();
        assert!(fit(&zero, &[init(48.0, 0.1)], true).is_none());
        let mut nan = d.clone();
        nan[5].1 = Complex::new(f64::NAN, 0.0);
        assert!(fit(&nan, &[init(48.0, 0.1)], true).is_none());
        let bad = Init {
            f: 48.0,
            zeta: 0.1,
            lo: f64::NAN,
            hi: 60.0,
        };
        assert!(fit(&d, &[bad], true).is_none());
        // two inits on one mode: finite, whatever it makes of them
        if let Some(j) = fit(&d, &[init(48.0, 0.1), init(52.0, 0.1)], true) {
            assert!(j.misfit.is_finite() && j.modes.iter().all(|m| m.f.is_finite()));
        }
        assert!(solve(vec![vec![1.0, 2.0], vec![2.0, 4.0]], vec![1.0, 2.0]).is_none());
        assert!(solve(vec![vec![f64::NAN]], vec![1.0]).is_none());
    }
}
