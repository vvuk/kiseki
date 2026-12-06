// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sample timing (rate, gaps) and Welch's averaged cross-spectra
//! (Welch 1967; Bendat and Piersol, *Random Data*, ch. 9): Hann window,
//! 50 % overlap, mean removed per segment, segments touching a gap
//! skipped. Normalisation constants are left out: every quantity built
//! from these spectra (H1, coherence, the least-squares gains) is a ratio
//! in which they cancel.

use super::above;
use super::fft::{Complex, Fft};
use std::f64::consts::PI;

/// The timing of a recording.
#[derive(Debug, Clone)]
pub struct Timing {
    /// Nominal sample interval (median), s.
    pub dt: f64,
    /// Gap-free runs `[start, end)` of sample indices.
    pub runs: Vec<(usize, usize)>,
    /// Samples missing in the gaps.
    pub missing: usize,
}

/// Why the timestamps cannot be used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimingError {
    /// Sample `index` is not later than the one before it, or far closer
    /// to it than the nominal interval.
    Irregular {
        /// Index of the offending sample.
        index: usize,
    },
}

/// A gap: an interval over 1.5 nominal intervals.
const GAP: f64 = 1.5;
/// Closer than half the nominal interval: irregular timing.
const TOO_CLOSE: f64 = 0.5;

/// Rate and gaps from strictly increasing, finite timestamps (at least two).
pub fn timing(times: &[f64]) -> Result<Timing, TimingError> {
    let mut d: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    if let Some(i) = d.iter().position(|x| !above(*x, 0.0)) {
        return Err(TimingError::Irregular { index: i + 1 });
    }
    let mut sorted = d.clone();
    sorted.sort_by(f64::total_cmp);
    let dt = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    if !above(dt, 0.0) || !dt.is_finite() {
        return Err(TimingError::Irregular { index: 1 });
    }
    let mut runs = Vec::new();
    let mut missing = 0usize;
    let mut start = 0usize;
    for (i, x) in d.iter_mut().enumerate() {
        let r = *x / dt;
        if r < TOO_CLOSE {
            return Err(TimingError::Irregular { index: i + 1 });
        }
        if r > GAP {
            runs.push((start, i + 1));
            start = i + 1;
            let lost = (r.round() - 1.0).max(1.0);
            missing = missing.saturating_add(lost.min(usize::MAX as f64 / 4.0) as usize);
        }
    }
    runs.push((start, times.len()));
    Ok(Timing { dt, runs, missing })
}

/// Welch spectra of the commanded `u` against the three sensor channels,
/// bins `0..=n/2`.
#[derive(Debug, Clone)]
pub struct Spectra {
    /// Bin spacing, Hz.
    pub df: f64,
    /// Segments averaged.
    pub segments: usize,
    /// `S_uu`.
    pub uu: Vec<f64>,
    /// `S_uy` per channel (`conj(U) Y`).
    pub uy: [Vec<Complex>; 3],
    /// `S_yy` as a 3x3 Hermitian matrix: `yy[i][j] = conj(Y_i) Y_j`.
    pub yy: [[Vec<Complex>; 3]; 3],
}

impl Spectra {
    /// Number of bins (`n/2 + 1`).
    pub fn bins(&self) -> usize {
        self.uu.len()
    }

    /// Frequency of bin `k`, Hz.
    pub fn freq(&self, k: usize) -> f64 {
        k as f64 * self.df
    }

    /// `S_dd` of the projection `d · y`.
    pub fn dd(&self, d: [f64; 3], k: usize) -> f64 {
        let mut s = 0.0;
        for (i, di) in d.iter().enumerate() {
            for (j, dj) in d.iter().enumerate() {
                s += di * dj * self.yy[i][j][k].re;
            }
        }
        s
    }

    /// `S_ud` of the projection `d · y`.
    pub fn ud(&self, d: [f64; 3], k: usize) -> Complex {
        let mut s = Complex::default();
        for (i, di) in d.iter().enumerate() {
            s = s + self.uy[i][k].scale(*di);
        }
        s
    }
}

