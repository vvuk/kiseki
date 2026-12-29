// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate screen's side of the view: its properties from the daemon's
//! state ([`crate::calib`]), its questions' subjects and answers, the eddy
//! session's Z keys and Abort.
//!
//! What runs and which eddy step is shown are what the daemon's state
//! says, whoever started it; this display's own request only names a
//! command the daemon reports as `gcode.run` until its first progress
//! event. Every start asks (no setting changes that); Abort is one tap
//! and never waits. A page or an eddy step that appears makes its starts
//! and Z keys wait [`IGNORE`] (checked again here against the clock).

use slint::{Color, ComponentHandle as _, ModelRc, SharedString, VecModel};

use super::{St, cap};
use crate::ask::{IGNORE, Topic};
use crate::calib::{self, AbortBy, EddyStep, Running};
use crate::msg::{Homing, Request};
use crate::ui;
use kiseki_api::objects::LevelBy;
use kiseki_api::{HeaterCalibrateMethod, HeaterGains};

/// The eddy session's Z keys, mm.
pub const Z_KEYS: [f64; 6] = [-1.0, -0.1, -0.01, 0.01, 0.1, 1.0];

#[path = "view_steps.rs"]
mod steps;
pub(super) use steps::Flow;

/// The pages (`Calib.page`).
pub(super) const MESH: i32 = 0;
pub(super) const LEVEL: i32 = 1;
pub(super) const PROBE: i32 = 2;
pub(super) const SHAPER: i32 = 3;
pub(super) const HEATERS: i32 = 4;
pub(super) const LOAD_CELL: i32 = 5;

/// Their names, by page.
const TITLES: [&str; 6] = [
    "Bed mesh",
    "Level Z",
    "Eddy probe",
    "Input shaper",
    "Heaters",
    "Load cell",
];

/// The order they are listed in, the same in every interface.
const ORDER: [i32; 6] = [HEATERS, PROBE, LOAD_CELL, LEVEL, MESH, SHAPER];

/// The pages offered, in [`ORDER`]: those whose capability is available (the daemon
/// not saying, or the config not loading, counts as available), the eddy
/// probe's also only with an eddy probe in the state, the load cell's
/// only with a load cell; the heaters always. The input shaper needs one axis.
pub(super) fn pages(extra: &crate::msg::Extra, eddy: bool) -> Vec<i32> {
    let off = |f: fn(
        &kiseki_api::objects::CapabilitiesObj,
    ) -> &Option<kiseki_api::objects::Capability>| { extra.unavailable(f).is_some() };
    let shaper = off(|c| &c.resonance_x) && off(|c| &c.resonance_y);
    ORDER
        .into_iter()
        .filter(|p| match *p {
            MESH => !off(|c| &c.bed_mesh),
            LEVEL => extra.level_z().1.is_none(),
            PROBE => eddy && !off(|c| &c.eddy_calibration),
            LOAD_CELL => extra.load_cell,
            SHAPER => !shaper,
            _ => true,
        })
        .collect()
}

/// The page a calibration's label belongs to (its outcome shows there).
fn page_of(label: &str) -> usize {
    match label {
        "Level Z" => 1,
        _ => 0,
    }
}

fn axis_of(t: Topic) -> usize {
    usize::from(matches!(t, Topic::ShaperY | Topic::ApplyY))
}

/// The bed when the settings file names none: the first heater named as
/// a bed (`bed`, `plate`) that is no toolhead's heater, so a hotend
/// called `hotplate` is never given the bed's target or fit.
fn fallback_bed<'a, S: AsRef<str>>(
    heaters: impl IntoIterator<Item = &'a str>,
    tool_heaters: impl IntoIterator<Item = S> + Clone,
) -> Option<String> {
    heaters
        .into_iter()
        .filter(|h| !tool_heaters.clone().into_iter().any(|t| t.as_ref() == *h))
        .find(|h| crate::model::heater_role(h, None) == ui::HeaterRole::Bed)
        .map(str::to_string)
}

impl St {
    /// The hotend's and the bed's config names (the toolhead's heater;
    /// the settings file's `bed-heater`, else the first heater named as a
    /// bed that is no toolhead's), as the presets and the fits use them.
    pub(super) fn hotend_and_bed(&self) -> [Option<String>; 2] {
        let hs = self
            .doc
            .as_ref()
            .map(|d| d.heaters.as_slice())
            .unwrap_or(&[]);
        let hotend = self
            .extra
            .hotend
            .clone()
            .filter(|h| hs.iter().any(|x| &x.name == h));
        let bed = self
            .choices
            .bed
            .clone()
            .filter(|b| hs.iter().any(|x| &x.name == b))
            .or_else(|| {
                fallback_bed(
                    hs.iter().map(|h| h.name.as_str()),
                    self.extra.hotend.iter().chain(&self.extra.tool_heaters),
                )
            });
        [hotend, bed]
    }

    /// A heater's target until it is changed here, °C: the first preset's
    /// value for the hotend and the bed; one of 0 (a preset for the other
    /// heater only) or above the heater's highest target, and any other
    /// heater, gets the default ([`FIT_DEFAULT`], the bed's for another
    /// heater), held to the highest target.
    fn first_target(&self, h: &str) -> f64 {
        let first = self
            .choices
            .presets
            .first()
            .map_or(FIT_DEFAULT, |p| [p.hotend, p.bed]);
        let limit = self.extra.limit(h).unwrap_or(f64::INFINITY);
        let i = self
            .hotend_and_bed()
            .iter()
            .position(|x| x.as_deref() == Some(h));
        match i.map(|i| first[i]) {
            Some(v) if v > 0.0 && v <= limit => v,
            _ => FIT_DEFAULT[i.unwrap_or(1)].min(limit).max(0.0),
        }
    }

