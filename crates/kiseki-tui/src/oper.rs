// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The long operation under way (TUI stage 3): a bed mesh measurement,
//! Z levelling, a resonance measurement, a heater calibration or the eddy
//! probe's calibration sweep. One at a time: the app starts one when it
//! sends such a request ([`long`]) and refuses a second while it runs; it
//! also follows one another client started, from the daemon's `progress`
//! events. Its progress lines are kept in order; it ends with the answer,
//! with a halt (the state goes halted: "halted", never "still running"),
//! or when the session is lost.

use crate::panel::PanelId;
use kiseki_api::Call;
use std::collections::VecDeque;
use std::time::Instant;

/// Progress lines kept per operation (the oldest go first).
pub const LINES_KEPT: usize = 200;

/// How an operation ended.
#[derive(Debug, Clone, PartialEq)]
pub enum OpEnd {
    /// It finished; what it said (the daemon's output lines).
    Done(Vec<String>),
    /// The daemon refused it or it failed (an abort included): why.
    Failed(String),
    /// The machine halted while it ran (the emergency stop, a fault).
    Halted(String),
    /// The session was lost while it ran: the daemon may still run it.
    Lost(String),
}

/// A long operation, ours or another client's.
#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    /// The panel it belongs to (where it is shown on the Calibrate tab).
    pub panel: PanelId,
    /// What it is, for people (`calibrate hotend at 210 °C`).
    pub what: String,
    /// The daemon's progress name of it (`bed-mesh`, `z-tilt`,
    /// `resonance`, `heater-calibrate`); `None`: it has none (the eddy
    /// sweep: its progress is in `calibration.eddy`).
    pub name: Option<String>,
    /// Our request's tag; `None`: another client started it.
    pub tag: Option<u64>,
    /// When it started (the TUI's clock).
    pub started: Instant,
    /// The daemon's progress lines, in order (daemon text as it came).
    pub lines: VecDeque<String>,
    /// The daemon was seen running a command since it started.
    pub seen_running: bool,
    /// How and when it ended (`None`: it runs).
    pub end: Option<(Instant, OpEnd)>,
}

impl Op {
    /// It runs still.
    pub fn running(&self) -> bool {
        self.end.is_none()
    }

    /// Its phase, for people: sent, running (with the line count), or how
    /// it ended.
    pub fn phase(&self) -> String {
        match &self.end {
            None if self.lines.is_empty() && !self.seen_running => {
                "sent, waiting for the daemon".into()
            }
            None => "running".into(),
            Some((_, OpEnd::Done(_))) => "done".into(),
            Some((_, OpEnd::Failed(_))) => "ended without a result".into(),
            Some((_, OpEnd::Halted(_))) => "halted".into(),
            Some((_, OpEnd::Lost(_))) => "connection lost".into(),
        }
    }

    /// The newest line to show: the end's text once ended, else the last
    /// progress line.
    pub fn last(&self) -> Option<String> {
        match &self.end {
            Some((_, OpEnd::Done(l))) => l.last().cloned().or_else(|| Some("done".into())),
            Some((_, OpEnd::Failed(w) | OpEnd::Halted(w) | OpEnd::Lost(w))) => Some(w.clone()),
            None => self.lines.back().cloned(),
        }
    }

    /// Elapsed seconds at `now` (to its end once ended).
    pub fn elapsed(&self, now: Instant) -> f64 {
        let to = self.end.as_ref().map_or(now, |e| e.0);
        to.saturating_duration_since(self.started).as_secs_f64()
    }

    /// A progress line of the daemon (text after its `name: ` prefix).
    pub fn push(&mut self, line: &str) {
        let l = self
            .name
            .as_deref()
            .and_then(|n| line.strip_prefix(n))
            .and_then(|r| r.strip_prefix(": "))
            .unwrap_or(line);
        self.lines.push_back(l.to_string());
        while self.lines.len() > LINES_KEPT {
            self.lines.pop_front();
        }
    }

    /// End it now (once: a later end is ignored).
    pub fn finish(&mut self, at: Instant, e: OpEnd) {
        if self.end.is_none() {
            self.end = Some((at, e));
        }
    }
}

