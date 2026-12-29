// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The long operation under way (TUI stage 3): a bed mesh measurement,
//! Z levelling, a resonance measurement, a heater calibration or the eddy
//! probe's calibration sweep. One at a time: the app starts one when it
//! sends such a request ([`long`]) and refuses a second while it runs; it
//! also follows one another client started, from the daemon's `progress`
//! events. Its progress lines are kept in order.
//!
//! How it ended is said only from facts the TUI has (review of stage 3,
//! finding 1): ours ends by its own request's answer (done; or the
//! daemon's error, "aborted" only when its code is `cancelled`); one
//! another client started ends, when the state shows no command running,
//! as "ended", its result not known here. When the session is lost while
//! ours is unanswered, its answer can no longer come: it is kept as
//! started here before the connection dropped ([`Op::dropped`]), may still
//! run on the printer, and ends like another client's, from the state. A
//! halt the state shows while it runs is said beside that, never in place
//! of the answer's reason.

use crate::panel::PanelId;
use kiseki_api::objects::LevelBy;
use kiseki_api::{Call, ErrorCode};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// The next operation's [`Op::id`].
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Progress lines kept per operation (the oldest go first).
pub const LINES_KEPT: usize = 200;

/// How an operation ended.
#[derive(Debug, Clone, PartialEq)]
pub enum OpEnd {
    /// Our request was answered with success: what it said (the daemon's
    /// output lines).
    Done(Vec<String>),
    /// Our request was answered with an error: its code and its text,
    /// unchanged.
    Failed {
        /// The daemon's error code.
        code: ErrorCode,
        /// The daemon's text (`code: message`).
        why: String,
    },
    /// Another client's operation (or ours whose answer was lost with
    /// the connection) stopped running: its result is not known here.
    Ended,
}

/// A long operation, ours or another client's.
#[derive(Debug, Clone, PartialEq)]
pub struct Op {
    /// This operation among all of this run of the TUI (the key run that
    /// aborted it is bound to it).
    pub id: u64,
    /// The panel it belongs to (where it is shown on the Calibrate tab).
    pub panel: PanelId,
    /// What it is, for people (`calibrate hotend at 210 °C`).
    pub what: String,
    /// The daemon's progress name of it (`bed-mesh`, `z-tilt`,
    /// `quad-gantry-level`, `resonance`, `heater-calibrate`); `None`: it
    /// has none (the eddy sweep: its progress is in `calibration.eddy`).
    pub name: Option<String>,
    /// Our request's tag; `None`: another client started it.
    pub tag: Option<u64>,
    /// Our request's method (`None`: another client's).
    pub method: Option<&'static str>,
    /// The heater and target of a heater calibration of ours.
    pub heater: Option<(String, f64)>,
    /// When it started (the TUI's clock).
    pub started: Instant,
    /// The daemon's progress lines, in order (daemon text as it came).
    pub lines: VecDeque<String>,
    /// The daemon was seen running it (ours: its method; another
    /// client's: any command) since it started (a dropped one: since the
    /// drop).
    pub seen_running: bool,
    /// Ours, and the session was lost before its answer: its answer can
    /// no longer come ([`Op::tag`] is `None`, [`Op::method`] kept). It may
    /// still run on the printer, perhaps another client's run now; it ends
    /// from the state as another client's does.
    pub dropped: bool,
    /// A dropped one: a session came up since the drop (its first live
    /// state is newer than the drop).
    pub renewed: bool,
    /// An abort of ours for it was answered by the daemon: no further
    /// abort goes out for it.
    pub abort_answered: bool,
    /// The objects' sequence number when it started: another client's
    /// ends only on a state newer than its first line.
    pub seq_at: u64,
    /// The state said halted while it ran: the reason.
    pub halted: Option<String>,
    /// How and when it ended (`None`: it runs).
    pub end: Option<(Instant, OpEnd)>,
}

impl Op {
    /// It runs still.
    pub fn running(&self) -> bool {
        self.end.is_none()
    }

