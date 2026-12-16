// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one parser of every number field (a port of the web page's
//! `web/src/lib/control/numbers.ts`, same rules, same messages, same
//! caps). Plain decimal only: an optional `-` where a sign means
//! something, digits, at most one `.` (`5`, `0.5`, `.5`, `5.`). No `+`,
//! no hex, no exponent, no `inf`, no trailing letters, no thousands
//! separator; a decimal comma is refused with a message saying to use a
//! point. Each field has its range; a value outside it is refused with the
//! range in the message. Nothing is ever replaced by a default.

/// What an empty field means.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Empty {
    /// Left out (an optional field): `Ok(None)`.
    Absent,
    /// That value (a heater target: 0, off).
    Value(f64),
    /// Refused: a number must be typed.
    Required,
}

/// One field: its name in messages, unit, range and what empty means.
#[derive(Debug, Clone, PartialEq)]
pub struct NumSpec {
    /// In messages: "<label>: ...".
    pub label: String,
    /// After the numbers in messages (`mm`, `°C`, `%`).
    pub unit: &'static str,
    /// Lowest (`-inf`: none).
    pub min: f64,
    /// Highest (`inf`: none).
    pub max: f64,
    /// The minimum itself is not allowed (a length above 0).
    pub min_exclusive: bool,
    /// A leading `-` is allowed.
    pub signed: bool,
    /// What empty text means.
    pub empty: Empty,
}

/// A number as the messages write it: whole numbers bare, others to six
/// significant digits without trailing zeros (as `numbers.ts` `show`).
pub fn show(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{v:.0}");
    }
    let mag = if v == 0.0 {
        0
    } else {
        v.abs().log10().floor() as i32
    };
    let decimals = (5 - mag).clamp(0, 15) as usize;
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    };
    if s == "-0" { "0".into() } else { s }
}

/// The range of `s` in words (`above 0 up to 100 mm`).
pub fn range_text(s: &NumSpec) -> String {
    let unit = if s.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", s.unit)
    };
    match (s.min.is_finite(), s.max.is_finite()) {
        (false, false) => "any number".into(),
        (true, false) if s.min_exclusive => format!("above {}{unit}", show(s.min)),
        (true, false) => format!("at least {}{unit}", show(s.min)),
        (false, true) => format!("at most {}{unit}", show(s.max)),
        (true, true) if s.min_exclusive => {
            format!("above {} up to {}{unit}", show(s.min), show(s.max))
        }
        (true, true) => format!("{} to {}{unit}", show(s.min), show(s.max)),
    }
}

/// `-?(\d+\.?\d*|\.\d+)`, the whole text.
fn plain(t: &str) -> bool {
    let b = t.strip_prefix('-').unwrap_or(t);
    let (int, frac) = match b.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (b, None),
    };
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    match frac {
        None => !int.is_empty() && digits(int),
        Some(f) => digits(int) && digits(f) && (!int.is_empty() || !f.is_empty()),
    }
}

/// `-?\d*,\d*` holding a digit: a decimal comma.
fn comma(t: &str) -> bool {
    let b = t.strip_prefix('-').unwrap_or(t);
    let Some((i, f)) = b.split_once(',') else {
        return false;
    };
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    digits(i) && digits(f) && b.chars().any(|c| c.is_ascii_digit())
}

/// `raw` read by `s`: the value (`None`: empty and optional), or why not.
pub fn parse_num(raw: &str, s: &NumSpec) -> Result<Option<f64>, String> {
    let t = raw.trim();
    if t.is_empty() {
        return match s.empty {
            Empty::Required => Err(format!("{}: type a number ({})", s.label, range_text(s))),
            Empty::Absent => Ok(None),
            Empty::Value(v) => Ok(Some(v)),
        };
    }
    if comma(t) {
        return Err(format!(
            "{}: use a point for decimals ({}), not a comma",
            s.label,
            t.replacen(',', ".", 1)
        ));
    }
    if !plain(t) {
        return Err(format!(
            "{}: \"{t}\" is not a plain number ({})",
            s.label,
            range_text(s)
        ));
    }
    if t.starts_with('-') && !s.signed {
        return Err(format!(
            "{}: no minus sign here ({})",
            s.label,
            range_text(s)
        ));
    }
    let v: f64 = match t.parse() {
        Ok(v) if f64::is_finite(v) => v,
        _ => {
            return Err(format!(
                "{}: \"{t}\" is not a plain number ({})",
                s.label,
                range_text(s)
            ));
        }
    };
    let low = if s.min_exclusive {
        v <= s.min
    } else {
        v < s.min
    };
    if low || v > s.max {
        let word = if s.min.is_finite() && s.max.is_finite() {
            "outside"
        } else {
            "not"
        };
        return Err(format!(
            "{}: {} is {word} {}",
            s.label,
            show(v),
            range_text(s)
        ));
    }
    // `-0` is 0.
    Ok(Some(if v == 0.0 { 0.0 } else { v }))
}

// The page-side caps for fields the daemon does not bound (as
// `numbers.ts`; the ones stage 1's panels use).

