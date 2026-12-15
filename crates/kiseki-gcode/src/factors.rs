// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The speed and flow factors (`M220`, `M221`, `factors.set`;
//! `docs/proposals/explicit-actions-proposal.md` section 5) as a shared value.
//!
//! One [`MotionFactors`] cell is held per daemon session and shared by the
//! console interpreter and every job's interpreter, like the live G-code
//! offset ([`crate::GcodeOffset`]); a default interpreter has its own.
//! `M220 S`/`M221 S` write it when the line is read, `factors.set` when the
//! call arrives. The interpreter reads it once per planned straight move
//! (each `G1`, and each chord of a `G2`/`G3`): a change applies from the
//! next move planned, moves already planned keep theirs. A job resets it
//! to 100 % when it starts and when it ends.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The smallest factor, percent (as `M220`/`M221` accept).
pub const MIN_PERCENT: f64 = 1.0;
/// The largest factor, percent.
pub const MAX_PERCENT: f64 = 1000.0;

/// The two factors, percent (kept as given, so 90 reads back as 90).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Factors {
    /// Feed rate factor of moves with X/Y/Z motion, percent.
    pub speed: f64,
    /// Filament factor of extruding moves with X/Y/Z motion, percent.
    pub flow: f64,
}

impl Default for Factors {
    fn default() -> Self {
        Self {
            speed: 100.0,
            flow: 100.0,
        }
    }
}

impl Factors {
    /// The speed factor as a multiplier (1.0 = 100 %).
    pub fn speed_ratio(&self) -> f64 {
        self.speed / 100.0
    }

    /// The flow factor as a multiplier (1.0 = 100 %).
    pub fn flow_ratio(&self) -> f64 {
        self.flow / 100.0
    }
}

/// The shared cell (cheap to clone; clones share the value).
#[derive(Clone, Debug, Default)]
pub struct MotionFactors(Arc<Mutex<Factors>>);

impl MotionFactors {
    fn lock(&self) -> MutexGuard<'_, Factors> {
        // Plain values: a poisoned lock still holds consistent factors.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The factors now.
    pub fn get(&self) -> Factors {
        *self.lock()
    }

    /// Back to 100 % (a job's start and end).
    pub fn reset(&self) {
        *self.lock() = Factors::default();
    }

    /// Set either or both, in percent, checked as a whole (nothing changes
    /// on a refusal): each must be a number in
    /// [`MIN_PERCENT`]..=[`MAX_PERCENT`]. Returns the old and the new
    /// factors.
    pub fn apply(
        &self,
        speed_pct: Option<f64>,
        flow_pct: Option<f64>,
    ) -> Result<(Factors, Factors), String> {
        for (name, v) in [("speed", speed_pct), ("flow", flow_pct)] {
            if let Some(v) = v
                && !(MIN_PERCENT..=MAX_PERCENT).contains(&v)
            {
                return Err(format!(
                    "{name} {v} % outside {MIN_PERCENT}..{MAX_PERCENT} %"
                ));
            }
        }
        let mut g = self.lock();
        let old = *g;
        if let Some(v) = speed_pct {
            g.speed = v;
        }
        if let Some(v) = flow_pct {
            g.flow = v;
        }
        Ok((old, *g))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_whole_refusal() {
        let f = MotionFactors::default();
        assert_eq!(f.get(), Factors::default());
        for bad in [0.0, 0.99, 1000.5, f64::NAN, f64::INFINITY, -5.0] {
            assert!(f.apply(Some(bad), None).is_err(), "{bad}");
            assert!(f.apply(None, Some(bad)).is_err(), "{bad}");
        }
        // One bad value refuses both.
        assert!(f.apply(Some(50.0), Some(0.0)).is_err());
        assert_eq!(f.get(), Factors::default());
        let (old, new) = f.apply(Some(1.0), Some(1000.0)).unwrap();
        assert_eq!(old, Factors::default());
        assert_eq!(
            new,
            Factors {
                speed: 1.0,
                flow: 1000.0
            }
        );
        assert_eq!(new.flow_ratio(), 10.0);
        // An absent value is kept; percent reads back as given.
        f.apply(None, Some(90.0)).unwrap();
        assert_eq!(f.get().speed, 1.0);
        assert_eq!(f.get().flow, 90.0);
        assert_eq!(f.get().flow_ratio(), 90.0 / 100.0);
        f.reset();
        assert_eq!(f.get(), Factors::default());
    }

    #[test]
    fn clones_share_the_value() {
        let a = MotionFactors::default();
        let b = a.clone();
        b.apply(Some(50.0), None).unwrap();
        assert_eq!(a.get().speed, 50.0);
        let c = MotionFactors::default();
        assert_eq!(c.get().speed, 100.0);
    }
}
