// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Temperature sensor models (resistance <-> temperature) and the ADC
//! divider (temperature <-> raw ADC units).
//!
//! Sources for the built-in curves (see `docs/thermal.md`):
//!
//! * `epcos-b57560g104f`: EPCOS (TDK) data sheet "NTC G560/100k/+",
//!   B57560G104+, issue a, 25.09.01, pages 3-5: resistance/temperature
//!   table -55..300 °C in 5 K steps, R25 = 100 kΩ ± 1 %, B(0/100) = 4036 K.
//! * `semitec-104nt-4-r025h42g`, `semitec-104nt-4-r025h43g`: SEMITEC NTC
//!   thermistor product catalog Cat. No. 129M, "NT Thermistor" page:
//!   R25 = 100 kΩ ± 3 %, B25/85 = 4267 K resp. 4390 K ± 2 %, table -50..300
//!   °C. (The older 104GT-2 has no table in that catalog; it is not built
//!   in.)
//! * `pt1000`: Callendar-Van Dusen with the IEC 60751 coefficients
//!   A = 3.9083e-3, B = -5.775e-7, C = -4.183e-12 (C below 0 °C only),
//!   R0 = 1000 Ω.
//! * `ntc-100k-3950`: the generic part name states its own numbers
//!   (R25 = 100 kΩ, B = 3950 K); the beta model is exact only at 25 °C and
//!   at the (unstated) second B temperature, so expect several °C error at
//!   printing temperatures (resolution warnings do not cover it).

/// 0 °C in kelvin.
pub const KELVIN: f64 = 273.15;

/// EPCOS B57560G104F: (°C, Ω). Data sheet G560/100k/+, issue a, 25.09.01.
pub const EPCOS_B57560G104F: &[(f64, f64)] = &[
    (-55.0, 10_723_236.0),
    (-50.0, 7_366_689.0),
    (-45.0, 5_132_757.0),
    (-40.0, 3_624_165.0),
    (-35.0, 2_591_304.0),
    (-30.0, 1_874_913.0),
    (-25.0, 1_371_886.0),
    (-20.0, 1_014_545.0),
    (-15.0, 757_881.0),
    (-10.0, 571_590.0),
    (-5.0, 435_026.0),
    (0.0, 333_964.0),
    (5.0, 258_497.0),
    (10.0, 201_659.0),
    (15.0, 158_499.0),
    (20.0, 125_468.0),
    (25.0, 100_000.0),
    (30.0, 80_223.0),
    (35.0, 64_759.0),
    (40.0, 52_589.0),
    (45.0, 42_951.0),
    (50.0, 35_272.0),
    (55.0, 29_119.0),
    (60.0, 24_161.0),
    (65.0, 20_144.0),
    (70.0, 16_874.0),
    (75.0, 14_198.0),
    (80.0, 11_998.0),
    (85.0, 10_181.0),
    (90.0, 8_674.0),
    (95.0, 7_419.0),
    (100.0, 6_369.0),
    (105.0, 5_487.0),
    (110.0, 4_744.0),
    (115.0, 4_115.0),
    (120.0, 3_581.0),
    (125.0, 3_126.0),
    (130.0, 2_737.0),
    (135.0, 2_404.0),
    (140.0, 2_117.0),
    (145.0, 1_869.0),
    (150.0, 1_655.0),
    (155.0, 1_469.0),
    (160.0, 1_307.0),
    (165.0, 1_166.0),
    (170.0, 1_043.0),
    (175.0, 934.5),
    (180.0, 839.3),
    (185.0, 755.4),
    (190.0, 681.3),
    (195.0, 615.8),
    (200.0, 557.6),
    (205.0, 505.9),
    (210.0, 459.9),
    (215.0, 418.8),
    (220.0, 382.0),
    (225.0, 349.1),
    (230.0, 319.5),
    (235.0, 292.9),
    (240.0, 269.0),
    (245.0, 247.3),
    (250.0, 227.8),
    (255.0, 210.1),
    (260.0, 194.1),
    (265.0, 179.5),
    (270.0, 166.3),
    (275.0, 154.2),
    (280.0, 143.2),
    (285.0, 133.2),
    (290.0, 124.0),
    (295.0, 115.5),
    (300.0, 107.8),
];

/// SEMITEC 104NT-4-R025H42G: (°C, kΩ). Catalog Cat. No. 129M, NT page.
pub const SEMITEC_104NT4_H42G: &[(f64, f64)] = &[
    (-50.0, 8887.0),
    (-30.0, 2156.0),
    (-10.0, 623.2),
    (0.0, 354.6),
    (10.0, 208.8),
    (25.0, 100.0),
    (40.0, 50.90),
    (50.0, 33.45),
    (60.0, 22.48),
    (80.0, 10.80),
    (85.0, 9.094),
    (100.0, 5.569),
    (120.0, 3.058),
    (140.0, 1.770),
    (160.0, 1.074),
    (180.0, 0.6793),
    (200.0, 0.4452),
    (220.0, 0.3016),
    (240.0, 0.2104),
    (260.0, 0.1507),
    (280.0, 0.1105),
    (300.0, 0.08278),
];

