// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The live G-code offset: a user
//! offset `u = [x, y, z]` (mm), separate from G92, added to every G-code
//! move target from the next planned move on:
//!
//! ```text
//! machine = logical + g92_offset + u
//! ```
//!
//! One [`GcodeOffset`] cell is held per daemon session and shared by the
//! console interpreter and every job's interpreter; each interpreter keeps
//! the value its last planned move used (`u_applied`). A change applies on
//! the next move that names any of X, Y or Z, on all three axes (user
//! decision 2026-12-03); nothing already planned is rewritten.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The shared offset cell (cheap to clone; clones share the value).
#[derive(Clone, Debug, Default)]
pub struct GcodeOffset(Arc<Mutex<Inner>>);

#[derive(Debug)]
struct Inner {
    u: [f64; 3],
    max_change: f64,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            u: [0.0; 3],
            max_change: kiseki_config::gcode_offset::DEFAULT_MAX_CHANGE,
        }
    }
}

/// One offset change: per axis a new value (`set`) or a change (`adjust`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OffsetChange {
    /// New values, mm.
    pub set: [Option<f64>; 3],
    /// Changes, mm.
    pub adjust: [Option<f64>; 3],
}

impl OffsetChange {
    /// True when no axis is named.
    pub fn is_empty(&self) -> bool {
        self.set.iter().chain(&self.adjust).all(Option::is_none)
    }
}

const AXES: [&str; 3] = ["X", "Y", "Z"];

impl GcodeOffset {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Plain values: a poisoned lock still holds a consistent offset.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current offset, mm.
    pub fn get(&self) -> [f64; 3] {
        self.lock().u
    }

    /// The per-command change limit, mm.
    pub fn max_change(&self) -> f64 {
        self.lock().max_change
    }

    /// Set the per-command change limit (the config's `gcode-offset
    /// { max-change }`).
    pub fn set_max_change(&self, mm: f64) {
        self.lock().max_change = mm;
    }

    /// Back to zero (a new daemon session).
    pub fn reset(&self) {
        self.lock().u = [0.0; 3];
    }

    /// Take `mm` off the Z offset, whatever the limit: it is in Z's reference
    /// from now on ([`crate::Interpreter::save_tap_offset`]).
    pub(crate) fn take_z(&self, mm: f64) {
        let mut g = self.lock();
        g.u[2] -= mm;
        if g.u[2].abs() < 1e-9 {
            g.u[2] = 0.0;
        }
    }

    /// Apply a change, checked as a whole (nothing changes on a refusal):
    /// set and adjust of one axis, a non-finite value or a change of one
    /// axis above the limit (`|new - old|` for a set) are refused. Returns
    /// the old and the new offset.
    pub fn apply(&self, c: &OffsetChange) -> Result<([f64; 3], [f64; 3]), String> {
        self.apply_inner(c, true)
    }

    /// The checks and result of [`GcodeOffset::apply`] without storing
    /// anything: the new offset `c` would give now.
    pub fn preview(&self, c: &OffsetChange) -> Result<[f64; 3], String> {
        self.apply_inner(c, false).map(|(_, new)| new)
    }

    fn apply_inner(&self, c: &OffsetChange, store: bool) -> Result<([f64; 3], [f64; 3]), String> {
        let mut g = self.lock();
        let old = g.u;
        let mut new = old;
        for i in 0..3 {
            let a = AXES[i];
            let v = match (c.set[i], c.adjust[i]) {
                (Some(_), Some(_)) => {
                    return Err(format!(
                        "SET_GCODE_OFFSET: {a} and {a}_ADJUST together; give one of them"
                    ));
                }
                (Some(s), None) => s,
                (None, Some(d)) => old[i] + d,
                (None, None) => continue,
            };
            if !v.is_finite() {
                return Err(format!("SET_GCODE_OFFSET: {a} is not a finite number"));
            }
            let change = (v - old[i]).abs();
            if change > g.max_change + 1e-9 {
                return Err(format!(
                    "SET_GCODE_OFFSET: {a} would change by {change:.4} mm, more than max-change {} mm (the config's `gcode-offset {{ max-change }}`)",
                    g.max_change
                ));
            }
            new[i] = v;
        }
        if store {
            g.u = new;
        }
        Ok((old, new))
    }
}

/// `gcode offset X:.. Y:.. Z:..` (the text GET_GCODE_OFFSET prints).
pub fn format_offset(u: [f64; 3]) -> String {
    format!("gcode offset X:{:.4} Y:{:.4} Z:{:.4}", u[0], u[1], u[2])
}

