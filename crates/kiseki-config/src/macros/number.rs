// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The number type of the expression language: an exact decimal (user
//! decision 2026-12-03: exact comparison keeps the language simple and
//! unsurprising), and how numbers are read from and written into G-code
//! text. The representation lives here alone.
//!
//! [`Num`] is a decimal floating-point number: a 96-bit integer mantissa
//! and a decimal scale of 0 to 28 (`rust_decimal`), so about 28
//! significant digits, magnitudes up to about 7.9e28.
//!
//! - Literals and parameters are held exactly (`0.2` is two tenths).
//! - `+`, `-`, `*` of exact values are exact; a result that needs more
//!   digits than the type holds is a run-time error, never a silent
//!   rounding or wrap.
//! - `/`, `%`, `sqrt` and `pi` round to the type's precision (28
//!   significant digits at most, fewer for large magnitudes: 28 decimals
//!   below 1). Their results are marked inexact, and so is anything
//!   computed from them: `+ - *` on an inexact value round to the
//!   precision instead of failing (`pi * d * d` works; it was never
//!   exact). A result out of range is always an error. Comparison looks
//!   at the value only.
//! - A value read from the machine (an f64: positions, temperatures)
//!   becomes the shortest decimal that round-trips to that f64 (`0.1`
//!   stays `0.1`).
//! - Written into a G-code line, a number is its exact decimal text,
//!   trailing zeros trimmed, never an exponent (at most 28 decimals); the
//!   G-code parser then reads it as an f64 (about 16 significant digits),
//!   far below any machine's resolution.

use rust_decimal::{Decimal, MathematicalOps, RoundingStrategy};
use std::cmp::Ordering;

/// A decimal number: its value and whether it is exact (not the result
/// of a rounding operation).
#[derive(Clone, Copy, Debug, Default)]
pub struct Num(Decimal, Inexact);

/// Set when a value came from a rounding operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Inexact(bool);

impl PartialEq for Num {
    fn eq(&self, o: &Num) -> bool {
        self.0 == o.0
    }
}
impl Eq for Num {}
impl PartialOrd for Num {
    fn partial_cmp(&self, o: &Num) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Num {
    fn cmp(&self, o: &Num) -> Ordering {
        self.0.cmp(&o.0)
    }
}

const EXACT: Inexact = Inexact(false);
const ROUNDED: Inexact = Inexact(true);

fn num(d: Decimal) -> Num {
    Num(d, EXACT)
}
fn rounded(d: Decimal) -> Num {
    Num(d, ROUNDED)
}

const EXHAUSTED: &str = "the result needs more than the 28 significant digits a number holds";

impl Num {
    /// Zero.
    pub const ZERO: Num = Num(Decimal::ZERO, EXACT);
    /// `pi` to 28 digits.
    pub const PI: Num = Num(Decimal::PI, ROUNDED);

    /// A whole number.
    pub fn int(i: i64) -> Num {
        num(Decimal::from(i))
    }

    /// Plain decimal text (`12`, `-0.5`, `.25`, `+3`): no exponent, no
    /// `inf`/`nan`; held exactly (`None`: not such text, or more digits
    /// than the type holds).
    pub fn parse(s: &str) -> Option<Num> {
        let body = s.strip_prefix(['-', '+']).unwrap_or(s);
        let ok = !body.is_empty()
            && body.chars().all(|c| c.is_ascii_digit() || c == '.')
            && body.chars().filter(|c| *c == '.').count() <= 1
            && body.chars().any(|c| c.is_ascii_digit());
        if !ok {
            return None;
        }
        let t = s.strip_prefix('+').unwrap_or(s);
        let t = if let Some(r) = t.strip_prefix("-.") {
            format!("-0.{r}")
        } else if let Some(r) = t.strip_prefix('.') {
            format!("0.{r}")
        } else {
            t.to_string()
        };
        Decimal::from_str_exact(&t).ok().map(num)
    }

    /// An f64 from the machine: the shortest decimal that round-trips to
    /// it. Errors: not finite, or out of the type's range.
    pub fn from_f64(x: f64) -> Result<Num, String> {
        if !x.is_finite() {
            return Err(format!("{x} is not a finite number"));
        }
        // Rust's `Display` for f64 is the shortest round-trip text, never
        // an exponent.
        let t = format!("{x}");
        Decimal::from_str_exact(&t)
            .map(num)
            .or_else(|_| {
                // More decimals than the type holds (a tiny value): round.
                t.parse::<Decimal>().map(rounded)
            })
            .map_err(|_| format!("{x} is out of the range of a number"))
    }

