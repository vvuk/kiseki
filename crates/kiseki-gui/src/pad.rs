// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The number pad's entry, pure: digits typed one at a time (whole
//! numbers only: no point and no sign, proposal U3), and the check of a
//! value against the limits the daemon serves. A value out of range is
//! refused here, with the limit in the words shown; nothing is sent.
#![forbid(unsafe_code)]

/// At most this many digits are taken (a further key does nothing).
pub const MAX_DIGITS: usize = 4;

/// What a value is checked against.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    /// The lowest value.
    pub min: f64,
    /// The highest value, when the daemon serves one (`None`: not
    /// checked here; the daemon checks it).
    pub max: Option<f64>,
    /// The unit as shown after a number ("°", "%").
    pub unit: &'static str,
}

impl Limit {
    /// The limit as shown next to the entry ("max 260°", "1 to 1000%";
    /// "max 259.6°" for a limit that is not whole, never rounded up).
    pub fn text(&self) -> String {
        match self.max {
            Some(m) if self.min > 0.0 => format!("{} to {}{}", num(self.min), num(m), self.unit),
            Some(m) => format!("max {}{}", num(m), self.unit),
            None => "no limit served".into(),
        }
    }
}

/// A limit as shown: whole, or with its first decimal (cut, not
/// rounded: a limit is never shown above what it is).
fn num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{:.1}", (v * 10.0).floor() / 10.0)
    }
}

/// The digits typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry(String);

impl Entry {
    /// Nothing typed.
    pub fn new() -> Entry {
        Entry::default()
    }

    /// Type digit `d` (0..=9; anything else does nothing). A leading
    /// zero is replaced by the next digit.
    pub fn key(&mut self, d: i32) {
        let Some(c) = u32::try_from(d).ok().and_then(|d| char::from_digit(d, 10)) else {
            return;
        };
        if self.0 == "0" {
            self.0.clear();
        }
        if self.0.len() < MAX_DIGITS {
            self.0.push(c);
        }
    }

    /// Take back the last digit.
    pub fn back(&mut self) {
        self.0.pop();
    }

    /// Forget every digit.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Put `v` as the entry (a preset); `false`, and the entry as it
    /// was, when `v` has more than [`MAX_DIGITS`] digits (never cut to
    /// another value).
    pub fn set(&mut self, v: u32) -> bool {
        let t = v.to_string();
        if t.len() > MAX_DIGITS {
            return false;
        }
        self.0 = t;
        true
    }

    /// The digits as shown.
    pub fn text(&self) -> &str {
        &self.0
    }

    /// Nothing typed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value typed, checked against `limit`: the value, or why it
    /// is refused.
    pub fn value(&self, limit: &Limit) -> Result<f64, String> {
        let v: f64 = self
            .0
            .parse::<u32>()
            .map_err(|_| "Type a value".to_string())?
            .into();
        check(v, limit)
    }
}

/// `v` checked against `limit`.
pub fn check(v: f64, limit: &Limit) -> Result<f64, String> {
    if v < limit.min {
        return Err(format!(
            "{v:.0}{}: below min {}{}",
            limit.unit,
            num(limit.min),
            limit.unit
        ));
    }
    if let Some(m) = limit.max
        && v > m
    {
        return Err(format!(
            "{v:.0}{}: above max {}{}",
            limit.unit,
            num(m),
            limit.unit
        ));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAT: Limit = Limit {
        min: 0.0,
        max: Some(260.0),
        unit: "°",
    };

    fn typed(keys: &[i32]) -> Entry {
        let mut e = Entry::new();
        for k in keys {
            e.key(*k);
        }
        e
    }

    #[test]
    fn digits_are_typed_and_taken_back() {
        let mut e = typed(&[2, 1, 5]);
        assert_eq!(e.text(), "215");
        assert_eq!(e.value(&HEAT), Ok(215.0));
        e.back();
        assert_eq!(e.text(), "21");
        e.back();
        e.back();
        e.back();
        assert!(e.is_empty());
        assert!(e.value(&HEAT).is_err());
    }

    #[test]
    fn only_digits_and_at_most_four() {
        let e = typed(&[1, 2, 3, 4, 5, -1, 10, 99]);
        assert_eq!(e.text(), "1234");
        let e = typed(&[0, 0, 7]);
        assert_eq!(e.text(), "7", "a leading zero is replaced");
        assert_eq!(typed(&[0]).value(&HEAT), Ok(0.0), "0 is off");
    }

    #[test]
    fn out_of_range_is_refused_with_the_limit() {
        assert_eq!(
            typed(&[3, 0, 0]).value(&HEAT),
            Err("300°: above max 260°".into())
        );
        assert_eq!(typed(&[2, 6, 0]).value(&HEAT), Ok(260.0));
        let f = Limit {
            min: 1.0,
            max: Some(1000.0),
            unit: "%",
        };
        assert_eq!(typed(&[0]).value(&f), Err("0%: below min 1%".into()));
        assert_eq!(f.text(), "1 to 1000%");
        assert_eq!(HEAT.text(), "max 260°");
        let none = Limit {
            min: 0.0,
            max: None,
            unit: "°",
        };
        assert_eq!(typed(&[9, 9, 9, 9]).value(&none), Ok(9999.0));
        assert_eq!(none.text(), "no limit served");
    }

    #[test]
    fn a_preset_is_put_as_the_entry() {
        let mut e = typed(&[1]);
        assert!(e.set(245));
        assert_eq!(e.text(), "245");
        // Five digits: refused, never cut to "1234".
        assert!(!e.set(12_345));
        assert_eq!(e.text(), "245");
        e.clear();
        assert!(e.is_empty());
    }

    #[test]
    fn a_limit_that_is_not_whole_is_never_shown_rounded_up() {
        let l = Limit {
            min: 0.0,
            max: Some(259.6),
            unit: "°",
        };
        assert_eq!(l.text(), "max 259.6°");
        assert_eq!(
            typed(&[2, 6, 0]).value(&l),
            Err("260°: above max 259.6°".into())
        );
        assert_eq!(typed(&[2, 5, 9]).value(&l), Ok(259.0));
        let l = Limit {
            min: 0.0,
            max: Some(259.96),
            unit: "°",
        };
        assert_eq!(l.text(), "max 259.9°");
    }
}
