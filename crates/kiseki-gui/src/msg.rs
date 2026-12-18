// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the touch thread and the session thread tell the screens. Plain
//! data: the threads never touch Slint; the loop's thread applies each
//! message ([`crate::view`]).
#![forbid(unsafe_code)]

use kiseki_api::{EstopResult, Event, FileInfo, MacroInfo, StateDoc};

/// A message for the screens.
#[derive(Debug, Clone, PartialEq)]
pub enum UiMsg {
    /// From the touch thread: the stop.
    Stop(StopUi),
    /// From the session thread.
    Session(SessionUi),
}

/// What the stop did.
#[derive(Debug, Clone, PartialEq)]
pub enum StopUi {
    /// Armed (`TAP AGAIN`) or not.
    Armed(bool),
    /// The stop's own connection came up, or went down and why.
    Line {
        /// Up: a stop can be sent.
        up: bool,
        /// Why it is down.
        why: Option<String>,
    },
    /// An `estop` was written to the stop's connection.
    Sent,
    /// A tap that should have stopped sent nothing (no connection, or
    /// the daemon has not read the stops already sent). Never sent later.
    NotSent {
        /// Why.
        why: String,
    },
    /// The daemon answered the `estop`.
    Answered(EstopResult),
    /// The daemon answered the `estop` with an error.
    Refused(String),
    /// No answer within 2 s (nothing is resent).
    NoAnswer {
        /// The daemon's side closed the connection first: it will not
        /// act on it later.
        lost: bool,
    },
    /// The guard next to the stop: while on, the controls that clear a
    /// halt or close the stop's red line take no touch (the stop is
    /// armed, or a touch armed, fired or disarmed it within
    /// [`crate::touch::GUARD`]).
    Guard(bool),
    /// The touch input is there (`true`) or not (no device found, or it
    /// was lost): without it the stop cannot be tapped.
    Touch(bool),
    /// The touch thread ended (it panicked): no touch reaches the stop
    /// or the screens any more. Said once, never taken back.
    Ended,
}

/// The session's connection.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// The daemon has never answered (since start-up).
    Waiting {
        /// Why the last attempt failed, if one did.
        why: Option<String>,
    },
    /// Connected; the state follows.
    Up {
        /// The printer's name from the hello.
        printer: String,
    },
    /// The connection was lost (or the daemon went away); retrying.
    Lost {
        /// Why.
        why: String,
    },
}

/// What the session says.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUi {
    /// The connection's state.
    Link(Link),
    /// The machine's state now.
    State(Box<StateDoc>),
    /// What the state document does not carry: the heaters' limits,
    /// the factors, the part fan. Sent before the state when it changed.
    Extra(Box<Extra>),
    /// A request has its answer (or will never have one): its slot is
    /// free again, the screens may send the next. Every request the
    /// screens hand to [`crate::session::Requests::ask`] gets exactly
    /// one. `ok`: the daemon did it.
    Answered {
        /// The request's slot.
        slot: Slot,
        /// The token [`crate::session::Requests::ask`] gave it.
        token: u64,
        /// Done (else refused, not sent, or the connection was lost).
        ok: bool,
    },
    /// A request the screens made was refused, or could not be sent.
    Refused {
        /// What was asked ("Recover"; several joined by ", ").
        what: String,
        /// The daemon's answer, or why it was not sent.
        why: String,
    },
    /// The daemon's macros (`macros.list`).
    Macros(Vec<MacroInfo>),
    /// The daemon's last events (`log.get`), oldest first.
    Events {
        /// Oldest first.
        events: Vec<Event>,
        /// More kept events follow the last one.
        more: bool,
    },
}

/// What the screens read from the objects beyond the state document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Extra {
    /// Each heater's highest accepted target, by name (`None`: the
    /// daemon serves none).
    pub limits: Vec<(String, Option<f64>)>,
    /// The speed and flow factors, percent.
    pub factors: Option<(f64, f64)>,
    /// The active toolhead's part fan.
    pub part_fan: Option<PartFan>,
    /// The active toolhead's heater (its config name).
    pub hotend: Option<String>,
    /// The print files, by name, as the daemon last listed them (`None`:
    /// not listed yet).
    pub files: Option<Vec<FileInfo>>,
    /// The daemon's version.
    pub daemon: Option<String>,
    /// The printer config: its file and whether it loaded.
    pub config: Option<(String, bool)>,
    /// The devices: name, board, why its link failed (`None`: up).
    pub devices: Vec<(String, String, Option<String>)>,
}