/// SEMITEC 104NT-4-R025H43G: (°C, kΩ). Catalog Cat. No. 129M, NT page.
pub const SEMITEC_104NT4_H43G: &[(f64, f64)] = &[
    (-50.0, 10090.0),
    (-30.0, 2353.0),
    (-10.0, 657.0),
    (0.0, 368.1),
    (10.0, 213.5),
    (25.0, 100.0),
    (40.0, 49.90),
    (50.0, 32.42),
    (60.0, 21.54),
    (80.0, 10.13),
    (85.0, 8.486),
    (100.0, 5.122),
    (120.0, 2.763),
    (140.0, 1.574),
    (160.0, 0.9414),
    (180.0, 0.5873),
    (200.0, 0.3804),
    (220.0, 0.2549),
    (240.0, 0.1760),
    (260.0, 0.1250),
    (280.0, 0.09101),
    (300.0, 0.06772),
];

/// IEC 60751 Callendar-Van Dusen coefficients.
pub const CVD_A: f64 = 3.9083e-3;
/// See [`CVD_A`].
pub const CVD_B: f64 = -5.775e-7;
/// See [`CVD_A`] (below 0 °C only).
pub const CVD_C: f64 = -4.183e-12;

/// A resistance/temperature curve.
#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    /// NTC, beta model: `1/T = 1/T0 + ln(R/R0)/B`.
    Beta {
        /// Resistance at `t0`, Ω.
        r0: f64,
        /// Reference temperature, °C (usually 25).
        t0: f64,
        /// B constant, K.
        beta: f64,
    },
    /// NTC, Steinhart-Hart: `1/T = a + b ln R + c (ln R)^3` (T in K).
    SteinhartHart {
        /// a.
        a: f64,
        /// b.
        b: f64,
        /// c.
        c: f64,
    },
    /// NTC table (°C, Ω), ascending temperature; interpolated linearly in
    /// (ln R, 1/T), which is exact for a beta curve between the points.
    Table(Vec<(f64, f64)>),
    /// Platinum RTD, Callendar-Van Dusen (IEC 60751) with `r0` at 0 °C.
    Platinum {
        /// Resistance at 0 °C.
        r0: f64,
    },
    /// Rising (RTD-like) curve `R = c0 + c1 t + c2 t^2` (t in °C), the
    /// Callendar-Van Dusen form above 0 °C, through three measured points.
    /// Built only by [`Curve::rising_points_from`], which checks that it
    /// rises over [`RISING_FIT_RANGE`].
    Quadratic {
        /// Resistance at 0 °C, Ω.
        c0: f64,
        /// Ω per °C.
        c1: f64,
        /// Ω per °C².
        c2: f64,
    },
}

/// Temperatures (°C) over which a [`Curve::Quadratic`] must rise and stay
/// positive: from the lowest `min-temp` a config takes (-100) to the
/// highest temperature the device's range check uses, the largest
/// `max-temp` (500) plus the 40 °C margin above it.
pub const RISING_FIT_RANGE: (f64, f64) = (-100.0, 540.0);

/// The error for three points whose resistance does not change in one
/// direction.
const MIXED_POINTS: &str = "points must change resistance in one direction: falling with rising temperature (NTC) or rising (RTD)";

impl Curve {
    /// A built-in curve by its config name.
    pub fn builtin(name: &str) -> Option<Curve> {
        let kohm = |t: &[(f64, f64)]| t.iter().map(|&(c, k)| (c, k * 1000.0)).collect();
        Some(match name {
            "epcos-b57560g104f" => Curve::Table(EPCOS_B57560G104F.to_vec()),
            "semitec-104nt-4-r025h42g" => Curve::Table(kohm(SEMITEC_104NT4_H42G)),
            "semitec-104nt-4-r025h43g" => Curve::Table(kohm(SEMITEC_104NT4_H43G)),
            "ntc-100k-3950" => Curve::Beta {
                r0: 100_000.0,
                t0: 25.0,
                beta: 3950.0,
            },
            "pt1000" => Curve::Platinum { r0: 1000.0 },
            _ => return None,
        })
    }

