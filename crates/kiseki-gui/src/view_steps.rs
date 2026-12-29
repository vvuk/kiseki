// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The stepped pages of the Calibrate screen (heaters, load cell, input
//! shaper): which step each shows and what that step says and offers.
//!
//! What runs, what is homed and what a run gave are the daemon's
//! (`heater.last`, `resonance.last`, the state). This display adds only
//! what the user chose here (the heater, the method, the target, the
//! axis) and what a load cell command run from here printed, which the
//! daemon does not serve.

use std::collections::HashMap;

use kiseki_api::{
    HeaterCalibrateMethod, HeaterCalibrateResult, HeaterGains, HeaterLast, HeaterLastResult,
};
use slint::ComponentHandle as _;

use super::{HEATERS, LOAD_CELL, MESH, PROBE, SHAPER, St, axis_shaper, cap};
use crate::cal_text::{self, Texts};
use crate::calib;
use crate::msg::{Axis, Request, Slot};
use crate::ui;

/// The heater page's step when nothing runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::view) enum HeatStep {
    #[default]
    Choose,
    Target,
    Result,
}

/// The load cell's delay, measured from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Delay {
    /// Not measured, or being measured again.
    #[default]
    No,
    /// Measured; the state does not say yet that Z is no longer homed.
    Measured,
    /// Z is to be homed with it.
    ZLost,
    /// Z was homed with it: nothing is left to do, whatever is homed.
    Homed,
}

/// The tap's steps on the eddy page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TapStep {
    Home,
    Offset,
    Sensitivity,
}

/// What this display holds of the stepped pages.
#[derive(Default)]
pub(in crate::view) struct Flow {
    /// Calibrate was entered before (its page is kept).
    pub(super) entered: bool,
    /// The step last shown: a new one waits like a new page.
    pub(super) shown: String,
    /// The mesh whose cells are shown.
    pub(super) mesh: Option<kiseki_api::MeshState>,
    pub(super) heat: HeatStep,
    heater: Option<String>,
    pid: bool,
    /// Targets changed here, by heater.
    targets: HashMap<String, f64>,
    /// The heater of the run seen last.
    ran: Option<String>,
    /// That run got past the daemon's checks (it has a result or an
    /// error in `heater.last`).
    started: bool,
    /// What this display asked for and waits for: heater, target, method.
    pub(super) asked: Option<(String, f64, HeaterCalibrateMethod)>,
    /// A result that is not saved: its config text instead of the reason.
    config: bool,
    pub(in crate::view) last: Option<HeaterLastResult>,
    /// The daemon has no `heater.last`.
    pub(in crate::view) no_last: bool,
    /// The model the daemon answered to a PID asked from here (it has no
    /// PID method): said of that result only.
    no_pid: Option<HeaterCalibrateResult>,
    /// The eddy page shows the tap, at this step.
    tap: Option<TapStep>,
    axis: Option<usize>,
    /// The axis being measured, once known.
    measuring: Option<usize>,
    /// The load cell: the last output shown, the mean of the last
    /// reading, whether that reading shows a cell that does not work, and
    /// the delay measured from here.
    cell: Option<Texts>,
    mean: Option<f64>,
    bad: bool,
    delay: Delay,
    /// A command was refused because the nozzle may rest on the bed: until
    /// Z is lifted from here, or homed by anyone. `true`: the state has
    /// shown Z not homed since, so homed means homed again.
    pub(in crate::view) on_bed: Option<bool>,
}