    /// What runs now.
    pub(super) fn cal_running(&self) -> Option<Running> {
        calib::running(self.doc.as_ref()?, self.cal_op_now())
    }

    /// The operation's name: the daemon's progress events', else (until
    /// the first) this display's own request's.
    fn cal_op_now(&self) -> Option<&str> {
        self.cal_op.as_deref().or_else(|| {
            self.busy(crate::msg::Slot::Calib)
                .then_some(self.cal_asked.as_deref())
                .flatten()
        })
    }

    /// The shaper the daemon would apply on axis `i` now, as last read
    /// (`resonance.last`): (kind, frequency), or why there is none.
    fn shaper_result(&self, i: usize) -> Result<(String, f64), String> {
        match &self.resonance {
            Some(last) => calib::suggestion(last, i),
            None => Err(format!("No {} result to apply.", ["X", "Y"][i])),
        }
    }

    /// What to say before the shaper of axis `i` is applied.
    fn shaper_warning(&self, i: usize) -> Option<&str> {
        let last = self.resonance.as_ref()?;
        let axis = if i == 0 { &last.x } else { &last.y };
        axis.result.as_ref()?.warning.as_deref()
    }

    /// The reasons for the Calibrate screen's controls.
    pub(super) fn cal_why(&self) -> calib::CalWhy {
        let run = self.cal_running();
        let h = self.heat_chosen();
        calib::why(
            self.doc.as_ref(),
            &self.extra,
            self.up,
            run.as_ref(),
            [0, 1].map(|i| self.shaper_result(i).err()),
            h.as_deref().map(|h| (h, self.heat_target(h))),
        )
    }

    /// The subject of a calibration's question now (`None`: it cannot
    /// be asked now, and a question open about it is withdrawn).
    pub(super) fn cal_subject(&self, t: Topic) -> Option<String> {
        let w = self.cal_why();
        let doc = self.doc.as_ref()?;
        let step = calib::eddy_step(doc);
        let session = doc
            .eddy
            .as_ref()
            .and_then(|e| e.session.as_ref())
            .map_or(0, |s| s.id);
        let ok = |x: &Option<String>| x.is_none().then(String::new);
        // While the nozzle may rest on the bed nothing probes or shakes,
        // and homing asks another question.
        let lift = self.lift_now();
        let home = |can: bool| {
            (w.idle.is_none() && can).then(|| if lift { "lift" } else { "" }.to_string())
        };
        match t {
            Topic::LiftZ => (lift && w.idle.is_none()).then(String::new),
            Topic::Mesh
            | Topic::Level
            | Topic::ShaperX
            | Topic::ShaperY
            | Topic::CellDelay
            | Topic::TapHome
            | Topic::TapMeasure
                if lift =>
            {
                None
            }
            Topic::TapHome => {
                let [x, y, _] = self.homed();
                (self.tap().is_some() && w.idle.is_none() && x && y).then(String::new)
            }
            Topic::TapMeasure => (self.tap().is_some() && w.probe.is_none()).then(String::new),
            // The value asked about: another withdraws the question.
            Topic::TapApply => {
                let f = self.tap()?.measured.as_ref()?;
                w.idle.is_none().then(|| f.recommended_hz.to_string())
            }
            Topic::TapOffset => {
                (self.tap().is_some() && w.idle.is_none()).then(|| doc.gcode_offset.z.to_string())
            }
            // The capability first, as the daemon refuses in that order.
            Topic::Mesh => ok(&self.extra.unavailable(|c| &c.bed_mesh).or(w.probe)),
            // The line: a reload that changes it withdraws the question.
            Topic::Level => {
                let (by, why) = self.extra.level_z();
                why.or(w.probe).is_none().then(|| by.line().to_string())
            }
            Topic::ClearMesh => ok(&w.clear),
            Topic::ShaperX | Topic::ShaperY => ok(&w.resonance[axis_of(t)]),
            // The result's identity: its axis, kind and frequency (the
            // daemon's number, in full); the answer sends exactly these.
            Topic::ApplyX | Topic::ApplyY => {
                let i = axis_of(t);
                if w.apply[i].is_some() {
                    return None;
                }
                let (s, f) = self.shaper_result(i).ok()?;
                Some(format!("{}:{s}:{f:?}", ["x", "y"][i]))
            }
            // The heater's name last: it may hold a colon.
            Topic::Fit => {
                if self.flow.heat != steps::HeatStep::Target || w.heat.is_some() {
                    return None;
                }
                let h = self.heat_chosen()?;
                let m = method_word(self.heat_method());
                Some(format!("{m}:{:?}:{h}", self.heat_target(&h)))
            }
            Topic::Gains => {
                if self.flow.heat != steps::HeatStep::Result || w.heat.is_some() {
                    return None;
                }
                let l = self.heat_last()?;
                let g = crate::cal_text::other_gains(l)?;
                let kp = l.result.as_ref()?.pid.as_ref()?.gains.kp;
                Some(format!("{}:{kp:?}:{}", gains_word(g), l.heater))
            }
            Topic::HomeAll => home(self.homed() != [true; 3]),
            Topic::HomeXy => home(self.homed()[..2] != [true; 2]),
            Topic::HomeZ => home(self.homed() == [true, true, false] || self.home_z_again()),
            Topic::CellDelay => (self.extra.load_cell && w.probe.is_none()).then(String::new),
            Topic::EddyHome | Topic::EddyStart | Topic::EddyAccept | Topic::EddyHomeZ => {
                let want = match t {
                    Topic::EddyHome => EddyStep::HomeXy,
                    Topic::EddyStart => EddyStep::Start,
                    Topic::EddyAccept => EddyStep::Lower,
                    _ => EddyStep::HomeZ,
                };
                // Start again from a calibration done, too.
                let here =
                    step == Some(want) || (want == EddyStep::Start && step == Some(EddyStep::Done));
                (w.eddy.is_none() && here).then(|| format!("{want:?}:{session}"))
            }
            _ => None,
        }
    }