    /// Names of the built-in curves.
    pub const BUILTIN: &'static [&'static str] = &[
        "epcos-b57560g104f",
        "semitec-104nt-4-r025h42g",
        "semitec-104nt-4-r025h43g",
        "ntc-100k-3950",
        "pt1000",
    ];

    /// Steinhart-Hart coefficients through three (°C, Ω) points.
    pub fn steinhart_hart_from(p: [(f64, f64); 3]) -> Result<Curve, String> {
        let rows: Vec<[f64; 4]> = p
            .iter()
            .map(|&(t, r)| {
                let l = r.ln();
                [1.0, l, l * l * l, 1.0 / (t + KELVIN)]
            })
            .collect();
        let x = solve3([rows[0], rows[1], rows[2]])
            .ok_or("the three points do not define a curve (repeated or collinear)")?;
        let c = Curve::SteinhartHart {
            a: x[0],
            b: x[1],
            c: x[2],
        };
        // Must be a falling (NTC) curve through the points.
        let mut s = p;
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        if !(s[0].1 > s[1].1 && s[1].1 > s[2].1) || !x.iter().all(|v| v.is_finite()) {
            return Err("points must have falling resistance with rising temperature (NTC)".into());
        }
        // The curve must fall at every point, not only from one point to
        // the next (a turned-over fit can pass through falling points).
        if p.iter().any(|&(_, r)| sh_slope(x[1], x[2], r.ln()) <= 0.0) {
            return Err(
                "the Steinhart-Hart curve through these points turns over between them: check the points"
                    .into(),
            );
        }
        Ok(c)
    }

    /// Checks that a Steinhart-Hart curve maps resistance to temperature
    /// one to one over `lo..=hi` °C (K-603): `1/T = a + b L + c L^3`
    /// (L = ln R) must rise with L across the resistances of that range.
    /// A fit with `c < 0` turns over: past its turning point a larger
    /// resistance reads hotter again. Other curves pass (the quadratic is
    /// checked when it is built, the tables and the beta curve are
    /// monotonic).
    pub fn check_monotonic(&self, lo: f64, hi: f64) -> Result<(), String> {
        let &Curve::SteinhartHart { a, b, c } = self else {
            return Ok(());
        };
        let y = |l: f64| a + b * l + c * l * l * l;
        let t_of = |l: f64| 1.0 / y(l) - KELVIN;
        // The interval of L on which y rises: the slope b + 3 c L^2 is
        // positive. `None` is unbounded on that side. With c > 0 and b < 0
        // the slope is positive on two rays; only the right one (R > 1 Ω
        // past the turn) is considered: the left one needs R < 1 Ω.
        let (llo, lhi) = if c == 0.0 && b > 0.0 || c > 0.0 && b > 0.0 {
            (None, None)
        } else if c > 0.0 {
            (Some((-b / (3.0 * c)).sqrt()), None)
        } else if c < 0.0 && b > 0.0 {
            let s = (-b / (3.0 * c)).sqrt();
            (Some(-s), Some(s))
        } else {
            return Err("the curve does not fall with resistance anywhere (b <= 0)".into());
        };
        // Extreme coefficients put the turning point at infinity and y
        // there at NaN, which passed every comparison below: refuse.
        if [llo, lhi].into_iter().flatten().any(|l| !y(l).is_finite()) {
            return Err("the curve's coefficients put its turning point out of range".into());
        }
        // Cold end: y must exceed 1/(lo + K) inside the interval.
        if let Some(l) = lhi
            && y(l) <= 1.0 / (lo + KELVIN)
        {
            return Err(format!(
                "the curve turns over at {:.1} °C ({:.0} Ω): larger resistances read hotter again, so it cannot read down to {lo} °C",
                t_of(l),
                l.exp()
            ));
        }
        // Hot end: y must fall below 1/(hi + K) inside the interval.
        if let Some(l) = llo
            && y(l) >= 1.0 / (hi + KELVIN)
        {
            // y(l) >= 1/(hi + K) > 0: a finite temperature.
            return Err(format!(
                "the curve turns over at {:.1} °C ({:.3} Ω): smaller resistances read colder again, so it cannot read up to {hi} °C",
                t_of(l),
                l.exp()
            ));
        }
        Ok(())
    }

    /// A curve through three (°C, Ω) points: Steinhart-Hart when the
    /// resistance falls with temperature (NTC), the quadratic
    /// [`Curve::Quadratic`] when it rises (RTD-like sensors).
    pub fn from_points(p: [(f64, f64); 3]) -> Result<Curve, String> {
        let mut s = p;
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        if s[0].1 < s[1].1 && s[1].1 < s[2].1 {
            Curve::rising_points_from(p)
        } else if s[0].1 > s[1].1 && s[1].1 > s[2].1 {
            Curve::steinhart_hart_from(p)
        } else {
            Err(MIXED_POINTS.into())
        }
    }

    /// `R = c0 + c1 t + c2 t^2` through three (°C, Ω) points of a sensor
    /// whose resistance rises with temperature; refused unless the curve
    /// rises and stays positive over [`RISING_FIT_RANGE`], so every
    /// resistance maps to one temperature.
    pub fn rising_points_from(p: [(f64, f64); 3]) -> Result<Curve, String> {
        let rows: Vec<[f64; 4]> = p.iter().map(|&(t, r)| [1.0, t, t * t, r]).collect();
        let x = solve3([rows[0], rows[1], rows[2]])
            .ok_or("the three points do not define a curve (repeated temperatures)")?;
        let mut s = p;
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        if !(s[0].1 < s[1].1 && s[1].1 < s[2].1) {
            return Err(MIXED_POINTS.into());
        }
        let c = Curve::Quadratic {
            c0: x[0],
            c1: x[1],
            c2: x[2],
        };
        let (lo, hi) = RISING_FIT_RANGE;
        // The slope c1 + 2 c2 t is linear in t: positive at both ends
        // means positive across the range.
        if !(x[1] + 2.0 * x[2] * lo > 0.0 && x[1] + 2.0 * x[2] * hi > 0.0 && c.resistance(lo) > 0.0)
        {
            return Err(format!(
                "the curve through these points does not rise over {lo}..{hi} °C: check the points (a rising sensor needs resistance growing steadily with temperature)"
            ));
        }
        Ok(c)
    }

    /// Resistance raises with temperature (RTD).
    pub fn rising(&self) -> bool {
        matches!(self, Curve::Platinum { .. } | Curve::Quadratic { .. })
    }

    /// Resistance at `t` °C.
    pub fn resistance(&self, t: f64) -> f64 {
        match self {
            Curve::Beta { r0, t0, beta } => {
                r0 * (beta * (1.0 / (t + KELVIN) - 1.0 / (t0 + KELVIN))).exp()
            }
            Curve::SteinhartHart { a, b, c } => {
                // Solve c x^3 + b x + (a - 1/T) = 0 for x = ln R (one real
                // root for b, c > 0), Newton from the beta-like guess.
                let y = 1.0 / (t + KELVIN);
                let mut x = (y - a) / b;
                for _ in 0..50 {
                    let f = c * x * x * x + b * x + a - y;
                    let d = 3.0 * c * x * x + b;
                    let s = f / d;
                    x -= s;
                    if s.abs() < 1e-14 {
                        break;
                    }
                }
                x.exp()
            }
            Curve::Table(pts) => {
                let i = segment(pts.len(), |k| pts[k].0, t);
                let (t1, r1) = pts[i];
                let (t2, r2) = pts[i + 1];
                let (y1, y2, y) = (1.0 / (t1 + KELVIN), 1.0 / (t2 + KELVIN), 1.0 / (t + KELVIN));
                let f = (y - y1) / (y2 - y1);
                (r1.ln() + f * (r2.ln() - r1.ln())).exp()
            }
            Curve::Platinum { r0 } => {
                let c = if t < 0.0 { CVD_C } else { 0.0 };
                r0 * (1.0 + CVD_A * t + CVD_B * t * t + c * (t - 100.0) * t * t * t)
            }
            Curve::Quadratic { c0, c1, c2 } => c0 + c1 * t + c2 * t * t,
        }
    }

    /// Temperature in °C at resistance `r`.
    pub fn temperature(&self, r: f64) -> f64 {
        let r = r.max(1e-6);
        match self {
            Curve::Beta { r0, t0, beta } => {
                1.0 / (1.0 / (t0 + KELVIN) + (r / r0).ln() / beta) - KELVIN
            }
            Curve::SteinhartHart { a, b, c } => {
                let l = r.ln();
                1.0 / (a + b * l + c * l * l * l) - KELVIN
            }
            Curve::Table(pts) => {
                // ln R falls with temperature.
                let l = r.ln();
                let i = segment(pts.len(), |k| -pts[k].1.ln(), -l);
                let (t1, r1) = pts[i];
                let (t2, r2) = pts[i + 1];
                let f = (l - r1.ln()) / (r2.ln() - r1.ln());
                let y = 1.0 / (t1 + KELVIN) + f * (1.0 / (t2 + KELVIN) - 1.0 / (t1 + KELVIN));
                1.0 / y - KELVIN
            }
            Curve::Platinum { r0 } => {
                // Closed form for T >= 0; Newton below 0 °C.
                let q = r / r0;
                let disc = CVD_A * CVD_A - 4.0 * CVD_B * (1.0 - q);
                let mut t = (-CVD_A + disc.max(0.0).sqrt()) / (2.0 * CVD_B);
                if t < 0.0 {
                    for _ in 0..50 {
                        let f = self.resistance(t) - r;
                        let d = (self.resistance(t + 0.01) - self.resistance(t - 0.01)) / 0.02;
                        let s = f / d;
                        t -= s;
                        if s.abs() < 1e-9 {
                            break;
                        }
                    }
                }
                t
            }
            Curve::Quadratic { c0, c1, c2 } => {
                // The root on the rising branch, in the form that stays
                // exact as c2 goes to 0: t = 2 (r - c0) / (c1 + sqrt(c1^2
                // + 4 c2 (r - c0))). Past the vertex (outside the checked
                // range) the discriminant is clamped.
                let d = r - c0;
                let disc = (c1 * c1 + 4.0 * c2 * d).max(0.0);
                let den = c1 + disc.sqrt();
                if den > 0.0 {
                    2.0 * d / den
                } else {
                    f64::INFINITY
                }
            }
        }
    }
}

