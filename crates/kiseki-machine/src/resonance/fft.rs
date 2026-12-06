// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A complex number and an iterative radix-2 FFT (textbook Cooley-Tukey,
//! decimation in time). Only power-of-two lengths; the Welch segments are
//! 2048 samples.

use std::f64::consts::PI;
use std::ops::{Add, Mul, Sub};

/// A complex number.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    /// Real part.
    pub re: f64,
    /// Imaginary part.
    pub im: f64,
}

impl Complex {
    /// `re + j im`.
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    /// Complex conjugate.
    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    /// Squared magnitude.
    pub fn norm_sqr(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    /// Magnitude.
    pub fn abs(self) -> f64 {
        self.norm_sqr().sqrt()
    }

    /// Times a real number.
    pub fn scale(self, k: f64) -> Self {
        Self::new(self.re * k, self.im * k)
    }

    /// Quotient; zero when `d` is zero.
    pub fn div(self, d: Complex) -> Self {
        let n = d.norm_sqr();
        if n > 0.0 {
            (self * d.conj()).scale(1.0 / n)
        } else {
            Complex::default()
        }
    }
}

impl Add for Complex {
    type Output = Complex;
    fn add(self, o: Complex) -> Complex {
        Complex::new(self.re + o.re, self.im + o.im)
    }
}

impl Sub for Complex {
    type Output = Complex;
    fn sub(self, o: Complex) -> Complex {
        Complex::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for Complex {
    type Output = Complex;
    fn mul(self, o: Complex) -> Complex {
        Complex::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

/// A forward FFT of one power-of-two length, twiddles precomputed.
pub struct Fft {
    n: usize,
    twiddle: Vec<Complex>,
}

impl Fft {
    /// An FFT of length `n`; `None` unless `n` is a power of two of at least 2.
    pub fn new(n: usize) -> Option<Self> {
        if n < 2 || !n.is_power_of_two() {
            return None;
        }
        let twiddle = (0..n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                Complex::new(a.cos(), a.sin())
            })
            .collect();
        Some(Self { n, twiddle })
    }

    /// In place: `x[k] <- Σ_t x[t] e^{-2πj kt/n}`. A buffer of another
    /// length is left unchanged.
    pub fn forward(&self, x: &mut [Complex]) {
        let n = self.n;
        if x.len() != n {
            return;
        }
        // Bit-reversal permutation.
        let mut j = 0usize;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                x.swap(i, j);
            }
        }
        // Butterflies.
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let w = self.twiddle[k * step];
                    let a = x[start + k];
                    let b = x[start + k + len / 2] * w;
                    x[start + k] = a + b;
                    x[start + k + len / 2] = a - b;
                }
            }
            len <<= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the direct DFT on a pseudo-random signal; tolerance 1e-9
    /// relative to the largest coefficient (rounding of 11 butterfly
    /// stages of f64, far below it).
    #[test]
    fn matches_the_direct_dft() {
        for n in [2usize, 8, 64, 256] {
            let mut s = 12345u64;
            let x: Vec<Complex> = (0..n)
                .map(|_| {
                    s = s
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let a = (s >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
                    s = s
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let b = (s >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
                    Complex::new(a, b)
                })
                .collect();
            let mut y = x.clone();
            Fft::new(n).unwrap().forward(&mut y);
            let mut big = 0.0f64;
            let mut err = 0.0f64;
            for (k, yk) in y.iter().enumerate() {
                let mut d = Complex::default();
                for (t, xt) in x.iter().enumerate() {
                    let a = -2.0 * PI * (k * t) as f64 / n as f64;
                    d = d + *xt * Complex::new(a.cos(), a.sin());
                }
                big = big.max(d.abs());
                err = err.max((d - *yk).abs());
            }
            assert!(err <= 1e-9 * big.max(1.0), "n {n}: error {err}");
        }
    }

    #[test]
    fn refuses_other_lengths() {
        assert!(Fft::new(0).is_none());
        assert!(Fft::new(1).is_none());
        assert!(Fft::new(12).is_none());
        let f = Fft::new(4).unwrap();
        let mut x = vec![Complex::new(1.0, 0.0); 3];
        f.forward(&mut x);
        assert_eq!(x, vec![Complex::new(1.0, 0.0); 3]);
    }
}