/// What a long request is: its panel, its words, its progress name.
#[derive(Debug, Clone, PartialEq)]
pub struct Long {
    /// The panel.
    pub panel: PanelId,
    /// For people.
    pub what: String,
    /// The daemon's progress name.
    pub name: Option<&'static str>,
}

/// The G-code line of a bed mesh measurement, and of Z levelling.
pub const MESH_LINE: &str = "BED_MESH_CALIBRATE";
/// Z levelling.
pub const TILT_LINE: &str = "Z_TILT_ADJUST";

/// Whether `call` starts a long operation, and which.
pub fn long(call: &Call) -> Option<Long> {
    Some(match call {
        Call::GcodeRun(p) if p.line.trim().eq_ignore_ascii_case(MESH_LINE) => Long {
            panel: PanelId::Mesh,
            what: "measure the bed mesh".into(),
            name: Some("bed-mesh"),
        },
        Call::GcodeRun(p) if p.line.trim().eq_ignore_ascii_case(TILT_LINE) => Long {
            panel: PanelId::Mesh,
            what: "level Z".into(),
            name: Some("z-tilt"),
        },
        Call::ResonanceMeasure(p) => Long {
            panel: PanelId::Shaper,
            what: format!(
                "measure {} resonances",
                crate::panel::clean(&p.axis.to_uppercase())
            ),
            name: Some("resonance"),
        },
        Call::HeaterCalibrate(p) => Long {
            panel: PanelId::Models,
            what: format!(
                "calibrate {} at {} °C",
                crate::panel::clean(&p.heater),
                crate::numbers::show(p.target)
            ),
            name: Some("heater-calibrate"),
        },
        Call::EddyAccept(_) => Long {
            panel: PanelId::Probe,
            what: "eddy calibration sweep".into(),
            name: None,
        },
        _ => return None,
    })
}

/// The panel of another client's operation by its progress name.
pub fn panel_of(name: &str) -> PanelId {
    match name {
        "bed-mesh" | "z-tilt" => PanelId::Mesh,
        "heater-calibrate" => PanelId::Models,
        _ => PanelId::Shaper,
    }
}

/// An operation started now.
pub fn start(l: &Long, tag: Option<u64>, now: Instant) -> Op {
    Op {
        panel: l.panel,
        what: l.what.clone(),
        name: l.name.map(str::to_string),
        tag,
        started: now,
        lines: VecDeque::new(),
        seen_running: false,
        end: None,
    }
}

/// The lines of an answer for people: its `output` strings, else none.
pub fn output(v: &serde_json::Value) -> Vec<String> {
    v.get("output")
        .and_then(|o| o.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|l| l.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kiseki_api::{GcodeRunParams, HeaterCalibrateParams};

    #[test]
    fn long_requests_and_their_lines() {
        let t = kiseki_time::World::new(1).now();
        let mesh = Call::GcodeRun(GcodeRunParams {
            line: "bed_mesh_calibrate".into(),
        });
        assert_eq!(long(&mesh).map(|l| l.panel), Some(PanelId::Mesh));
        assert!(
            long(&Call::GcodeRun(GcodeRunParams {
                line: "BED_MESH_CLEAR".into()
            }))
            .is_none()
        );
        let cal = Call::HeaterCalibrate(HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 210.0,
            fan: None,
        });
        let l = long(&cal).unwrap();
        assert_eq!(l.what, "calibrate hotend at 210 °C");
        let mut o = start(&l, Some(3), t);
        assert_eq!(o.phase(), "sent, waiting for the daemon");
        o.push("heater-calibrate: heating to 210");
        assert_eq!(o.last().as_deref(), Some("heating to 210"));
        assert_eq!(o.phase(), "running");
        for i in 0..(LINES_KEPT + 5) {
            o.push(&format!("line {i}"));
        }
        assert_eq!(o.lines.len(), LINES_KEPT);
        o.finish(t, OpEnd::Halted("emergency stop".into()));
        o.finish(t, OpEnd::Done(vec![]));
        assert_eq!(o.phase(), "halted");
        assert!(!o.running());
    }
}
