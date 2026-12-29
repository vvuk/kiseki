// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the touch thread and the session thread tell the screens. Plain
//! data: the threads never touch Slint; the loop's thread applies each
//! message ([`crate::view`]).
#![forbid(unsafe_code)]

use kiseki_api::objects::{CapabilitiesObj, Capability, LevelBy, ShaperObj};
use kiseki_api::{
    EstopResult, Event, FileInfo, HeaterApplyResult, HeaterCalibrateMethod, HeaterCalibrateResult,
    HeaterGains, HeaterLastResult, MacroInfo, MeshState, ResonanceLastResult, StateDoc,
};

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
    /// A progress event of a long operation (any client's): its name
    /// (`bed-mesh`, `z-tilt`, `quad-gantry-level`, `heater-calibrate`,
    /// `resonance`) and line.
    Progress {
        /// The operation.
        op: String,
        /// The event's text.
        line: String,
    },
    /// The last resonance measurement of each axis (`resonance.last`).
    Resonance(Box<ResonanceLastResult>),
    /// The result of a heater calibration run from here
    /// (`heater.calibrate`).
    HeaterFit(Box<HeaterCalibrateResult>),
    /// The last calibration of each heater (`heater.last`).
    HeaterLast(Box<HeaterLastResult>),
    /// The daemon has no `heater.last`: it keeps no results.
    NoHeaterLast,
    /// A command was refused because the nozzle may rest on the bed
    /// (`ApiError::nozzle_on_bed`): Z is lifted before anything homes.
    NozzleOnBed,
    /// Z was lifted off the bed, or homed, from here.
    OffBed,
    /// Another set of a PID calibration's gains is in use
    /// (`heater.apply`).
    HeaterApplied(Box<HeaterApplyResult>),
    /// A line for the notice that is no refusal (an apply that set
    /// another shaper than the one shown).
    Said {
        /// The line.
        text: String,
        /// Its detail.
        detail: String,
    },
    /// What a calibration that ran from this display printed at its end
    /// (`gcode.run` of the mesh or Z levelling): its label and lines.
    Output {
        /// What ran.
        what: String,
        /// Its lines.
        lines: Vec<String>,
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
    /// Every toolhead's heater (config names): never taken for the bed.
    pub tool_heaters: Vec<String>,
    /// The print files, by name, as the daemon last listed them (`None`:
    /// not listed yet).
    pub files: Option<Vec<FileInfo>>,
    /// The daemon's version.
    pub daemon: Option<String>,
    /// The printer config: its file and whether it loaded.
    pub config: Option<(String, bool)>,
    /// The devices: name, board, why its link failed (`None`: up).
    pub devices: Vec<(String, String, Option<String>)>,
    /// The bed mesh held (`mesh` object).
    pub mesh: Option<MeshState>,
    /// The config has a load cell that probes (a `probe` object of kind
    /// `load_cell`).
    pub load_cell: bool,
    /// The eddy probe's last probed point (`probes.<name>.last`).
    pub eddy_last: Option<kiseki_api::objects::ProbeLast>,
    /// The input shaper in force (`shaper` object).
    pub shaper: Option<ShaperObj>,
    /// What the printer can do (`capabilities` object). `None`: the
    /// daemon serves none (an older one); a field of it `None`: the
    /// config does not load. Neither counts as "not available".
    pub capabilities: Option<CapabilitiesObj>,
}

impl Extra {
    /// Why the procedure `of` picks from the capabilities is not
    /// available (`None`: it is, or the daemon does not say).
    pub fn unavailable(
        &self,
        of: impl Fn(&CapabilitiesObj) -> &Option<Capability>,
    ) -> Option<String> {
        let c = of(self.capabilities.as_ref()?).as_ref()?;
        (!c.available).then(|| {
            c.reason
                .clone()
                .unwrap_or_else(|| "The printer config does not allow it.".to_string())
        })
    }