    /// Ours, unanswered, and the connection was lost: no answer comes now.
    /// It stays running (the daemon may still run it) until the state or
    /// a later line shows nothing running, or it is aborted.
    pub fn drop_answer(&mut self, seq: u64) {
        if self.running() && self.ours() {
            self.tag = None;
            self.dropped = true;
            self.renewed = false;
            self.seen_running = false;
            self.seq_at = seq;
        }
    }

    /// What a dropped one says until it is seen running again.
    pub fn lost_text(&self) -> String {
        format!(
            "connection lost during {}: it may still be running on the printer",
            crate::panel::clean(&self.what)
        )
    }

    /// This TUI started it.
    pub fn ours(&self) -> bool {
        self.tag.is_some()
    }

    /// An abort of it halts the machine (the daemon's design: a mesh
    /// measurement or a Z levelling aborted faults the machine; a recover
    /// and homing are needed after).
    pub fn abort_halts(&self) -> bool {
        abort_halts(self.name.as_deref())
    }

    /// Its phase, for people: sent, running, or how it ended; a halt the
    /// state showed is added.
    pub fn phase(&self) -> String {
        let base = match &self.end {
            None if self.dropped && self.halted.is_some() => {
                return "halted (started here before the connection dropped)".into();
            }
            None if self.dropped && self.abort_answered => {
                return "abort sent (started here before the connection dropped)".into();
            }
            None if self.dropped && !self.seen_running => return "connection lost".into(),
            None if self.dropped => {
                return "running (started here before the connection dropped; result not known here)"
                    .into();
            }
            None if self.halted.is_some() && self.ours() => {
                return "halted, waiting for its answer".into();
            }
            None if self.halted.is_some() => return "halted (started by another client)".into(),
            None if self.ours() && self.lines.is_empty() && !self.seen_running => {
                return "sent, waiting for the daemon".into();
            }
            None if self.ours() => return "running".into(),
            None => return "running (started by another client)".into(),
            Some((_, OpEnd::Done(_))) => "done",
            Some((
                _,
                OpEnd::Failed {
                    code: ErrorCode::Cancelled,
                    ..
                },
            )) => "aborted",
            Some((
                _,
                OpEnd::Failed {
                    code: ErrorCode::Fault,
                    ..
                },
            )) => "failed: the machine faulted",
            Some((_, OpEnd::Failed { .. })) => "failed",
            Some((_, OpEnd::Ended)) if self.dropped => {
                "ended (started here before the connection dropped; result not known here)"
            }
            Some((_, OpEnd::Ended)) => "ended (started by another client; result not known here)",
        };
        match &self.halted {
            Some(_) => format!("{base} · machine halted"),
            None => base.into(),
        }
    }

    /// The newest line to show: the answer's text once ended (the last
    /// progress line for another client's), else the last progress line.
    pub fn last(&self) -> Option<String> {
        match &self.end {
            Some((_, OpEnd::Done(l))) => l.last().cloned().or_else(|| Some("done".into())),
            Some((_, OpEnd::Failed { why, .. })) => Some(why.clone()),
            None if self.dropped && !self.seen_running => Some(self.lost_text()),
            Some((_, OpEnd::Ended)) | None => self.lines.back().cloned(),
        }
    }

    /// Elapsed seconds at `now` (to its end once ended).
    pub fn elapsed(&self, now: Instant) -> f64 {
        let to = self.end.as_ref().map_or(now, |e| e.0);
        to.saturating_duration_since(self.started).as_secs_f64()
    }

    /// `line` without the operation's `name: ` prefixes (the daemon names
    /// the operation, and its output may again).
    pub fn bare<'a>(&self, line: &'a str) -> &'a str {
        let mut l = line;
        while let Some(r) = self
            .name
            .as_deref()
            .and_then(|n| l.strip_prefix(n))
            .and_then(|r| r.strip_prefix(": "))
        {
            l = r;
        }
        l
    }

    /// A progress line of the daemon (text after its `name: ` prefix).
    pub fn push(&mut self, line: &str) {
        let l = self.bare(line).to_string();
        self.lines.push_back(l);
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

    /// The state says halted while it runs: noted once, with the reason.
    pub fn halt(&mut self, why: &str) {
        if self.running() && self.halted.is_none() {
            self.halted = Some(why.to_string());
        }
    }
}