    /// What a calibration's answer sends.
    pub(super) fn cal_request(&mut self, t: Topic, subject: &str) -> Option<Request> {
        let gcode = |line: &str, label: &str| Request::Calibrate {
            line: line.into(),
            label: label.into(),
        };
        let (r, op) = match t {
            Topic::Mesh => (
                gcode("BED_MESH_CALIBRATE", "Measure mesh"),
                Some("bed-mesh"),
            ),
            Topic::ClearMesh => (gcode("BED_MESH_CLEAR", "Clear the mesh"), None),
            Topic::Level => {
                let by = LevelBy::of_line(subject)?;
                (gcode(by.line(), "Level Z"), Some(by.op()))
            }
            Topic::ShaperX | Topic::ShaperY => (Request::Resonance(steps::axis(axis_of(t))), None),
            Topic::ApplyX | Topic::ApplyY => {
                let mut p = subject.split(':');
                let (_, shaper, frequency) = (p.next()?, p.next()?, p.next()?.parse().ok()?);
                (
                    Request::ApplyShaper {
                        axis: steps::axis(axis_of(t)),
                        shaper: shaper.to_string(),
                        frequency,
                    },
                    None,
                )
            }
            Topic::Fit => {
                let mut p = subject.splitn(3, ':');
                let (m, v, h) = (p.next()?, p.next()?.parse().ok()?, p.next()?);
                let method = if m == method_word(HeaterCalibrateMethod::Pid) {
                    HeaterCalibrateMethod::Pid
                } else {
                    HeaterCalibrateMethod::Model
                };
                (
                    Request::HeaterFit {
                        heater: h.into(),
                        target: v,
                        method,
                    },
                    None,
                )
            }
            Topic::Gains => {
                let mut p = subject.splitn(3, ':');
                let (g, _, h) = (p.next()?, p.next()?, p.next()?);
                (
                    Request::HeaterGains {
                        heater: h.into(),
                        gains: if g == gains_word(HeaterGains::Aggressive) {
                            HeaterGains::Aggressive
                        } else {
                            HeaterGains::Standard
                        },
                    },
                    None,
                )
            }
            Topic::HomeAll => (Request::Home(Homing::All), None),
            Topic::HomeXy => (Request::Home(Homing::Xy), None),
            Topic::HomeZ => (Request::Home(Homing::Z), None),
            Topic::LiftZ => (Request::ForceZ(calib::LIFT_Z), None),
            Topic::CellDelay => (
                gcode("LOAD_CELL_CALIBRATE_DELAY", steps::DELAY),
                Some(calib::CELL_DELAY),
            ),
            Topic::EddyHome => (Request::Home(Homing::Xy), None),
            Topic::EddyHomeZ => (Request::Home(Homing::Z), None),
            Topic::EddyStart => (Request::EddyStart, None),
            Topic::TapHome => (
                gcode(calib::HOME_TAP_LINE, steps::TAP),
                Some(calib::HOME_TAP),
            ),
            Topic::TapMeasure => (Request::TapMeasure, None),
            Topic::TapApply => (Request::TapApply, None),
            Topic::TapOffset => (Request::TapOffset, None),
            Topic::EddyAccept => {
                let id = subject.rsplit_once(':')?.1.parse().ok()?;
                (Request::EddyAccept(id), None)
            }
            _ => return None,
        };
        if r.slot() == crate::msg::Slot::Calib {
            self.cal_asked = op.map(str::to_string);
            self.flow_sent(&r);
        }
        Some(r)
    }

