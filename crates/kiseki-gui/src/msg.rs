// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the touch thread and the session thread tell the screens. Plain
//! data: the threads never touch Slint; the loop's thread applies each
//! message ([`crate::view`]).
#![forbid(unsafe_code)]

use kiseki_api::{EstopResult, StateDoc};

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
    /// A request the screens made was refused, or could not be sent.
    Refused {
        /// What was asked ("Recover").
        what: String,
        /// The daemon's answer, or why it was not sent.
        why: String,
    },
}

/// What the screens ask the session to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// `machine.recover`.
    Recover,
    /// `job.pause`.
    Pause,
    /// `job.resume`.
    Resume,
}

impl Request {
    /// The name on the button.
    pub fn label(self) -> &'static str {
        match self {
            Request::Recover => "Recover",
            Request::Pause => "Pause",
            Request::Resume => "Resume",
        }
    }

    /// The call.
    pub fn call(self) -> kiseki_api::Call {
        match self {
            Request::Recover => kiseki_api::Call::MachineRecover,
            Request::Pause => kiseki_api::Call::JobPause,
            Request::Resume => kiseki_api::Call::JobResume,
        }
    }
}
