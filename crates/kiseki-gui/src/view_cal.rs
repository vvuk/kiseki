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
use crate::msg::{Axis, Homing, Request};
use crate::ui;

/// The eddy session's Z keys, mm.
pub const Z_KEYS: [f64; 6] = [-1.0, -0.1, -0.01, 0.01, 0.1, 1.0];

/// The pages: mesh, level Z, eddy probe, input shaper, heater model.
const TITLES: [&str; 5] = [
    "Bed mesh",
    "Level Z",
    "Probe",
    "Input shaper",
    "Heater model",
];

/// The pages offered: those whose capability is available (the daemon
/// not saying, or the config not loading, counts as available), the eddy
/// probe's also only with an eddy probe in the state; the heater model
/// always. The input shaper needs one axis.
pub(super) fn pages(extra: &crate::msg::Extra, eddy: bool) -> Vec<i32> {
    let off = |f: fn(
        &kiseki_api::objects::CapabilitiesObj,
    ) -> &Option<kiseki_api::objects::Capability>| { extra.unavailable(f).is_some() };
    let shaper = off(|c| &c.resonance_x) && off(|c| &c.resonance_y);
    (0..5)
        .filter(|p| match p {
            0 => !off(|c| &c.bed_mesh),
            1 => !off(|c| &c.z_tilt),
            2 => eddy && !off(|c| &c.eddy_calibration),
            3 => !shaper,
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

    /// The heaters the fits are for.
    pub(super) fn fit_heaters(&self) -> [Option<String>; 2] {
        self.hotend_and_bed()
    }

    /// The fits' targets, °C, exactly what a fit sends: the first
    /// preset's hotend and bed values; one of 0 (a preset for the other
    /// heater only) or above the heater's highest target falls back to
    /// [`FIT_DEFAULT`], and that is held to the highest target (0: no
    /// target, the fit is disabled with the reason).
    pub(super) fn fit_targets(&self) -> [f64; 2] {
        let first = self
            .choices
            .presets
            .first()
            .map_or(FIT_DEFAULT, |p| [p.hotend, p.bed]);
        let heaters = self.fit_heaters();
        [0, 1].map(|i| {
            let limit = heaters[i]
                .as_deref()
                .and_then(|h| self.extra.limit(h))
                .unwrap_or(f64::INFINITY);
            let v = first[i];
            if v > 0.0 && v <= limit {
                v
            } else {
                FIT_DEFAULT[i].min(limit).max(0.0)
            }
        })
    }

    /// What runs now.
    pub(super) fn cal_running(&self) -> Option<Running> {
        let doc = self.doc.as_ref()?;
        let op = self.cal_op.as_deref().or_else(|| {
            // Named by this display's own request until the daemon's
            // first progress event names it.
            self.busy(crate::msg::Slot::Calib)
                .then_some(self.cal_asked.as_deref())
                .flatten()
        });
        calib::running(doc, op)
    }

    /// The shaper the daemon would apply on axis `i` now, as last read
    /// (`resonance.last`): (kind, frequency), or why there is none.
    fn shaper_result(&self, i: usize) -> Result<(String, f64), String> {
        match &self.resonance {
            Some(last) => calib::suggestion(last, i),
            None => Err(format!("No {} result to apply.", ["X", "Y"][i])),
        }
    }

    /// The reasons for the Calibrate screen's controls.
    pub(super) fn cal_why(&self) -> calib::CalWhy {
        let run = self.cal_running();
        let h = self.fit_heaters();
        calib::why(
            self.doc.as_ref(),
            &self.extra,
            self.up,
            run.as_ref(),
            [0, 1].map(|i| self.shaper_result(i).err()),
            [h[0].as_deref(), h[1].as_deref()],
            self.fit_targets(),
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
        match t {
            // The capability first, as the daemon refuses in that order.
            Topic::Mesh => ok(&self.extra.unavailable(|c| &c.bed_mesh).or(w.probe)),
            Topic::Level => ok(&self.extra.unavailable(|c| &c.z_tilt).or(w.probe)),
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
            Topic::FitHotend | Topic::FitBed => {
                let i = usize::from(t == Topic::FitBed);
                let h = self.fit_heaters()[i].clone()?;
                let v = self.fit_targets()[i];
                w.fit[i].is_none().then(|| format!("{h}:{v:?}"))
            }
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
            Topic::Level => (gcode("Z_TILT_ADJUST", "Level Z"), Some("z-tilt")),
            Topic::ShaperX => (Request::Resonance(Axis::X), None),
            Topic::ShaperY => (Request::Resonance(Axis::Y), None),
            Topic::ApplyX | Topic::ApplyY => {
                let mut p = subject.split(':');
                let (_, shaper, frequency) = (p.next()?, p.next()?, p.next()?.parse().ok()?);
                (
                    Request::ApplyShaper {
                        axis: if t == Topic::ApplyX { Axis::X } else { Axis::Y },
                        shaper: shaper.to_string(),
                        frequency,
                    },
                    None,
                )
            }
            Topic::FitHotend | Topic::FitBed => {
                let (h, v) = subject.rsplit_once(':')?;
                (
                    Request::HeaterFit {
                        heater: h.into(),
                        target: v.parse().ok()?,
                    },
                    None,
                )
            }
            Topic::EddyHome => (Request::Home(Homing::Xy), None),
            Topic::EddyHomeZ => (Request::Home(Homing::Z), None),
            Topic::EddyStart => (Request::EddyStart, None),
            Topic::EddyAccept => {
                let id = subject.rsplit_once(':')?.1.parse().ok()?;
                (Request::EddyAccept(id), None)
            }
            _ => return None,
        };
        if r.slot() == crate::msg::Slot::Calib {
            self.cal_asked = op.map(str::to_string);
        }
        Some(r)
    }

    /// What a calibration's question says: in full, and short.
    pub(super) fn cal_question(&self, t: Topic) -> (String, String) {
        let [h, b] = self.fit_heaters();
        let [vh, vb] = self.fit_targets();
        let axis = ["X", "Y"][axis_of(t)];
        match t {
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
                    format!("Use {s} {f:.1} Hz on {axis} from now on? It is saved."),
                    format!("Use {s} {f:.1} Hz?"),
                )
            }
            Topic::FitHotend | Topic::FitBed => {
                let (n, v) = if t == Topic::FitHotend {
                    (h.unwrap_or_default(), vh)
                } else {
                    (b.unwrap_or_default(), vb)
                };
                (
                    format!("Heat {n} to {v:.0}° and hold it there? It ends off."),
                    format!("Heat to {v:.0}°?"),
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
        if app.global::<ui::Calib>().get_page() == 3 {
            self.send(app, vec![Request::ResonanceLast]);
        }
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

    /// The Calibrate screen was entered: its first page.
    pub(super) fn cal_entered(&mut self, app: &ui::App) {
        let eddy = self.doc.as_ref().is_some_and(|d| d.eddy.is_some());
        app.global::<ui::Calib>().set_page(if app.get_medium() {
            pages(&self.extra, eddy).first().copied().unwrap_or(0)
        } else {
            -1
        });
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
        match op.as_str() {
            "bed-mesh" => self.cal_outcome[0].clear(),
            "z-tilt" => self.cal_outcome[1].clear(),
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
            if let Some(ended) = &self.cal_method {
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
            }
            self.cal_method = now;
        }
        let run = self.cal_running();
        let w = self.cal_why();
        let t = |x: &Option<String>| SharedString::from(x.as_deref().unwrap_or(""));
        c.set_why_probe(t(&w.probe));
        c.set_why_clear(t(&w.clear));
        c.set_why_resonance_x(t(&w.resonance[0]));
        c.set_why_resonance_y(t(&w.resonance[1]));
        c.set_why_apply_x(t(&w.apply[0]));
        c.set_why_apply_y(t(&w.apply[1]));
        c.set_why_fit_a(t(&w.fit[0]));
        c.set_why_fit_b(t(&w.fit[1]));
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
        let page = usize::try_from(c.get_page()).unwrap_or(5);
        let own = self.cal_outcome.get(page).cloned().unwrap_or_default();
        // The mesh page says the mesh held, whoever measured it; its own
        // outcome only without one (a Clear's line).
        let outcome = match (page, &self.extra.mesh) {
            (0, Some(m)) => mesh_line(m),
            (3, _) => "Apply also saves the shaper.".to_string(),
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
            Some(m) => {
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
            "Levels the bed or gantry with its Z motors, from the printer config's z-tilt \
             (ks-printer refuses it without one), then homes Z."
                .into(),
        );
        let (results, rest) = self.shaper_text(app.get_medium());
        c.set_shaper_results(results.into());
        c.set_shaper_text(rest.into());
        c.set_heater_text(self.heater_text().into());
        let [vh, vb] = self.fit_targets();
        c.set_fit_a(format!("Hotend {vh:.0}°").into());
        c.set_fit_b(format!("Bed {vb:.0}°").into());

        // The eddy session's step: a new one waits like a new page.
        let step = self.doc.as_ref().and_then(calib::eddy_step);
        if step != self.cal_step {
            self.cal_step = step;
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

    fn cal_details(&self) -> [String; 5] {
        let mesh = match &self.extra.mesh {
            Some(m) => format!(
                "{} × {}, range {:.2} mm",
                m.count[0], m.count[1], m.stats.range
            ),
            None => "No mesh held".into(),
        };
        let probe = match self.doc.as_ref().and_then(|d| d.eddy.as_ref()) {
            Some(e) if e.problem.is_some() => "Eddy probe: not working".into(),
            Some(e) if e.calibrated.is_some() => "Eddy probe, calibrated".into(),
            Some(_) => "Eddy probe, not calibrated".into(),
            None => String::new(),
        };
        let shaper = match &self.extra.shaper {
            Some(s) => format!("{}, {}", shaper_in(&s.x, "X"), shaper_in(&s.y, "Y")),
            None => "Not served".into(),
        };
        let heaters = self
            .fit_heaters()
            .iter()
            .flatten()
            .map(|h| cap(h))
            .collect::<Vec<_>>()
            .join(", ");
        [
            mesh,
            "From the config's z-tilt".into(),
            probe,
            shaper,
            heaters,
        ]
    }

    /// The input shaper page's text: each axis's last result (`medium`:
    /// with its config line), then what is in force.
    fn shaper_text(&self, medium: bool) -> (String, String) {
        // On the medium layout the list beside the page says what is in
        // force; that Apply saves is the page's status line.
        let rest = if medium {
            String::new()
        } else {
            match &self.extra.shaper {
                Some(x) => format!(
                    "In force: {}, {}.",
                    shaper_in(&x.x, "X"),
                    shaper_in(&x.y, "Y")
                ),
                None => "In force: not served.".into(),
            }
        };
        let Some(last) = &self.resonance else {
            return ("No measurement read yet.".into(), rest);
        };
        let mut s = String::new();
        for (n, a) in [("X", &last.x), ("Y", &last.y)] {
            if !s.is_empty() {
                s.push('\n');
            }
            // The latest run decides (the daemon applies nothing older).
            match (&a.error, &a.result) {
                (Some(e), _) => s.push_str(&format!("{n}: failed: {e}")),
                (None, Some(r)) => {
                    if let Some(c) = r.candidates.get(r.suggested) {
                        s.push_str(&format!(
                            "{n}: {} {:.1} Hz, {:.0} % left{}.",
                            c.shaper.to_uppercase(),
                            c.frequency,
                            c.remaining * 100.0,
                            if r.flagged || r.unresolved {
                                " (flagged: see the web interface)"
                            } else {
                                ""
                            },
                        ));
                        if medium {
                            s.push_str(&format!(" Config line: {}", c.config_line));
                        }
                    }
                }
                (None, None) if a.cleared => s.push_str(&format!("{n}: cleared.")),
                (None, None) => s.push_str(&format!("{n}: not measured.")),
            }
        }
        (s, rest)
    }

    fn heater_text(&self) -> String {
        let mut s = String::new();
        for h in self.fit_heaters().iter().flatten() {
            let ctl = self
                .doc
                .as_ref()
                .and_then(|d| d.heaters.iter().find(|x| &x.name == h))
                .and_then(|x| x.control.clone())
                .unwrap_or_else(|| "?".into());
            s.push_str(&format!("{}: control {ctl}.\n", cap(h)));
        }
        match &self.fit {
            Some(f) => {
                s.push_str(&format!("Last fit, {}: ", f.heater));
                if let Some(m) = &f.model {
                    s.push_str(&format!(
                        "gain {:.1}, time constant {:.1} s, dead time {:.1} s. ",
                        m.gain, m.time_constant, m.dead_time
                    ));
                }
                let what = match (&f.saved, &f.not_saved) {
                    (Some(_), _) => "Saved and in force:".to_string(),
                    (None, Some(why)) => format!("Not saved and not in force ({why}):"),
                    (None, None) => "Not saved: put this in its config and reload:".to_string(),
                };
                s.push_str(&format!("{what}\n{}", f.config_text));
            }
            None => s.push_str(
                "The fit heats at full power, coasts and holds; it starts cold and ends off.",
            ),
        }
        s
    }

    /// A calibration run from here printed its end (`gcode.run`): its
    /// result line, the last line of the output (an element may hold
    /// several lines: the whole Z levelling report is one).
    pub(super) fn cal_output(&mut self, what: &str, lines: &[String]) {
        if let Some(l) = result_line(lines) {
            self.cal_outcome[page_of(what)] = l;
        }
    }
}

/// The fits' targets without a preset that gives one: hotend, bed, °C.
pub const FIT_DEFAULT: [f64; 2] = [215.0, 60.0];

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

fn shaper_in(a: &kiseki_api::objects::ShaperAxis, n: &str) -> String {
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
    use kiseki_api::objects::{CapabilitiesObj, Capability};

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
    /// heater model is always there; the eddy page also needs the probe
    /// in the state.
    #[test]
    fn a_page_is_listed_by_its_capability() {
        assert_eq!(pages(&extra(|_| {}), true), [0, 1, 2, 3, 4]);
        assert_eq!(pages(&extra(|_| {}), false), [0, 1, 3, 4]);
        assert_eq!(
            pages(&extra(|c| c.bed_mesh = cap(false)), true),
            [1, 2, 3, 4]
        );
        assert_eq!(pages(&extra(|c| c.z_tilt = cap(false)), true), [0, 2, 3, 4]);
        assert_eq!(
            pages(&extra(|c| c.eddy_calibration = cap(false)), true),
            [0, 1, 3, 4]
        );
        // The probe capability alone does not hide a page: the mesh and
        // Level Z carry it in their own.
        assert_eq!(
            pages(&extra(|c| c.probe = cap(false)), true),
            [0, 1, 2, 3, 4]
        );
        let none = |c: &mut CapabilitiesObj| {
            c.bed_mesh = cap(false);
            c.z_tilt = cap(false);
            c.eddy_calibration = cap(false);
            c.resonance_x = cap(false);
            c.resonance_y = cap(false);
        };
        assert_eq!(pages(&extra(none), true), [4]);
    }

    /// The input shaper is listed while one axis can be measured, and
    /// each axis has its own reason.
    #[test]
    fn the_shaper_page_needs_one_axis() {
        let x = extra(|c| c.resonance_y = cap(false));
        assert_eq!(pages(&x, false), [0, 1, 3, 4]);
        assert_eq!(x.unavailable(|c| &c.resonance_x), None);
        assert_eq!(
            x.unavailable(|c| &c.resonance_y).as_deref(),
            Some("why not")
        );
        let both = extra(|c| {
            c.resonance_x = cap(false);
            c.resonance_y = cap(false);
        });
        assert_eq!(pages(&both, false), [0, 1, 4]);
    }

    /// No `capabilities` object (an older daemon), or a `null` field (the
    /// config does not load), is not "not available".
    #[test]
    fn a_missing_capability_offers_the_page() {
        assert_eq!(pages(&Extra::default(), true), [0, 1, 2, 3, 4]);
        let unloaded = extra(|c| *c = CapabilitiesObj::default());
        assert_eq!(pages(&unloaded, true), [0, 1, 2, 3, 4]);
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