    /// What a calibration's question says: in full, and short.
    pub(super) fn cal_question(&self, t: Topic) -> (String, String) {
        let axis = ["X", "Y"][axis_of(t)];
        match t {
            Topic::LiftZ => (
                "Lift Z 2 mm? It only moves up; home again after.".into(),
                "Lift Z 2 mm?".into(),
            ),
            Topic::HomeAll | Topic::HomeXy | Topic::HomeZ if self.lift_now() => (
                "Lift Z first: the nozzle may rest on the bed. Home all the same?".into(),
                "Lift Z first! Home?".into(),
            ),
            Topic::Mesh => (
                "Measure the mesh? The probe moves over the whole bed; the new mesh is used at once."
                    .into(),
                "Probe the bed?".into(),
            ),
            Topic::ClearMesh => (
                "Clear the mesh? Z is no longer corrected.".into(),
                "Clear the mesh?".into(),
            ),
            Topic::Level => (
                "Level Z? Each Z motor moves on its own, then Z homes.".into(),
                "Level Z?".into(),
            ),
            Topic::ShaperX | Topic::ShaperY => (
                format!("Shake the head along {axis}? It moves fast: keep clear."),
                format!("Shake along {axis}?"),
            ),
            Topic::ApplyX | Topic::ApplyY => {
                let (s, f) = self
                    .shaper_result(axis_of(t))
                    .map_or((String::new(), 0.0), |(s, f)| (s.to_uppercase(), f));
                (
                    match self.shaper_warning(axis_of(t)) {
                        Some(w) => {
                            format!("Use {s} {f:.1} Hz on {axis} from now on? It is saved. {w}")
                        }
                        None => format!("Use {s} {f:.1} Hz on {axis} from now on? It is saved."),
                    },
                    format!("Use {s} {f:.1} Hz?"),
                )
            }
            Topic::Fit => {
                let h = self.heat_chosen().unwrap_or_default();
                let v = crate::cal_text::degrees(self.heat_target(&h));
                let short = |m| format!("{}, {m}, {v}?", crate::cal_text::short_name(&cap(&h)));
                match self.heat_method() {
                    HeaterCalibrateMethod::Pid => (
                        format!("Heat {h} to {v} and swing around it (PID)? It ends off."),
                        short("PID"),
                    ),
                    HeaterCalibrateMethod::Model => (
                        format!("Heat {h} towards {v} at full power (Model)? It ends off."),
                        short("Model"),
                    ),
                }
            }
            Topic::Gains => {
                let h = self.heat_chosen().unwrap_or_default();
                match self.heat_last().and_then(crate::cal_text::other_gains) {
                    Some(HeaterGains::Standard) => (
                        format!("Use the standard gains on {h} from now on? They are saved."),
                        "Use standard?".into(),
                    ),
                    _ => (
                        format!(
                            "Use the more aggressive gains on {h}? They overshoot more, and \
                             are saved."
                        ),
                        "Use aggressive?".into(),
                    ),
                }
            }
            Topic::HomeAll if self.extra.load_cell => (
                "Home all axes? The nozzle touches the bed: both must be clean, the nozzle \
                 cold."
                    .into(),
                "Home all? All clean?".into(),
            ),
            Topic::HomeAll => (
                "Home all axes? The head moves.".into(),
                "Home all?".into(),
            ),
            Topic::HomeXy => (
                "Home X and Y? The head moves.".into(),
                "Home X and Y?".into(),
            ),
            Topic::HomeZ => (
                "Home Z? The nozzle moves down to the bed.".into(),
                "Home Z?".into(),
            ),
            Topic::CellDelay => (
                "Measure the delay? The nozzle, cold and clean, touches the bed several times."
                    .into(),
                "Touch the bed?".into(),
            ),
            Topic::TapHome => (
                "Home Z by tap? The nozzle touches the bed: both must be clean.".into(),
                "Touch bed? Clean?".into(),
            ),
            Topic::TapMeasure => (
                "Measure for 2 minutes? The nozzle touches the bed: both must be clean.".into(),
                "Touch bed? Clean?".into(),
            ),
            Topic::TapApply => {
                let hz = self
                    .tap()
                    .and_then(|t| t.measured.as_ref())
                    .map_or(0.0, |f| f.recommended_hz);
                (
                    format!("Use {hz:.0} Hz from the next tap on? It is saved."),
                    format!("Use {hz:.0} Hz?"),
                )
            }
            Topic::TapOffset => {
                let z = self.doc.as_ref().map_or(0.0, |d| d.gcode_offset.z);
                (
                    format!("Add {z:+.3} mm to the tap's adjust? It is saved; the live offset goes to 0."),
                    format!("Save {z:+.3}?"),
                )
            }
            Topic::EddyHome => (
                "Home X and Y? The head moves.".into(),
                "Home X and Y?".into(),
            ),
            Topic::EddyStart => (
                "Start? The head moves to the calibration point; Z is then not homed.".into(),
                "Start the session?".into(),
            ),
            Topic::EddyAccept => (
                "Accept? Z sweeps, then the calibration is written to the saved-data file.".into(),
                "Sweep and save?".into(),
            ),
            Topic::EddyHomeZ => (
                "Home Z with the eddy probe? Z moves down to the bed.".into(),
                "Home Z?".into(),
            ),
            _ => (String::new(), String::new()),
        }
    }

    /// A page or an eddy step appeared: its starts and Z keys wait
    /// [`IGNORE`].
    pub(super) fn cal_opened(&mut self, app: &ui::App) {
        self.cal_settle(app);
        // The page's own lines (its outcome).
        self.show_calib(app);
        self.cal_read(app);
    }

    /// The results the page shows are read.
    pub(super) fn cal_read(&mut self, app: &ui::App) {
        match app.global::<ui::Calib>().get_page() {
            SHAPER => self.send(app, vec![Request::ResonanceLast]),
            HEATERS => self.send(app, vec![Request::HeaterLast]),
            _ => false,
        };
    }

    /// From now, the Calibrate screen's starts and Z keys wait
    /// [`IGNORE`] (a timer of an earlier page or step does nothing).
    fn cal_settle(&mut self, app: &ui::App) {
        self.cal_at = Some(self.clock.now());
        app.global::<ui::Calib>().set_ready(false);
        let g = self.cal_gen.get() + 1;
        self.cal_gen.set(g);
        let (tick, w) = (self.cal_gen.clone(), app.as_weak());
        slint::Timer::single_shot(IGNORE, move || {
            if let Some(app) = w.upgrade()
                && tick.get() == g
            {
                app.global::<ui::Calib>().set_ready(true);
            }
        });
    }