/// d(1/T)/d(ln R) of a Steinhart-Hart curve at `l` = ln R: positive where
/// the temperature falls with resistance.
fn sh_slope(b: f64, c: f64, l: f64) -> f64 {
    b + 3.0 * c * l * l
}

/// Index `i` of the segment `[i, i+1]` of an ascending key sequence that
/// holds `x` (end segments extrapolate).
fn segment(n: usize, key: impl Fn(usize) -> f64, x: f64) -> usize {
    let mut i = 0;
    while i + 2 < n && x > key(i + 1) {
        i += 1;
    }
    i
}

/// Solve a 3x3 system given as augmented rows (Gaussian elimination with
/// partial pivoting).
pub(crate) fn solve3(mut m: [[f64; 4]; 3]) -> Option<[f64; 3]> {
    for c in 0..3 {
        let p = (c..3).max_by(|&a, &b| m[a][c].abs().total_cmp(&m[b][c].abs()))?;
        m.swap(c, p);
        let d = m[c][c];
        if d.abs() < 1e-300 {
            return None;
        }
        for r in 0..3 {
            if r != c {
                let f = m[r][c] / d;
                let pivot = m[c];
                for (k, v) in m[r].iter_mut().enumerate().skip(c) {
                    *v -= f * pivot[k];
                }
            }
        }
    }
    let x = [m[0][3] / m[0][0], m[1][3] / m[1][1], m[2][3] / m[2][2]];
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// A sensor in a divider: pull-up `pullup` from the ADC reference to the
/// ADC node, sensor (+ `series` in its leg) from the node to ground. The
/// ADC reference and the pull-up supply are the same rail (ratiometric:
/// the rail voltage cancels). Raw values are sums of `oversample`
/// conversions of a `bits`-bit ADC, as the device reports them.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    /// Sensor curve.
    pub curve: Curve,
    /// Pull-up, Ω.
    pub pullup: f64,
    /// Resistance in series with the sensor, in its leg, Ω.
    pub series: f64,
    /// ADC bits.
    pub bits: u8,
    /// Conversions per raw value.
    pub oversample: u8,
}

