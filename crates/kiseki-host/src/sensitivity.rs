// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which `sensitivity` fits a coil (`docs/eddy-probe.md` "Measuring the
//! sensitivity"): recorded descents replayed through the device's own
//! contact filter ([`kiseki_fw_core::contact`]), once for each value.

use crate::contact::contact_trigger;
use crate::lift_fit::descent_contact;
use kiseki_fw_core::contact::{ContactFilter, ContactParams};
use kiseki_proto::TriggerCondition;

/// The least ratio between the ends of a range that is used: the value in
/// the middle is then 1.3 times off either end.
pub const LEAST_RATIO: f64 = 1.7;

/// The settings the config takes, Hz.
const VALUES: (f64, f64) = (10.0, 100_000.0);

/// One reading of a descent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DescentReading {
    /// Toolhead Z, mm.
    pub z: f64,
    /// The raw reading.
    pub raw: u32,
    /// Z had not begun to slow down: only here is a trigger a contact.
    pub steady: bool,
}

/// A descent that no contact trigger stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedDescent {
    /// The raw reading the trigger looks from.
    pub from: u32,
    /// In time order, from the start of the move.
    pub readings: Vec<DescentReading>,
    /// Z of the contact, mm; `None`: it stayed above the bed.
    pub contact: Option<f64>,
    /// How far Z goes on after the reading that fires, at the most, mm.
    pub stop: f64,
}

/// What [`measure`] found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sensitivity {
    /// The lowest and the highest value that fire at every contact, at full
    /// speed, and never above the bed, Hz.
    pub range: (f64, f64),
    /// The value to use, Hz.
    pub recommended: f64,
    /// How far past the contact the recommended value fires, on average and
    /// at most, mm. The stop comes on top.
    pub press: (f64, f64),
}

/// How a value did on one descent.
enum Fired {
    /// In contact, this far past it.
    Contact(f64),
    /// Above the bed, or so soon after the contact that the tap, which
    /// wants to see the contact on the descent too, would refuse it.
    Early,
    /// Not before Z slowed down.
    Never,
}

/// The descent as the device would see it with a fall of `drop` raw counts.
/// `None`: no trigger with that fall.
fn replay(d: &RecordedDescent, rate: f64, drop: f64, stop: f64) -> Option<Fired> {
    let TriggerCondition::EddyContact {
        drop,
        from,
        first,
        second,
        ..
    } = contact_trigger(0, rate, d.from, drop.round() as u32)?
    else {
        return None;
    };
    let (start, rest) = d.readings.split_first()?;
    let mut filter = ContactFilter::IDLE;
    filter.start(
        ContactParams {
            drop,
            first,
            second,
        },
        start.raw,
    );
    let fired = rest.iter().find(|r| filter.step(r.raw, from));
    Some(match (fired, d.contact) {
        (Some(r), _) if !r.steady => Fired::Never,
        (Some(r), Some(c)) if r.z <= c && shown(d, r.z - stop) => Fired::Contact(c - r.z),
        (Some(_), _) => Fired::Early,
        (None, _) => Fired::Never,
    })
}

/// Does the descent, stopped at `z`, show its contact?
fn shown(d: &RecordedDescent, z: f64) -> bool {
    let cut: Vec<(f64, f64)> = d
        .readings
        .iter()
        .take_while(|r| r.z >= z)
        .map(|r| (r.z, f64::from(r.raw)))
        .collect();
    descent_contact(&cut).is_ok()
}

/// The values tried: two significant digits, which is also how the result
/// reads.
fn values() -> impl Iterator<Item = f64> {
    [10.0, 100.0, 1000.0, 10_000.0]
        .into_iter()
        .flat_map(|d| (10..100).map(move |n| f64::from(n) * d / 10.0))
        .chain([VALUES.1])
}

