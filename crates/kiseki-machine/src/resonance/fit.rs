// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The single-mode model and its fit (section 3.6, step 3).
//!
//! A base-excited single-degree-of-freedom system (spring and damper from
//! the commanded position to the sensor's mass) answers the commanded
//! acceleration with the absolute acceleration of the mass:
//! `H(r) = (1 + j 2ζr) / (1 - r² + j 2ζr)`, `r = f / f_n`, so
//! `|H|² = (1 + (2ζr)²) / ((1 - r²)² + (2ζr)²)` (the transmissibility of
//! any vibration textbook).

use super::above;
#[cfg(test)]
use super::fft::Complex;

/// `H(f)` of a single mode (the tests' reference; the analysis uses the
/// composite model of `modal`).
#[cfg(test)]
pub(crate) fn model(f: f64, f_n: f64, zeta: f64) -> Complex {
    let r = f / f_n;
    let num = Complex::new(1.0, 2.0 * zeta * r);
    let den = Complex::new(1.0 - r * r, 2.0 * zeta * r);
    num.div(den)
}

/// `|H(f)|²` of a single mode.
pub(crate) fn model_sqr(f: f64, f_n: f64, zeta: f64) -> f64 {
    let r = f / f_n;
    let a = (2.0 * zeta * r).powi(2);
    let den = (1.0 - r * r).powi(2) + a;
    if den > 0.0 {
        (1.0 + a) / den
    } else {
        f64::INFINITY
    }
}

/// Lowest damping the fit searches.
pub(crate) const ZETA_FIT_MIN: f64 = 0.002;
/// Highest damping the fit searches; a fit at this bound is not a mode.
pub(crate) const ZETA_FIT_MAX: f64 = 0.5;
/// The fit window and the search range of `f_n`: ±30 % of the peak.
pub(crate) const WINDOW: f64 = 0.3;

/// Fit the single-mode model to `(f, |H|)` points (the good bins within
/// the window around the peak) by least squares on `|H|²`. `None` with
/// fewer than 4 points, or when the best fit sits on a bound of the
/// search (no mode of this family explains the points).
pub(crate) fn fit(points: &[(f64, f64)], f_peak: f64) -> Option<(f64, f64)> {
    if points.len() < 4 || !above(f_peak, 0.0) {
        return None;
    }
    let cost = |f_n: f64, z: f64| -> f64 {
        points
            .iter()
            .map(|(f, h)| (h * h - model_sqr(*f, f_n, z)).powi(2))
            .sum()
    };
    let f_lo = f_peak * (1.0 - WINDOW);
    let f_hi = f_peak * (1.0 + WINDOW);
    let (lz_lo, lz_hi) = (ZETA_FIT_MIN.ln(), ZETA_FIT_MAX.ln());
    // Coarse grid: 61 frequencies, 48 log-spaced dampings.
    let (nf, nz) = (61usize, 48usize);
    let mut best = (f64::INFINITY, f_peak, 0.1f64.ln());
    for i in 0..nf {
        let f_n = f_lo + (f_hi - f_lo) * i as f64 / (nf - 1) as f64;
        for j in 0..nz {
            let lz = lz_lo + (lz_hi - lz_lo) * j as f64 / (nz - 1) as f64;
            let c = cost(f_n, lz.exp());
            if c < best.0 {
                best = (c, f_n, lz);
            }
        }
    }
    // Pattern search from the best grid point, steps halved on failure.
    let (mut c, mut f_n, mut lz) = best;
    let mut sf = (f_hi - f_lo) / (nf - 1) as f64;
    let mut sz = (lz_hi - lz_lo) / (nz - 1) as f64;
    for _ in 0..200 {
        let mut moved = false;
        for (df, dz) in [(sf, 0.0), (-sf, 0.0), (0.0, sz), (0.0, -sz)] {
            let (nf_, nz_) = ((f_n + df).clamp(f_lo, f_hi), (lz + dz).clamp(lz_lo, lz_hi));
            let cn = cost(nf_, nz_.exp());
            if cn < c {
                (c, f_n, lz) = (cn, nf_, nz_);
                moved = true;
            }
        }
        if !moved {
            sf *= 0.5;
            sz *= 0.5;
            if sf < 1e-6 * f_peak && sz < 1e-6 {
                break;
            }
        }
    }
    if !c.is_finite() {
        return None;
    }
    let on_bound = |x: f64, lo: f64, hi: f64| {
        (x - lo).abs() < 1e-9 * hi.abs().max(1.0) || (hi - x).abs() < 1e-9 * hi.abs().max(1.0)
    };
    if on_bound(f_n, f_lo, f_hi) || on_bound(lz, lz_lo, lz_hi) {
        return None;
    }
    Some((f_n, lz.exp()))
}

