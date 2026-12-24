// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Scoring of the shapers and the suggestion (section 3.6 steps 4 and 5,
//! as decided). The shaper maths is
//! [`crate::shaping`]'s: [`impulses`] and [`residual`] are the functions
//! the motion path runs.
//!
//! **Predicted remaining vibration** of a shaper: the position ringing it
//! leaves after a corner (one acceleration edge) on the fitted modes, as a
//! fraction of the unshaped ringing. A mode `i` with participation `c_i`
//! rings after an acceleration edge with a position amplitude
//! `c_i a / ω_i²` that decays at `ζ_i ω_i`, so its share of the ringing's
//! energy is `w_i = (c_i / ω_i²)² / (ζ_i ω_i)`; the shaper scales each
//! mode's amplitude by `R_i = residual(impulses, f_i, ζ_i)`, and
//! `V = sqrt(Σ w_i R_i² / Σ w_i)` (modes at different frequencies do not
//! interfere in the energy). For one mode `V = R`.
//!
//! **Robustness**: `V(s)` with every mode's frequency moved
//! by the common factor `s`, worst over `|s - 1| <= tol`. A common
//! factor scales every `w_i` alike, so the weights stay those of the fit.

use super::Mode;
use crate::shaping::{impulses, residual};
use kiseki_config::{
    SHAPER_DAMPING_MAX, SHAPER_FREQUENCY_MAX, SHAPER_FREQUENCY_MIN, ShaperConfig, ShaperKind,
};
use std::f64::consts::PI;

/// The frequency tolerance the predicted vibration must hold within
/// (the direction DECIDED, the value PROPOSED).
pub(crate) const TOLERANCE: f64 = 0.05;

/// The same for a result whose remaining vibration is an estimate: its
/// suggestion must forgive more. It rules out `zv`, which leaves over 10 %
/// when the frequency is 10 % off, unless the mode is strongly damped.
pub(crate) const TOLERANCE_ESTIMATE: f64 = 0.10;

/// Points of the coarse grid over `±TOLERANCE` the frequency search
/// minimises over (every 0.5 %; every 1 % over `±TOLERANCE_ESTIMATE`).
const SEARCH_GRID: usize = 21;

/// The worst case reported is the fine grid's maximum plus its bound
/// between points; the grid is made fine enough for this bound.
const WORST_SLACK: f64 = 0.001;

/// One fitted mode as the score sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Weighted {
    /// Natural frequency, Hz.
    pub f: f64,
    /// Damping ratio.
    pub zeta: f64,
    /// Share of the unshaped position ringing's energy (unnormalised).
    pub w: f64,
}

/// The modes with their weights; modes whose weight is not finite and
/// positive are left out.
pub(crate) fn weighted(modes: &[Mode]) -> Vec<Weighted> {
    modes
        .iter()
        .filter_map(|m| {
            let om = 2.0 * PI * m.frequency;
            let w = (m.participation / (om * om)).powi(2) / (m.damping * om);
            (w.is_finite() && w > 0.0).then_some(Weighted {
                f: m.frequency,
                zeta: m.damping,
                w,
            })
        })
        .collect()
}

/// `V(s)`: the predicted remaining vibration with every mode's frequency
/// times `s`. 1 (nothing removed) without modes.
pub(crate) fn predicted(imp: &[(f64, f64)], modes: &[Weighted], s: f64) -> f64 {
    let (mut num, mut den) = (0.0, 0.0);
    for m in modes {
        let r = residual(imp, m.f * s, m.zeta);
        num += m.w * r * r;
        den += m.w;
    }
    let v = if den > 0.0 { (num / den).sqrt() } else { 1.0 };
    if v.is_finite() { v } else { 1.0 }
}

/// The maximum of `V(s)` over `n` evenly spaced `s` in `1 ± tol`.
fn grid_worst(imp: &[(f64, f64)], modes: &[Weighted], tol: f64, n: usize) -> f64 {
    let n = n.max(2);
    (0..n)
        .map(|k| {
            let s = 1.0 - tol + 2.0 * tol * k as f64 / (n - 1) as f64;
            predicted(imp, modes, s)
        })
        .fold(predicted(imp, modes, 1.0), f64::max)
}