/// One step of a page.
#[derive(Default)]
struct Step {
    head: String,
    body: Texts,
    /// Buttons that ask nothing.
    left: &'static str,
    left_primary: bool,
    /// Neither asking button is the one to press next.
    quiet: bool,
    right: &'static str,
    /// Buttons that ask: key, label, answer, enabled.
    a: Option<(&'static str, &'static str, &'static str, bool)>,
    b: Option<(&'static str, &'static str, &'static str, bool)>,
    note: Option<String>,
}

fn texts(full: &str, short: &str) -> Texts {
    (full.into(), short.into())
}

/// The labels of the load cell's commands (their output comes back under
/// them).
pub(super) const READ: &str = "Read the load cell";
pub(super) const DELAY: &str = "Measure the delay";
/// The label of homing Z by tap.
pub(super) const TAP: &str = "Home Z by tap";

/// How far a target key moves, °C, and the lowest target it gives.
const TARGET_STEP: f64 = 5.0;
const TARGET_LEAST: f64 = 30.0;

impl St {
    /// Every heater of the config: the hotend, the bed, then the others.
    pub(super) fn cal_heaters(&self) -> Vec<String> {
        let mut v: Vec<String> = self.hotend_and_bed().into_iter().flatten().collect();
        for h in self.doc.iter().flat_map(|d| &d.heaters) {
            if !v.contains(&h.name) {
                v.push(h.name.clone());
            }
        }
        v
    }

    /// The heater chosen (the first until one is).
    pub(super) fn heat_chosen(&self) -> Option<String> {
        let all = self.cal_heaters();
        self.flow
            .heater
            .clone()
            .filter(|h| all.contains(h))
            .or_else(|| all.into_iter().next())
    }

    /// The target of heater `h`, exactly what a start sends: as changed
    /// here, else [`St::first_target`].
    pub(super) fn heat_target(&self, h: &str) -> f64 {
        let limit = self.extra.limit(h).unwrap_or(f64::INFINITY);
        self.flow
            .targets
            .get(h)
            .copied()
            .unwrap_or_else(|| self.first_target(h))
            .min(limit)
            .max(0.0)
    }

    pub(super) fn heat_method(&self) -> HeaterCalibrateMethod {
        if self.flow.pid {
            HeaterCalibrateMethod::Pid
        } else {
            HeaterCalibrateMethod::Model
        }
    }

    /// The last calibration of the heater chosen.
    pub(super) fn heat_last(&self) -> Option<&HeaterLast> {
        let h = self.heat_chosen()?;
        self.flow
            .last
            .as_ref()?
            .heaters
            .iter()
            .find(|l| l.heater == h)
    }

    /// A heater calibration runs (any client's).
    fn heating(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| d.queue.running.as_deref() == Some("heater.calibrate"))
    }

    /// The axis the input shaper page shows: the one chosen, else X, or Y
    /// when only Y can be measured.
    pub(super) fn shaper_axis(&self) -> usize {
        self.flow.axis.unwrap_or_else(|| {
            usize::from(
                self.extra.unavailable(|c| &c.resonance_x).is_some()
                    && self.extra.unavailable(|c| &c.resonance_y).is_none(),
            )
        })
    }

    /// The refusal that says the nozzle may rest on the bed came, or was
    /// dealt with. Every page that homes or probes, and Home and Move,
    /// follow this one flag.
    pub(in crate::view) fn on_bed(&mut self, on: bool) {
        self.flow.on_bed = on.then(|| self.doc.is_some() && !self.homed()[2]);
    }

    /// Home on another screen while the nozzle may rest on the bed: the
    /// load cell page, which lifts Z first; where there is none, said.
    pub(in crate::view) fn lift_first(&mut self, app: &ui::App) {
        let shown = app.get_cls() != 0
            && self
                .choices
                .screens
                .contains(&crate::defaults::Screen::Calibrate);
        if !shown || !self.extra.load_cell {
            self.lines.refused = Some((
                "Home: not done.".into(),
                "The nozzle may rest on the bed. Raise Z (FORCE_MOVE Z=2) and home from another \
                 interface."
                    .into(),
            ));
            self.show_lines(app);
            return;
        }
        self.flow.entered = true;
        let c = app.global::<ui::Calib>();
        c.set_page(LOAD_CELL);
        if app.get_screen() == 4 {
            self.cal_opened(app);
        } else {
            self.seen_calib = Some(false);
            app.set_screen(4);
        }
    }

    /// A calibration asked from here was refused, or never answered.
    pub(in crate::view) fn flow_refused(&mut self) {
        self.flow.asked = None;
        self.flow.measuring = None;
    }

    /// A calibration is sent: what it makes old goes.
    pub(super) fn flow_sent(&mut self, r: &Request) {
        match r {
            Request::HeaterFit {
                heater,
                target,
                method,
            } => {
                self.flow.asked = Some((heater.clone(), *target, *method));
                self.forget_result(&heater.clone());
            }
            Request::Resonance(a) => self.flow.measuring = Some(usize::from(*a == Axis::Y)),
            Request::Calibrate { label, .. } if label == DELAY => {
                if self.flow.delay != Delay::No {
                    self.flow.cell = None;
                }
                self.flow.delay = Delay::No;
            }
            _ => {}
        }
    }

    /// Without `heater.last` nothing replaces a heater's old result when
    /// its next run fails.
    fn forget_result(&mut self, heater: &str) {
        if self.flow.no_last
            && let Some(l) = &mut self.flow.last
        {
            l.heaters.retain(|x| x.heater != heater);
        }
    }

    /// A progress line of a run: whose it is.
    pub(super) fn flow_progress(&mut self, op: &str, line: &str) {
        match op {
            "heater-calibrate" => self.flow.started = true,
            // The page follows the axis measured.
            "resonance" => {
                let i = match line.split_once(':').map(|(a, _)| a) {
                    Some("X") => 0,
                    Some("Y") => 1,
                    _ => return,
                };
                self.flow.axis = Some(i);
                self.flow.measuring = Some(i);
            }
            _ => {}
        }
    }

    /// The state as it is now: whether Z was homed since the nozzle was
    /// said to rest on the bed or the delay was measured, whether the
    /// heater chosen is still there, and, while a heater calibration
    /// runs, which heater it is.
    pub(super) fn flow_watch(&mut self) {
        let homed = self.homed();
        if self.doc.is_some() {
            self.flow.on_bed = match self.flow.on_bed {
                Some(true) if homed[2] => None,
                Some(seen) => Some(seen || !homed[2]),
                None => None,
            };
            self.flow.delay = match self.flow.delay {
                Delay::Measured if !homed[2] => Delay::ZLost,
                Delay::ZLost if homed == [true; 3] => Delay::Homed,
                d => d,
            };
        }
        let all = self.cal_heaters();
        if !self.heating()
            && !all.is_empty()
            && self.flow.heater.as_ref().is_some_and(|h| !all.contains(h))
        {
            self.flow.heater = None;
            self.flow.heat = HeatStep::Choose;
        }
        if !self.heating() {
            return;
        }
        let own = self.busy(Slot::Calib);
        if !own {
            self.flow.asked = None;
        }
        let now = self
            .doc
            .iter()
            .flat_map(|d| &d.heaters)
            .find(|h| h.control.as_deref() == Some("calibration"))
            .map(|h| h.name.clone());
        if let Some(h) = now {
            if !own {
                self.forget_result(&h);
            }
            self.flow.started = true;
            self.flow.ran = Some(h);
        } else if let Some((h, _, _)) = &self.flow.asked {
            self.flow.ran = Some(h.clone());
        }
    }

    /// The daemon's command `ended`: a heater calibration that ran shows
    /// its result. `true`: the heaters' results are read again.
    pub(super) fn flow_ended(&mut self, ended: &str) -> bool {
        match ended {
            "heater.calibrate" => {
                if std::mem::take(&mut self.flow.started) {
                    self.flow.heat = HeatStep::Result;
                    self.flow.config = false;
                    if let Some(h) = self.flow.ran.take() {
                        self.flow.heater = Some(h);
                    }
                }
                true
            }
            "config.reload" | "session.reconnect" => {
                self.flow.delay = Delay::No;
                true
            }
            "resonance.measure" => {
                self.flow.measuring = None;
                false
            }
            "heater.apply" => true,
            _ => false,
        }
    }

    /// This display's own calibration answered: shown even by a daemon
    /// without `heater.last`.
    pub(in crate::view) fn heat_answered(&mut self, r: HeaterCalibrateResult) {
        let pid = self
            .flow
            .asked
            .as_ref()
            .is_some_and(|(_, _, m)| *m == HeaterCalibrateMethod::Pid);
        self.flow.no_pid = (pid && r.pid.is_none()).then(|| r.clone());
        let l = HeaterLast {
            heater: r.heater.clone(),
            gains: (r.pid.is_some() && r.saved.is_some()).then_some(HeaterGains::Standard),
            result: Some(r),
            error: None,
            cleared: false,
        };
        let all = &mut self.flow.last.get_or_insert_default().heaters;
        all.retain(|x| x.heater != l.heater);
        all.push(l);
    }

    /// Other gains are in use.
    pub(in crate::view) fn gains_applied(&mut self, a: kiseki_api::HeaterApplyResult) {
        for l in self.flow.last.iter_mut().flat_map(|l| &mut l.heaters) {
            if l.heater == a.heater {
                l.gains = Some(a.gains);
                if let Some(r) = &mut l.result {
                    r.saved = Some(a.saved.clone());
                    r.not_saved = None;
                    r.config_text = a.config_text.clone();
                }
            }
        }
    }

    /// The output of a load cell command run from here.
    pub(super) fn cell_output(&mut self, what: &str, lines: &[String]) {
        if what == READ {
            self.flow.cell = Some(cal_text::cell_read(lines, self.flow.mean));
            self.flow.mean = cal_text::cell_mean(lines);
            self.flow.bad = cal_text::cell_bad(lines);
        } else {
            self.flow.cell = Some(cal_text::cell_delay(lines));
            self.flow.bad = false;
            self.flow.delay = Delay::Measured;
        }
    }

    /// Another heater of the list (`by`: -1 or 1).
    pub(in crate::view) fn cal_pick(&mut self, app: &ui::App, by: i32) {
        let all = self.cal_heaters();
        let Some(h) = self.heat_chosen() else { return };
        let i = all.iter().position(|x| *x == h).unwrap_or(0);
        let n = if by < 0 { i + all.len() - 1 } else { i + 1 };
        self.flow.heater = all.get(n % all.len()).cloned();
        self.refresh(app);
    }

    /// The method: 0 the model, 1 PID.
    pub(in crate::view) fn cal_heat_method(&mut self, app: &ui::App, i: i32) {
        self.flow.pid = i == 1;
        self.refresh(app);
    }

    /// A target key (`by`: -1 or 1), held to the heater's limit.
    pub(in crate::view) fn cal_target(&mut self, app: &ui::App, by: i32) {
        let Some(h) = self.heat_chosen() else { return };
        let limit = self.extra.limit(&h).unwrap_or(f64::INFINITY);
        let v = self.heat_target(&h) + TARGET_STEP * f64::from(by.signum());
        self.flow
            .targets
            .insert(h, v.max(TARGET_LEAST).min(limit).max(0.0));
        self.refresh(app);
    }

    /// The input shaper page's axis.
    pub(in crate::view) fn cal_axis(&mut self, app: &ui::App, i: i32) {
        // The page is the running measurement's.
        if self.measures() {
            return;
        }
        self.flow.axis = Some(usize::from(i == 1));
        self.withdraw(app);
        self.refresh(app);
    }

    /// A step's button that asks nothing: 0 the left one, 1 the right.
    pub(in crate::view) fn cal_go(&mut self, app: &ui::App, i: i32) {
        if !self.settled(self.cal_at) {
            return;
        }
        match app.global::<ui::Calib>().get_page() {
            HEATERS if !self.heating() => match (self.flow.heat, i) {
                (HeatStep::Choose, 0) if self.heat_last().is_some() => {
                    self.flow.heater = self.heat_chosen();
                    self.flow.config = false;
                    self.flow.heat = HeatStep::Result;
                }
                (HeatStep::Choose, 1) if self.heat_chosen().is_some() => {
                    self.flow.heater = self.heat_chosen();
                    self.flow.heat = HeatStep::Target;
                }
                (HeatStep::Target | HeatStep::Result, 0) => self.flow.heat = HeatStep::Choose,
                (HeatStep::Result, 1) => self.flow.config = !self.flow.config,
                _ => return,
            },
            PROBE => {
                if self.tap().is_none() || self.taps() {
                    return;
                }
                self.withdraw(app);
                self.flow.tap = match (self.flow.tap, i) {
                    (None, 1) => Some(TapStep::Home),
                    (Some(TapStep::Home), 1) => Some(TapStep::Offset),
                    (Some(TapStep::Offset), 1) => Some(TapStep::Sensitivity),
                    (Some(TapStep::Sensitivity), 0) => Some(TapStep::Offset),
                    (Some(TapStep::Offset), 0) => Some(TapStep::Home),
                    (Some(TapStep::Home), 0) => None,
                    _ => return,
                };
            }
            LOAD_CELL if i == 0 => {
                if self.cal_why().idle.is_some() {
                    return;
                }
                self.withdraw(app);
                self.cal_asked = Some(calib::CELL_READ.into());
                self.send(
                    app,
                    vec![Request::Calibrate {
                        line: "LOAD_CELL_READ".into(),
                        label: READ.into(),
                    }],
                );
            }
            _ => return,
        }
        self.refresh(app);
    }

    /// The page of what runs or is open now.
    pub(super) fn running_page(&self) -> Option<i32> {
        let d = self.doc.as_ref()?;
        let session = d.eddy.as_ref().is_some_and(|e| e.session.is_some());
        if session {
            return Some(PROBE);
        }
        self.cal_running()?;
        match (d.queue.running.as_deref()?, self.cal_op_now()) {
            ("heater.calibrate" | "heater.apply", _) => Some(HEATERS),
            ("resonance.measure" | "resonance.apply", _) => Some(SHAPER),
            ("eddy.start" | "eddy.accept" | "eddy.sensitivity", _) => Some(PROBE),
            ("gcode.run", Some(calib::HOME_TAP)) => Some(PROBE),
            ("gcode.run", Some("bed-mesh")) => Some(MESH),
            ("gcode.run", Some("z-tilt" | "quad-gantry-level")) => Some(super::LEVEL),
            ("gcode.run", Some(calib::CELL_READ | calib::CELL_DELAY)) => Some(LOAD_CELL),
            _ => None,
        }
    }

    fn heat_step(&self, w: &calib::CalWhy, wide: bool) -> Step {
        let name = |h: Option<String>| h.map_or("Heater".to_string(), |h| cap(&h));
        if self.heating() {
            let line = if self.cal_line.is_empty() {
                "Starting.".to_string()
            } else {
                cap(&self.cal_line)
            };
            return Step {
                head: format!("Step 3 of 4: {}", name(self.flow.ran.clone())),
                body: (line.clone(), line),
                ..Step::default()
            };
        }
        let chosen = self.heat_chosen();
        match self.flow.heat {
            HeatStep::Choose => Step {
                head: "Step 1 of 4: Heater".into(),
                body: if self.flow.pid {
                    texts(
                        "PID is the control most firmware uses. The heater may start warm.",
                        "The usual control. May start warm.",
                    )
                } else {
                    texts(
                        "Model holds more closely, knows the fan and notices a sensor that \
                         reads wrong. Best for a hotend. Start it cold.",
                        "Best for a hotend. Start it cold.",
                    )
                },
                left: if self.heat_last().is_some() {
                    "Last result"
                } else {
                    ""
                },
                right: if chosen.is_some() { "Next" } else { "" },
                ..Step::default()
            },
            HeatStep::Target => Step {
                head: format!("Step 2 of 4: {}", name(chosen)),
                body: if self.flow.pid {
                    texts(
                        "PID, at the temperature you print at. The first swing goes a few \
                         degrees past it: leave room below max-temp.",
                        "PID, at your print temperature.",
                    )
                } else {
                    texts(
                        "Model, for the temperature you print at. It heats part of the way at \
                         full power, then holds there and at the target until the duty is \
                         steady: 5 to 20 minutes.",
                        "Model, for your print temperature.",
                    )
                },
                left: "Back",
                a: Some(("fit", "Start", "Start", w.heat.is_none())),
                note: w.heat.clone(),
                ..Step::default()
            },
            HeatStep::Result => {
                let head = format!("Step 4 of 4: {}", name(chosen.clone()));
                let Some(l) = self.heat_last() else {
                    let t = if self.flow.no_last {
                        "This ks-printer keeps no results."
                    } else {
                        "Reading the result."
                    };
                    return Step {
                        head,
                        body: texts(t, t),
                        left: "Done",
                        left_primary: true,
                        ..Step::default()
                    };
                };
                let config = cal_text::unsaved_config(l);
                let no_pid = l.result.is_some() && l.result == self.flow.no_pid;
                let other = cal_text::other_gains(l);
                Step {
                    head,
                    body: match config {
                        Some(c) if self.flow.config => (c.into(), c.into()),
                        _ => cal_text::heater_result(l, no_pid),
                    },
                    left: "Done",
                    // An unsaved result is lost without its config text.
                    left_primary: config.is_none() || self.flow.config,
                    right: match config {
                        Some(_) if self.flow.config => "Result",
                        Some(_) => "Config text",
                        None => "",
                    },
                    a: other.map(|g| {
                        let label = match (g, wide) {
                            (HeaterGains::Aggressive, true) => "More aggressive",
                            (HeaterGains::Aggressive, false) => "Aggressive",
                            (HeaterGains::Standard, true) => "Standard gains",
                            (HeaterGains::Standard, false) => "Standard",
                        };
                        ("gains", label, "Use", w.heat.is_none())
                    }),
                    note: other.and(w.heat.clone()),
                    ..Step::default()
                }
            }
        }
    }

    fn cell_step(&self, w: &calib::CalWhy) -> Step {
        let homed = self.homed();
        let all = homed == [true; 3];
        let on = w.idle.is_none();
        if self.delays() {
            return Step {
                head: "Step 3 of 4: Delay".into(),
                body: texts(
                    "The nozzle touches the bed several times, at two speeds.",
                    "The nozzle touches the bed several times.",
                ),
                left: "Read",
                a: Some(("cell-delay", "Measure", "Measure", on)),
                note: w.idle.clone(),
                ..Step::default()
            };
        }
        let read = self.flow.cell.is_some() && !self.flow.bad;
        let again = matches!(self.flow.delay, Delay::Measured | Delay::ZLost);
        let done = self.flow.delay == Delay::Homed;
        let a = if homed == [true, true, false] || self.flow.delay == Delay::Measured && all {
            ("home-z", "Home Z", "Home Z", on)
        } else if !all {
            ("home-all", "Home all", "Home", on)
        } else {
            ("cell-delay", "Measure", "Measure", on)
        };
        let head = if self.flow.bad {
            "Step 1 of 4: Reading"
        } else if done {
            "Load cell: done"
        } else if again {
            "Step 4 of 4: Home Z again"
        } else if !read {
            "Step 1 of 4: Reading"
        } else if !all {
            "Step 2 of 4: Home"
        } else {
            "Step 3 of 4: Delay"
        };
        // What is next, in the words of the button that does it.
        let next = if self.flow.bad {
            texts(
                "Check the load cell first, then read it again.",
                "Check the load cell first.",
            )
        } else if done {
            texts("The load cell is calibrated.", "Calibrated.")
        } else {
            match (a.0, again) {
                ("home-z", true) => texts("Next: home Z, now with the new delay.", "Next: home Z."),
                ("home-z", false) => texts("Next: home Z.", "Next: home Z."),
                ("home-all", true) => texts(
                    "Next: home all axes, now with the new delay.",
                    "Next: home all.",
                ),
                ("home-all", false) => texts("Next: home all axes.", "Next: home all."),
                _ => texts(
                    "Next: measure the delay from touch to reading. The nozzle touches the bed \
                     several times.",
                    "Next: the nozzle touches the bed several times.",
                ),
            }
        };
        let body = match &self.flow.cell {
            // The result of a reading or a measurement, and what is next.
            Some(c) => (
                format!("{}\n{}", c.0, next.0),
                format!("{}\n{}", c.1, next.1),
            ),
            None => texts(
                "Read the load cell at rest. Nothing moves. No reading should fail, and the \
                 spread should stay below tare-spread. Then read it again while you press \
                 the nozzle up gently with a finger: the mean shows the direction.",
                "Nothing moves. Read it at rest, then again while you press the nozzle up \
                 gently.",
            ),
        };
        Step {
            head: head.into(),
            body,
            left: "Read",
            left_primary: self.flow.bad || !(read || again || done),
            quiet: done,
            a: Some(a),
            note: w.idle.clone(),
            ..Step::default()
        }
    }

    /// The delay was measured and the state still shows Z homed: Home Z is
    /// next all the same.
    pub(super) fn home_z_again(&self) -> bool {
        self.flow.delay == Delay::Measured
    }

    /// The nozzle may rest on the bed: Z is lifted first. (A measurement
    /// another client runs all the same has its page.)
    pub(super) fn lift_now(&self) -> bool {
        self.flow.on_bed.is_some() && !self.measures() && !self.delays()
    }

    /// The eddy probe's tap; none while its calibration session is open.
    pub(super) fn tap(&self) -> Option<&kiseki_api::EddyTap> {
        let e = self.doc.as_ref()?.eddy.as_ref()?;
        e.tap.as_ref().filter(|_| e.session.is_none())
    }

    /// The eddy page shows the tap's steps: opened here, or a tap runs.
    pub(super) fn tap_open(&self) -> bool {
        self.tap().is_some() && (self.flow.tap.is_some() || self.taps())
    }

    /// Z homes by tap, or the sensitivity is measured.
    fn taps(&self) -> bool {
        self.measures_tap()
            || self.cal_op_now() == Some(calib::HOME_TAP) && self.cal_running().is_some()
    }

    /// The tap's sensitivity is measured (by any client).
    fn measures_tap(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| d.queue.running.as_deref() == Some("eddy.sensitivity"))
    }