    /// What "Level Z" runs, and why it is not available (`None` as for
    /// [`Extra::unavailable`]).
    pub fn level_z(&self) -> (LevelBy, Option<String>) {
        self.capabilities
            .as_ref()
            .map_or((LevelBy::ZTilt, None), CapabilitiesObj::level_z)
    }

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
    /// Its letter.
    pub fn name(self) -> &'static str {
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
    /// A calibration started from this display (mesh, Z levelling,
    /// resonance, heater, load cell, the eddy session's steps): one at a
    /// time.
    Calib,
    /// `machine.abort`, `eddy.abort`: never waits behind a calibration.
    Abort,
    /// The last resonance results read.
    ReadResonance,
    /// The last heater calibrations read.
    ReadHeaters,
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
    /// `gcode.run` of a calibration command (`BED_MESH_CALIBRATE`,
    /// `BED_MESH_CLEAR`, `Z_TILT_ADJUST`, `QUAD_GANTRY_LEVEL`, `LOAD_CELL_READ`,
    /// `LOAD_CELL_CALIBRATE_DELAY`); `label` names it.
    Calibrate {
        /// The line.
        line: String,
        /// What it is, for people.
        label: String,
    },
    /// `resonance.measure` of one axis.
    Resonance(Axis),
    /// `resonance.apply` of one axis's shaper, exactly the one shown:
    /// the session reads `resonance.last` first and sends the apply only
    /// when the axis's suggestion there is still this kind at this
    /// frequency (refused otherwise: the measurement changed).
    ApplyShaper {
        /// The axis.
        axis: Axis,
        /// `zv`, `mzv`, `zvd`: sent as the shaper to apply.
        shaper: String,
        /// Hz, as shown.
        frequency: f64,
    },
    /// `resonance.last`.
    ResonanceLast,
    /// `heater.calibrate`.
    HeaterFit {
        /// The heater's config name.
        heater: String,
        /// °C.
        target: f64,
        /// The fitted model or PID.
        method: HeaterCalibrateMethod,
    },
    /// `heater.last`.
    HeaterLast,
    /// `heater.apply`: the other gains of the heater's last PID
    /// calibration.
    HeaterGains {
        /// The heater's config name.
        heater: String,
        /// The set.
        gains: HeaterGains,
    },
    /// `eddy.start`.
    EddyStart,
    /// `eddy.sensitivity`.
    TapMeasure,
    /// `eddy.sensitivity_apply`.
    TapApply,
    /// `eddy.offset_apply`.
    TapOffset,
    /// `eddy.accept` of a session.
    EddyAccept(u64),
    /// `eddy.abort`: ends the open session.
    EddyEnd,
    /// `machine.force_move` of Z, mm (the eddy session's lowering, the
    /// lift off the bed).
    ForceZ(f64),
    /// `machine.abort`.
    Abort,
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
            Request::Calibrate { label, .. } => label.clone(),
            Request::Resonance(a) => format!("Measure {}", a.name()),
            Request::ApplyShaper { axis, .. } => format!("Apply {}", axis.name()),
            Request::ResonanceLast => "The resonance results".into(),
            Request::HeaterFit { heater, target, .. } => {
                format!("Calibrate {heater} at {target:.0}°")
            }
            Request::HeaterLast => "The heater results".into(),
            Request::HeaterGains { heater, .. } => format!("The gains of {heater}"),
            Request::EddyStart => "Start the eddy session".into(),
            Request::TapMeasure => "Measure the sensitivity".into(),
            Request::TapApply => "Use the sensitivity".into(),
            Request::TapOffset => "Save the Z offset".into(),
            Request::EddyAccept(_) => "Accept the height".into(),
            Request::EddyEnd => "End the eddy session".into(),
            Request::ForceZ(d) => format!("Move Z {d:+}"),
            Request::Abort => "Abort".into(),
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
            Request::Calibrate { .. }
            | Request::Resonance(_)
            | Request::ApplyShaper { .. }
            | Request::HeaterFit { .. }
            | Request::HeaterGains { .. }
            | Request::EddyStart
            | Request::TapMeasure
            | Request::TapApply
            | Request::TapOffset
            | Request::EddyAccept(_) => Slot::Calib,
            Request::ForceZ(_) => Slot::Motion,
            Request::EddyEnd | Request::Abort => Slot::Abort,
            Request::ResonanceLast => Slot::ReadResonance,
            Request::HeaterLast => Slot::ReadHeaters,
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
            Request::Calibrate { line, .. } => {
                Call::GcodeRun(kiseki_api::GcodeRunParams { line: line.clone() })
            }
            Request::Resonance(a) => Call::ResonanceMeasure(kiseki_api::ResonanceParams {
                axis: a.name().to_lowercase(),
                ..Default::default()
            }),
            Request::ApplyShaper { axis, shaper, .. } => {
                Call::ResonanceApply(kiseki_api::ResonanceApplyParams {
                    axis: axis.name().to_lowercase(),
                    shaper: Some(shaper.clone()),
                })
            }
            Request::ResonanceLast => Call::ResonanceLast,
            Request::HeaterLast => Call::HeaterLast,
            Request::HeaterGains { heater, gains } => {
                Call::HeaterApply(kiseki_api::HeaterApplyParams {
                    heater: heater.clone(),
                    gains: *gains,
                })
            }
            Request::HeaterFit {
                heater,
                target,
                method,
            } => Call::HeaterCalibrate(kiseki_api::HeaterCalibrateParams {
                heater: heater.clone(),
                target: *target,
                fan: None,
                method: *method,
            }),
            Request::EddyStart => Call::EddyStart,
            Request::TapMeasure => Call::EddySensitivity,
            Request::TapApply => Call::EddySensitivityApply,
            Request::TapOffset => Call::EddyOffsetApply,
            Request::EddyAccept(s) => {
                Call::EddyAccept(kiseki_api::EddyAcceptParams { session: *s })
            }
            Request::EddyEnd => Call::EddyAbort,
            Request::ForceZ(d) => Call::MachineForceMove(kiseki_api::ForceMoveParams {
                z: Some(*d),
                ..Default::default()
            }),
            Request::Abort => Call::MachineAbort,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply names the shaper shown (the daemon's call takes no
    /// frequency: the session checks that beforehand).
    #[test]
    fn apply_sends_the_shaper_shown() {
        let r = Request::ApplyShaper {
            axis: Axis::Y,
            shaper: "zv".into(),
            frequency: 41.0,
        };
        assert_eq!(
            r.call(),
            kiseki_api::Call::ResonanceApply(kiseki_api::ResonanceApplyParams {
                axis: "y".into(),
                shaper: Some("zv".into()),
            })
        );
    }
}