/// An abort of the operation of progress name `name` halts the machine.
pub fn abort_halts(name: Option<&str>) -> bool {
    matches!(
        name,
        Some("bed-mesh" | "z-tilt" | "quad-gantry-level" | CELL_DELAY | TAP_HOME | SENSITIVITY)
    )
}

/// The quit question while ours runs: what goes on without this screen,
/// and how to end it first.
pub fn quit_text(o: &Op) -> String {
    let (it, and) = match o.name.as_deref() {
        Some("heater-calibrate") => ("The heater calibration", "the heater stays on"),
        Some("bed-mesh") => ("The bed mesh measure", "the toolhead keeps moving"),
        Some("z-tilt" | "quad-gantry-level") => ("Z levelling", "the toolhead keeps moving"),
        Some(CELL_READ) => ("The load cell read", "nothing moves"),
        Some(CELL_DELAY) => (
            "The load cell's delay measure",
            "the nozzle keeps touching the bed",
        ),
        Some(TAP_HOME) => ("Homing Z by tap", "the nozzle keeps touching the bed"),
        Some(SENSITIVITY) => (
            "The sensitivity measure",
            "the nozzle keeps touching the bed",
        ),
        Some("resonance") => ("The resonance measure", "the toolhead keeps shaking"),
        _ => ("The eddy calibration sweep", "the toolhead keeps moving"),
    };
    format!("Quit? {it} keeps running on the printer and {and}; abort it first with Ctrl-C.")
}

/// What an abort label adds for an operation whose abort halts the
/// machine.
pub const HALTS: &str = " (halts the machine: recover and home after)";
/// The same for a tap, which may leave the nozzle on the bed.
pub const HALTS_TAP: &str =
    " (halts the machine: recover, then home all axes, or raise Z first if its hop is 0)";

/// What a long request is: its panel, its words, its progress name.
#[derive(Debug, Clone, PartialEq)]
pub struct Long {
    /// The panel.
    pub panel: PanelId,
    /// For people.
    pub what: String,
    /// The daemon's progress name.
    pub name: Option<&'static str>,
    /// A heater calibration's heater and target.
    pub heater: Option<(String, f64)>,
}

/// The G-code line of a bed mesh measurement.
pub const MESH_LINE: &str = "BED_MESH_CALIBRATE";

/// The G-code lines of the load cell's tool: 10 s of readings, and the
/// delay measured.
pub const CELL_READ_LINE: &str = "LOAD_CELL_READ SECONDS=10";
/// The delay.
pub const CELL_DELAY_LINE: &str = "LOAD_CELL_CALIBRATE_DELAY";
/// Their names here (the daemon sends no progress of either).
pub const CELL_READ: &str = "load-cell-read";
/// The delay's.
pub const CELL_DELAY: &str = "load-cell-delay";

/// The G-code line that homes Z by touching the bed with the nozzle.
pub const TAP_HOME_LINE: &str = "HOME_AXIS Z METHOD=tap";
/// Its name here (the daemon sends no progress of it).
pub const TAP_HOME: &str = "home-tap";
/// The progress name of `eddy.sensitivity`.
pub const SENSITIVITY: &str = "eddy-sensitivity";