/// The worst `V(s)` within the tolerance, never below the true maximum.
///
/// Each term of `residual` has magnitude at most its impulse's share
/// `a_j` (`Σ a_j = 1`, all positive) and depends on `ω` through
/// `e^{-ζω(t_n - t_j)} e^{jω_d t_j}`, whose derivative in `ω` is at most
/// `t_n (ζ + sqrt(1 - ζ²))` times it; so `|dR_i/ds| <= 2π f_i (1 + tol)
/// t_n (ζ_i + sqrt(1 - ζ_i²))`. `V` is a weighted rms of the `R_i`, so it
/// moves no faster than the fastest `R_i`: with that bound `L` and grid
/// spacing `h`, `V` can exceed the grid's maximum by at most `L h / 2`.
/// The grid is chosen so that this is at most 0.001, and it is added.
pub(crate) fn worst(shaper: &ShaperConfig, modes: &[Weighted], tol: f64) -> f64 {
    let imp = impulses(shaper);
    let tn = imp.iter().map(|i| i.1).fold(0.0, f64::max);
    let lip = modes
        .iter()
        .map(|m| {
            2.0 * PI * m.f * (1.0 + tol) * tn * (m.zeta + (1.0 - m.zeta * m.zeta).max(0.0).sqrt())
        })
        .fold(0.0, f64::max);
    let span = 2.0 * tol;
    // h = span / (n - 1) and L h / 2 <= WORST_SLACK
    let n = if lip.is_finite() {
        ((span * lip / (2.0 * WORST_SLACK)).ceil() as usize + 1).clamp(SEARCH_GRID, 100_000)
    } else {
        SEARCH_GRID
    };
    let h = span / (n - 1) as f64;
    let bound = (lip * h / 2.0).min(1.0);
    (grid_worst(&imp, modes, tol, n) + bound).min(1.0)
}

/// Damping the scoring uses: the main mode's, clamped to 0.02..=0.5 and
/// rounded to the 0.01 the config text carries.
pub(crate) fn shaper_damping(main_zeta: f64) -> f64 {
    if !main_zeta.is_finite() {
        return kiseki_config::SHAPER_DAMPING_DEFAULT;
    }
    let z = main_zeta.clamp(0.02, SHAPER_DAMPING_MAX);
    ((z * 100.0).round() / 100.0).clamp(0.02, SHAPER_DAMPING_MAX)
}

/// The best frequency of one type: searched over 0.6 to 1.5 times the
/// main mode in 0.1 Hz steps (inside the config's shaper frequency
/// range), the one of least worst case within the tolerance (on the
/// coarse grid; ties to the lower nominal value): the requirement a
/// shaper must pass is the worst case, so that is what to minimise.
/// Returns the shaper, its nominal `V` and its worst case ([`worst`]).
pub(crate) fn best_of(
    kind: ShaperKind,
    main_f: f64,
    damping: f64,
    modes: &[Weighted],
    tol: f64,
) -> (ShaperConfig, f64, f64) {
    let lo = ((0.6 * main_f).max(SHAPER_FREQUENCY_MIN) * 10.0).ceil() as i64;
    let hi = ((1.5 * main_f).min(SHAPER_FREQUENCY_MAX) * 10.0).floor() as i64;
    let mut best: Option<(ShaperConfig, f64, f64)> = None;
    for k in lo..=hi.max(lo) {
        let s = ShaperConfig {
            kind,
            frequency: (k as f64 / 10.0).clamp(SHAPER_FREQUENCY_MIN, SHAPER_FREQUENCY_MAX),
            damping,
        };
        let imp = impulses(&s);
        let w = grid_worst(&imp, modes, tol, SEARCH_GRID);
        let v = predicted(&imp, modes, 1.0);
        if best.is_none_or(|(_, bv, bw)| w < bw || (w == bw && v < bv)) {
            best = Some((s, v, w));
        }
    }
    let s = best.map_or(
        ShaperConfig {
            kind,
            frequency: SHAPER_FREQUENCY_MIN,
            damping,
        },
        |b| b.0,
    );
    let imp = impulses(&s);
    (s, predicted(&imp, modes, 1.0), worst(&s, modes, tol))
}

/// A shaper passes the suggestion's target when
/// both its nominal and its worst-case predicted vibration are at most
/// `limit`.
pub(crate) fn passes(nominal: f64, worst: f64, limit: f64) -> bool {
    nominal <= limit && worst <= limit
}

/// The suggestion rule (DECIDED):
/// of `(nominal, worst, length)` per candidate, the shortest that passes;
/// if none passes, the one of least worst case, flagged. Returns the index
/// and whether it is flagged; `None` for an empty list.
pub(crate) fn suggest(c: &[(f64, f64, f64)], limit: f64) -> Option<(usize, bool)> {
    if let Some(i) = (0..c.len())
        .filter(|i| passes(c[*i].0, c[*i].1, limit))
        .min_by(|a, b| c[*a].2.total_cmp(&c[*b].2))
    {
        return Some((i, false));
    }
    let i = (0..c.len()).min_by(|a, b| c[*a].1.total_cmp(&c[*b].1))?;
    Some((i, true))
}