impl Extra {
    /// The highest target of `heater`, when served.
    pub fn limit(&self, heater: &str) -> Option<f64> {
        self.limits
            .iter()
            .find(|(n, _)| n == heater)
            .and_then(|(_, l)| *l)
    }
}

/// The part fan.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartFan {
    /// Its config name.
    pub name: String,
    /// The config rule that sets it (then it cannot be set by hand).
    pub rule: Option<String>,
}

/// An axis to jog or home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// X.
    X,
    /// Y.
    Y,
    /// Z.
    Z,
    /// The extruder (jog only).
    E,
}

impl Axis {
    fn name(self) -> &'static str {
        match self {
            Axis::X => "X",
            Axis::Y => "Y",
            Axis::Z => "Z",
            Axis::E => "E",
        }
    }
}

/// Which axes a home request homes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Homing {
    /// Every axis.
    All,
    /// X and Y.
    Xy,
    /// Z.
    Z,
}

/// What a request occupies until its answer: one request of a slot is
/// in flight at a time, and the controls of a busy slot are disabled. A
/// tap meanwhile sends nothing (a jog pad never piles up moves).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// Jog, home, motors off.
    Motion,
    /// Heater targets, a preset, all heaters off.
    Heat,
    /// The Z offset.
    Offset,
    /// The speed and flow factors.
    Factors,
    /// The part fan.
    Fan,
    /// Pause, resume, cancel, print a file.
    Job,
    /// Recover.
    Recover,
    /// Delete a file.
    Files,
    /// A macro.
    Macro,
    /// Reconnect, reload the config.
    Machine,
    /// The file list read (each list read has its own slot: one
    /// waiting never keeps another from being asked).
    ReadFiles,
    /// The macro list read.
    ReadMacros,
    /// The events read.
    ReadEvents,
}

/// What the screens ask the session to send.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// `machine.recover`.
    Recover,
    /// `job.pause`.
    Pause,
    /// `job.resume`.
    Resume,
    /// `job.cancel`.
    Cancel,
    /// `heater.set_target`.
    SetTarget {
        /// The heater's config name.
        heater: String,
        /// °C (0: off).
        target: f64,
    },
    /// `heater.off_all`.
    AllOff,
    /// `machine.jog` of one axis.
    Jog {
        /// The axis.
        axis: Axis,
        /// mm (negative: down, left, retract).
        mm: f64,
    },
    /// `machine.home`.
    Home(Homing),
    /// `machine.disable`.
    MotorsOff,
    /// `gcode_offset.adjust` of Z.
    ZAdjust(f64),
    /// `factors.set`.
    Factors {
        /// Speed factor, percent.
        speed: Option<f64>,
        /// Flow factor, percent.
        flow: Option<f64>,
    },
    /// `fan.set`.
    Fan {
        /// The fan's config name.
        fan: String,
        /// Duty, 0..1.
        duty: f64,
    },
    /// `job.start` of a file.
    Print(String),
    /// `files.delete`.
    Delete(String),
    /// `gcode.run` of a macro, by name, without parameters.
    Macro(String),
    /// `session.reconnect`.
    Reconnect,
    /// `config.reload`.
    Reload,
    /// `files.list` (the daemon's `files` object follows).
    ListFiles,
    /// `macros.list` (answered with [`SessionUi::Macros`]).
    ListMacros,
    /// `log.get` from the oldest kept event, or after `seq` (answered
    /// with [`SessionUi::Events`]).
    Events(Option<u64>),
}