    /// The Calibrate screen was entered: the page of what runs or is
    /// open, else the page last shown, else the first (the menu on the
    /// small layout). After that only the user changes the page.
    pub(super) fn cal_entered(&mut self, app: &ui::App) {
        let eddy = self.doc.as_ref().is_some_and(|d| d.eddy.is_some());
        let pages = pages(&self.extra, eddy);
        let c = app.global::<ui::Calib>();
        if let Some(p) = self.running_page().filter(|p| pages.contains(p)) {
            c.set_page(p);
        } else if !self.flow.entered {
            c.set_page(if app.get_medium() {
                pages.first().copied().unwrap_or(0)
            } else {
                -1
            });
        }
        self.flow.entered = true;
        self.cal_opened(app);
    }

    /// A Z key of the eddy session.
    pub(super) fn cal_z(&mut self, app: &ui::App, i: i32) {
        let Some(mm) = usize::try_from(i).ok().and_then(|i| Z_KEYS.get(i)) else {
            return;
        };
        let lower = self
            .doc
            .as_ref()
            .and_then(calib::eddy_step)
            .is_some_and(|s| s == EddyStep::Lower);
        if !lower || self.cal_why().eddy.is_some() || !self.settled(self.cal_at) {
            return;
        }
        self.send(app, vec![Request::ForceZ(*mm)]);
    }

    /// Abort: one tap, never waits, never asks (stopping is never made
    /// harder). What it sends is what runs now; only what is offered
    /// ([`Running::abortable`]).
    pub(super) fn cal_abort(&mut self, app: &ui::App) {
        if self.cal_why().abort.is_some() {
            return;
        }
        let Some(r) = self.cal_running().filter(|r| r.abortable) else {
            return;
        };
        self.withdraw(app);
        let req = match r.by {
            AbortBy::Machine => Request::Abort,
            AbortBy::EddyEnd => Request::EddyEnd,
        };
        self.send(app, vec![req]);
    }

    /// A progress event (any client's): the daemon's message is
    /// `{op}: {line}`, and a mesh or Z levelling line names its operation
    /// again: the name is said once, by the status line. A run of the
    /// mesh or Z levelling makes that page's last outcome old.
    pub(super) fn cal_progress(&mut self, op: String, line: String) {
        let prefix = format!("{op}: ");
        let mut l = line.as_str();
        while let Some(rest) = l.strip_prefix(&prefix) {
            l = rest;
        }
        self.cal_line = l.to_string();
        self.flow_progress(&op, l);
        match op.as_str() {
            "bed-mesh" => self.cal_outcome[0].clear(),
            "z-tilt" | "quad-gantry-level" => self.cal_outcome[1].clear(),
            _ => {}
        }
        self.cal_op = Some(op);
    }

