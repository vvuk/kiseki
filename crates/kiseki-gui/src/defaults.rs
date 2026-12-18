// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the settings file will set (proposal section 9), until it
//! exists: the presets, the steps and which actions ask first. One
//! [`Choices`] value holds them, so the settings file only has to build
//! another.
#![forbid(unsafe_code)]

/// A preheat preset: a name and the hotend's and the bed's targets, °C.
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    /// Its name ("PLA").
    pub name: String,
    /// The hotend's target.
    pub hotend: f64,
    /// The bed's target.
    pub bed: f64,
}

/// Which actions ask first (proposal section 7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Confirm {
    /// Cancel the job.
    pub cancel: bool,
    /// All heaters off.
    pub all_off: bool,
    /// Recover from a halt (user decision U14: it asks).
    pub recover: bool,
}

/// The choices of the settings file that the screens of this version
/// use.
#[derive(Debug, Clone, PartialEq)]
pub struct Choices {
    /// The preheat presets, at most three shown on a number pad.
    pub presets: Vec<Preset>,
    /// The jog steps, mm (four are shown).
    pub jog_steps: Vec<f64>,
    /// The extruder steps, filament mm (three are shown).
    pub e_steps: Vec<f64>,
    /// One Z offset step, mm.
    pub z_step: f64,
    /// One speed factor step, percent.
    pub speed_step: f64,
    /// One flow factor step, percent.
    pub flow_step: f64,
    /// One part fan step, percent.
    pub fan_step: f64,
    /// Which actions ask first.
    pub confirm: Confirm,
}

impl Default for Choices {
    fn default() -> Choices {
        let p = |name: &str, hotend, bed| Preset {
            name: name.into(),
            hotend,
            bed,
        };
        Choices {
            presets: vec![
                p("PLA", 215.0, 60.0),
                p("PETG", 240.0, 80.0),
                p("ABS", 245.0, 100.0),
            ],
            jog_steps: vec![0.1, 1.0, 10.0, 50.0],
            e_steps: vec![1.0, 5.0, 10.0],
            z_step: 0.01,
            speed_step: 5.0,
            flow_step: 1.0,
            fan_step: 10.0,
            confirm: Confirm {
                cancel: true,
                all_off: true,
                recover: true,
            },
        }
    }
}