/// Welch over the gap-free runs; `None` when `n` is not a usable FFT
/// length. Zero segments give all-zero spectra.
pub fn welch(
    n: usize,
    dt: f64,
    runs: &[(usize, usize)],
    u: &[f64],
    y: &[[f64; 3]],
) -> Option<Spectra> {
    let fft = Fft::new(n)?;
    let bins = n / 2 + 1;
    let window: Vec<f64> = (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos())
        .collect();
    let zero_c = || vec![Complex::default(); bins];
    let mut s = Spectra {
        df: 1.0 / (n as f64 * dt),
        segments: 0,
        uu: vec![0.0; bins],
        uy: [zero_c(), zero_c(), zero_c()],
        yy: [
            [zero_c(), zero_c(), zero_c()],
            [zero_c(), zero_c(), zero_c()],
            [zero_c(), zero_c(), zero_c()],
        ],
    };
    let hop = n / 2;
    let mut bu = vec![Complex::default(); n];
    let mut by = [bu.clone(), bu.clone(), bu.clone()];
    for &(a, b) in runs {
        let b = b.min(u.len()).min(y.len());
        let mut start = a;
        while start + n <= b {
            let seg = start..start + n;
            fill(&mut bu, &u[seg.clone()], &window, |v| *v);
            fft.forward(&mut bu);
            for (c, buf) in by.iter_mut().enumerate() {
                fill(buf, &y[seg.clone()], &window, |v| v[c]);
                fft.forward(buf);
            }
            for k in 0..bins {
                let uc = bu[k].conj();
                s.uu[k] += bu[k].norm_sqr();
                for i in 0..3 {
                    s.uy[i][k] = s.uy[i][k] + uc * by[i][k];
                    for j in 0..3 {
                        s.yy[i][j][k] = s.yy[i][j][k] + by[i][k].conj() * by[j][k];
                    }
                }
            }
            s.segments += 1;
            start += hop;
        }
    }
    Some(s)
}

/// Mean removed, windowed, into a complex buffer.
fn fill<T>(buf: &mut [Complex], x: &[T], w: &[f64], get: impl Fn(&T) -> f64) {
    let mean = x.iter().map(&get).sum::<f64>() / x.len().max(1) as f64;
    for ((b, v), wi) in buf.iter_mut().zip(x).zip(w) {
        *b = Complex::new((get(v) - mean) * wi, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_finds_rate_and_gaps() {
        let mut t: Vec<f64> = (0..100).map(|i| i as f64 * 0.01).collect();
        t.drain(40..43); // three samples lost
        let tm = timing(&t).unwrap();
        assert!((tm.dt - 0.01).abs() < 1e-12);
        assert_eq!(tm.runs, vec![(0, 40), (40, 97)]);
        assert_eq!(tm.missing, 3);
    }

    #[test]
    fn timing_refuses_irregular() {
        assert_eq!(
            timing(&[0.0, 0.1, 0.1, 0.3]).unwrap_err(),
            TimingError::Irregular { index: 2 }
        );
        assert_eq!(
            timing(&[0.0, 0.1, 0.05, 0.3]).unwrap_err(),
            TimingError::Irregular { index: 2 }
        );
        assert_eq!(
            timing(&[0.0, 0.1, 0.2, 0.21, 0.3]).unwrap_err(),
            TimingError::Irregular { index: 3 }
        );
    }

    /// A pure gain and delay-free channel: H1 = gain at every excited bin,
    /// coherence 1 (to 1e-9: f64 rounding).
    #[test]
    fn welch_of_a_scaled_copy() {
        let n = 256;
        let dt = 1e-3;
        let mut s = 7u64;
        let u: Vec<f64> = (0..4096)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                (s >> 11) as f64 / (1u64 << 53) as f64 - 0.5
            })
            .collect();
        let y: Vec<[f64; 3]> = u.iter().map(|v| [2.0 * v, -v, 9.81]).collect();
        let sp = welch(n, dt, &[(0, u.len())], &u, &y).unwrap();
        assert_eq!(sp.segments, 31);
        for k in 1..sp.bins() {
            let h0 = sp.uy[0][k].div(Complex::new(sp.uu[k], 0.0));
            let h1 = sp.uy[1][k].div(Complex::new(sp.uu[k], 0.0));
            assert!((h0 - Complex::new(2.0, 0.0)).abs() < 1e-9);
            assert!((h1 - Complex::new(-1.0, 0.0)).abs() < 1e-9);
            // the constant (gravity) channel leaves nothing after the mean
            assert!(sp.yy[2][2][k].re < 1e-12 * sp.uu[k]);
        }
    }
}
