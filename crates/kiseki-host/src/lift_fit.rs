// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The contact height from a lift: the nozzle rests pressed on the bed and
//! the toolhead rises through the contact at a steady speed while a sensor
//! is read (`docs/eddy-probe.md`, "Lift-off fit").
//!
//! While the nozzle presses, the toolhead's frame unbends and the signal
//! changes little; once the nozzle is off the bed, the signal follows the
//! height. The fit finds where the one becomes the other. It needs no
//! calibration, and the signal's unit and direction do not matter.

use crate::load_cell::{advancing, golden_min, solve};

/// What a lift must show for [`fit_lift`] to give a contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiftLimits {
    /// Readings needed in all.
    pub min_readings: usize,
    /// Readings allowed in all: the fit's time grows with their square.
    pub max_readings: usize,
    /// Travel needed from the first reading to the last, mm.
    pub min_lift: f64,
    /// Readings higher than this above the lowest point are left out, mm:
    /// the parabola does not follow a coil's signal much further.
    pub max_lift: f64,
    /// Readings needed below the contact.
    pub min_in_contact: usize,
    /// Travel needed below the contact, mm. A signal that starts to rise
    /// late (Z lash, readings placed late) looks like a contact as deep as
    /// it is late.
    pub min_contact_travel: f64,
    /// Readings needed above it.
    pub min_free: usize,
    /// Largest slope in contact as a share of the slope just above it. A
    /// frame that gives way a lot has a high share; a lift without contact
    /// has about 1 or more.
    pub max_slope_ratio: f64,
}

impl Default for LiftLimits {
    /// 20 to 2000 readings over 0.4 mm, from the lowest 1 mm, 5 of them and
    /// 0.04 mm in contact and 10 above, and at most 0.8 of the free slope in
    /// contact.
    fn default() -> Self {
        Self {
            min_readings: 20,
            max_readings: 2000,
            min_lift: 0.4,
            max_lift: 1.0,
            min_in_contact: 5,
            min_contact_travel: 0.04,
            min_free: 10,
            max_slope_ratio: 0.8,
        }
    }
}

/// A contact found by [`fit_lift`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiftContact {
    /// Toolhead Z where the nozzle left the bed, mm.
    pub z: f64,
    /// How far below `z` the lift began, mm: the depth of the press.
    pub depth: f64,
    /// Slope of the signal in contact, per mm.
    pub contact_slope: f64,
    /// Slope of the signal just above the contact, per mm.
    pub free_slope: f64,
    /// Residual RMS, in the signal's unit.
    pub rms: f64,
    /// Readings used below the contact.
    pub in_contact: usize,
    /// Readings used above it.
    pub free: usize,
}

/// Why a lift gives no contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LiftFitError {
    /// A position or reading is not finite, or they are too large to
    /// compute with.
    BadInput,
    /// Too few readings taken while the axis rose.
    TooFewReadings {
        /// Readings there were.
        got: usize,
        /// Needed.
        min: usize,
    },
    /// More readings than the fit may take time for.
    TooManyReadings {
        /// Readings there were.
        got: usize,
        /// Allowed.
        max: usize,
    },
    /// The readings span too little travel.
    ShortLift {
        /// Travel, mm.
        travel: f64,
        /// Needed, mm.
        min: f64,
    },
    /// The best contact lies at an end of the readings: the lift began
    /// above the bed, or it ended before the nozzle was off it.
    AtEdge {
        /// Where, mm.
        z: f64,
    },
    /// A reading lies far off the fit: a disturbed one moves the contact.
    Outlier {
        /// Toolhead Z of the reading, mm.
        z: f64,
        /// How far off it is, in the signal's unit.
        off: f64,
        /// Allowed.
        max: f64,
    },
    /// Too few readings below the contact.
    TooFewInContact {
        /// Readings there were.
        got: usize,
        /// Needed.
        min: usize,
    },
    /// The nozzle left the bed too soon after the lift began.
    ShortContact {
        /// Travel in contact, mm.
        travel: f64,
        /// Needed, mm.
        min: f64,
    },
    /// Too few readings above the contact.
    TooFewFree {
        /// Readings there were.
        got: usize,
        /// Needed.
        min: usize,
    },
    /// The signal has no kink: one smooth curve through all the readings
    /// fits them as well as the best contact does.
    NoKink,
    /// The signal in contact changes nearly as fast as above it, or faster
    /// (what a lift above the bed shows: the coil's signal flattens with
    /// height).
    SlopesAlike {
        /// Slope in contact as a share of the slope above.
        ratio: f64,
        /// Allowed.
        max: f64,
    },
}