/// Whether `call` starts a long operation, and which.
pub fn long(call: &Call) -> Option<Long> {
    Some(match call {
        Call::GcodeRun(p) if p.line.trim().eq_ignore_ascii_case(MESH_LINE) => Long {
            panel: PanelId::Mesh,
            what: "measure the bed mesh".into(),
            name: Some("bed-mesh"),
            heater: None,
        },
        Call::GcodeRun(p) if LevelBy::of_line(&p.line).is_some() => Long {
            panel: PanelId::Mesh,
            what: "level Z".into(),
            name: LevelBy::of_line(&p.line).map(LevelBy::op),
            heater: None,
        },
        Call::GcodeRun(p) if p.line.trim().eq_ignore_ascii_case(CELL_READ_LINE) => Long {
            panel: PanelId::LoadCell,
            what: "read the load cell".into(),
            name: Some(CELL_READ),
            heater: None,
        },
        Call::GcodeRun(p) if p.line.trim().eq_ignore_ascii_case(CELL_DELAY_LINE) => Long {
            panel: PanelId::LoadCell,
            what: "measure the load cell's delay".into(),
            name: Some(CELL_DELAY),
            heater: None,
        },
        Call::GcodeRun(p) if p.line.trim().eq_ignore_ascii_case(TAP_HOME_LINE) => Long {
            panel: PanelId::Probe,
            what: "home Z by tap".into(),
            name: Some(TAP_HOME),
            heater: None,
        },
        Call::EddySensitivity => Long {
            panel: PanelId::Probe,
            what: "measure the tap's sensitivity".into(),
            name: Some(SENSITIVITY),
            heater: None,
        },
        Call::ResonanceMeasure(p) => Long {
            panel: PanelId::Shaper,
            what: format!(
                "measure {} resonances",
                crate::panel::clean(&p.axis.to_uppercase())
            ),
            name: Some("resonance"),
            heater: None,
        },
        Call::HeaterCalibrate(p) => Long {
            panel: PanelId::Models,
            what: format!(
                "calibrate {} at {} °C{}",
                crate::panel::clean(&p.heater),
                crate::numbers::show(p.target),
                match p.method {
                    kiseki_api::HeaterCalibrateMethod::Pid => " (PID)",
                    kiseki_api::HeaterCalibrateMethod::Model => "",
                }
            ),
            name: Some("heater-calibrate"),
            heater: Some((p.heater.clone(), p.target)),
        },
        Call::EddyAccept(_) => Long {
            panel: PanelId::Probe,
            what: "eddy calibration sweep".into(),
            name: None,
            heater: None,
        },
        _ => return None,
    })
}

/// The panel of another client's operation by its progress name.
pub fn panel_of(name: &str) -> PanelId {
    match name {
        "bed-mesh" | "z-tilt" | "quad-gantry-level" => PanelId::Mesh,
        "heater-calibrate" => PanelId::Models,
        SENSITIVITY => PanelId::Probe,
        _ => PanelId::Shaper,
    }
}

/// An operation started now (ours: `tag` and `method` given).
pub fn start(l: &Long, tag: Option<u64>, now: Instant) -> Op {
    Op {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        panel: l.panel,
        what: l.what.clone(),
        name: l.name.map(str::to_string),
        tag,
        method: None,
        heater: l.heater.clone(),
        started: now,
        lines: VecDeque::new(),
        seen_running: false,
        dropped: false,
        renewed: false,
        abort_answered: false,
        seq_at: 0,
        halted: None,
        end: None,
    }
}

/// Our operation of `call`, sent now as request `tag`.
pub fn ours(call: &Call, tag: u64, now: Instant) -> Option<Op> {
    let l = long(call)?;
    let mut o = start(&l, Some(tag), now);
    o.method = Some(call.method());
    Some(o)
}

/// Another client's operation of progress name `name`, first seen now
/// (its first line `line`) with the objects at `seq`.
pub fn foreign(name: &str, line: &str, seq: u64, now: Instant) -> Op {
    let l = Long {
        panel: panel_of(name),
        what: name.to_string(),
        name: None,
        heater: None,
    };
    let mut o = start(&l, None, now);
    o.name = Some(name.to_string());
    o.seq_at = seq;
    o.push(line);
    o
}

/// The operation the daemon's running command `method` is, for the
/// methods that name one.
pub fn of_method(method: &str) -> Option<Long> {
    let (panel, what, name) = match method {
        "heater.calibrate" => (
            PanelId::Models,
            "heater-calibrate",
            Some("heater-calibrate"),
        ),
        "resonance.measure" => (PanelId::Shaper, "resonance", Some("resonance")),
        "eddy.accept" => (PanelId::Probe, "eddy calibration sweep", None),
        "eddy.sensitivity" => (
            PanelId::Probe,
            "measure the tap's sensitivity",
            Some(SENSITIVITY),
        ),
        _ => return None,
    };
    Some(Long {
        panel,
        what: what.into(),
        name,
        heater: None,
    })
}

/// Another client's operation known from the state alone (`method` runs),
/// with the objects at `seq`.
pub fn seen(method: &str, seq: u64, now: Instant) -> Option<Op> {
    let mut o = start(&of_method(method)?, None, now);
    o.seen_running = true;
    o.seq_at = seq;
    Some(o)
}

