// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-probe calibration through the daemon
//! (`docs/eddy-calibration-daemon-proposal.md`): the daemon's view of a
//! calibration session and the conversions to the API types. The machine
//! layer is the truth for whether a session is open; the daemon adds the
//! session id and jog count of the stale-jog rule (section 4) and what the
//! state document shows.

use kiseki_api::{
    EddyBudget, EddyCalibration, EddyLastResult, EddyReading, EddySessionState, EddyState,
    EddySweep,
};
use kiseki_config::eddy_probe::{FreqMap, MapHeight};
use kiseki_machine::{EddyProbeMeasurement, EddyProbeSessionInfo};
use std::time::Instant;

/// Session ids stay below 2^53: exact in a JavaScript number.
pub(crate) const SESSION_ID_MASK: u64 = (1 << 53) - 1;

/// The daemon's part of an open session.
#[derive(Debug, Clone)]
pub(crate) struct EddyOpen {
    pub id: u64,
    /// Jogs and budget resets sent to the machine (refused, failed and
    /// successful alike).
    pub jogs: u32,
    pub started_by: u64,
    /// An `eddy.accept` is running.
    pub sweeping: bool,
    /// When `eddy.start` opened it: a look at the machine older than this
    /// says nothing about it.
    pub opened: Instant,
}

/// What the daemon keeps about calibration (under its own lock; never held
/// across a machine call).
#[derive(Debug, Default)]
pub(crate) struct EddyLive {
    pub session: Option<EddyOpen>,
    pub last_reading: Option<(EddyReading, f64)>,
    pub sweep: Option<EddySweep>,
    pub last_result: Option<EddyLastResult>,
    pub closed: Option<String>,
}

impl EddyLive {
    /// Close the daemon's session (if any) with `why`; returns whether one
    /// was open.
    pub fn close(&mut self, why: impl Into<String>) -> bool {
        self.sweep = None;
        if self.session.take().is_some() {
            self.closed = Some(why.into());
            true
        } else {
            false
        }
    }

    /// Whether `(id, jogs)` names the open session as it is now (and no
    /// sweep runs).
    pub fn current(&self, id: u64, jogs: u32) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.id == id && s.jogs == jogs && !s.sweeping)
    }

    /// Whether `view` (an `eddy.reset-jog`'s `session`/`jogs`; `None`: no
    /// session was open) is the daemon's view now: the same open session
    /// with the same count and no sweep, or no session on both sides.
    pub fn view_current(&self, view: Option<(u64, u32)>) -> bool {
        match (view, &self.session) {
            (None, None) => true,
            (Some((id, jogs)), Some(_)) => self.current(id, jogs),
            _ => false,
        }
    }

    /// Why `view` is stale (for the `stale` answer).
    pub fn view_stale_reason(&self, method: &str, view: Option<(u64, u32)>) -> String {
        match (view, &self.session) {
            (None, Some(s)) => format!(
                "{method}: calibration session {} is open now (this request was built with none); read the state again, nothing changed",
                s.id
            ),
            (Some((id, jogs)), _) => self.stale_reason(method, id, jogs),
            (None, None) => format!("{method}: read the state again"),
        }
    }

    /// Count a jog or reset in the open session (before the machine call:
    /// whatever the machine does with it, a view from before is stale).
    /// `None` when no session is open or the count is at its end (never
    /// wraps, so a stale count can never come round again).
    pub fn count(&mut self) -> Option<u32> {
        let o = self.session.as_mut()?;
        o.jogs = o.jogs.checked_add(1)?;
        Some(o.jogs)
    }

    /// Why `(id, jogs)` is stale (for the `stale` answer).
    pub fn stale_reason(&self, method: &str, id: u64, jogs: u32) -> String {
        match &self.session {
            None => format!(
                "{method}: no calibration session is open{} (session {id} has ended); read the state again",
                self.closed
                    .as_ref()
                    .map_or(String::new(), |c| format!(" (last closed: {c})"))
            ),
            Some(s) if s.sweeping => format!("{method}: the session is sweeping (eddy.accept)"),
            Some(s) if s.id != id => {
                format!("{method}: session {id} is not the open session; read the state again")
            }
            Some(s) => format!(
                "{method}: jog count {jogs} is not the session's {} (another jog ran since this view); read the state again, nothing moved",
                s.jogs
            ),
        }
    }

    /// The state document's `eddy` object.
    pub fn state(&self, info: &EddyProbeSessionInfo) -> EddyState {
        EddyState {
            name: info.name.clone(),
            problem: info.ready.clone().err(),
            calibrated: info.calibration.as_ref().ok().map(calibration),
            uncalibrated: info.calibration.clone().err(),
            session: self.session.as_ref().map(|s| EddySessionState {
                id: s.id,
                jogs: s.jogs,
                started_by: s.started_by,
                step: if s.sweeping { "sweeping" } else { "open" }.into(),
            }),
            budget: budget(info),
            last_reading: self.last_reading.as_ref().map(|r| r.0.clone()),
            last_reading_t_s: self.last_reading.as_ref().map(|r| r.1),
            sweep: self.sweep,
            last_result: self.last_result.clone(),
            closed: self.closed.clone(),
        }
    }
}

/// The jog budget of `info`.
pub(crate) fn budget(info: &EddyProbeSessionInfo) -> EddyBudget {
    EddyBudget {
        down: info.jog.down,
        up: info.jog.up,
        max_descent: info.max_descent,
    }
}

/// A calibration map's summary.
pub(crate) fn calibration(m: &FreqMap) -> EddyCalibration {
    EddyCalibration {
        points: m.points.len() as u32,
        range_mm: [m.h_lo, m.h_hi],
        freq_hz: [m.f_lo, m.f_hi],
        rms_mm: m.rms,
        max_residual_mm: m.max_residual,
    }
}

/// A reading.
pub(crate) fn reading(m: &EddyProbeMeasurement) -> EddyReading {
    let (at, height_mm) = match m.height {
        _ if m.far > 0 => ("far", None),
        Some(MapHeight::Height(h)) => ("height", Some(h)),
        Some(MapHeight::BelowRange) => ("below", None),
        Some(MapHeight::AboveRange) => ("above", None),
        None => ("uncalibrated", None),
    };
    EddyReading {
        freq_hz: m.freq,
        std_hz: m.freq_std,
        samples: m.samples as u32,
        errors: m.errors as u32,
        far: m.far as u32,
        at: at.into(),
        height_mm,
        text: m.to_string(),
    }
}