/// Fewer readings than this on one side of the contact do not say where it
/// is: the contact lies at the edge of the searched range.
const EDGE_READINGS: usize = 3;

/// How many times its own residual variance the kink must explain, per
/// parameter it adds, over one smooth curve (an F statistic). Without this
/// rule about a quarter of the lifts that show nothing but noise pass the
/// others.
const MIN_KINK_F: f64 = 20.0;

/// A reading further off the fit than this many times the noise is an
/// outlier. The noise is taken from the median residual, which a few
/// outliers do not raise; the RMS they do.
const OUTLIER_SIGMAS: f64 = 6.0;

/// Residuals worth no more height than this above the contact are never
/// outliers, mm. A soft contact's bend leaves several micrometres that are
/// not noise.
const OUTLIER_FLOOR: f64 = 0.010;

/// The standard deviation of normal noise over its median size.
const SIGMA_PER_MEDIAN: f64 = 1.4826;

/// Least squares of `f = x . s` over `rows` of (regressors, value): the
/// coefficients and the sum of squared residuals.
fn least_squares<const N: usize>(
    rows: impl Iterator<Item = ([f64; N], f64)> + Clone,
) -> Option<([f64; N], f64)> {
    let mut m = [[0.0f64; N]; N];
    let mut r = [0.0f64; N];
    for (x, f) in rows.clone() {
        for i in 0..N {
            for j in 0..N {
                m[i][j] += x[i] * x[j];
            }
            r[i] += x[i] * f;
        }
    }
    let s = solve(m, r)?;
    let sse = rows
        .map(|(x, f)| (f - x.iter().zip(&s).map(|(x, s)| x * s).sum::<f64>()).powi(2))
        .sum();
    Some((s, sse))
}

/// The fit for a contact at `c`: `[a, b, d, e]` of `a + b (z - c)` below it
/// and `a + d (z - c) + e (z - c)^2` above, and the sum of squared
/// residuals.
fn at_contact(pts: &[(f64, f64)], c: f64) -> Option<([f64; 4], f64)> {
    least_squares(pts.iter().map(|&(z, f)| {
        let up = (z - c).max(0.0);
        ([1.0, (z - c).min(0.0), up, up * up], f)
    }))
}