    fn tap_step(&self, w: &calib::CalWhy) -> Step {
        let Some(t) = self.tap() else {
            return Step::default();
        };
        if self.taps() {
            return Step {
                head: if self.measures_tap() {
                    "Tap: measuring".into()
                } else {
                    "Tap: homing Z".into()
                },
                body: texts(
                    "The nozzle touches the bed several times.",
                    "The nozzle touches the bed.",
                ),
                ..Step::default()
            };
        }
        let [x, y, z] = self.homed();
        let idle = w.idle.is_none();
        match self.flow.tap.unwrap_or(TapStep::Home) {
            TapStep::Home => {
                let tap = t.homed.as_ref().map_or(
                    (
                        "No homing by tap yet.".to_string(),
                        "No homing by tap yet.".to_string(),
                    ),
                    |h| {
                        // The result stays when Z is lost.
                        let now = if z { "" } else { " Z is not homed now." };
                        (
                            format!(
                                "Last homing by tap: bed {:+.3} mm from the Z 0 before, spread \
                                 {:.3} mm, {} of {} taps used.{now}",
                                h.z, h.spread, h.samples, h.taps
                            ),
                            if z {
                                format!("Last tap: bed {:+.3} from old Z 0.", h.z)
                            } else {
                                format!("Z not homed. Last tap: {:+.3}.", h.z)
                            },
                        )
                    },
                );
                let cor = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.eddy.as_ref()?.correction.as_ref());
                let cor = cor.map_or(
                    (
                        "No correction in force.".to_string(),
                        "No correction.".to_string(),
                    ),
                    |c| {
                        (
                            format!(
                                "Correction in force: offset {:+.3} mm, scale {:.3}.",
                                c.offset_mm, c.scale
                            ),
                            format!("Correction {:+.3} mm, x {:.3}.", c.offset_mm, c.scale),
                        )
                    },
                );
                let last = self.extra.eddy_last.as_ref().map_or(String::new(), |l| {
                    format!(
                        "\nLast probed point: {:+.3} mm, spread {:.3} mm, {} readings, by {}.",
                        l.z, l.spread, l.samples, l.method
                    )
                });
                Step {
                    head: "Tap: home Z".into(),
                    body: (
                        format!("{}\n{}{last}", tap.0, cor.0),
                        format!("{}\n{}", tap.1, cor.1),
                    ),
                    left: "Back",
                    right: "Next",
                    a: Some(("tap-home", "Tap Z", "Home", idle && x && y)),
                    note: w
                        .idle
                        .clone()
                        .or_else(|| (!(x && y)).then(|| "Home X and Y first.".into())),
                    ..Step::default()
                }
            }
            TapStep::Offset => {
                let z = self.doc.as_ref().map_or(0.0, |d| d.gcode_offset.z);
                Step {
                    head: "Tap: save Z offset".into(),
                    body: (
                        format!(
                            "Live Z offset {z:+.3} mm, the tap's adjust {:+.3} mm. Save adds the \
                             offset to adjust and sets it to 0. Nothing moves.",
                            t.adjust_mm
                        ),
                        format!("Live offset {z:+.3} mm, adjust {:+.3} mm.", t.adjust_mm),
                    ),
                    left: "Back",
                    right: "Next",
                    a: Some(("tap-offset", "Save", "Save", idle)),
                    note: w.idle.clone(),
                    ..Step::default()
                }
            }
            TapStep::Sensitivity => {
                let now = t.sensitivity_hz;
                let body = match &t.measured {
                    None => (
                        format!(
                            "In use: {now:.0} Hz. Measuring takes about two minutes; the nozzle \
                             touches the bed. Nothing is saved."
                        ),
                        format!("In use: {now:.0} Hz. The nozzle touches the bed."),
                    ),
                    Some(f) => (
                        format!(
                            "In use: {now:.0} Hz. Measured: {:.0} to {:.0} Hz, best {:.0} Hz, \
                             which presses {:.3} mm, at most {:.3} mm.",
                            f.lowest_hz, f.highest_hz, f.recommended_hz, f.press_mm, f.press_max_mm
                        ),
                        format!(
                            "In use {now:.0}, best {:.0} Hz ({:.0} to {:.0}).",
                            f.recommended_hz, f.lowest_hz, f.highest_hz
                        ),
                    ),
                };
                Step {
                    head: "Tap: sensitivity".into(),
                    body,
                    left: "Back",
                    // Beside two other buttons the longer word is cut.
                    a: Some((
                        "tap-measure",
                        if t.measured.is_some() {
                            "Again"
                        } else {
                            "Measure"
                        },
                        "Measure",
                        w.probe.is_none(),
                    )),
                    b: t.measured
                        .is_some()
                        .then_some(("tap-apply", "Use it", "Use", idle)),
                    note: w.probe.clone(),
                    ..Step::default()
                }
            }
        }
    }

    /// The load cell's delay is being measured.
    fn delays(&self) -> bool {
        self.cal_op_now() == Some(calib::CELL_DELAY) && self.cal_running().is_some()
    }

    /// The step of a page that homes or probes while the nozzle may rest
    /// on the bed. Home stays, not as the button to press next, on the
    /// load cell's page.
    fn lift_step(&self, page: i32, w: &calib::CalWhy) -> Step {
        let on = w.idle.is_none();
        let homed = self.homed();
        Step {
            head: "Lift Z first".into(),
            body: texts(
                "Refused: the nozzle may rest on the bed, or something presses on it. Lift Z, \
                 then home. Homing again without that could press the nozzle harder on the bed.",
                "Refused: the nozzle may rest on the bed. Lift Z, then home.",
            ),
            a: Some(("lift-z", "Lift Z 2 mm", "Lift", on)),
            b: match homed {
                _ if page != LOAD_CELL => None,
                [true, true, false] => Some(("home-z", "Home Z", "Home Z", on)),
                [true, true, true] => None,
                _ => Some(("home-all", "Home all", "Home", on)),
            },
            note: w.idle.clone(),
            ..Step::default()
        }
    }

    /// A resonance measurement runs (any client's).
    fn measures(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| d.queue.running.as_deref() == Some("resonance.measure"))
    }

    fn shaper_step(&self, w: &calib::CalWhy) -> Step {
        let i = self.shaper_axis();
        let n = ["X", "Y"][i];
        let homed = self.homed();
        let xy = homed[0] && homed[1];
        let axis = self
            .resonance
            .as_ref()
            .map(|r| if i == 0 { &r.x } else { &r.y });
        let result = axis.filter(|a| a.error.is_none()).and_then(|a| {
            a.result
                .as_ref()
                .and_then(|r| r.candidates.get(r.suggested).map(|c| (r, c)))
        });
        let measure = |label: &'static str| {
            Some(if xy || w.resonance[i].is_some() && w.idle.is_some() {
                (
                    ["shaper-x", "shaper-y"][i],
                    label,
                    "Measure",
                    w.resonance[i].is_none(),
                )
            } else {
                ("home-xy", "Home X and Y", "Home", w.idle.is_none())
            })
        };
        if self.measures() {
            return Step {
                head: match self.flow.measuring {
                    Some(i) => format!("Step 3 of 4: Measuring {}", ["X", "Y"][i]),
                    None => "Step 3 of 4: Measuring".into(),
                },
                body: if self.cal_line.is_empty() {
                    texts("The head shakes: keep clear.", "Keep clear.")
                } else {
                    let l = &self.cal_line;
                    texts(
                        &format!("{l}\nThe head shakes: keep clear."),
                        &format!("{l}\nKeep clear."),
                    )
                },
                ..Step::default()
            };
        }
        if let Some((r, c)) = result {
            let flagged = r.flagged || r.unresolved;
            // No figure for a result that is not clear; of an estimate only
            // the worst case.
            let left = if r.unresolved {
                String::new()
            } else if r.warning.is_some() {
                let n = (c.worst * 100.0 - 1e-9).ceil().max(1.0);
                format!(", probably under {n:.0} % left")
            } else {
                format!(", {:.0} % left", c.remaining * 100.0)
            };
            let line = format!(
                "{n}: {} {:.1} Hz{left}.",
                c.shaper.to_uppercase(),
                c.frequency
            );
            let modes = r
                .modes
                .iter()
                .map(|m| format!("{:.1} Hz", m.frequency))
                .collect::<Vec<_>>()
                .join(", ");
            let mut full = line.clone();
            if !modes.is_empty() {
                full.push_str(&format!(" Resonances: {modes}."));
            }
            if r.advice.is_none() && !r.unresolved {
                full.push_str(" Apply uses this shaper from now on and saves it.");
            }
            let mut short = line;
            if let Some(advice) = &r.advice {
                full.push_str(&format!(" Not applied: {advice}."));
                short.push_str(" Not clear: see the web interface.");
            } else if r.unresolved {
                full.push_str(" Not applied: the frequency is not clear. Measure again.");
                short.push_str(" Not clear: see the web interface.");
            } else if let Some(w) = &r.warning {
                full.push_str(&format!(" {w} Check with a test print."));
                short.push_str(" Shape not ideal: an estimate.");
            } else if flagged {
                full.push_str(
                    " The measurement is flagged: look at its plot in the web interface.",
                );
                short.push_str(" Flagged: see the web interface.");
            }
            return Step {
                head: format!("Step 4 of 4: {n} result"),
                body: (full, short),
                a: Some((
                    ["apply-x", "apply-y"][i],
                    ["Apply X", "Apply Y"][i],
                    "Apply",
                    w.apply[i].is_none(),
                )),
                b: measure(["Measure X", "Measure Y"][i]),
                note: w.apply[i].clone().or_else(|| w.resonance[i].clone()),
                ..Step::default()
            };
        }
        let failed = axis.and_then(|a| a.error.as_ref());
        let body = match (failed, axis.is_some_and(|a| a.cleared)) {
            (Some(e), _) => {
                let s = format!("{n} failed: {}.", e.trim_end_matches('.'));
                (s.clone(), s)
            }
            (None, true) => texts(
                "The result was cleared by a reload or reconnect: measure again.",
                "The result was cleared.",
            ),
            _ => texts(
                "The head shakes along this axis for about a minute, fast. Move it to the \
                 middle first, clear of the bed.",
                "Shakes fast, about a minute. Head in the middle, clear of the bed.",
            ),
        };
        Step {
            head: if xy {
                format!("Step 2 of 4: Measure {n}")
            } else {
                "Step 1 of 4: Home".into()
            },
            body,
            a: measure(["Measure X", "Measure Y"][i]),
            note: w.resonance[i].clone(),
            ..Step::default()
        }
    }

    pub(super) fn homed(&self) -> [bool; 3] {
        self.doc
            .as_ref()
            .and_then(|d| d.machine.as_ref())
            .map_or([false; 3], |m| m.homed)
    }

    /// The stepped page's properties. What it shows as one text: a
    /// change of it is a new step.
    pub(super) fn show_step(&self, app: &ui::App, page: i32, w: &calib::CalWhy) -> String {
        let c = app.global::<ui::Calib>();
        let s = match page {
            HEATERS => {
                let win = app.window();
                let width = win.size().to_logical(win.scale_factor()).width;
                self.heat_step(w, width >= 800.0)
            }
            LOAD_CELL | SHAPER if self.lift_now() => self.lift_step(page, w),
            PROBE if self.tap_open() && self.lift_now() => self.lift_step(page, w),
            PROBE if self.tap_open() => self.tap_step(w),
            LOAD_CELL => self.cell_step(w),
            SHAPER => self.shaper_step(w),
            _ => Step::default(),
        };
        let (none, off) = (("", "", ""), false);
        let split = |x: Option<(&'static str, &'static str, &'static str, bool)>| {
            x.map_or((none, off), |(k, l, y, on)| ((k, l, y), on))
        };
        let ((key, button, yes), on) = split(s.a);
        let ((b_key, b_button, b_yes), b_on) = split(s.b);
        c.set_head(s.head.as_str().into());
        c.set_body(s.body.0.into());
        c.set_body_short(s.body.1.into());
        c.set_left(s.left.into());
        c.set_left_primary(s.left_primary);
        c.set_quiet(s.quiet);
        c.set_left_on(page != LOAD_CELL || w.idle.is_none());
        c.set_right(s.right.into());
        c.set_key(key.into());
        c.set_button(button.into());
        c.set_yes(yes.into());
        c.set_on(on);
        c.set_b_key(b_key.into());
        c.set_b_button(b_button.into());
        c.set_b_yes(b_yes.into());
        c.set_b_on(b_on);
        c.set_note(s.note.unwrap_or_default().into());

        // The heater page's own rows.
        c.set_heat_step(if page != HEATERS {
            0
        } else if self.heating() {
            3
        } else {
            match self.flow.heat {
                HeatStep::Choose => 1,
                HeatStep::Target => 2,
                HeatStep::Result => 4,
            }
        });
        let all = self.cal_heaters();
        let chosen = self.heat_chosen();
        c.set_heat_many(all.len() > 1);
        c.set_heat_method(i32::from(self.flow.pid));
        let heater = |h: &Option<String>| {
            self.doc
                .iter()
                .flat_map(|d| &d.heaters)
                .find(|x| Some(&x.name) == h.as_ref())
        };
        let temp = |h: &Option<String>| {
            heater(h)
                .and_then(|x| x.temp)
                .map_or("–".to_string(), |t| format!("{t:.0}°"))
        };
        c.set_heat_name(
            chosen
                .as_deref()
                .map(cap)
                .unwrap_or("No heater".into())
                .into(),
        );
        let mut now = temp(&chosen);
        if let Some(ctl) = heater(&chosen).and_then(|x| x.control.as_deref()) {
            now.push_str(&format!(", {ctl}"));
        }
        if let Some(l) = chosen.as_deref().and_then(|h| self.extra.limit(h)) {
            now.push_str(&format!(", up to {}", cal_text::degrees(l)));
        }
        c.set_heat_now(now.into());
        let target = chosen.as_deref().map_or(0.0, |h| self.heat_target(h));
        c.set_heat_target(cal_text::degrees(target).into());
        c.set_heat_temp(
            match &self.flow.asked {
                Some((h, t, _)) if self.heating() && self.flow.ran.as_ref() == Some(h) => {
                    format!("{} / {}", temp(&self.flow.ran), cal_text::degrees(*t))
                }
                _ => temp(&self.flow.ran),
            }
            .into(),
        );
        // The input shaper page's switch.
        c.set_axis(i32::try_from(self.shaper_axis()).unwrap_or(0));
        c.set_axis_on(!self.measures());
        c.set_axis_x(self.axis_label(0).into());
        c.set_axis_y(self.axis_label(1).into());
        format!("{}|{key}|{button}|{b_key}|{}", s.head, s.right)
    }

    /// An axis on the switch, with what its last run gave.
    fn axis_label(&self, i: usize) -> String {
        let n = ["X", "Y"][i];
        let Some(last) = &self.resonance else {
            return n.into();
        };
        let a = if i == 0 { &last.x } else { &last.y };
        if a.error.is_some() {
            return format!("{n}: failed");
        }
        match a
            .result
            .as_ref()
            .and_then(|r| r.candidates.get(r.suggested))
        {
            Some(c) => format!("{n}: {} {:.0} Hz", c.shaper.to_uppercase(), c.frequency),
            None => format!("{n}: not measured"),
        }
    }

    /// The shaper in force on the axis shown.
    pub(super) fn shaper_in_use(&self) -> String {
        match &self.extra.shaper {
            Some(s) => {
                let i = self.shaper_axis();
                let n = ["X", "Y"][i];
                let a = axis_shaper(if i == 0 { &s.x } else { &s.y }, n);
                match a.strip_suffix(&format!(" {n}")) {
                    Some(k) if !a.starts_with("none") => format!("In use on {n}: {k}."),
                    _ => format!("In use on {n}: none."),
                }
            }
            None => String::new(),
        }
    }
}

/// The axis of a shaper's question.
pub(super) fn axis(i: usize) -> Axis {
    if i == 0 { Axis::X } else { Axis::Y }
}
