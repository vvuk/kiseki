// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Eddy-probe calibration through the daemon
//!: the daemon's view of a
//! calibration session and the conversions to the API types. The machine
//! layer is the truth for whether a session is open; the daemon adds the
//! session id `eddy.accept` names and what the state document shows. Z is
//! brought to the bed by `machine.force_move` (user decision 2026-12-02).

use kiseki_api::{
    EddyCalibration, EddyCorrection, EddyLastResult, EddyPolls, EddyReading, EddySensitivity,
    EddySessionState, EddyState, EddySweep, EddyTap, EddyTapHomed,
};
use kiseki_config::eddy_probe::{FreqMap, MapHeight};
use kiseki_machine::{EddyProbeMeasurement, EddyProbeSessionInfo};
use std::time::Instant;

/// `eddy.status` advice when the reading is far (amplitude-high): the
/// standalone `eddy-probe` printed the same.
pub(crate) const FAR_ADVICE: &str = "  Before homing Z, hold the nozzle a few mm above the bed and check that a numeric height appears here.";

/// The device's poll timing as an API value.
pub(crate) fn polls(p: &kiseki_proto::EddyProbeStats) -> EddyPolls {
    EddyPolls {
        polls: p.polls,
        poll_min_us: p.poll_min_us.into(),
        poll_typical_us: p.poll_typical_us.into(),
        poll_max_us: p.poll_max_us.into(),
        interval_max_us: p.interval_max_us.into(),
    }
}

/// The `eddy.status` line of the poll timing (the standalone
/// `eddy-probe`'s text, the window now starting at the last `eddy status`).
pub(crate) fn polls_line(p: &kiseki_proto::EddyProbeStats) -> String {
    if p.polls > 0 {
        format!(
            "  eddy probe polls with data since the previous `eddy status` by any client: {}, each {}..{} us (typical {} us), longest interval between polls {} us",
            p.polls, p.poll_min_us, p.poll_max_us, p.poll_typical_us, p.interval_max_us
        )
    } else {
        "  eddy probe polls with data: none measured (simulator, or no conversion)".into()
    }
}

/// Session ids stay below 2^53: exact in a JavaScript number.
pub(crate) const SESSION_ID_MASK: u64 = (1 << 53) - 1;

/// The daemon's part of an open session.
#[derive(Debug, Clone)]
pub(crate) struct EddyOpen {
    pub id: u64,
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
    /// The last `eddy.sensitivity` with a result.
    pub measured: Option<EddySensitivity>,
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

    /// The state document's `eddy` object.
    pub fn state(&self, info: &EddyProbeSessionInfo) -> EddyState {
        EddyState {
            name: info.name.clone(),
            problem: info.ready.clone().err(),
            calibrated: info.calibration.as_ref().ok().map(calibration),
            uncalibrated: info.calibration.clone().err(),
            correction: info.correction.map(|c| EddyCorrection {
                at_mm: c.at(),
                offset_mm: c.offset(),
                scale: c.scale(),
            }),
            tap: info.tap.map(|t| EddyTap {
                sensitivity_hz: t.sensitivity,
                adjust_mm: t.adjust,
                homed: info.tap_homed.as_ref().map(homed),
                measured: self.measured.clone(),
            }),
            session: self.session.as_ref().map(|s| EddySessionState {
                id: s.id,
                started_by: s.started_by,
                step: if s.sweeping { "sweeping" } else { "open" }.into(),
            }),
            last_reading: self.last_reading.as_ref().map(|r| r.0.clone()),
            last_reading_t_s: self.last_reading.as_ref().map(|r| r.1),
            sweep: self.sweep,
            last_result: self.last_result.clone(),
            closed: self.closed.clone(),
        }
    }
}

fn homed(p: &kiseki_machine::TapPoint) -> EddyTapHomed {
    EddyTapHomed {
        x: p.at.0,
        y: p.at.1,
        z: p.z,
        spread: p.spread,
        samples: p.used.len() as u32,
        taps: p.taps.len() as u32,
        pressed: p.taps.iter().map(|t| t.pressed).fold(0.0, f64::max),
    }
}

/// The `eddy.status` lines of the tap.
pub(crate) fn tap_lines(e: &EddyState) -> Vec<String> {
    let Some(t) = &e.tap else {
        return Vec::new();
    };
    let mut out = vec![format!(
        "  tap: sensitivity {} Hz, adjust {:.4} mm",
        t.sensitivity_hz, t.adjust_mm
    )];
    if let Some(h) = &t.homed {
        out.push(format!(
            "  Z last homed by tap at X{:.2} Y{:.2}: {} of {} taps within {:.4} mm, pressed at most {:.3} mm; the bed was {:+.4} mm from the Z 0 before",
            h.x, h.y, h.samples, h.taps, h.spread, h.pressed, h.z
        ));
    }
    out
}

/// What `eddy.sensitivity` found.
pub(crate) fn sensitivity(r: &kiseki_machine::TapSensitivity) -> EddySensitivity {
    EddySensitivity {
        lowest_hz: r.found.range.0,
        highest_hz: r.found.range.1,
        recommended_hz: r.found.recommended,
        press_mm: r.found.press.0,
        press_max_mm: r.found.press.1,
        touches: r.touches as u32,
        above_bed: r.free as u32,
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

/// A reading; `corrected`: its height with the correction of a homing tap.
pub(crate) fn reading(m: &EddyProbeMeasurement, corrected: Option<f64>) -> EddyReading {
    let (at, height_mm) = match m.height {
        _ if m.far > 0 => ("far", None),
        Some(MapHeight::Height(h)) => ("height", Some(corrected.unwrap_or(h))),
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
        text: reading_text(m, corrected),
    }
}

/// A reading in words: the calibration's height, then the corrected one.
pub(crate) fn reading_text(m: &EddyProbeMeasurement, corrected: Option<f64>) -> String {
    match corrected {
        Some(h) => format!("{m}; corrected {h:.4} mm"),
        None => m.to_string(),
    }
}