/// The contact from a lift's `points` in time order (toolhead Z at the
/// reading's tick, mm; the reading, in any unit). The signal is a line
/// below the contact and a parabola above it, meeting there; for a fixed
/// contact that is linear least squares, and the contact is searched over
/// the readings and refined between them.
///
/// Only readings taken while the axis rose count, from the lowest point
/// (the last one there) to [`LiftLimits::max_lift`] above it, so `points`
/// may hold the descent, the rest at the bottom and what follows the lift.
///
/// Refuses what does not look like a contact ([`LiftFitError`]). It cannot
/// refuse a lift above the bed whose signal starts to rise late by more
/// than [`LiftLimits::min_contact_travel`]: that looks exactly like a
/// contact, and the caller must check for one by other means. Never panics.
pub fn fit_lift(points: &[(f64, f64)], lim: &LiftLimits) -> Result<LiftContact, LiftFitError> {
    if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return Err(LiftFitError::BadInput);
    }
    let lowest = points
        .iter()
        .enumerate()
        .rev()
        .min_by(|a, b| a.1.0.total_cmp(&b.1.0))
        .map_or(0, |(i, _)| i);
    let lift = points.get(lowest..).unwrap_or_default();
    let top = lift.first().map_or(0.0, |p| p.0 + lim.max_lift);
    let end = lift.iter().position(|p| p.0 > top).unwrap_or(lift.len());
    let (kept, _) = advancing(lift.get(..end).unwrap_or_default());
    // The search below needs a reading on both sides whatever the limits.
    let min = lim.min_readings.max(2 * EDGE_READINGS);
    let (Some(&(z0, f0)), Some(&(z1, _)), true) = (kept.first(), kept.last(), kept.len() >= min)
    else {
        return Err(LiftFitError::TooFewReadings {
            got: kept.len(),
            min,
        });
    };
    if kept.len() > lim.max_readings {
        return Err(LiftFitError::TooManyReadings {
            got: kept.len(),
            max: lim.max_readings,
        });
    }
    let travel = z1 - z0;
    if travel < lim.min_lift {
        return Err(LiftFitError::ShortLift {
            travel,
            min: lim.min_lift,
        });
    }
    // Travel and signal scaled to about 1, the signal from its first
    // reading: a coil's few hundred hertz of change ride on megahertz.
    let size = kept.iter().fold(0.0f64, |m, p| m.max((p.1 - f0).abs()));
    if !travel.is_finite() || !size.is_finite() {
        return Err(LiftFitError::BadInput);
    }
    if size == 0.0 {
        return Err(LiftFitError::NoKink);
    }
    let pts: Vec<(f64, f64)> = kept
        .iter()
        .map(|&(z, f)| ((z - z0) / travel, (f - f0) / size))
        .collect();
    let sse = |c: f64| at_contact(&pts, c).map_or(f64::INFINITY, |r| r.1);
    let (lo, hi, _) = pts
        .windows(3)
        .map(|p| (p[0].0, p[2].0, sse(p[1].0)))
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .ok_or(LiftFitError::NoKink)?;
    let c = golden_min(lo, hi, sse);
    let ([a, b, d, e], left) = at_contact(&pts, c).ok_or(LiftFitError::NoKink)?;
    let z = z0 + c * travel;
    // Outliers before the other reasons, which they may cause.
    let off = |&(z, f): &(f64, f64)| {
        let up = (z - c).max(0.0);
        (f - (a + b * (z - c).min(0.0) + d * up + e * up * up)).abs()
    };
    let mut sizes: Vec<f64> = pts.iter().map(off).collect();
    sizes.sort_by(f64::total_cmp);
    let median = sizes.get(sizes.len() / 2).copied().unwrap_or(0.0);
    let allowed =
        (OUTLIER_SIGMAS * SIGMA_PER_MEDIAN * median).max(OUTLIER_FLOOR / travel * d.abs());
    if let Some(p) = pts.iter().max_by(|a, b| off(a).total_cmp(&off(b)))
        && off(p) > allowed
    {
        return Err(LiftFitError::Outlier {
            z: z0 + p.0 * travel,
            off: off(p) * size,
            max: allowed * size,
        });
    }
    let in_contact = pts.iter().filter(|p| p.0 < c).count();
    let free = pts.len() - in_contact;
    if in_contact < EDGE_READINGS || free < EDGE_READINGS {
        return Err(LiftFitError::AtEdge { z });
    }
    if in_contact < lim.min_in_contact {
        return Err(LiftFitError::TooFewInContact {
            got: in_contact,
            min: lim.min_in_contact,
        });
    }
    if z - z0 < lim.min_contact_travel {
        return Err(LiftFitError::ShortContact {
            travel: z - z0,
            min: lim.min_contact_travel,
        });
    }
    if free < lim.min_free {
        return Err(LiftFitError::TooFewFree {
            got: free,
            min: lim.min_free,
        });
    }
    // One parabola through everything: three parameters, the contact's fit
    // has five.
    let n = pts.len() as f64;
    let smooth = least_squares(pts.iter().map(|&(z, f)| ([1.0, z, z * z], f)))
        .map_or(f64::INFINITY, |r| r.1);
    let explained = (smooth - left) / 2.0;
    let noise = left / (n - 5.0);
    if explained.is_nan() || noise.is_nan() || explained <= MIN_KINK_F * noise {
        return Err(LiftFitError::NoKink);
    }
    let ratio = (b / d).abs();
    if ratio.is_nan() || ratio > lim.max_slope_ratio {
        return Err(LiftFitError::SlopesAlike {
            ratio,
            max: lim.max_slope_ratio,
        });
    }
    Ok(LiftContact {
        z,
        depth: z - z0,
        contact_slope: b * size / travel,
        free_slope: d * size / travel,
        rms: (left / n).sqrt() * size,
        in_contact,
        free,
    })
}