/// The damping of the mode nearest to `f` (the default without modes).
pub(crate) fn nearest_zeta(modes: &[Mode], f: f64) -> f64 {
    modes
        .iter()
        .min_by(|a, b| (a.frequency - f).abs().total_cmp(&(b.frequency - f).abs()))
        .map_or(kiseki_config::SHAPER_DAMPING_DEFAULT, |m| m.damping)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(f: f64, zeta: f64) -> Vec<Weighted> {
        vec![Weighted { f, zeta, w: 1.0 }]
    }

    /// One mode: `V` is exactly `shaping::residual` at the mode (to
    /// 1e-12, rounding), `V(s)` at the moved mode, and the weights cancel.
    #[test]
    fn predicted_is_shaping_residual() {
        let s = ShaperConfig {
            kind: ShaperKind::Mzv,
            frequency: 48.0,
            damping: 0.1,
        };
        let imp = impulses(&s);
        let r = residual(&imp, 52.8, 0.1);
        assert!((predicted(&imp, &one(52.8, 0.1), 1.0) - r).abs() < 1e-12);
        assert!((predicted(&imp, &one(48.0, 0.1), 1.1) - r).abs() < 1e-12);
        let heavy = vec![Weighted {
            f: 52.8,
            zeta: 0.1,
            w: 1e9,
        }];
        assert!((predicted(&imp, &heavy, 1.0) - r).abs() < 1e-12);
        assert!(predicted(&imp, &one(48.0, 0.1), 1.0) < 1e-9);
        assert_eq!(predicted(&imp, &[], 1.0), 1.0);
    }

    /// Two modes: the weighted rms of the two residuals.
    #[test]
    fn predicted_weighs_the_modes() {
        let s = ShaperConfig {
            kind: ShaperKind::Zv,
            frequency: 40.0,
            damping: 0.05,
        };
        let imp = impulses(&s);
        let m = vec![
            Weighted {
                f: 40.0,
                zeta: 0.05,
                w: 3.0,
            },
            Weighted {
                f: 60.0,
                zeta: 0.05,
                w: 1.0,
            },
        ];
        let (r1, r2) = (residual(&imp, 40.0, 0.05), residual(&imp, 60.0, 0.05));
        let v = ((3.0 * r1 * r1 + r2 * r2) / 4.0).sqrt();
        assert!((predicted(&imp, &m, 1.0) - v).abs() < 1e-12);
    }

    /// The reported worst case is never below a brute-force maximum over
    /// 20 001 points and at most 0.001 above it (the bound between
    /// points), for each type off and on its mode, on a mode that varies
    /// fast (a weak 130 Hz mode under a 20 Hz `zvd`).
    #[test]
    fn worst_bounds_the_maximum() {
        let modes = vec![
            Weighted {
                f: 20.0,
                zeta: 0.05,
                w: 1.0,
            },
            Weighted {
                f: 130.0,
                zeta: 0.02,
                w: 0.3,
            },
        ];
        for kind in [ShaperKind::Zv, ShaperKind::Mzv, ShaperKind::Zvd] {
            for (f, tol) in [
                (17.0, TOLERANCE),
                (20.0, TOLERANCE),
                (23.0, TOLERANCE),
                (20.0, TOLERANCE_ESTIMATE),
            ] {
                let s = ShaperConfig {
                    kind,
                    frequency: f,
                    damping: 0.05,
                };
                let imp = impulses(&s);
                let brute = grid_worst(&imp, &modes, tol, 20_001);
                let w = worst(&s, &modes, tol);
                assert!(
                    w >= brute - 1e-12 && w <= brute + 0.001 + 1e-12,
                    "{w} {brute}"
                );
            }
        }
    }

    /// The suggestion's target at its boundaries: exactly
    /// 10 % (nominal and worst) passes; a nominal pass with a worst case a
    /// hair over does not, and the next passing candidate is taken; the
    /// shortest passing wins over a longer one that leaves less; none
    /// passing gives the least worst case, flagged.
    #[test]
    fn suggestion_rule_at_its_boundaries() {
        assert_eq!(suggest(&[(0.10, 0.10, 0.01)], 0.10), Some((0, false)));
        assert_eq!(
            suggest(&[(0.01, 0.100_000_1, 0.01), (0.05, 0.10, 0.02)], 0.10),
            Some((1, false))
        );
        assert_eq!(
            suggest(&[(0.08, 0.09, 0.01), (0.001, 0.01, 0.02)], 0.10),
            Some((0, false))
        );
        // shortest by length, not by position in the list
        assert_eq!(
            suggest(&[(0.001, 0.01, 0.03), (0.08, 0.09, 0.012)], 0.10),
            Some((1, false))
        );
        assert_eq!(
            suggest(
                &[(0.3, 0.4, 0.01), (0.02, 0.2, 0.02), (0.05, 0.25, 0.03)],
                0.10
            ),
            Some((1, true))
        );
        assert_eq!(suggest(&[], 0.10), None);
        assert!(passes(0.1, 0.1, 0.1) && !passes(0.1, f64::NAN, 0.1));
    }

    #[test]
    fn damping_is_clamped_and_rounded() {
        assert_eq!(shaper_damping(0.004), 0.02);
        assert_eq!(shaper_damping(0.0749), 0.07);
        assert_eq!(shaper_damping(0.9), 0.5);
        assert_eq!(shaper_damping(f64::NAN), 0.1);
    }
}