/// The range of `sensitivity` that fits every descent. `rate`: conversions a
/// second; `hz`: what one raw count is worth.
///
/// This takes seconds on a slow host. `between` runs before each value is
/// tried, for the caller to service what cannot wait that long; its error
/// ends the calculation.
pub fn measure(
    descents: &[RecordedDescent],
    rate: f64,
    hz: f64,
    between: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Sensitivity, String> {
    let touches = descents.iter().filter(|d| d.contact.is_some()).count();
    if touches == 0 || touches == descents.len() {
        return Err("it takes descents to the bed and descents that stay above it".into());
    }
    // The good values in runs without a gap; the widest is the range.
    let (mut runs, mut open): (Vec<Vec<f64>>, bool) = (Vec::new(), false);
    // Bad values: too low ones fire above the bed, too high ones not at all.
    let (mut early, mut late) = (None, None);
    for v in values() {
        between()?;
        let (mut e, mut n) = (false, false);
        for d in descents {
            match replay(d, rate, v / hz, d.stop) {
                Some(Fired::Early) => e = true,
                Some(Fired::Contact(_)) => {}
                Some(Fired::Never) => n |= d.contact.is_some(),
                None => n = true,
            }
        }
        if e {
            early = Some(v);
        }
        if n && !e && late.is_none() {
            late = Some(v);
        }
        if e || n {
            open = false;
        } else if open && let Some(r) = runs.last_mut() {
            r.push(v);
        } else {
            runs.push(vec![v]);
            open = true;
        }
    }
    let ends = |r: &Vec<f64>| Some((*r.first()?, *r.last()?));
    let Some(range) = runs
        .iter()
        .filter_map(ends)
        .max_by(|a, b| (a.1 / a.0).total_cmp(&(b.1 / b.0)))
    else {
        let say = |v: Option<f64>| v.map_or("none".to_string(), |v| format!("{v} Hz"));
        return Err(format!(
            "no value fires at the bed in every touch and never above it (highest that fires too early: {}; lowest that misses a contact: {})",
            say(early),
            say(late)
        ));
    };
    if range.1 / range.0 < LEAST_RATIO {
        return Err(format!(
            "only {} to {} Hz fires at the bed in every touch and never above it, too narrow to rely on (the upper end has to be {LEAST_RATIO} times the lower)",
            range.0, range.1
        ));
    }
    // How soon Z really stops is not known: the value to use is from the part
    // of the range that would do with a stop at the reading itself.
    let sure = |v: f64| {
        descents
            .iter()
            .filter(|d| d.contact.is_some())
            .all(|d| matches!(replay(d, rate, v / hz, 0.0), Some(Fired::Contact(_))))
    };
    let mut from = None;
    for v in values().filter(|v| (range.0..=range.1).contains(v)) {
        between()?;
        match (sure(v), from) {
            (true, None) => from = Some(v),
            (false, _) => from = None,
            _ => {}
        }
    }
    let Some(from) = from else {
        return Err(format!(
            "{} to {} Hz fires at the bed and never above it, but none of these values late enough for the descent to show the contact for certain: a lower `speed` may help",
            range.0, range.1
        ));
    };
    let middle = (from * range.1).sqrt();
    let recommended = values()
        .min_by(|a, b| (a / middle).ln().abs().total_cmp(&(b / middle).ln().abs()))
        .unwrap_or(middle);
    let press: Vec<f64> = descents
        .iter()
        .filter_map(|d| match replay(d, rate, recommended / hz, d.stop) {
            Some(Fired::Contact(p)) => Some(p),
            _ => None,
        })
        .collect();
    Ok(Sensitivity {
        range,
        recommended,
        press: (
            press.iter().sum::<f64>() / press.len().max(1) as f64,
            press.iter().copied().fold(0.0, f64::max),
        ),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A raw count on the Sovol Zero, Hz (12 MHz reference, divider 4).
    const HZ: f64 = 800.0 / 4474.0;
    const RATE: f64 = 249.979;

    /// A recorded descent of `data/test-data/eddy-descents`, looked at from
    /// `arm` mm.
    fn recorded(name: &str, arm: f64) -> RecordedDescent {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/test-data/eddy-descents")
            .join(name);
        let text = std::fs::read_to_string(path).unwrap();
        let head = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix("# ")?.strip_prefix(k)?.strip_prefix('='))
                .unwrap()
        };
        let speed: f64 = head("speed").parse().unwrap();
        let rows: Vec<(f64, u32)> = text
            .lines()
            .filter_map(|l| l.split_once(','))
            .filter_map(|(z, v)| Some((z.parse().ok()?, v.parse().ok()?)))
            .collect();
        // Full speed: the last reading that is nearly a period's travel
        // below the one before.
        let last = rows
            .windows(2)
            .rposition(|w| w[0].0 - w[1].0 > 0.9 * speed / RATE)
            .unwrap();
        RecordedDescent {
            from: rows.iter().find(|r| r.0 <= arm).unwrap().1,
            readings: rows
                .iter()
                .enumerate()
                .map(|(i, &(z, raw))| DescentReading {
                    z,
                    raw,
                    steady: i <= last + 1,
                })
                .collect(),
            contact: head("contact").parse().ok(),
            stop: speed * 0.007,
        }
    }

    const FREE: [&str; 2] = ["cold-above-first-001.csv", "cold-above005-001.csv"];

    #[test]
    fn the_recordings_of_the_sovol_zero_give_a_range_around_800_hz() {
        for (touches, arm) in [
            (&["cold-s1-001.csv", "hot-s1-d030-001.csv"][..], 0.6),
            (&["cold-main-001.csv"][..], 0.6),
            (&["cold-s5-001.csv"][..], 0.6),
            (
                &[
                    "cold-s1-001.csv",
                    "hot-s1-d030-001.csv",
                    "cold-main-001.csv",
                    "cold-s5-001.csv",
                ][..],
                0.6,
            ),
        ] {
            let d: Vec<_> = touches
                .iter()
                .chain(&FREE)
                .map(|n| recorded(n, arm))
                .collect();
            let s = measure(&d, RATE, HZ, &mut || Ok(())).unwrap();
            println!("{touches:?}: {s:?}");
            assert!(s.range.0 < 800.0 && 800.0 < s.range.1, "{s:?}");
            assert!(s.range.0 < s.recommended && s.recommended < s.range.1);
            assert!(s.press.0 > 0.0 && s.press.1 < 0.13, "{s:?}");
        }
    }

    /// The reading that stands still at 6 MHz, about 1 mm above the bed,
    /// fires the low values: they are not in the range.
    #[test]
    fn a_still_reading_above_the_bed_raises_the_lower_end() {
        let low = |arm: f64| {
            let d: Vec<_> = ["cold-s1-001.csv", FREE[0]]
                .map(|n| recorded(n, arm))
                .to_vec();
            measure(&d, RATE, HZ, &mut || Ok(())).unwrap().range.0
        };
        let (without, with) = (low(0.5), low(1.4));
        println!("{without} {with}");
        assert!(with > without);
    }

    #[test]
    fn what_gives_no_range_is_refused() {
        let touch = recorded("cold-main-001.csv", 0.6);
        let free = recorded(FREE[1], 0.6);
        assert!(measure(std::slice::from_ref(&touch), RATE, HZ, &mut || Ok(())).is_err());
        assert!(measure(std::slice::from_ref(&free), RATE, HZ, &mut || Ok(())).is_err());
        // A touch taken for a descent above the bed: nothing fits both.
        let not = RecordedDescent {
            contact: None,
            ..touch.clone()
        };
        let e = measure(&[touch.clone(), not], RATE, HZ, &mut || Ok(())).unwrap_err();
        assert!(
            e.contains("no value fires") || e.contains("too narrow"),
            "{e}"
        );
        // Never at full speed.
        let mut slow = touch;
        for r in &mut slow.readings {
            r.steady &= r.z > 0.0;
        }
        let e = measure(&[slow, free], RATE, HZ, &mut || Ok(())).unwrap_err();
        assert!(e.contains("no value fires"), "{e}");
    }

    #[test]
    fn the_caller_has_its_turn_before_every_value() {
        let d = ["cold-main-001.csv", FREE[1]].map(|n| recorded(n, 0.6));
        let mut turns = 0;
        let s = measure(&d, RATE, HZ, &mut || {
            turns += 1;
            Ok(())
        })
        .unwrap();
        let again = values()
            .filter(|v| (s.range.0..=s.range.1).contains(v))
            .count();
        assert_eq!(turns, values().count() + again);
        // Its error ends the calculation, in either pass.
        for last in [1, turns] {
            let mut n = 0;
            let e = measure(&d, RATE, HZ, &mut || {
                n += 1;
                if n == last {
                    Err("stop".into())
                } else {
                    Ok(())
                }
            });
            assert_eq!((e, n), (Err("stop".to_string()), last));
        }
    }
}
