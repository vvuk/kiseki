// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The screens' choices (proposal section 9): the presets, the steps,
//! which actions ask first, the screens on the rail and the macros on
//! Home. [`Choices::default`] is what holds without a settings file;
//! [`crate::settings`] builds another from `gui.kdl`.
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
    /// Delete a file.
    pub delete: bool,
    /// Start printing a file.
    pub print: bool,
    /// Reconnect the devices (`session.reconnect`).
    pub reconnect: bool,
    /// Reload the printer config (`config.reload`).
    pub reload: bool,
    /// Run a macro (from More or a Home button).
    pub macros: bool,
}

/// A screen of the rail (its number is `App.screen`'s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Home (0).
    Home,
    /// Files (1).
    Files,
    /// Move (2).
    Move,
    /// Heat (3).
    Heat,
    /// Calibrate (4).
    Calibrate,
    /// More (5).
    More,
}

impl Screen {
    /// Every screen, in the default order, with its word in `gui.kdl`.
    pub const ALL: [(&'static str, Screen); 6] = [
        ("home", Screen::Home),
        ("files", Screen::Files),
        ("move", Screen::Move),
        ("heat", Screen::Heat),
        ("calibrate", Screen::Calibrate),
        ("more", Screen::More),
    ];

    /// Its number (`App.screen`).
    pub fn index(self) -> i32 {
        match self {
            Screen::Home => 0,
            Screen::Files => 1,
            Screen::Move => 2,
            Screen::Heat => 3,
            Screen::Calibrate => 4,
            Screen::More => 5,
        }
    }
}

/// A macro button on Home: the macro's name and the button's label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeMacro {
    /// The macro (called by name, no parameters).
    pub name: String,
    /// The button's text.
    pub label: String,
    /// It asks first, whatever `confirm macros=` says.
    pub ask: bool,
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
    /// The screens on the rail, in order (Home and More always among
    /// them).
    pub screens: Vec<Screen>,
    /// The macro buttons on Home (while idle).
    pub home_macros: Vec<HomeMacro>,
    /// The bed heater's config name for the presets (`None`: the first
    /// heater whose name has `bed` or `plate` in it).
    pub bed: Option<String>,
    /// How far a finger may move on a list and still tap, pixels
    /// ([`crate::scroll`]).
    pub drag_px: f32,
    /// The `layout` blocks of the settings file, in order
    /// ([`crate::layout::resolve`] picks one for the display).
    pub layouts: Vec<crate::layout::Block>,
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
                delete: true,
                print: true,
                reconnect: true,
                reload: true,
                macros: false,
            },
            screens: Screen::ALL.iter().map(|(_, s)| *s).collect(),
            home_macros: Vec::new(),
            bed: None,
            drag_px: crate::scroll::SLOP,
            layouts: Vec::new(),
        }
    }
}