    /// The Calibrate screen's properties, from the state.
    pub(super) fn show_calib(&mut self, app: &ui::App) {
        let c = app.global::<ui::Calib>();
        // The daemon's running method changed (it ended, or another
        // followed): the operation's name and line were that command's.
        // Something ended: the results are read again (a resonance run
        // from any client included).
        let method = self.doc.as_ref().map(|d| d.queue.running.clone());
        if let Some(now) = method
            && now != self.cal_method
        {
            if let Some(ended) = self.cal_method.clone() {
                self.cal_op = None;
                self.cal_line.clear();
                // The results are read again after any run while some are
                // shown or the page about them is open, and after a
                // measurement or a reload (which clears them) always.
                let changes = matches!(
                    ended.as_str(),
                    "resonance.measure" | "config.reload" | "session.reconnect"
                );
                let page = app.get_screen() == 4 && c.get_page() == 3;
                if self.up && (changes || page || self.resonance.is_some()) {
                    self.send(app, vec![Request::ResonanceLast]);
                }
                if self.flow_ended(&ended) && self.up {
                    self.send(app, vec![Request::HeaterLast]);
                }
            }
            self.cal_method = now;
        }
        self.flow_watch();
        let run = self.cal_running();
        let w = self.cal_why();
        let t = |x: &Option<String>| SharedString::from(x.as_deref().unwrap_or(""));
        c.set_why_probe(t(&w.probe));
        c.set_why_clear(t(&w.clear));
        c.set_why_resonance_x(t(&w.resonance[0]));
        c.set_why_resonance_y(t(&w.resonance[1]));
        c.set_why_apply_x(t(&w.apply[0]));
        c.set_why_apply_y(t(&w.apply[1]));
        c.set_why_heat(t(&w.heat));
        c.set_why_idle(t(&w.idle));
        c.set_why_eddy(t(&w.eddy));
        c.set_why_abort(t(&w.abort));
        c.set_running(run.as_ref().map_or("", |r| r.label.as_str()).into());
        c.set_abortable(run.as_ref().is_some_and(|r| r.abortable));
        c.set_progress(
            if run.is_some() {
                self.cal_line.as_str()
            } else {
                ""
            }
            .into(),
        );
        c.set_abort_text(
            match &run {
                Some(r) if r.by == AbortBy::EddyEnd => "End session",
                Some(r) if r.halts => "Abort (halts)",
                _ => "Abort",
            }
            .into(),
        );
        c.set_running_page(self.running_page().unwrap_or(-1));
        let page = usize::try_from(c.get_page()).unwrap_or(usize::MAX);
        let own = self.cal_outcome.get(page).cloned().unwrap_or_default();
        // The mesh page says the mesh held, whoever measured it; its own
        // outcome only without one (a Clear's line).
        let outcome = match (page, &self.extra.mesh) {
            (0, Some(m)) => mesh_line(m),
            (3, _) => self.shaper_in_use(),
            _ => own,
        };
        c.set_outcome(outcome.into());

        let doc = self.doc.as_ref();
        let eddy = doc.and_then(|d| d.eddy.as_ref());
        let pages = pages(&self.extra, eddy.is_some());
        let details = self.cal_details();
        let titles: Vec<SharedString> = pages.iter().map(|p| TITLES[*p as usize].into()).collect();
        let details: Vec<SharedString> = pages
            .iter()
            .map(|p| details[*p as usize].as_str().into())
            .collect();
        set_if(&c.get_titles(), titles, |m| c.set_titles(m));
        set_if(&c.get_details(), details, |m| c.set_details(m));
        set_if(&c.get_pages(), pages.clone(), |m| c.set_pages(m));
        // The page being shown went (a config reload): back to the first.
        if c.get_page() >= 0 && !pages.contains(&c.get_page()) {
            c.set_page(if app.get_medium() {
                pages.first().copied().unwrap_or(-1)
            } else {
                -1
            });
        }

        // The mesh.
        match &self.extra.mesh {
            Some(m) if self.flow.mesh.as_ref() == Some(m) => {}
            Some(m) => {
                self.flow.mesh = Some(m.clone());
                let (cols, rows, cells) = calib::cells(m);
                let cells: Vec<ui::MeshCell> = cells
                    .into_iter()
                    .map(|x| ui::MeshCell {
                        text: x.text.into(),
                        color: Color::from_rgb_u8(
                            (x.rgb >> 16) as u8,
                            (x.rgb >> 8) as u8,
                            x.rgb as u8,
                        ),
                    })
                    .collect();
                c.set_cols(i32::try_from(cols).unwrap_or(0));
                c.set_rows(i32::try_from(rows).unwrap_or(0));
                set_if(&c.get_cells(), cells, |x| c.set_cells(x));
                c.set_mesh_range(format!("{:.2}", m.stats.range).into());
                c.set_mesh_low(calib::height_text(m.stats.min).into());
                c.set_mesh_high(calib::height_text(m.stats.max).into());
            }
            None => {
                self.flow.mesh = None;
                c.set_cols(0);
                c.set_rows(0);
                set_if(&c.get_cells(), Vec::new(), |x| c.set_cells(x));
                c.set_mesh_range("–".into());
                c.set_mesh_low("–".into());
                c.set_mesh_high("–".into());
            }
        }
        c.set_mesh_note(
            match &self.extra.mesh {
                None => "No mesh is held: measure one.",
                Some(m) if !m.active => "Held, not in use: an axis is not homed.",
                Some(_) => "",
            }
            .into(),
        );
        c.set_level_text(
            match self.extra.level_z().0 {
                LevelBy::ZTilt => {
                    "Levels the bed or gantry with its Z motors, from the printer config's \
                     z-tilt (ks-printer refuses it without one), then homes Z."
                }
                LevelBy::QuadGantry => {
                    "Levels the gantry with its four Z motors, from the printer config's \
                     quad-gantry-level, then homes Z."
                }
            }
            .into(),
        );
        c.set_lift(self.lift_now());
        c.set_need_home(self.doc.is_some() && self.homed() != [true; 3]);

        // The eddy session's step: a new one waits like a new page.
        let step = self.doc.as_ref().and_then(calib::eddy_step);
        c.set_tap(c.get_page() == PROBE && self.tap_open());
        c.set_tap_button(if self.tap().is_some() { "Tap" } else { "" }.into());
        let shown = self.show_step(app, c.get_page(), &w);
        let shown = format!("{shown}|{}|{}|{step:?}", c.get_need_home(), c.get_lift());
        if shown != self.flow.shown {
            self.flow.shown = shown;
            self.cal_settle(app);
        }
        let eddy = self.doc.as_ref().and_then(|d| d.eddy.as_ref());
        let (n, title, text, key, button, yes) = eddy_texts(step, eddy);
        c.set_step(n);
        c.set_step_title(title.into());
        c.set_step_text(text.into());
        c.set_step_key(key.into());
        c.set_step_button(button.into());
        c.set_step_yes(yes.into());
    }

    fn cal_details(&self) -> [String; 6] {
        let mesh = match &self.extra.mesh {
            Some(m) => format!(
                "{} × {}, range {:.2} mm",
                m.count[0], m.count[1], m.stats.range
            ),
            None => "No mesh held".into(),
        };
        let probe = match self.doc.as_ref().and_then(|d| d.eddy.as_ref()) {
            Some(e) if e.problem.is_some() => "Not working".into(),
            Some(e) if e.calibrated.is_some() => "Calibrated".into(),
            Some(_) => "Not calibrated".into(),
            None => String::new(),
        };
        let shaper = match &self.extra.shaper {
            Some(s) => format!("{}, {}", axis_shaper(&s.x, "X"), axis_shaper(&s.y, "Y")),
            None => "Not served".into(),
        };
        let heaters = self
            .cal_heaters()
            .iter()
            .map(|h| cap(h))
            .collect::<Vec<_>>()
            .join(", ");
        [
            mesh,
            format!("From the config's {}", self.extra.level_z().0.op()),
            probe,
            shaper,
            heaters,
            "The nozzle is the Z probe".into(),
        ]
    }