    /// As an f64 (nearest).
    pub fn to_f64(self) -> f64 {
        use rust_decimal::prelude::ToPrimitive;
        self.0.to_f64().unwrap_or(f64::NAN)
    }

    /// Exact text: trailing zeros trimmed, no exponent, `0` for zero.
    pub fn text(self) -> String {
        let n = self.0.normalize();
        if n.is_zero() {
            "0".into()
        } else {
            n.to_string()
        }
    }

    /// As it is written into a G-code line or an `ECHO`: an exact value in
    /// full ([`Num::text`]); a rounded one with at most 17 significant
    /// digits (enough for an f64 to read back the same value it reads
    /// from the full text, to within its last bit; a value with 17 digits
    /// or fewer is written unchanged).
    pub fn line_text(self) -> String {
        if !self.1.0 {
            return self.text();
        }
        let r = self.0.round_sf(17).unwrap_or(self.0).normalize();
        if r.is_zero() {
            "0".into()
        } else {
            r.to_string()
        }
    }

    /// Whether the value came from a rounding operation.
    pub fn is_rounded(self) -> bool {
        self.1.0
    }

    fn inexact(self, o: Num) -> bool {
        self.1.0 || o.1.0
    }

    /// `self + o`: exact for exact values.
    pub fn checked_add(self, o: Num) -> Result<Num, String> {
        let (a, b) = (self.0.normalize(), o.0.normalize());
        let s = a.scale().max(b.scale());
        let r = (|| {
            let ma = scale_up(a.mantissa(), s - a.scale())?;
            let mb = scale_up(b.mantissa(), s - b.scale())?;
            exact(ma.checked_add(mb).ok_or(EXHAUSTED)?, s)
        })();
        match r {
            Ok(n) => Ok(Num(n.0, Inexact(self.inexact(o)))),
            Err(_) if self.inexact(o) => a
                .checked_add(b)
                .map(rounded)
                .ok_or_else(|| "the sum is out of the range of a number".into()),
            Err(e) => Err(e),
        }
    }

    /// `self - o`, exact.
    pub fn checked_sub(self, o: Num) -> Result<Num, String> {
        self.checked_add(o.negate())
    }

    /// `self * o`: exact for exact values.
    pub fn checked_mul(self, o: Num) -> Result<Num, String> {
        let (a, b) = (self.0.normalize(), o.0.normalize());
        let r = a
            .mantissa()
            .checked_mul(b.mantissa())
            .ok_or_else(|| EXHAUSTED.to_string())
            .and_then(|m| exact(m, a.scale() + b.scale()));
        match r {
            Ok(n) => Ok(Num(n.0, Inexact(self.inexact(o)))),
            Err(_) if self.inexact(o) => a
                .checked_mul(b)
                .map(rounded)
                .ok_or_else(|| "the product is out of the range of a number".into()),
            Err(e) => Err(e),
        }
    }

    /// `self / o`, rounded to the type's precision; exact when both are
    /// exact and the true quotient fits the type exactly (decided with
    /// integer arithmetic, never by a rounded round trip).
    pub fn checked_div(self, o: Num) -> Result<Num, String> {
        if o.0.is_zero() {
            return Err("division by zero".into());
        }
        if !self.inexact(o)
            && let Some(q) = exact_quotient(self.0, o.0)
        {
            return Ok(q);
        }
        self.0
            .checked_div(o.0)
            .map(rounded)
            .ok_or_else(|| "the quotient is out of the range of a number".into())
    }

    /// `self % o` (sign of `self`); exact when both are exact and
    /// `self - r` is a whole multiple of `o` (checked exactly).
    pub fn checked_rem(self, o: Num) -> Result<Num, String> {
        if o.0.is_zero() {
            return Err("division by zero".into());
        }
        let r = self
            .0
            .checked_rem(o.0)
            .ok_or_else(|| "the remainder is out of the range of a number".to_string())?;
        let whole = !self.inexact(o)
            && num(self.0)
                .checked_sub(num(r))
                .ok()
                .and_then(|d| exact_quotient(d.0, o.0))
                .is_some_and(|q| q.0.fract().is_zero());
        Ok(if whole { num(r) } else { rounded(r) })
    }

    /// `-self`.
    pub fn negate(self) -> Num {
        Num(-self.0, self.1)
    }