/// Limits for [`descent_contact`]: the device stops the descent soon after
/// the contact, so fewer readings and less travel lie in it than on a lift.
pub const DESCENT: LiftLimits = LiftLimits {
    min_readings: 20,
    max_readings: 2000,
    min_lift: 0.4,
    max_lift: 1.0,
    min_in_contact: 4,
    min_contact_travel: 0.02,
    min_free: 10,
    max_slope_ratio: 0.8,
};

/// Where the readings of a descent change slope: [`fit_lift`] over the
/// descent backwards. `points` are in time order and end where the descent
/// stopped, before anything else moved the axis. A descent stopped in free
/// air has no such place, whatever the lift after it shows.
pub fn descent_contact(points: &[(f64, f64)]) -> Result<LiftContact, LiftFitError> {
    let back: Vec<(f64, f64)> = points.iter().rev().copied().collect();
    fit_lift(&back, &DESCENT)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kiseki_sim::{SimEddyProbeSpec, SimNozzleContact};

    /// Toolhead Z of the contact in every lift here, mm.
    const BED: f64 = 0.37;
    const RIGID: SimNozzleContact = SimNozzleContact {
        share: 0.0,
        knee_mm: 0.0,
    };

    /// A lift of the simulator's coil, read at 250 conversions per second.
    #[derive(Clone, Copy)]
    struct Lift {
        contact: Option<SimNozzleContact>,
        /// Start below the bed, mm (negative: above it).
        press: f64,
        height: f64,
        speed: f64,
        accel: f64,
        /// Standard deviation, Hz.
        noise: f64,
        seed: u64,
    }

    const LIFT: Lift = Lift {
        contact: Some(RIGID),
        press: 0.15,
        height: 1.0,
        speed: 1.0,
        accel: 100.0,
        noise: 5.0,
        seed: 1,
    };

    impl Lift {
        /// (toolhead Z at the middle of the conversion, Hz averaged over it).
        fn points(&self) -> Vec<(f64, f64)> {
            let spec = SimEddyProbeSpec {
                contact: self.contact,
                ..SimEddyProbeSpec::default()
            };
            let ramp = self.speed / self.accel;
            let up = |t: f64| {
                if t < ramp {
                    self.accel * t * t / 2.0
                } else {
                    self.speed * (t - ramp / 2.0)
                }
            };
            let period = 0.004;
            let mut x = self.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut uniform = move || {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 11) as f64 / (1u64 << 53) as f64
            };
            // The conversions fall anywhere against the start of the lift.
            let phase = uniform();
            (0..)
                .map(|i| (f64::from(i) + phase) * period)
                .take_while(|&t| up(t + period) <= self.height)
                .map(|t| {
                    let f = (0..8)
                        .map(|k| {
                            let gap = up(t + period * (f64::from(k) + 0.5) / 8.0) - self.press;
                            let held = self.contact.map_or(0.0, |c| c.held_mm(gap));
                            spec.freq(gap + held)
                        })
                        .sum::<f64>()
                        / 8.0;
                    // Twelve uniform values: a normal one.
                    let g = (0..12).map(|_| uniform()).sum::<f64>() - 6.0;
                    (BED - self.press + up(t + period / 2.0), f + self.noise * g)
                })
                .collect()
        }

        /// Mean and standard deviation of the error over 40 lifts, um.
        fn errors(&self) -> (f64, f64) {
            let e: Vec<f64> = (1..=40)
                .map(|seed| {
                    let p = Lift { seed, ..*self }.points();
                    (fit_lift(&p, &LiftLimits::default()).unwrap().z - BED) * 1e3
                })
                .collect();
            let n = e.len() as f64;
            let mean = e.iter().sum::<f64>() / n;
            let var = e.iter().map(|e| (e - mean).powi(2)).sum::<f64>() / (n - 1.0);
            println!(
                "{:?} noise {} Hz, {} mm/s: {mean:.2} um, sd {:.2} um",
                self.contact,
                self.noise,
                self.speed,
                var.sqrt()
            );
            (mean, var.sqrt())
        }
    }

    fn soft(share: f64, knee_mm: f64) -> Option<SimNozzleContact> {
        Some(SimNozzleContact { share, knee_mm })
    }

    #[test]
    fn a_rigid_contact_is_found_to_a_few_micrometres() {
        for noise in [5.0, 30.0] {
            for speed in [1.0, 3.0, 5.0] {
                let l = Lift {
                    noise,
                    speed,
                    ..LIFT
                };
                let (mean, sd) = l.errors();
                assert!(mean.abs() < 3.0 && sd < 2.0, "{mean} {sd}");
            }
        }
    }

    /// A soft contact reads low: the coil already follows part of the travel
    /// in the knee. The bias is the model's, the spread stays small.
    #[test]
    fn a_soft_contact_reads_low_by_part_of_its_knee() {
        for (share, knee) in [(0.2, 0.05), (0.5, 0.1)] {
            for (noise, speed) in [(5.0, 1.0), (30.0, 1.0), (30.0, 5.0)] {
                let l = Lift {
                    contact: soft(share, knee),
                    noise,
                    speed,
                    ..LIFT
                };
                let (mean, sd) = l.errors();
                assert!(mean < 0.0 && mean > -knee * 1e3 && sd < 4.0, "{mean} {sd}");
            }
        }
    }

    #[test]
    fn what_the_fit_reports() {
        let p = Lift { noise: 0.0, ..LIFT }.points();
        let c = fit_lift(&p, &LiftLimits::default()).unwrap();
        assert!((c.depth - 0.15).abs() < 0.004, "{c:?}");
        let spec = SimEddyProbeSpec::default();
        let free = (spec.freq(1e-3) - spec.freq(0.0)) / 1e-3;
        assert!((c.free_slope / free - 1.0).abs() < 0.05, "{c:?} {free}");
        assert!(c.contact_slope.abs() < 0.02 * free.abs(), "{c:?}");
        assert!((30..=42).contains(&c.in_contact), "{c:?}");
        assert!(c.in_contact + c.free <= p.len());
        let noisy = Lift {
            noise: 30.0,
            ..LIFT
        }
        .points();
        let c = fit_lift(&noisy, &LiftLimits::default()).unwrap();
        assert!((25.0..40.0).contains(&c.rms), "{c:?}");
        // A signal that falls towards the bed gives the same contact, and
        // so does another unit.
        let other: Vec<_> = noisy.iter().map(|p| (p.0, 7.0 - p.1 * 11.18)).collect();
        let o = fit_lift(&other, &LiftLimits::default()).unwrap();
        assert!((o.z - c.z).abs() < 1e-6, "{o:?} {c:?}");
    }

    #[test]
    fn a_slow_start_and_missing_readings_do_not_matter() {
        // Half the press passes before the lift is at speed.
        let slow = Lift { accel: 7.0, ..LIFT };
        assert!(slow.errors().0.abs() < 3.0);
        for seed in 1..=40 {
            let l = Lift { seed, ..LIFT };
            // At rest before the lift, and the end of the descent.
            let mut p = l.points();
            let first = p[0];
            let mut all = vec![(BED + 0.2, 3.07e6), (BED, 3.0759e6)];
            all.extend([first; 50]);
            all.extend(&p);
            let whole = fit_lift(&all, &LiftLimits::default()).unwrap();
            assert!((whole.z - BED).abs() < 0.008, "{whole:?}");
            // A batch of five missing right at the contact, every seventh
            // reading elsewhere.
            let at = p.iter().position(|p| p.0 > BED - 0.01).unwrap();
            p.drain(at..at + 5);
            let p: Vec<_> = p
                .iter()
                .enumerate()
                .filter(|(i, _)| i % 7 != 3)
                .map(|(_, p)| *p)
                .collect();
            let c = fit_lift(&p, &LiftLimits::default()).unwrap();
            assert!((c.z - BED).abs() < 0.008, "{c:?}");
        }
    }

    /// Lifts that never had contact: from above the bed, and signals with
    /// nothing in them.
    #[test]
    fn no_contact_is_refused() {
        let refused = |p: &[(f64, f64)], what: &str| {
            let r = fit_lift(p, &LiftLimits::default());
            assert!(r.is_err(), "{what}: {r:?}");
        };
        for seed in 1..=100 {
            for noise in [0.0, 5.0, 30.0, 300.0] {
                for speed in [1.0, 5.0] {
                    for press in [-0.02, -1.0, -3.0] {
                        let l = Lift {
                            press,
                            noise,
                            speed,
                            seed,
                            ..LIFT
                        };
                        refused(&l.points(), &format!("above, {noise} Hz"));
                    }
                    // Nothing but noise, and a straight line.
                    let l = Lift {
                        noise,
                        speed,
                        seed,
                        press: -100.0,
                        ..LIFT
                    };
                    refused(&l.points(), "flat");
                    let line: Vec<_> = l
                        .points()
                        .iter()
                        .map(|p| (p.0, p.1 - 3e4 * (p.0 - 100.0)))
                        .collect();
                    refused(&line, "line");
                }
            }
        }
    }

    /// Disturbed readings: refused, whether one or several, and never a
    /// wrong height. Judged by the RMS, which they raise themselves, three
    /// of them pass.
    #[test]
    fn outliers_are_refused() {
        let lim = LiftLimits::default();
        for (n, size) in [(1, 3e3), (3, 3e3), (1, 1e4), (3, 1e4), (1, 1e6)] {
            let mut said = 0;
            for seed in 1..=200u64 {
                let l = Lift {
                    speed: 1.0 + (seed % 5) as f64,
                    noise: 5.0 + (seed % 6) as f64 * 5.0,
                    seed,
                    ..LIFT
                };
                let mut p = l.points();
                let len = p.len() as u64;
                for k in 0..n {
                    // Anywhere, up or down.
                    let r = (seed * 3 + k).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20;
                    let sign = if r % 2 == 0 { 1.0 } else { -1.0 };
                    p[(r / 2 % len) as usize].1 += sign * size;
                }
                match fit_lift(&p, &lim) {
                    // It hit a reading too close to the one before to count.
                    Ok(c) => assert!((c.z - BED).abs() < 0.008, "{n} of {size}: {c:?}"),
                    Err(LiftFitError::Outlier { off, max, .. }) => {
                        assert!(off > max, "{off} {max}");
                        said += 1;
                    }
                    Err(_) => {}
                }
            }
            assert!(said >= 180, "{n} of {size}: {said}");
        }
        // The reading is named.
        let mut p = LIFT.points();
        p[120].1 += 3e3;
        let r = fit_lift(&p, &lim);
        assert!(
            matches!(r, Err(LiftFitError::Outlier { z, off, .. })
                if (z - p[120].0).abs() < 1e-9 && (2.5e3..3.5e3).contains(&off)),
            "{r:?}"
        );
    }

    /// Above the bed, with a coil that starts to rise late by `late` mm of
    /// toolhead travel (Z lash).
    fn late(late: f64, seed: u64) -> Vec<(f64, f64)> {
        let spec = SimEddyProbeSpec::default();
        let l = Lift {
            press: -0.3,
            seed,
            ..LIFT
        };
        let p = l.points();
        let z0 = p[0].0;
        p.iter()
            .map(|&(z, f)| {
                let (gap, moved) = (z - BED, (z - z0 - late).max(0.0));
                (z, f - spec.freq(gap) + spec.freq(z0 - BED + moved))
            })
            .collect()
    }

    /// 0.02 mm of lash passed for a contact when only readings were counted.
    /// 0.05 mm still does: the lift alone cannot tell, and this test says so.
    #[test]
    fn a_late_rise_is_refused_up_to_the_contact_travel() {
        let lim = LiftLimits::default();
        let count_only = LiftLimits {
            min_contact_travel: 0.0,
            ..lim
        };
        let mut passed = 0;
        for seed in 1..=100 {
            let p = late(0.02, seed);
            passed += usize::from(fit_lift(&p, &count_only).is_ok());
            assert!(fit_lift(&p, &lim).is_err());
            assert!(fit_lift(&late(0.05, seed), &lim).is_ok());
        }
        assert!(passed > 0);
        let r = fit_lift(
            &Lift {
                press: 0.03,
                ..LIFT
            }
            .points(),
            &lim,
        );
        assert!(
            matches!(r, Err(LiftFitError::ShortContact { travel, min })
                if travel < min && min == 0.04),
            "{r:?}"
        );
    }

    /// The part above `max_lift` changes nothing, whatever its speed. Fitted
    /// too, a 3 mm lift read 29 um low.
    #[test]
    fn a_long_lift_gives_the_height_of_a_short_one() {
        let lim = LiftLimits::default();
        for height in [2.0, 3.0, 4.0, 6.0] {
            let mut p = Lift { height, ..LIFT }.points();
            let c = fit_lift(&p, &lim).unwrap();
            assert!((c.z - BED).abs() < 0.004, "{height}: {c:?}");
            let short: Vec<_> = p.iter().copied().filter(|q| q.0 <= p[0].0 + 1.0).collect();
            assert_eq!(fit_lift(&short, &lim), Ok(c));
            // A fast retract from the top.
            let top = p[p.len() - 1];
            p.extend((1..=50).map(|i| (top.0 + f64::from(i) * 0.1, top.1)));
            assert_eq!(fit_lift(&p, &lim), Ok(c));
        }
    }

    /// The descent may start above the end of the lift.
    #[test]
    fn a_descent_before_the_lift_does_not_matter() {
        let lim = LiftLimits::default();
        let p = LIFT.points();
        let c = fit_lift(&p, &lim).unwrap();
        for height in [0.5, 1.5, 3.0] {
            let down = Lift {
                height,
                seed: 9,
                ..LIFT
            };
            let mut all = down.points();
            all.reverse();
            // The descent ends just above where the lift begins.
            all.retain(|q| q.0 > p[0].0);
            all.extend(&p);
            assert_eq!(fit_lift(&all, &lim), Ok(c), "{height}");
        }
    }

    #[test]
    fn too_many_readings_are_refused() {
        let lim = LiftLimits::default();
        let line = |n: usize| -> Vec<_> { (0..n).map(|i| (i as f64 / n as f64, 0.0)).collect() };
        assert_eq!(
            fit_lift(&line(2001), &lim),
            Err(LiftFitError::TooManyReadings {
                got: 2001,
                max: 2000
            })
        );
        assert_eq!(fit_lift(&line(2000), &lim), Err(LiftFitError::NoKink));
    }

    #[test]
    fn refusals_say_why() {
        let lim = LiftLimits::default();
        let fit = |l: Lift| fit_lift(&l.points(), &lim);
        let p = LIFT.points();
        assert!(matches!(
            fit_lift(&[], &lim),
            Err(LiftFitError::TooFewReadings { got: 0, min: 20 })
        ));
        assert!(matches!(
            fit_lift(&p[..15], &lim),
            Err(LiftFitError::TooFewReadings { .. })
        ));
        // Readings, but none while the axis rose.
        assert!(matches!(
            fit_lift(&[(0.3, 1.0); 100], &lim),
            Err(LiftFitError::TooFewReadings { got: 1, .. })
        ));
        assert!(matches!(
            fit(Lift {
                height: 0.3,
                ..LIFT
            }),
            Err(LiftFitError::ShortLift { .. })
        ));
        let r = fit(Lift {
            press: 0.016,
            ..LIFT
        });
        assert!(
            matches!(r, Err(LiftFitError::TooFewInContact { got: 3..=4, .. })),
            "{r:?}"
        );
        // Off the bed only for the last few readings, and never.
        let r = fit(Lift {
            press: 0.98,
            ..LIFT
        });
        assert!(
            matches!(r, Err(LiftFitError::TooFewFree { got: 3..=9, .. })),
            "{r:?}"
        );
        let r = fit(Lift {
            press: -0.5,
            noise: 0.0,
            ..LIFT
        });
        assert!(
            matches!(r, Err(LiftFitError::SlopesAlike { ratio, .. }) if ratio > 1.0),
            "{r:?}"
        );
        // The coil follows nearly everything.
        let r = fit(Lift {
            contact: soft(0.9, 0.0),
            ..LIFT
        });
        assert!(
            matches!(r, Err(LiftFitError::SlopesAlike { ratio, .. }) if (0.8..1.0).contains(&ratio)),
            "{r:?}"
        );
        for bad in [f64::NAN, f64::INFINITY] {
            let mut q = p.clone();
            q[40].1 = bad;
            assert_eq!(fit_lift(&q, &lim), Err(LiftFitError::BadInput));
            q[40] = (bad, 3e6);
            assert_eq!(fit_lift(&q, &lim), Err(LiftFitError::BadInput));
        }
        let huge: Vec<_> = p
            .iter()
            .enumerate()
            .map(|(i, p)| (p.0, if i % 2 == 0 { f64::MAX } else { f64::MIN }))
            .collect();
        assert_eq!(fit_lift(&huge, &lim), Err(LiftFitError::BadInput));
        // Limits of nothing at all still do not panic.
        let none = LiftLimits {
            min_readings: 0,
            max_readings: usize::MAX,
            min_lift: 0.0,
            max_lift: f64::INFINITY,
            min_in_contact: 0,
            min_contact_travel: 0.0,
            min_free: 0,
            max_slope_ratio: f64::INFINITY,
        };
        for n in 0..12 {
            let _ = fit_lift(&p[..n], &none);
        }
    }

    /// A recorded descent of the Sovol Zero (`data/test-data/eddy-descents`),
    /// and the contact its lift gave.
    fn recorded(name: &str) -> (Option<f64>, Vec<(f64, f64)>) {
        let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/test-data/eddy-descents")
            .join(name);
        let text = std::fs::read_to_string(f).unwrap();
        let contact = text
            .lines()
            .find_map(|l| l.strip_prefix("# contact="))
            .and_then(|v| v.parse().ok());
        let points = text
            .lines()
            .filter_map(|l| {
                let (z, d) = l.split_once(',')?;
                Some((z.parse().ok()?, d.parse().ok()?))
            })
            .collect();
        (contact, points)
    }

    #[test]
    fn a_recorded_descent_shows_its_contact_and_none_in_free_air() {
        for (name, press) in [
            ("cold-s1-001.csv", 0.05),
            ("hot-s1-d030-001.csv", 0.05),
            ("cold-main-001.csv", 0.08),
            ("cold-s5-001.csv", 0.12),
        ] {
            let (contact, all) = recorded(name);
            let contact = contact.unwrap();
            for more in [0.0, 0.02, 0.04] {
                let end = contact - press - more;
                let p: Vec<_> = all.iter().copied().take_while(|p| p.0 >= end).collect();
                // The lift's is higher by the lash and the readings' lag.
                let above = contact - descent_contact(&p).unwrap().z;
                assert!((0.0..0.03).contains(&above), "{name}, {more}: {above}");
            }
        }
        // Stopped anywhere above the bed, also at the 6 MHz spot: none.
        for (name, lowest) in [
            ("cold-above-first-001.csv", 0.26),
            ("cold-above005-001.csv", -0.11),
            ("cold-main-001.csv", -0.14),
            ("cold-s5-001.csv", -0.14),
        ] {
            let (_, all) = recorded(name);
            for i in 0..200 {
                let end = lowest + 0.01 * f64::from(i);
                let p: Vec<_> = all.iter().copied().take_while(|p| p.0 >= end).collect();
                let found = descent_contact(&p);
                assert!(found.is_err(), "{name} stopped at {end:.3}: {found:?}");
            }
        }
    }
}