/// Parse the arguments of `SET_GCODE_OFFSET`: `X=`, `Y=`, `Z=`,
/// `X_ADJUST=`, `Y_ADJUST=`, `Z_ADJUST=`, `MOVE=0|1`.
pub(crate) fn parse_set_gcode_offset(
    args: &[kiseki_config::macros::Arg],
) -> Result<(OffsetChange, bool), String> {
    const USAGE: &str = "SET_GCODE_OFFSET [X=<mm>] [Y=<mm>] [Z=<mm>] [X_ADJUST=<mm>] [Y_ADJUST=<mm>] [Z_ADJUST=<mm>] [MOVE=1]";
    let mut c = OffsetChange::default();
    let mut mv: Option<bool> = None;
    for (k, v) in &crate::kv("SET_GCODE_OFFSET", args, &[], USAGE)? {
        let tok = format!("{k}={v}");
        let (k, v) = (k.as_str(), v.as_str());
        let ku = k.to_ascii_uppercase();
        if ku == "MOVE" {
            if mv.is_some() {
                return Err("SET_GCODE_OFFSET: `MOVE` given twice".into());
            }
            mv = Some(match v {
                "0" => false,
                "1" => true,
                _ => return Err(format!("SET_GCODE_OFFSET: MOVE is 0 or 1, got `{v}`")),
            });
            continue;
        }
        let (slot, i) = match ku.as_str() {
            "X" => (&mut c.set, 0),
            "Y" => (&mut c.set, 1),
            "Z" => (&mut c.set, 2),
            "X_ADJUST" => (&mut c.adjust, 0),
            "Y_ADJUST" => (&mut c.adjust, 1),
            "Z_ADJUST" => (&mut c.adjust, 2),
            _ => return Err(format!("SET_GCODE_OFFSET: unexpected `{tok}` ({USAGE})")),
        };
        if slot[i].is_some() {
            return Err(format!("SET_GCODE_OFFSET: `{k}` given twice"));
        }
        let x = v
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or_else(|| format!("SET_GCODE_OFFSET: {ku} must be a number of mm, got `{v}`"))?;
        slot[i] = Some(x);
    }
    for (i, a) in AXES.iter().enumerate() {
        if c.set[i].is_some() && c.adjust[i].is_some() {
            return Err(format!(
                "SET_GCODE_OFFSET: {a} and {a}_ADJUST together; give one of them"
            ));
        }
    }
    Ok((c, mv.unwrap_or(false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pso(s: &str) -> Result<(OffsetChange, bool), String> {
        parse_set_gcode_offset(&kiseki_config::macros::line::args(s)?)
    }

    #[test]
    fn parse_forms() {
        let (c, m) = pso("Z_ADJUST=-0.02 x=1").unwrap();
        assert_eq!(c.adjust, [None, None, Some(-0.02)]);
        assert_eq!(c.set, [Some(1.0), None, None]);
        assert!(!m);
        assert!(pso("Z=0.1 MOVE=1").unwrap().1);
        for bad in [
            "Z=0.1 Z_ADJUST=0.1",
            "Z=nan",
            "Z=inf",
            "Z",
            "Q=1",
            "Z=1 Z=2",
            "MOVE=2",
        ] {
            assert!(pso(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn limits_by_difference() {
        let o = GcodeOffset::default();
        assert_eq!(o.max_change(), 0.5);
        let adj = |z| OffsetChange {
            adjust: [None, None, Some(z)],
            ..Default::default()
        };
        let set = |z| OffsetChange {
            set: [None, None, Some(z)],
            ..Default::default()
        };
        assert!(o.apply(&adj(0.6)).is_err());
        assert_eq!(o.get(), [0.0; 3]);
        o.apply(&adj(0.5)).unwrap();
        o.apply(&set(0.9)).unwrap(); // |0.9 - 0.5| = 0.4
        assert!(o.apply(&set(-0.2)).is_err());
        assert_eq!(o.get(), [0.0, 0.0, 0.9]);
        // No total bound.
        o.apply(&adj(0.5)).unwrap();
        o.apply(&adj(0.5)).unwrap();
        assert!((o.get()[2] - 1.9).abs() < 1e-12);
        // A refusal on one axis changes no axis.
        let both = OffsetChange {
            adjust: [Some(0.1), None, Some(5.0)],
            ..Default::default()
        };
        assert!(o.apply(&both).is_err());
        assert_eq!(o.get()[0], 0.0);
        o.set_max_change(5.0);
        o.apply(&both).unwrap();
    }
}
