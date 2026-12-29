// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Saving settings of the tap (`docs/eddy-probe.md` "Saving the live
//! offset"): the `sensitivity` that was measured, and a live Z offset as
//! `adjust`.

use crate::machine::lock;
use crate::{Machine, MachineError, State};
use kiseki_config::Axis;
use kiseki_config::eddy_tap::{ADJUST_MAX, TapConfig};
use std::path::PathBuf;

/// What [`Machine::save_tap_offset`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedOffset {
    /// The saved data file.
    pub file: PathBuf,
    /// `adjust` before and now, mm.
    pub adjust: (f64, f64),
    /// Z is homed and counts from the new `adjust` already: every Z is lower
    /// by the offset, with nothing moved.
    pub shifted: bool,
}

const OP: &str = "saving the Z offset";

impl Machine {
    /// Save `hz` as the tap's `sensitivity` in the saved data; in force from
    /// the next tap.
    pub fn save_tap_sensitivity(&self, hz: f64) -> Result<PathBuf, MachineError> {
        self.refuse_if_moving("saving the sensitivity")?;
        self.write_tap(|t| t.sensitivity = hz)
    }

    /// Save the live Z offset `offset` in the tap's `adjust`, so that homing
    /// by tap gives Z 0 where the offset puts it now. The caller takes the
    /// offset off its live one. With Z homed its reference moves by as much
    /// at once: the same nozzle height is then the same Z without the
    /// offset.
    ///
    /// Refused, with nothing changed, unless the last homing of Z was by
    /// tap: only there does `adjust` say where Z 0 is.
    pub fn save_tap_offset(&self, offset: f64) -> Result<SavedOffset, MachineError> {
        let refused = |m: String| MachineError::Refused(format!("{OP}: {m}"));
        let _busy = self.hold_busy();
        self.refuse_if_moving(OP)?;
        let g = lock(&self.inner);
        self.refuse_if_moving(OP)?;
        let Some(tap) = g.tap_homed.clone() else {
            return Err(refused(
                "Z was not last homed by tap (HOME_AXIS Z METHOD=tap), and `adjust` counts only there"
                    .into(),
            ));
        };
        // False for a NaN, as the two below.
        let some = offset.abs() >= 1e-4;
        if !some {
            return Err(refused("there is no live Z offset to save".into()));
        }
        // As the file has it: 0.1 um.
        let new = ((tap.adjust + offset) * 1e4).round() / 1e4;
        let fits = new.abs() <= ADJUST_MAX;
        if !fits {
            return Err(refused(format!(
                "`adjust` would be {new:.4} mm, and it is at most {ADJUST_MAX} mm: check the nozzle and the bed for dirt and home by tap again"
            )));
        }
        let from = if g.homed[2] {
            g.require_ready(OP)?;
            let from = g.toolhead()?;
            let z = from[2] - offset;
            let c = g.cfg.axis(Axis::Z);
            if !(z >= c.min && z <= c.max) {
                return Err(refused(format!(
                    "Z would be {z:.3}, outside Z{} to {}: move Z away from its end first",
                    c.min, c.max
                )));
            }
            Some(from)
        } else {
            None
        };
        drop(g);
        let file = self.write_tap(|t| t.adjust = new)?;
        Ok(SavedOffset {
            file,
            adjust: (tap.adjust, new),
            shifted: self.offset_saved(&tap, from, offset, new)?,
        })
    }

    /// `offset` is in the file, as part of the `adjust` `new`: take it into
    /// Z's reference too, and tell whether that happened. The machine was
    /// free while the file was written. Another homing since has a tap of its
    /// own, and Z's reference moves only if the toolhead still stands at
    /// `from`, homed and at rest.
    fn offset_saved(
        &self,
        tap: &crate::TapPoint,
        from: Option<[f64; 3]>,
        offset: f64,
        new: f64,
    ) -> Result<bool, MachineError> {
        let mut g = lock(&self.inner);
        if g.tap_homed.as_ref() != Some(tap) {
            return Ok(false);
        }
        let still = from.filter(|&at| {
            g.homed[2]
                && matches!(g.state, State::Ready)
                && self.refuse_if_moving(OP).is_ok()
                && g.toolhead().is_ok_and(|now| now == at)
        });
        if let Some(at) = still {
            let tapped = g.tapped;
            g.set_axis_here(Axis::Z, at[2] - offset)?;
            // Where the queue ends is a Z of the reference before.
            self.forget_tail();
            g.last_dir = None;
            g.tapped = tapped.map(|t| t.shifted(offset));
        }
        g.tap_homed = Some(crate::TapPoint {
            z: tap.z + offset,
            adjust: new,
            ..tap.clone()
        });
        Ok(still.is_some())
    }

    /// Change settings of the tap, in the saved data and in force. The save
    /// is checked first; nothing changes when it fails.
    fn write_tap(&self, change: impl Fn(&mut TapConfig)) -> Result<PathBuf, MachineError> {
        let refused = |e| MachineError::Refused(format!("the tap's settings cannot be saved: {e}"));
        let cfg = self.config();
        let mut want = cfg
            .eddy_probe
            .as_ref()
            .and_then(|p| p.tap)
            .ok_or_else(|| refused("the eddy probe has no `tap` block".into()))?;
        let old = want;
        change(&mut want);
        let (new, edit) = cfg
            .with_saved_tap(
                (want.sensitivity != old.sensitivity).then_some(want.sensitivity),
                (want.adjust != old.adjust).then_some(want.adjust),
            )
            .map_err(refused)?;
        edit.write().map_err(refused)?;
        let mut g = lock(&self.inner);
        let put = |t: &mut Option<TapConfig>| {
            if let Some(t) = t {
                t.sensitivity = new.sensitivity;
                t.adjust = new.adjust;
            }
        };
        self.change_config(&mut g, |c| {
            if let Some(p) = c.eddy_probe.as_mut() {
                put(&mut p.tap);
            }
        });
        if let Some(p) = g.eddy_probe.as_mut() {
            put(&mut p.cfg.tap);
        }
        Ok(edit.path)
    }
}

/// What may happen to the machine while the file is written.
#[cfg(all(test, feature = "sim"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use crate::Machine;
    use crate::eddy_correction::separation::tapped;
    use crate::machine::lock;
    use kiseki_config::Axis;

    #[test]
    fn the_reference_moves_only_from_where_the_offset_was_checked() {
        type Do = fn(&Machine);
        let meanwhile: [(&str, Do, bool); 5] = [
            ("nothing", |_| (), true),
            (
                "a move",
                |m| {
                    m.move_to([None, None, Some(5.0)], 5.0).unwrap();
                },
                false,
            ),
            ("a stop", |m| m.emergency_stop("test"), false),
            ("released motors", |m| m.disable().unwrap(), false),
            (
                "a homing by scan",
                |m| {
                    m.home(&[Axis::Z]).unwrap();
                },
                false,
            ),
        ];
        for (what, act, moves) in meanwhile {
            let (_sim, m) = tapped();
            let (tap, from) = {
                let g = lock(&m.inner);
                (g.tap_homed.clone().unwrap(), g.toolhead().unwrap())
            };
            act(&m);
            let before = lock(&m.inner).toolhead().unwrap()[2];
            let did = m.offset_saved(&tap, Some(from), 0.1, 0.1).unwrap();
            assert_eq!(did, moves, "{what}");
            let after = lock(&m.inner).toolhead().unwrap()[2];
            let want = if moves { 0.1 } else { 0.0 };
            assert!(
                (before - after - want).abs() < 0.003,
                "{what}: {before} {after}"
            );
        }
    }
}