/// A heater target when the heater's own limit is not served, °C.
pub const TARGET_MAX_UNKNOWN: f64 = 500.0;
/// The speed and flow factor fields, percent: what the daemon takes
/// (`factors.set`, 1..=1000).
pub const FACTOR_FIELD: (f64, f64) = (1.0, 1000.0);
/// The speed and flow steps (as the web's sliders: 10..300 %, step 5).
pub const FACTOR_MIN: f64 = 10.0;
/// See [`FACTOR_MIN`].
pub const FACTOR_MAX: f64 = 300.0;
/// See [`FACTOR_MIN`].
pub const FACTOR_STEP: f64 = 5.0;
/// Jog steps, mm (the web's `JOG_STEPS`).
pub const JOG_STEPS: [f64; 4] = [0.1, 1.0, 10.0, 50.0];
/// A typed jog step, mm: above 0, at most this (the TUI's own cap; the
/// daemon refuses a jog outside the axis limits anyway).
pub const JOG_STEP_MAX: f64 = 100.0;
/// Z offset steps, mm (the web's Live tune buttons; user ruling
/// 2026-12-16): the first is the default.
pub const Z_STEPS: [f64; 4] = [0.01, 0.05, 0.10, 0.25];

/// A heater's target field (`max`: the heater's `max_target`). Empty is
/// 0 (off).
pub fn target_spec(heater: &str, max: Option<f64>) -> NumSpec {
    NumSpec {
        label: format!("{heater} target"),
        unit: "°C",
        min: 0.0,
        max: max.filter(|m| m.is_finite()).unwrap_or(TARGET_MAX_UNKNOWN),
        min_exclusive: false,
        signed: false,
        empty: Empty::Value(0.0),
    }
}

/// The speed or flow factor field.
pub fn factor_spec(which: &str) -> NumSpec {
    NumSpec {
        label: format!("{which} factor"),
        unit: "%",
        min: FACTOR_FIELD.0,
        max: FACTOR_FIELD.1,
        min_exclusive: false,
        signed: false,
        empty: Empty::Required,
    }
}

/// The part fan field, percent of its maximum.
pub fn fan_spec(fan: &str) -> NumSpec {
    NumSpec {
        label: format!("{fan} fan"),
        unit: "%",
        min: 0.0,
        max: 100.0,
        min_exclusive: false,
        signed: false,
        empty: Empty::Required,
    }
}

/// The typed jog step.
pub fn jog_step_spec() -> NumSpec {
    NumSpec {
        label: "jog step".into(),
        unit: "mm",
        min: 0.0,
        max: JOG_STEP_MAX,
        min_exclusive: true,
        signed: false,
        empty: Empty::Required,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn spec() -> NumSpec {
        target_spec("hotend", Some(300.0))
    }

    /// The cases of `web/src/lib/control/numbers.test.ts`'s rules: plain
    /// decimals only, the comma refused with a hint, the range in the
    /// message, `-0` is 0.
    #[test]
    fn parses_as_the_web_page_does() {
        let s = spec();
        for (t, v) in [
            ("5", 5.0),
            ("0.5", 0.5),
            (".5", 0.5),
            ("5.", 5.0),
            (" 215 ", 215.0),
            ("300", 300.0),
        ] {
            assert_eq!(parse_num(t, &s), Ok(Some(v)), "{t}");
        }
        assert_eq!(parse_num("", &s), Ok(Some(0.0)));
        for t in [
            "+5", "0x10", "1e2", "inf", "NaN", "5a", "1 000", "1.2.3", ".", "-", "--1", "Infinity",
        ] {
            let e = parse_num(t, &s).unwrap_err();
            assert!(
                e.contains("is not a plain number (0 to 300 °C)"),
                "{t}: {e}"
            );
        }
        assert_eq!(
            parse_num("210,5", &s).unwrap_err(),
            "hotend target: use a point for decimals (210.5), not a comma"
        );
        assert_eq!(
            parse_num("-1", &s).unwrap_err(),
            "hotend target: no minus sign here (0 to 300 °C)"
        );
        assert_eq!(
            parse_num("301", &s).unwrap_err(),
            "hotend target: 301 is outside 0 to 300 °C"
        );
        let j = jog_step_spec();
        assert_eq!(
            parse_num("0", &j).unwrap_err(),
            "jog step: 0 is outside above 0 up to 100 mm"
        );
        assert_eq!(
            parse_num("", &j).unwrap_err(),
            "jog step: type a number (above 0 up to 100 mm)"
        );
        let signed = NumSpec {
            signed: true,
            min: -10.0,
            ..spec()
        };
        assert_eq!(parse_num("-0", &signed), Ok(Some(0.0)));
        assert!(
            parse_num("-0", &signed)
                .unwrap()
                .unwrap()
                .is_sign_positive()
        );
        // A heater without a served limit gets the page's cap.
        assert_eq!(target_spec("bed", None).max, TARGET_MAX_UNKNOWN);
        assert_eq!(
            parse_num("1000.5", &factor_spec("speed")).unwrap_err(),
            "speed factor: 1000.5 is outside 1 to 1000 %"
        );
    }

    #[test]
    fn numbers_show_as_the_web_writes_them() {
        assert_eq!(show(5.0), "5");
        assert_eq!(show(0.1), "0.1");
        assert_eq!(show(1.0 / 3.0), "0.333333");
        assert_eq!(show(123.456789), "123.457");
        assert_eq!(show(-0.0), "0");
    }
}