/// Damping from the half-power bandwidth: the frequencies either side of
/// the peak where `|H|` falls to `peak / √2`, linearly interpolated
/// between bins, `ζ ≈ (f_2 - f_1) / (2 f_n)`. `points` are the usable
/// bins in frequency order (a bin left out breaks the walk).
pub(crate) fn half_power(points: &[(f64, f64)], i_peak: usize, f_n: f64) -> Option<f64> {
    let (_, peak) = *points.get(i_peak)?;
    let level = peak / std::f64::consts::SQRT_2;
    let cross = |a: (f64, f64), b: (f64, f64)| a.0 + (b.0 - a.0) * (a.1 - level) / (a.1 - b.1);
    let mut f1 = None;
    for i in (0..i_peak).rev() {
        if points[i].1 <= level {
            f1 = Some(cross(points[i + 1], points[i]));
            break;
        }
    }
    let mut f2 = None;
    for i in i_peak + 1..points.len() {
        if points[i].1 <= level {
            f2 = Some(cross(points[i - 1], points[i]));
            break;
        }
    }
    let z = (f2? - f1?) / (2.0 * f_n);
    (z.is_finite() && z > 0.0).then_some(z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_matches_its_magnitude() {
        for (f, fnat, z) in [(10.0, 48.0, 0.08), (48.0, 48.0, 0.08), (100.0, 37.0, 0.12)] {
            let a = model(f, fnat, z).norm_sqr();
            let b = model_sqr(f, fnat, z);
            assert!((a - b).abs() < 1e-12 * b, "{a} {b}");
        }
    }

    /// Exact model points: the fit returns the truth to 1e-4 relative
    /// (the pattern search stops at steps of 1e-6 of the peak frequency;
    /// 1e-4 leaves margin for the flat cost valley in ζ).
    #[test]
    fn fit_recovers_exact_model() {
        for (fnat, z) in [(48.0, 0.08), (37.0, 0.12), (25.0, 0.1), (48.0, 0.03)] {
            let pts: Vec<(f64, f64)> = (0..200)
                .map(|i| 0.7 * fnat + i as f64 * 0.6 * fnat / 199.0)
                .map(|f| (f, model_sqr(f, fnat, z).sqrt()))
                .collect();
            let (f, zz) = fit(&pts, fnat).unwrap();
            assert!((f / fnat - 1.0).abs() < 1e-4, "{f}");
            assert!((zz / z - 1.0).abs() < 1e-4, "{zz}");
            let ip = pts
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
                .unwrap()
                .0;
            // half power of the transmissibility: within 15 % of ζ for
            // ζ up to 0.12 (the numerator 1 + (2ζr)² widens it slightly)
            let hp = half_power(&pts, ip, f).unwrap();
            assert!((hp / z - 1.0).abs() < 0.15, "{fnat} {z}: {hp}");
        }
    }

    #[test]
    fn fit_refuses_flat_or_short_data() {
        assert!(fit(&[(10.0, 1.0), (11.0, 1.0), (12.0, 1.0)], 11.0).is_none());
        let flat: Vec<(f64, f64)> = (0..40).map(|i| (30.0 + i as f64, 1.6)).collect();
        assert!(fit(&flat, 45.0).is_none());
        assert!(fit(&flat, f64::NAN).is_none());
    }
}