impl Request {
    /// What it is, for a line that says it was refused.
    pub fn label(&self) -> String {
        match self {
            Request::Recover => "Recover".into(),
            Request::Pause => "Pause".into(),
            Request::Resume => "Resume".into(),
            Request::Cancel => "Cancel".into(),
            Request::SetTarget { heater, target } => format!("{heater} target {target:.0}°"),
            Request::AllOff => "All heaters off".into(),
            Request::Jog { axis, mm } => format!("Jog {} {mm:+}", axis.name()),
            Request::Home(Homing::All) => "Home all".into(),
            Request::Home(Homing::Xy) => "Home X and Y".into(),
            Request::Home(Homing::Z) => "Home Z".into(),
            Request::MotorsOff => "Motors off".into(),
            Request::ZAdjust(d) => format!("Z offset {d:+.3}"),
            Request::Factors { speed: Some(s), .. } => format!("Speed {s:.0}%"),
            Request::Factors { flow, .. } => format!("Flow {:.0}%", flow.unwrap_or(0.0)),
            Request::Fan { duty, .. } => format!("Fan {:.0}%", duty * 100.0),
            Request::Print(f) => format!("Print {f}"),
            Request::Delete(f) => format!("Delete {f}"),
            Request::Macro(m) => m.clone(),
            Request::Reconnect => "Reconnect".into(),
            Request::Reload => "Reload the config".into(),
            Request::ListFiles => "The file list".into(),
            Request::ListMacros => "The macro list".into(),
            Request::Events(_) => "The events".into(),
        }
    }

    /// Its slot.
    pub fn slot(&self) -> Slot {
        match self {
            Request::Recover => Slot::Recover,
            Request::Pause | Request::Resume | Request::Cancel => Slot::Job,
            Request::SetTarget { .. } | Request::AllOff => Slot::Heat,
            Request::Jog { .. } | Request::Home(_) | Request::MotorsOff => Slot::Motion,
            Request::ZAdjust(_) => Slot::Offset,
            Request::Factors { .. } => Slot::Factors,
            Request::Fan { .. } => Slot::Fan,
            Request::Print(_) => Slot::Job,
            Request::Delete(_) => Slot::Files,
            Request::Macro(_) => Slot::Macro,
            Request::Reconnect | Request::Reload => Slot::Machine,
            Request::ListFiles => Slot::ReadFiles,
            Request::ListMacros => Slot::ReadMacros,
            Request::Events(_) => Slot::ReadEvents,
        }
    }

    /// The call.
    pub fn call(&self) -> kiseki_api::Call {
        use kiseki_api::Call;
        match self {
            Request::Recover => Call::MachineRecover,
            Request::Pause => Call::JobPause,
            Request::Resume => Call::JobResume,
            Request::Cancel => Call::JobCancel,
            Request::SetTarget { heater, target } => {
                Call::HeaterSetTarget(kiseki_api::HeaterSetTargetParams {
                    heater: heater.clone(),
                    target: *target,
                })
            }
            Request::AllOff => Call::HeaterOffAll,
            Request::Jog { axis, mm } => {
                let mut p = kiseki_api::JogParams {
                    x: None,
                    y: None,
                    z: None,
                    e: None,
                    speed: None,
                };
                *match axis {
                    Axis::X => &mut p.x,
                    Axis::Y => &mut p.y,
                    Axis::Z => &mut p.z,
                    Axis::E => &mut p.e,
                } = Some(*mm);
                Call::MachineJog(p)
            }
            Request::Home(h) => Call::MachineHome(kiseki_api::HomeParams {
                axes: match h {
                    Homing::All => vec![],
                    Homing::Xy => vec!["x".into(), "y".into()],
                    Homing::Z => vec!["z".into()],
                },
            }),
            Request::MotorsOff => Call::MachineDisable,
            Request::ZAdjust(d) => Call::GcodeOffsetAdjust(kiseki_api::GcodeOffsetParams {
                x: None,
                y: None,
                z: Some(*d),
            }),
            Request::Factors { speed, flow } => Call::FactorsSet(kiseki_api::FactorsParams {
                speed: *speed,
                flow: *flow,
            }),
            Request::Fan { fan, duty } => Call::FanSet(kiseki_api::FanSetParams {
                fan: fan.clone(),
                duty: *duty,
            }),
            Request::Print(f) => Call::JobStart(kiseki_api::JobStartParams {
                file: f.clone(),
                run: None,
            }),
            Request::Delete(f) => {
                Call::FilesDelete(kiseki_api::FilesDeleteParams { name: f.clone() })
            }
            Request::Macro(m) => Call::GcodeRun(kiseki_api::GcodeRunParams { line: m.clone() }),
            Request::Reconnect => Call::SessionReconnect,
            Request::Reload => Call::ConfigReload,
            Request::ListFiles => Call::FilesList,
            Request::ListMacros => Call::MacrosList,
            Request::Events(after) => Call::LogGet(kiseki_api::LogGetParams {
                after: *after,
                limit: Some(kiseki_api::LOG_PAGE_MAX),
            }),
        }
    }
}