impl Divider {
    /// Codes of one conversion (2^bits).
    fn codes(&self) -> f64 {
        f64::from(1u32 << self.bits.min(16))
    }

    /// Largest raw value (all conversions at full scale).
    pub fn raw_full(&self) -> f64 {
        (self.codes() - 1.0) * f64::from(self.oversample)
    }

    /// Raw values grow with temperature.
    pub fn rising(&self) -> bool {
        self.curve.rising()
    }

    /// Expected raw value at `t` °C (not rounded): an ideal ADC's code
    /// `floor(v * 2^bits)` has mean `v * 2^bits - 1/2` across noise.
    pub fn raw(&self, t: f64) -> f64 {
        let rs = self.curve.resistance(t) + self.series;
        let v = rs / (rs + self.pullup);
        ((v * self.codes() - 0.5) * f64::from(self.oversample)).clamp(0.0, self.raw_full())
    }

    /// Sensor resistance (sensor leg minus `series`) for a raw value.
    pub fn resistance(&self, raw: f64) -> f64 {
        let code = raw / f64::from(self.oversample.max(1));
        let v = ((code + 0.5) / self.codes()).clamp(1e-9, 1.0 - 1e-9);
        (self.pullup * v / (1.0 - v) - self.series).max(1e-6)
    }

    /// Temperature °C for a raw value.
    pub fn temperature(&self, raw: f64) -> f64 {
        self.curve.temperature(self.resistance(raw))
    }

    /// Resolution at `t` °C: °C per one ADC code (one LSB of a single
    /// conversion; the oversampled sum resolves finer only with noise).
    pub fn resolution(&self, t: f64) -> f64 {
        let h = 0.5;
        let d = (self.raw(t + h) - self.raw(t - h)) / (2.0 * h);
        let per_code = d.abs() / f64::from(self.oversample.max(1));
        if per_code > 0.0 {
            1.0 / per_code
        } else {
            f64::INFINITY
        }
    }