    /// `|self|`.
    pub fn abs(self) -> Num {
        Num(self.0.abs(), self.1)
    }

    /// Largest whole number not above.
    pub fn floor(self) -> Num {
        Num(self.0.floor(), self.1)
    }

    /// Smallest whole number not below.
    pub fn ceil(self) -> Num {
        Num(self.0.ceil(), self.1)
    }

    /// Rounded to `digits` decimals, halves away from zero.
    pub fn round(self, digits: u32) -> Num {
        // Rounding on purpose gives the value the user asked for.
        num(self
            .0
            .round_dp_with_strategy(digits, RoundingStrategy::MidpointAwayFromZero))
    }

    /// Square root, rounded to the type's precision.
    pub fn sqrt(self) -> Result<Num, String> {
        if self.0.is_sign_negative() && !self.0.is_zero() {
            return Err(format!("sqrt of a negative number ({})", self.text()));
        }
        self.0
            .sqrt()
            .map(|r| {
                // Exact when the root's square is the operand, computed
                // on the integer mantissas: a normalized mantissa has no
                // trailing zero, so neither has its square.
                let (rn, sn) = (r.normalize(), self.0.normalize());
                let square = rn.mantissa().checked_mul(rn.mantissa());
                if !self.1.0 && square == Some(sn.mantissa()) && 2 * rn.scale() == sn.scale() {
                    num(r)
                } else {
                    rounded(r)
                }
            })
            .ok_or_else(|| format!("sqrt({}) cannot be computed", self.text()))
    }

    /// A whole number in `0..=max`, if it is one.
    pub fn as_index(self, max: u32) -> Option<u32> {
        use rust_decimal::prelude::ToPrimitive;
        (self.0.fract().is_zero())
            .then(|| self.0.to_u32())
            .flatten()
            .filter(|d| *d <= max)
    }