    /// A calibration run from here printed its end (`gcode.run`): its
    /// result line, the last line of the output (an element may hold
    /// several lines: the whole Z levelling report is one).
    pub(super) fn cal_output(&mut self, what: &str, lines: &[String]) {
        if what == steps::READ || what == steps::DELAY {
            self.cell_output(what, lines);
        } else if what == steps::TAP {
            // The page shows the tap from the state.
        } else if let Some(l) = result_line(lines) {
            self.cal_outcome[page_of(what)] = l;
        }
    }
}

/// The targets of a heater calibration without a preset that gives one:
/// hotend, bed, °C.
pub const FIT_DEFAULT: [f64; 2] = [215.0, 60.0];

fn method_word(m: HeaterCalibrateMethod) -> &'static str {
    match m {
        HeaterCalibrateMethod::Model => "model",
        HeaterCalibrateMethod::Pid => "pid",
    }
}

fn gains_word(g: HeaterGains) -> &'static str {
    match g {
        HeaterGains::Standard => "standard",
        HeaterGains::Aggressive => "aggressive",
    }
}

/// The last non-empty line of a command's output, each element split at
/// its line breaks.
pub fn result_line(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .flat_map(|l| l.lines())
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .map(str::to_string)
}

/// The mesh page's line: its range, its lowest and highest point, the
/// colour scale when that is wider than the range ([`calib::scale`]),
/// and whether it is in use.
pub fn mesh_line(m: &kiseki_api::MeshState) -> String {
    let (lo, hi, widened) = calib::scale(m);
    format!(
        "Range {:.2} mm: {} to {}{}{}",
        m.stats.range,
        calib::height_text(m.stats.min),
        calib::height_text(m.stats.max),
        if widened {
            format!(
                "; colours {} to {}",
                calib::height_text(lo),
                calib::height_text(hi)
            )
        } else {
            String::new()
        },
        if m.active { "" } else { "; not in use" }
    )
}

fn axis_shaper(a: &kiseki_api::objects::ShaperAxis, n: &str) -> String {
    match (&a.kind, a.frequency) {
        (Some(k), Some(f)) if k != "none" => format!("{} {f:.0} Hz {n}", k.to_uppercase()),
        _ => format!("none on {n}"),
    }
}

/// The eddy step's number, title, text, asking key, button and answer.
fn eddy_texts(
    step: Option<EddyStep>,
    e: Option<&kiseki_api::EddyState>,
) -> (
    i32,
    String,
    String,
    &'static str,
    &'static str,
    &'static str,
) {
    let Some(step) = step else {
        return (0, String::new(), String::new(), "", "", "");
    };
    let closed = e
        .and_then(|e| e.closed.as_ref())
        .map(|c| format!(" The last session ended: {c}."))
        .unwrap_or_default();
    let failed = e
        .and_then(|e| e.last_result.as_ref())
        .filter(|r| !r.ok)
        .map(|r| format!(" The last accept failed: {}.", r.message))
        .unwrap_or_default();
    match step {
        EddyStep::HomeXy => (
            1,
            "Home X and Y".into(),
            format!("The session starts from X and Y homed.{closed}{failed}"),
            "eddy-home",
            "Home X and Y",
            "Home",
        ),
        EddyStep::Start => (
            2,
            "Start the session".into(),
            format!(
                "The head moves to the calibration point and Z is no longer homed.{closed}{failed}"
            ),
            "eddy-start",
            "Start",
            "Start",
        ),
        EddyStep::Lower => (
            3,
            "Lower the nozzle to the bed".into(),
            "Put a sheet of paper under the nozzle. Lower Z until the paper just drags, \
             then accept."
                .into(),
            "eddy-accept",
            "Accept this height",
            "Accept",
        ),
        EddyStep::Sweep => (
            4,
            "Sweeping".into(),
            e.and_then(|e| e.sweep.as_ref())
                .map(|s| format!("Point {} of {}, Z {:.2} mm.", s.index, s.total, s.z))
                .unwrap_or_else(|| "The sweep is starting.".into()),
            "",
            "Accept this height",
            "",
        ),
        EddyStep::HomeZ => (
            5,
            "Home Z".into(),
            format!(
                "Written to the saved-data file. {} Home Z with the probe now.",
                e.and_then(|e| e.last_result.as_ref())
                    .map(|r| r.message.clone())
                    .unwrap_or_default()
            ),
            "eddy-home-z",
            "Home Z",
            "Home Z",
        ),
        EddyStep::Done => (
            6,
            "Calibrated".into(),
            e.and_then(|e| e.calibrated.as_ref())
                .map(|c| {
                    format!(
                        "{} points over {:.2} to {:.2} mm, {:.3} mm rms. Start again to redo it.",
                        c.points, c.range_mm[0], c.range_mm[1], c.rms_mm
                    )
                })
                .unwrap_or_default(),
            "eddy-start",
            "Start again",
            "Start",
        ),
    }
}

/// Set a list property only when it changed (no redraw otherwise).
fn set_if<T: Clone + PartialEq + 'static>(
    now: &ModelRc<T>,
    want: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    use slint::Model as _;
    if now.row_count() != want.len()
        || (0..want.len()).any(|i| now.row_data(i).as_ref() != want.get(i))
    {
        set(ModelRc::new(VecModel::from(want)));
    }
}

#[cfg(test)]
mod tests {
    use super::{fallback_bed, pages};
    use crate::msg::Extra;
    use kiseki_api::objects::{CapabilitiesObj, Capability, LevelBy};

