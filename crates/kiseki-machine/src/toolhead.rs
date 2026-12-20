// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The toolheads at run time (`docs/host-architecture.md`, "The active
//! toolhead"): which toolhead is active, and the run-time state of each
//! toolhead's extruder.
//!
//! The active toolhead's extruder is the pose's E axis (its steppers are
//! the motors with an E share), its limits and pressure advance shape the
//! moves, and its heater is the one the cold-extrusion guard reads at
//! queue and at commit time and that M104/M109 address without `T`.
//! Until tool changing exists the active toolhead is the one toolhead
//! (the config loader refuses a second), fixed from bring-up on.
//!
//! What run-time commands change about an extruder is kept per toolhead
//! ([`ExtruderState`]): the active one's is also the setting in force in
//! [`crate::Shaping`], and the two are written together.

use kiseki_config::{ExtruderConfig, PrinterConfig, ToolheadConfig};

/// The run-time settings of one toolhead's extruder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtruderState {
    /// Pressure advance, s (0: off).
    pub pressure_advance: f64,
    /// Its smoothing window, s.
    pub smooth_time: f64,
}

impl ExtruderState {
    /// The config's values.
    pub fn of_config(x: &ExtruderConfig) -> Self {
        Self {
            pressure_advance: x.pressure_advance,
            smooth_time: x.pressure_advance_smooth_time,
        }
    }
}

/// The active toolhead and each toolhead's extruder state.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Toolheads {
    /// Index into [`PrinterConfig::toolheads`] (`None`: the config has
    /// no toolhead).
    active: Option<usize>,
    /// Per toolhead, in [`PrinterConfig::toolheads`] order: its
    /// extruder's state (`None`: it has no extruder).
    extruders: Vec<Option<ExtruderState>>,
}

impl Toolheads {
    /// At bring-up: the config's values; the first toolhead (by tool
    /// number) is active.
    pub fn of_config(cfg: &PrinterConfig) -> Self {
        Self {
            active: (!cfg.toolheads.is_empty()).then_some(0),
            extruders: cfg
                .toolheads
                .iter()
                .map(|t| t.extruder.as_ref().map(ExtruderState::of_config))
                .collect(),
        }
    }

    /// The active toolhead's index into [`PrinterConfig::toolheads`].
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    /// The active toolhead of `cfg` (the config these were made from).
    pub fn active_of<'a>(&self, cfg: &'a PrinterConfig) -> Option<&'a ToolheadConfig> {
        self.active.and_then(|i| cfg.toolheads.get(i))
    }

    /// Toolhead `i`'s extruder state (`None`: no such toolhead, or it has
    /// no extruder).
    pub fn extruder(&self, i: usize) -> Option<ExtruderState> {
        self.extruders.get(i).copied().flatten()
    }

    /// Set the active toolhead's pressure advance (`advance`, s; its
    /// window `smooth_time`, s). Nothing without an active extruder.
    pub fn set_active_advance(&mut self, advance: f64, smooth_time: f64) {
        if let Some(Some(x)) = self.active.and_then(|i| self.extruders.get_mut(i)) {
            x.pressure_advance = advance;
            x.smooth_time = smooth_time;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_toolhead_has_nothing_active() {
        let t = Toolheads {
            active: None,
            extruders: Vec::new(),
        };
        assert_eq!(t.active(), None);
        assert_eq!(t.extruder(0), None);
        let mut t2 = t.clone();
        t2.set_active_advance(0.05, 0.04);
        assert_eq!(t2, t);
    }

    #[test]
    fn the_active_extruder_takes_the_advance() {
        let x = ExtruderState {
            pressure_advance: 0.0,
            smooth_time: 0.04,
        };
        let mut t = Toolheads {
            active: Some(0),
            extruders: vec![Some(x), Some(x)],
        };
        t.set_active_advance(0.05, 0.03);
        assert_eq!(
            t.extruder(0),
            Some(ExtruderState {
                pressure_advance: 0.05,
                smooth_time: 0.03
            })
        );
        assert_eq!(t.extruder(1), Some(x));
    }
}