    /// Smallest |d raw / d T| (raw units per °C) over `[lo, hi]`.
    pub fn min_slope(&self, lo: f64, hi: f64) -> f64 {
        let mut m = f64::INFINITY;
        let n = 64;
        for i in 0..=n {
            let t = lo + (hi - lo) * f64::from(i) / f64::from(n);
            let s = (self.raw(t + 0.5) - self.raw(t - 0.5)).abs();
            m = m.min(s);
        }
        m
    }

    /// Largest |d raw / d T| over `[lo, hi]`.
    pub fn max_slope(&self, lo: f64, hi: f64) -> f64 {
        let mut m: f64 = 0.0;
        let n = 64;
        for i in 0..=n {
            let t = lo + (hi - lo) * f64::from(i) / f64::from(n);
            m = m.max((self.raw(t + 0.5) - self.raw(t - 0.5)).abs());
        }
        m
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "{a} vs {b} (tol {tol})");
    }

    #[test]
    fn tables_hit_their_datasheet_points() {
        let e = Curve::builtin("epcos-b57560g104f").unwrap();
        for &(t, r) in EPCOS_B57560G104F {
            close(e.resistance(t), r, r * 1e-9);
            close(e.temperature(r), t, 1e-9);
        }
        // Between points: 252.5 °C lies between 227.8 and 210.1 Ω.
        let r = e.resistance(252.5);
        assert!(r < 227.8 && r > 210.1);
        let s = Curve::builtin("semitec-104nt-4-r025h43g").unwrap();
        close(s.resistance(25.0), 100_000.0, 1e-6);
        close(s.resistance(300.0), 67.72, 1e-6);
        close(s.temperature(380.4), 200.0, 1e-9);
        // B25/85 of the catalog from its own table: 4390 K (H43G),
        // 4267 K (H42G), within the 2 % tolerance at least.
        for (name, b) in [
            ("semitec-104nt-4-r025h43g", 4390.0),
            ("semitec-104nt-4-r025h42g", 4267.0),
        ] {
            let c = Curve::builtin(name).unwrap();
            let bb = (c.resistance(25.0) / c.resistance(85.0)).ln()
                / (1.0 / (25.0 + KELVIN) - 1.0 / (85.0 + KELVIN));
            close(bb, b, b * 0.005);
        }
        // EPCOS B(0/100) 4036 K from its table.
        let b = (e.resistance(0.0) / e.resistance(100.0)).ln()
            / (1.0 / KELVIN - 1.0 / (100.0 + KELVIN));
        close(b, 4036.0, 4.0);
    }

    #[test]
    fn datasheet_spot_points_re_verified() {
        // Re-read 2026-11-27 from the fetched data sheets (EPCOS G560/100k/+
        // pages 3-5; SEMITEC Cat. No. 129M NT page), three points each.
        let pts: [(&str, [(f64, f64); 3]); 3] = [
            (
                "epcos-b57560g104f",
                [(25.0, 100_000.0), (150.0, 1655.0), (250.0, 227.8)],
            ),
            (
                "semitec-104nt-4-r025h42g",
                [(25.0, 100_000.0), (100.0, 5569.0), (200.0, 445.2)],
            ),
            (
                "semitec-104nt-4-r025h43g",
                [(25.0, 100_000.0), (100.0, 5122.0), (200.0, 380.4)],
            ),
        ];
        for (name, p) in pts {
            let c = Curve::builtin(name).unwrap();
            for (t, r) in p {
                close(c.resistance(t), r, r * 1e-9);
            }
        }
    }

    #[test]
    fn beta_and_steinhart_hart_round_trip() {
        let b = Curve::builtin("ntc-100k-3950").unwrap();
        close(b.resistance(25.0), 100_000.0, 1e-6);
        for t in [0.0, 25.0, 100.0, 200.0, 280.0] {
            close(b.temperature(b.resistance(t)), t, 1e-9);
        }
        // Steinhart-Hart through three EPCOS points matches the table
        // within 0.5 °C over 25..300 °C.
        let sh = Curve::steinhart_hart_from([(25.0, 100_000.0), (150.0, 1655.0), (250.0, 227.8)])
            .unwrap();
        for &(t, r) in EPCOS_B57560G104F.iter().filter(|p| p.0 >= 25.0) {
            close(sh.temperature(r), t, 0.5);
            close(sh.temperature(sh.resistance(t)), t, 1e-6);
        }
        assert!(Curve::steinhart_hart_from([(25.0, 1.0), (25.0, 1.0), (50.0, 2.0)]).is_err());
    }

    #[test]
    fn rising_points_fit_a_quadratic_through_them() {
        // The Sovol Zero's stock hotend sensor (three points, rising).
        let pts = [(25.0, 1268.6), (180.0, 1920.98), (300.0, 2398.52)];
        let q = Curve::from_points(pts).unwrap();
        assert!(matches!(q, Curve::Quadratic { .. }));
        assert!(q.rising());
        for (t, r) in pts {
            close(q.resistance(t), r, 1e-6);
            close(q.temperature(r), t, 1e-6);
        }
        for t in [-100.0, -20.0, 0.0, 120.0, 250.0, 400.0, 500.0] {
            close(q.temperature(q.resistance(t)), t, 1e-6);
        }
        // Monotonic across the range.
        let mut last = 0.0;
        for i in 0..=640 {
            let r = q.resistance(-100.0 + f64::from(i));
            assert!(r > last);
            last = r;
        }
        // The PT1000's own points give back the IEC curve above 0 °C
        // (Callendar-Van Dusen has no cubic term there).
        let p = Curve::builtin("pt1000").unwrap();
        let q = Curve::from_points([0.0, 150.0, 300.0].map(|t| (t, p.resistance(t)))).unwrap();
        for t in [10.0, 100.0, 220.0, 400.0] {
            close(q.temperature(p.resistance(t)), t, 1e-6);
        }
        // Falling points still give Steinhart-Hart.
        let n = Curve::from_points([(25.0, 100_000.0), (150.0, 1655.0), (250.0, 227.8)]).unwrap();
        assert!(matches!(n, Curve::SteinhartHart { .. }) && !n.rising());
        // Not monotonic in the points, or bending over inside the range.
        // Points that do not change in one direction get the message
        // naming both directions, not the NTC-only one.
        for p in [
            [(25.0, 1000.0), (100.0, 1500.0), (200.0, 1200.0)],
            [(25.0, 100_000.0), (150.0, 1655.0), (250.0, 2000.0)],
        ] {
            let e = Curve::from_points(p).unwrap_err();
            assert_eq!(e, MIXED_POINTS);
        }
        let e = Curve::from_points([(25.0, 1000.0), (100.0, 1500.0), (200.0, 1550.0)]).unwrap_err();
        assert!(e.contains("does not rise"), "{e}");
        assert!(Curve::rising_points_from([(25.0, 1.0), (25.0, 1.0), (50.0, 2.0)]).is_err());
        // The fit must rise up to max-temp 500 + the device's 40 °C margin:
        // this one turns over at 510 °C and is refused.
        let p = [(0.0, 1500.0), (200.0, 3140.0), (400.0, 3980.0)];
        let e = Curve::from_points(p).unwrap_err();
        assert!(e.contains("does not rise over -100..540"), "{e}");
    }

    /// Extreme coefficients: the turning point overflows to infinity and
    /// y there is NaN, which passed every comparison (K-402 review,
    /// finding 7). A tiny negative c alone keeps the turn far out but
    /// finite, and the curve is monotonic over the range: accepted.
    #[test]
    fn steinhart_hart_extreme_coefficients_are_refused() {
        let cv = Curve::SteinhartHart {
            a: 1e-3,
            b: 1e300,
            c: -1e-300,
        };
        assert!(cv.check_monotonic(0.0, 340.0).is_err());
        for c in [-1e-310, -f64::MIN_POSITIVE] {
            let cv = Curve::SteinhartHart {
                a: 1e-3,
                b: 2e-4,
                c,
            };
            assert_eq!(cv.check_monotonic(0.0, 340.0), Ok(()), "{c}");
        }
        // A sound curve still passes.
        let cv = Curve::SteinhartHart {
            a: 7e-4,
            b: 2.2e-4,
            c: 7e-8,
        };
        assert_eq!(cv.check_monotonic(0.0, 340.0), Ok(()));
    }

    /// K-603: a Steinhart-Hart fit with c < 0 turns over. The Sovol Zero's
    /// stock bed points give a curve with its coldest reading near 25 °C.
    #[test]
    fn steinhart_hart_turning_over_is_refused_over_the_range() {
        let pts = [(25.0, 100_000.0), (50.0, 18_085.4), (100.0, 5_762.6)];
        let c = Curve::from_points(pts).unwrap();
        let Curve::SteinhartHart { c: c3, .. } = c else {
            panic!("{c:?}")
        };
        assert!(c3 < 0.0);
        // Exact through its points.
        for (t, r) in pts {
            close(c.temperature(r), t, 1e-6);
        }
        // An open-ish sensor reads warm: the issue's numbers.
        assert!((c.temperature(300_000.0) - 33.0).abs() < 1.0);
        assert!((c.temperature(1_000_000.0) - 71.0).abs() < 1.0);
        let e = c.check_monotonic(0.0, 155.0).unwrap_err();
        assert!(
            e.contains("turns over at") && e.contains("down to 0 °C"),
            "{e}"
        );
        // Above the turning point the fit is one to one.
        let turn: f64 = e["the curve turns over at ".len()..]
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!((20.0..=25.0).contains(&turn), "{turn}");
        c.check_monotonic(turn + 0.1, 155.0).unwrap();
        // Falling points of which one lies past the turning point: the
        // same curve, refused when it is built.
        let past = (c.temperature(300_000.0), 300_000.0);
        let e = Curve::from_points([past, pts[1], pts[2]]).unwrap_err();
        assert!(e.contains("turns over between them"), "{e}");
        // A sound NTC fit and the other curves pass over the widest range.
        let n = Curve::from_points([(25.0, 100_000.0), (150.0, 1655.0), (250.0, 227.8)]).unwrap();
        n.check_monotonic(-100.0, 540.0).unwrap();
        for name in Curve::BUILTIN {
            Curve::builtin(name)
                .unwrap()
                .check_monotonic(-100.0, 540.0)
                .unwrap();
        }
        // Hot end: c > 0 with b < 0 is monotonic only above sqrt(-b / 3c).
        let h = Curve::SteinhartHart {
            a: 2.0e-3,
            b: -1.0e-5,
            c: 1.0e-6,
        };
        let e = h.check_monotonic(0.0, 300.0).unwrap_err();
        assert!(e.contains("up to 300 °C"), "{e}");
        // b <= 0 and c <= 0: never falls.
        let e = Curve::SteinhartHart {
            a: 1.0e-3,
            b: -1.0e-4,
            c: -1.0e-7,
        }
        .check_monotonic(0.0, 300.0)
        .unwrap_err();
        assert!(e.contains("b <= 0"), "{e}");
    }

    #[test]
    fn pt1000_matches_iec_60751() {
        let p = Curve::builtin("pt1000").unwrap();
        close(p.resistance(0.0), 1000.0, 1e-9);
        // IEC 60751 reference values: 100 °C 1385.055 Ω, 200 °C 1758.56 Ω,
        // -50 °C 803.063 Ω (from the defining equation).
        close(p.resistance(100.0), 1385.055, 0.001);
        close(p.resistance(200.0), 1758.56, 0.01);
        close(p.resistance(-50.0), 803.063, 0.001);
        for t in [-60.0, -10.0, 0.0, 50.0, 250.0, 400.0] {
            close(p.temperature(p.resistance(t)), t, 1e-6);
        }
        assert!(p.rising());
    }

    #[test]
    fn divider_round_trip_and_resolution() {
        // SKR Mini E3: 4.7 k pull-up, 12-bit, 16 conversions per report.
        let d = Divider {
            curve: Curve::builtin("epcos-b57560g104f").unwrap(),
            pullup: 4700.0,
            series: 0.0,
            bits: 12,
            oversample: 16,
        };
        for t in [20.0, 60.0, 110.0, 200.0, 250.0, 290.0] {
            close(d.temperature(d.raw(t)), t, 1e-6);
        }
        // Spot value: 25 °C, 100 k over 4.7 k: v = 0.95511, code 3911.6.
        close(d.raw(25.0) / 16.0, 0.955_109 * 4096.0 - 0.5, 0.01);
        // Resolution: fine around 200 °C, poor at 290 °C.
        let r200 = d.resolution(200.0);
        let r290 = d.resolution(290.0);
        assert!(r200 < 0.5 && r200 > 0.05, "{r200}");
        std::println!("EPCOS 100k on 4.7k: {r200:.3} °C/code at 200 °C, {r290:.3} at 290 °C");
        assert!(r290 > r200, "{r290}");
        // Open sensor reads near full scale, short near 0.
        assert!(d.raw(-55.0) > 0.99 * d.raw_full());
        // PT1000 on the EBB36's 2188 Ω pull-up rises with temperature.
        let p = Divider {
            curve: Curve::builtin("pt1000").unwrap(),
            pullup: 2188.0,
            series: 0.0,
            bits: 12,
            oversample: 16,
        };
        assert!(p.raw(300.0) > p.raw(20.0));
        close(p.temperature(p.raw(240.0)), 240.0, 1e-6);
        // A series resistance in the sensor leg shifts the reading.
        let s = Divider {
            series: 100.0,
            ..d.clone()
        };
        close(s.temperature(s.raw(250.0)), 250.0, 1e-6);
        assert!(s.raw(250.0) > d.raw(250.0));
    }
}