/// The lines of an answer for people: its `output` strings (a G-code
/// line's whole output is one string of several lines), else none.
pub fn output(v: &serde_json::Value) -> Vec<String> {
    v.get("output")
        .and_then(|o| o.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|l| l.as_str())
                .flat_map(|l| l.lines().map(str::to_string))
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
            method: kiseki_api::HeaterCalibrateMethod::Model,
        });
        let l = long(&cal).unwrap();
        assert_eq!(l.what, "calibrate hotend at 210 °C");
        let mut o = ours(&cal, 3, t).unwrap();
        assert_eq!(o.method, Some("heater.calibrate"));
        assert_eq!(o.heater, Some(("hotend".into(), 210.0)));
        assert_eq!(o.phase(), "sent, waiting for the daemon");
        o.push("heater-calibrate: heating to 210");
        assert_eq!(o.last().as_deref(), Some("heating to 210"));
        assert_eq!(o.phase(), "running");
        for i in 0..(LINES_KEPT + 5) {
            o.push(&format!("line {i}"));
        }
        assert_eq!(o.lines.len(), LINES_KEPT);
        // A halt the state shows is said beside the answer, which still
        // ends it (with its reason kept).
        o.halt("emergency stop");
        assert_eq!(o.phase(), "halted, waiting for its answer");
        assert!(o.running());
        let why = "fault: bed-mesh: aborted (no mesh applied)";
        o.finish(
            t,
            OpEnd::Failed {
                code: ErrorCode::Fault,
                why: why.into(),
            },
        );
        o.finish(t, OpEnd::Done(vec![]));
        assert_eq!(o.phase(), "failed: the machine faulted · machine halted");
        assert_eq!(o.last().as_deref(), Some(why));
        assert!(!o.running());
        // The name's prefixes cut however often the daemon repeats them;
        // an answer reads "aborted" by its code only.
        let mut o = start(&l, Some(4), t);
        o.push("heater-calibrate: heater-calibrate: hold");
        assert_eq!(o.lines.back().map(String::as_str), Some("hold"));
        assert_eq!(o.bare("heater-calibrate:x"), "heater-calibrate:x");
        o.finish(
            t,
            OpEnd::Failed {
                code: ErrorCode::Cancelled,
                why: "cancelled: heater.calibrate: aborted (machine.abort) before it started"
                    .into(),
            },
        );
        assert_eq!(o.phase(), "aborted");
        // Another client's: never "done".
        let mut o = foreign("resonance", "resonance: X: 40 Hz", 3, t);
        assert_eq!(o.phase(), "running (started by another client)");
        o.finish(t, OpEnd::Ended);
        assert_eq!(
            o.phase(),
            "ended (started by another client; result not known here)"
        );
        assert_eq!(o.last().as_deref(), Some("X: 40 Hz"));
    }

    /// Review finding 4 (U3): answers that name `abort` without being an
    /// abort read "failed", with the daemon's text unchanged; only the
    /// `cancelled` code reads "aborted".
    #[test]
    fn aborted_only_by_the_code() {
        let t = kiseki_time::World::new(1).now();
        let l = long(&Call::HeaterCalibrate(HeaterCalibrateParams {
            heater: "hotend".into(),
            target: 210.0,
            fan: None,
            method: kiseki_api::HeaterCalibrateMethod::Model,
        }))
        .unwrap();
        for why in [
            "refused: heater.calibrate: a probe calibration session is open (`ks eddy accept` or `abort`)",
            "refused: resonance.measure: an accelerometer recording is running (it runs at rest; machine.abort ends it)",
            "refused: heater `hotend` is driven by heater.calibrate (machine.abort ends it)",
            "refused: heater calibration aborted; the heater is off",
        ] {
            let mut o = start(&l, Some(1), t);
            o.finish(
                t,
                OpEnd::Failed {
                    code: ErrorCode::Refused,
                    why: why.into(),
                },
            );
            assert_eq!(o.phase(), "failed", "{why}");
            assert_eq!(o.last().as_deref(), Some(why));
        }
    }
}