    fn cap(available: bool) -> Option<Capability> {
        Some(Capability {
            available,
            reason: (!available).then(|| "why not".to_string()),
        })
    }

    fn extra(f: impl FnOnce(&mut CapabilitiesObj)) -> Extra {
        let mut c = CapabilitiesObj {
            probe: cap(true),
            bed_mesh: cap(true),
            z_tilt: cap(true),
            quad_gantry_level: cap(false),
            eddy_calibration: cap(true),
            resonance_x: cap(true),
            resonance_y: cap(true),
        };
        f(&mut c);
        Extra {
            capabilities: Some(c),
            ..Extra::default()
        }
    }

    /// Each page is listed by its capability and gone without it; the
    /// heaters are always there; the eddy page also needs the probe
    /// in the state.
    #[test]
    fn a_page_is_listed_by_its_capability() {
        assert_eq!(pages(&extra(|_| {}), true), [4, 2, 1, 0, 3]);
        assert_eq!(pages(&extra(|_| {}), false), [4, 1, 0, 3]);
        assert_eq!(
            pages(&extra(|c| c.bed_mesh = cap(false)), true),
            [4, 2, 1, 3]
        );
        assert_eq!(pages(&extra(|c| c.z_tilt = cap(false)), true), [4, 2, 0, 3]);
        assert_eq!(
            pages(&extra(|c| c.eddy_calibration = cap(false)), true),
            [4, 1, 0, 3]
        );
        // Level Z is one page, for either levelling.
        let gantry = extra(|c| {
            c.z_tilt = cap(false);
            c.quad_gantry_level = cap(true);
        });
        assert_eq!(pages(&gantry, true), [4, 2, 1, 0, 3]);
        assert_eq!(gantry.level_z(), (LevelBy::QuadGantry, None));
        // An older daemon: `z_tilt` alone decides.
        let old = |tilt| {
            extra(|c| {
                c.z_tilt = cap(tilt);
                c.quad_gantry_level = None;
            })
        };
        assert_eq!(old(true).level_z(), (LevelBy::ZTilt, None));
        assert_eq!(pages(&old(true), true), [4, 2, 1, 0, 3]);
        assert_eq!(pages(&old(false), true), [4, 2, 0, 3]);
        // The probe capability alone does not hide a page: the mesh and
        // Level Z carry it in their own.
        assert_eq!(
            pages(&extra(|c| c.probe = cap(false)), true),
            [4, 2, 1, 0, 3]
        );
        let none = |c: &mut CapabilitiesObj| {
            c.bed_mesh = cap(false);
            c.z_tilt = cap(false);
            c.eddy_calibration = cap(false);
            c.resonance_x = cap(false);
            c.resonance_y = cap(false);
        };
        assert_eq!(pages(&extra(none), true), [4]);
        // With a load cell, its page after the eddy probe's place.
        let mut x = extra(|_| {});
        x.load_cell = true;
        assert_eq!(pages(&x, true), [4, 2, 5, 1, 0, 3]);
        assert_eq!(pages(&x, false), [4, 5, 1, 0, 3]);
    }

    /// The input shaper is listed while one axis can be measured, and
    /// each axis has its own reason.
    #[test]
    fn the_shaper_page_needs_one_axis() {
        let x = extra(|c| c.resonance_y = cap(false));
        assert_eq!(pages(&x, false), [4, 1, 0, 3]);
        assert_eq!(x.unavailable(|c| &c.resonance_x), None);
        assert_eq!(
            x.unavailable(|c| &c.resonance_y).as_deref(),
            Some("why not")
        );
        let both = extra(|c| {
            c.resonance_x = cap(false);
            c.resonance_y = cap(false);
        });
        assert_eq!(pages(&both, false), [4, 1, 0]);
    }

    /// No `capabilities` object (an older daemon), or a `null` field (the
    /// config does not load), is not "not available".
    #[test]
    fn a_missing_capability_offers_the_page() {
        assert_eq!(pages(&Extra::default(), true), [4, 2, 1, 0, 3]);
        let unloaded = extra(|c| *c = CapabilitiesObj::default());
        assert_eq!(pages(&unloaded, true), [4, 2, 1, 0, 3]);
        assert_eq!(unloaded.unavailable(|c| &c.bed_mesh), None);
        // The page that goes (a reload without the node) is not in the
        // list `show_calib` falls back from.
        let after = extra(|c| c.bed_mesh = cap(false));
        assert!(!pages(&after, true).contains(&0));
    }

    /// Without `bed-heater` the bed is the first heater named as a bed
    /// that no toolhead heats: a toolhead heater called `hotplate` (or
    /// `bed`) listed first is skipped, and with no other bed-like heater
    /// there is no bed.
    #[test]
    fn the_bed_fallback_skips_every_toolhead_heater() {
        let tools = ["hotplate".to_string()];
        assert_eq!(
            fallback_bed(["hotplate", "chamber", "heater_bed"], &tools).as_deref(),
            Some("heater_bed")
        );
        assert_eq!(fallback_bed(["hotplate", "chamber"], &tools), None);
        let tools = ["melt".to_string(), "bed".to_string()];
        assert_eq!(
            fallback_bed(["bed", "melt", "plate"], &tools).as_deref(),
            Some("plate")
        );
        assert_eq!(
            fallback_bed(["hotplate", "heater_bed"], &[] as &[String]).as_deref(),
            Some("hotplate")
        );
    }
}