    /// Ordering (total).
    pub fn compare(self, o: Num) -> Ordering {
        self.0.cmp(&o.0)
    }
}

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

/// `a / b` exactly, when the quotient is a finite decimal that fits the
/// type; `None` otherwise. With `a = ma 10^-sa`, `b = mb 10^-sb` and
/// `n/d = ma/mb` in lowest terms, the quotient is finite exactly when
/// `d = 2^i 5^j`; then it is `n c 10^(sb - sa - k)` with `k = max(i, j)`
/// and `c = 10^k / d`. `n c` has no trailing zero (`n` shares no factor 2
/// or 5 with `d`), so an `n c` past i128 needs far more digits than the
/// type holds.
fn exact_quotient(a: Decimal, b: Decimal) -> Option<Num> {
    let (a, b) = (a.normalize(), b.normalize());
    let (ma, mb) = (a.mantissa(), b.mantissa());
    if mb == 0 {
        return None;
    }
    if ma == 0 {
        return Some(Num::ZERO);
    }
    let g = gcd(ma.unsigned_abs(), mb.unsigned_abs());
    let mut n = ma / g as i128;
    let mut d = mb / g as i128;
    if d < 0 {
        n = -n;
        d = -d;
    }
    let (mut i, mut j) = (0u32, 0u32);
    while d % 2 == 0 {
        d /= 2;
        i += 1;
    }
    while d % 5 == 0 {
        d /= 5;
        j += 1;
    }
    if d != 1 {
        return None;
    }
    let k = i.max(j);
    let c = 2i128
        .checked_pow(k - i)?
        .checked_mul(5i128.checked_pow(k - j)?)?;
    let m = n.checked_mul(c)?;
    // The value is m * 10^(sb - sa - k).
    let e = i64::from(b.scale()) - i64::from(a.scale()) - i64::from(k);
    if e >= 0 {
        let m = scale_up(m, u32::try_from(e).ok()?).ok()?;
        exact(m, 0).ok()
    } else {
        exact(m, u32::try_from(-e).ok()?).ok()
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn scale_up(m: i128, by: u32) -> Result<i128, String> {
    10i128
        .checked_pow(by)
        .and_then(|p| m.checked_mul(p))
        .ok_or_else(|| EXHAUSTED.to_string())
}

/// `m * 10^-scale` as a number when it fits exactly.
fn exact(mut m: i128, mut scale: u32) -> Result<Num, String> {
    while scale > 0 && m % 10 == 0 && m != 0 {
        m /= 10;
        scale -= 1;
    }
    if m == 0 {
        return Ok(Num::ZERO);
    }
    Decimal::try_from_i128_with_scale(m, scale)
        .map(num)
        .map_err(|_| {
            // Fractional digits that do not fit: precision; a whole
            // number that does not fit: range.
            if scale > 0 {
                EXHAUSTED.to_string()
            } else {
                "the result is out of the range of a number (about 7.9e28)".to_string()
            }
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn n(s: &str) -> Num {
        Num::parse(s).unwrap()
    }

    #[test]
    fn exact_arithmetic() {
        assert_eq!(n("0.1").checked_add(n("0.2")).unwrap(), n("0.3"));
        assert_eq!(n("0.1").checked_add(n("0.2")).unwrap().text(), "0.3");
        assert_eq!(n("1.10").checked_mul(n("3")).unwrap().text(), "3.3");
        assert_eq!(n("-0.5").checked_sub(n("0.25")).unwrap().text(), "-0.75");
        assert_eq!(
            n("123456789012345678.5")
                .checked_mul(n("2"))
                .unwrap()
                .text(),
            "246913578024691357"
        );
        // Small times small stays exact.
        assert_eq!(
            n("0.000001").checked_mul(n("0.000001")).unwrap().text(),
            "0.000000000001"
        );
        // 0.2 added 200 times is exactly 40.
        let mut x = Num::ZERO;
        for _ in 0..200 {
            x = x.checked_add(n("0.2")).unwrap();
        }
        assert_eq!(x, n("40"));
        assert_eq!(x.text(), "40");
    }

    #[test]
    fn exhaustion_and_range_are_errors() {
        // 1e28 + 1e-10 needs 39 digits.
        let big = n("10000000000000000000000000000");
        assert!(
            big.checked_add(n("0.0000000001"))
                .unwrap_err()
                .contains("significant digits")
        );
        assert!(big.checked_mul(n("100")).is_err());
        assert!(
            n("0.000000000000001")
                .checked_mul(n("0.000000000000001"))
                .unwrap_err()
                .contains("significant")
        );
        assert_eq!(
            n("1").checked_div(Num::ZERO).unwrap_err(),
            "division by zero"
        );
        assert_eq!(
            n("1").checked_rem(Num::ZERO).unwrap_err(),
            "division by zero"
        );
        assert!(n("-4").sqrt().unwrap_err().contains("negative"));
        // A rounded value (pi, a quotient) may round again: never exact.
        let area = Num::PI
            .checked_mul(n("1.75"))
            .unwrap()
            .checked_mul(n("1.75"))
            .unwrap();
        assert_eq!(area.round(6).text(), "9.621128");
        let third = n("1").checked_div(n("3")).unwrap();
        assert!(third.checked_mul(n("3")).is_ok());
        // An exact quotient stays exact.
        assert!(
            big.checked_div(n("4"))
                .unwrap()
                .checked_add(n("0.0000000001"))
                .is_err()
        );
    }

    #[test]
    fn rounded_operations() {
        assert_eq!(
            n("1").checked_div(n("3")).unwrap().text(),
            "0.3333333333333333333333333333"
        );
        assert_eq!(
            n("2").sqrt().unwrap().text(),
            "1.4142135623730950488016887242"
        );
        assert_eq!(n("16").sqrt().unwrap().text(), "4");
        assert_eq!(Num::PI.text(), "3.1415926535897932384626433833");
        assert_eq!(n("2.5").round(0).text(), "3");
        assert_eq!(n("-2.5").round(0).text(), "-3");
        assert_eq!(n("0.12345").round(3).text(), "0.123");
        assert_eq!(n("7").checked_rem(n("3")).unwrap().text(), "1");
    }

    #[test]
    fn exactness_is_decided_exactly() {
        // sqrt(2) squared rounds back to 2 in 28 digits, yet it is not
        // exact: later arithmetic rounds instead of failing.
        let r2 = n("2").sqrt().unwrap();
        assert!(r2.is_rounded());
        assert!(r2.checked_mul(n("3.7")).is_ok());
        let two = r2.checked_mul(r2).unwrap();
        assert!(two.is_rounded());
        assert!(n("3").sqrt().unwrap().is_rounded());
        assert!(!n("16").sqrt().unwrap().is_rounded());
        assert!(!n("0.0625").sqrt().unwrap().is_rounded());
        assert!(!n("1.44").sqrt().unwrap().is_rounded());
        // A rounded quotient whose product with the divisor rounds back
        // to the dividend is still rounded.
        let mut back = 0;
        for b in 3..200 {
            let b = Num::int(b);
            let q = n("2").checked_div(b).unwrap();
            if q.0.checked_mul(b.0) == Some(n("2").0) && q.0 * b.0 == n("2").0 {
                back += 1;
                if exact_quotient(n("2").0, b.0).is_none() {
                    assert!(q.is_rounded(), "2/{b}");
                    assert!(q.checked_mul(n("3.7")).is_ok());
                }
            }
        }
        assert!(back > 10, "{back}");
        let q = n("1").checked_div(n("7")).unwrap();
        assert!(q.is_rounded());
        // Exact quotients.
        for (a, b, t) in [
            ("1", "8", "0.125"),
            ("-3", "0.4", "-7.5"),
            ("10", "0.001", "10000"),
            ("0.6", "3", "0.2"),
            ("1", "1024", "0.0009765625"),
            ("7", "-7", "-1"),
            ("0", "3", "0"),
        ] {
            let q = n(a).checked_div(n(b)).unwrap();
            assert!(!q.is_rounded(), "{a}/{b}");
            assert_eq!(q.text(), t, "{a}/{b}");
        }
        // A finite quotient with more digits than the type holds rounds.
        let tiny = n("1").checked_div(n("1237940039285380274899124224")); // 2^90
        assert!(tiny.unwrap().is_rounded());
        let q = n("1")
            .checked_div(n("0.0000000000000000000000000004"))
            .unwrap();
        assert!(!q.is_rounded());
        // Remainders of exact values are exact.
        for (a, b, t) in [
            ("7", "3", "1"),
            ("-7", "3", "-1"),
            ("5.5", "2", "1.5"),
            ("1", "0.3", "0.1"),
        ] {
            let r = n(a).checked_rem(n(b)).unwrap();
            assert!(!r.is_rounded(), "{a}%{b}");
            assert_eq!(r.text(), t, "{a}%{b}");
        }
        assert!(Num::PI.checked_rem(n("1")).unwrap().is_rounded());
    }

    #[test]
    fn line_text_caps_rounded_values_at_17_digits() {
        let third = n("1").checked_div(n("3")).unwrap();
        assert_eq!(third.line_text(), "0.33333333333333333");
        assert_eq!(third.text(), "0.3333333333333333333333333333");
        let x = n("110").checked_add(third).unwrap();
        assert_eq!(x.line_text(), "110.33333333333333");
        assert_eq!(Num::PI.line_text(), "3.1415926535897932");
        // Exact values in full, whatever their length.
        let e = n("0.123456789012345678901");
        assert_eq!(e.line_text(), "0.123456789012345678901");
        // A rounded value with 17 digits or fewer is unchanged.
        let r = Num::PI.checked_mul(Num::ZERO).unwrap();
        assert_eq!(r.line_text(), "0");
        let q = n("1").checked_div(n("3")).unwrap().round(4);
        assert_eq!(q.line_text(), "0.3333");
        // The f64 the machine gets is the nearest to the full value.
        for v in [third, x, Num::PI, n("2").sqrt().unwrap()] {
            let full: f64 = v.text().parse().unwrap();
            let short: f64 = v.line_text().parse().unwrap();
            assert!(
                (full - short).abs() <= full.abs() * 2.0 * f64::EPSILON,
                "{v}"
            );
        }
    }

    #[test]
    fn text_in_and_out() {
        for (s, t) in [
            ("40", "40"),
            ("0.0425", "0.0425"),
            ("-1.50", "-1.5"),
            ("-0", "0"),
            (".25", "0.25"),
            ("+3", "3"),
            ("-.5", "-0.5"),
        ] {
            assert_eq!(n(s).text(), t, "{s}");
        }
        for bad in ["", "-", ".", "1e3", "inf", "nan", "1.2.3", "0x10", "1 2"] {
            assert!(Num::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(Num::from_f64(0.1).unwrap().text(), "0.1");
        assert_eq!(
            Num::from_f64(0.1 + 0.2).unwrap().text(),
            "0.30000000000000004"
        );
        assert_eq!(Num::from_f64(1e20).unwrap().text(), "100000000000000000000");
        assert_eq!(Num::from_f64(-0.0).unwrap().text(), "0");
        assert!(Num::from_f64(f64::NAN).is_err());
        assert!(Num::from_f64(1e30).is_err());
        assert_eq!(n("0.0425").to_f64(), 0.0425);
    }
}
