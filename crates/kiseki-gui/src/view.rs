// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The screens' side of the other threads, on the loop's thread: the
//! session's and the stop's messages applied to the Slint model, the
//! screens' requests handed to the session, and where the stop is drawn
//! handed to the touch thread: once when the view is made (the place is
//! layout arithmetic of the window's size, known before any frame), and
//! again after any frame that moved it.
//!
//! What the line under the top bar says, most important first:
//! 1. the touch thread ended: the stop does not work (red, stays);
//! 2. a stop that was NOT sent, had no answer or was refused (red, with
//!    a close button; a later stop sent clears it);
//! 3. no touch input: the stop cannot be tapped (amber, until the
//!    device is back);
//! 4. a request the daemon refused (amber, closable);
//! 5. the stop's own connection down while the session is up (amber);
//! 6. the session's connection lost (amber);
//! 7. the settings file's problems, from the start (amber, closable; the
//!    whole list is on This display and in the log).
//!
//! The guard next to the stop (from the touch thread) disables Recover
//! and the line's close button while it is on, and every button that
//! reaches into the stop's near-miss zone (the screens hold the zone,
//! set here from the stop's place).
//!
//! The screens' controls come here: the requests go to the session, one
//! of a kind at a time (a tap while one waits for its answer sends
//! nothing); the number pad's digits and limits ([`crate::pad`]); the
//! questions ([`crate::ask`]) with their 500 ms and 10 s, withdrawn when
//! their subject changes (compared on every state), the connection drops
//! or a stop is sent. What is shown is what the daemon serves: a target
//! typed is the entry until the daemon's state carries it.
//!
//! A slot is busy from its request until that request's one outcome
//! (answered, refused, not sent, or lost with the connection: see
//! [`crate::session`]), matched by its token; a lost connection frees
//! every slot here at once and nothing is asked while it is down. The
//! pad's presets, Off and Set, and the small sheets' sending controls,
//! act only 500 ms after the pad or sheet appeared, and never on a touch
//! that began before (a double tap opens and does nothing more).
//!
//! A message that arrives while a control's callback holds the state
//! waits in a backlog and is applied right after: none is dropped.
#![forbid(unsafe_code)]

#[path = "view_cal.rs"]
mod cal;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use kiseki_api::{Event, FileInfo, MacroInfo, StateDoc, Summary};
use kiseki_time::Clock;
use slint::{ComponentHandle as _, Model as _, ModelRc, SharedString, VecModel};

use crate::ask::{ASK_FOR, Asks, IGNORE, Topic};
use crate::controls::{self, Why};
use crate::defaults::Choices;
use crate::layout;
use crate::model;
use crate::msg::{Axis, Extra, Homing, Link, Request, SessionUi, Slot, StopUi, UiMsg};
use crate::pad::{self, Entry, Limit};
use crate::platform::Shell;
use crate::scroll::{Scroll, Tap};
use crate::session::Requests;
use crate::taps::Area;
use crate::touch::Touches;
use crate::ui;

/// The text of a stop that was not sent.
pub const NOT_SENT: &str = "Couldn't send emergency stop: printer NOT stopped.";
/// The text when the touch thread has ended.
pub const STOP_DEAD: &str = "The emergency stop on this screen is NOT working.";
/// The text while there is no touch input.
pub const NO_TOUCH: &str = "No touch input: the stop cannot be tapped.";

#[derive(Debug, Default)]
struct Lines {
    /// The stop's red line: (text, detail).
    stop: Option<(String, String)>,
    /// A refused request: (text, detail).
    refused: Option<(String, String)>,
    /// The stop's connection is down: why (`None`: up, or not known yet).
    line_down: Option<String>,
    /// The session's connection.
    link: Option<Link>,
    /// No touch input.
    no_touch: bool,
    /// The touch thread ended.
    ended: bool,
    /// The settings file's problems: (text, detail), until closed.
    settings: Option<(String, String)>,
}

/// What a number pad sets.
#[derive(Debug, Clone, PartialEq)]
enum PadFor {
    Heater(String),
    Speed,
    Flow,
    Fan,
}

/// The view's state, shared with the screens' callbacks (all on the
/// loop's thread).
struct St {
    clock: Clock,
    requests: Option<Arc<Requests>>,
    choices: Choices,
    lines: Lines,
    doc: Option<StateDoc>,
    extra: Extra,
    up: bool,
    why: Why,
    /// Requests asked and not answered: their tokens, by slot.
    busy: HashMap<Slot, Vec<u64>>,
    asks: Asks,
    /// Counts the questions armed: a timer of an earlier one does nothing.
    ask_gen: u64,
    pad: Option<PadFor>,
    entry: Entry,
    /// The pad's own value refused on the display, or a preset's.
    pad_error: Option<String>,
    /// The pad replaces a screen (closes when its value is done).
    sheet: bool,
    /// The pad sent its value, waiting for the answer.
    pad_sent: bool,
    /// When the pad appeared or changed what it sets: its presets, Off
    /// and Set take no touch until [`IGNORE`] after.
    pad_at: Option<Instant>,
    /// When a sheet or page appeared (`Sheet.opened`): the same for its
    /// controls that send.
    sheet_at: Option<Instant>,
    /// Counts the pads (0), the sheets (1) and Home (2) shown: a timer
    /// of an earlier one does nothing.
    fresh_gen: [u64; 4],
    /// The print files as last served.
    files: Vec<FileInfo>,
    /// Counts the changes of the file list: a file question is about
    /// the list as it was asked.
    files_gen: u64,
    /// The file chosen on Files.
    chosen: Option<FileInfo>,
    /// The macros a front end lists (`visible`), by name.
    macros: Vec<MacroInfo>,
    /// Every macro the daemon lists (a Home button may name one that
    /// is not `visible`).
    macros_all: Vec<MacroInfo>,
    /// The last events, newest first.
    events: Vec<Event>,
    /// Events being read page by page: those so far, oldest first, and
    /// the `seq` to ask after next (the daemon said there are more).
    events_more: Option<(Vec<Event>, u64)>,
    /// What is known of the files, macros and events lists.
    listed: [Listed; 3],
    /// The rows each list holds now (its window: first, count).
    windows: [(usize, usize); 4],
    /// When Home appeared: its macro buttons wait [`IGNORE`].
    home_at: Option<Instant>,
    /// The settings file's problems, one line each.
    problems: Vec<String>,
    /// The lists: files, macros, events, problems.
    scrolls: [Scroll; 4],
    /// The stop's guard (as the screens show it).
    guard: bool,
    /// The screen and More's page last drawn.
    seen: (i32, i32),
    /// The operation the daemon's last progress event named, and its
    /// line (while the daemon runs a command).
    cal_op: Option<String>,
    cal_line: String,
    /// The operation this display's own calibration request runs (it
    /// names a `gcode.run` until the daemon's first progress event).
    cal_asked: Option<String>,
    /// The last outcome of a calibration run from here, by page.
    cal_outcome: [String; 5],
    /// When a Calibrate page or eddy step appeared.
    cal_at: Option<Instant>,
    /// Counts the Calibrate pages and steps shown: a timer of an
    /// earlier one does nothing.
    cal_gen: Rc<std::cell::Cell<u64>>,
    /// The Calibrate screen was the one last entered.
    seen_calib: Option<bool>,
    /// The daemon's running method when last looked.
    cal_method: Option<String>,
    /// The last resonance results (`resonance.last`).
    resonance: Option<kiseki_api::ResonanceLastResult>,
    /// The stepped Calibrate pages.
    flow: cal::Flow,
    /// Home is a grid of panels (its live tune is on no sheet).
    home_grid: bool,
    /// Heat has a place for a heater's pad.
    heat_target: bool,
}

/// The number of events shown.
const EVENTS: usize = 30;

/// What is known of a list the daemon serves.
#[derive(Debug, Clone, Default, PartialEq)]
enum Listed {
    /// Not answered yet.
    #[default]
    NotYet,
    /// The last request was not answered (refused, not sent, lost).
    Failed,
    /// Answered.
    Done,
}

/// The row heights of the lists, as the screens lay them out (files,
/// macros, events, problems; medium and small): the rows drawn before a
/// touch has told the view the list's own geometry
/// (`tests/lists.rs` checks them against the screens).
pub const ROW_H: [(f32, f32); 4] = [(54.0, 40.0), (54.0, 40.0), (48.0, 40.0), (48.0, 40.0)];

/// Characters that draw nothing or change the direction of the text
/// around them: shown as `<U+XXXX>` in a name, so two names that look
/// alike are told apart on the screen.
fn invisible(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5
        | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E
        | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0
        | 0xFFF0..=0xFFFB | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// A name as shown: control characters escaped, and characters that
/// draw nothing or turn the text's direction shown as `<U+XXXX>`.
pub fn shown_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in kiseki_api::text::escape_controls(name).chars() {
        if invisible(c) {
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// A size in bytes, for people.
pub fn size_text(n: u64) -> String {
    let f = n as f64;
    if n < 1000 {
        format!("{n} B")
    } else if n < 1_000_000 {
        format!("{:.1} kB", f / 1e3)
    } else if n < 1_000_000_000 {
        format!("{:.1} MB", f / 1e6)
    } else {
        format!("{:.2} GB", f / 1e9)
    }
}

/// A macro's parameter that a call must give (no default): this
/// display cannot type one.
fn required(m: &MacroInfo) -> Option<&str> {
    m.params
        .iter()
        .find(|p| p.required || p.default.is_none())
        .map(|p| p.name.as_str())
}

/// Applies the messages to the screens.
pub struct View {
    st: Rc<RefCell<St>>,
    backlog: Backlog,
    touches: Option<Arc<Touches>>,
    area: Area,
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// What the number pad shows for a value: title, limit, why it cannot
/// set now, the value in force, presets (label, value), whether it has
/// "Off".
type PadSpec = (
    String,
    Limit,
    Option<String>,
    Option<f64>,
    Vec<(String, f64)>,
    bool,
);

impl St {
    fn busy(&self, s: Slot) -> bool {
        self.busy.get(&s).is_some_and(|t| !t.is_empty())
    }

    fn show_busy(&self, app: &ui::App) {
        let b = app.global::<ui::Busy>();
        b.set_motion(self.busy(Slot::Motion));
        b.set_heat(self.busy(Slot::Heat));
        b.set_offset(self.busy(Slot::Offset));
        b.set_factors(self.busy(Slot::Factors));
        b.set_fan(self.busy(Slot::Fan));
        b.set_job(self.busy(Slot::Job));
        b.set_recover(self.busy(Slot::Recover));
        b.set_files(self.busy(Slot::Files));
        b.set_macro(self.busy(Slot::Macro));
        b.set_machine(self.busy(Slot::Machine));
        app.global::<ui::Calib>()
            .set_moving(self.busy(Slot::Motion));
    }

    /// Hand `rs` to the session (nothing without one: a fixture); their
    /// slot is busy until each is answered. Nothing is sent while a
    /// request of the slot waits, nor without a connection (never sent
    /// later).
    fn send(&mut self, app: &ui::App, rs: Vec<Request>) -> bool {
        let Some(q) = &self.requests else {
            return false;
        };
        if !self.up || rs.is_empty() || rs.iter().any(|r| self.busy(r.slot())) {
            return false;
        }
        for r in rs {
            let slot = r.slot();
            let token = q.ask(r);
            self.busy.entry(slot).or_default().push(token);
        }
        self.show_busy(app);
        true
    }

    /// The request `token` of `slot` has its outcome: the slot is free
    /// once every request of it has one. A token not waited for (its
    /// slot freed by a lost connection) changes nothing.
    fn answered(&mut self, app: &ui::App, slot: Slot, token: u64, ok: bool) {
        let Some(waiting) = self.busy.get_mut(&slot) else {
            return;
        };
        let Some(i) = waiting.iter().position(|t| *t == token) else {
            return;
        };
        waiting.remove(i);
        if slot == Slot::Calib && !ok {
            self.flow_refused();
        }
        self.show_busy(app);
        let pad_slot = match &self.pad {
            Some(PadFor::Heater(_)) => Some(Slot::Heat),
            Some(PadFor::Speed | PadFor::Flow) => Some(Slot::Factors),
            Some(PadFor::Fan) => Some(Slot::Fan),
            None => None,
        };
        if self.pad_sent && pad_slot == Some(slot) && !self.busy(slot) {
            self.pad_sent = false;
            if ok {
                self.entry.clear();
                if self.sheet {
                    self.pad = None;
                }
            }
        }
        let list = match slot {
            Slot::ReadFiles => Some(0),
            Slot::ReadMacros => Some(1),
            Slot::ReadEvents => Some(2),
            _ => None,
        };
        if let Some(i) = list {
            if !ok {
                self.events_more = None;
                if self.listed[i] != Listed::Done {
                    self.listed[i] = Listed::Failed;
                }
                self.show_notes(app);
            } else if let Some((_, after)) = &self.events_more
                && i == 2
            {
                // The daemon has more events: the next page.
                let after = *after;
                if !self.send(app, vec![Request::Events(Some(after))]) {
                    self.events_more = None;
                }
            }
        }
        self.refresh(app);
    }

    /// What the lists say when they show nothing yet, or could not be
    /// read: "No macros." only when the daemon said so.
    fn show_notes(&self, app: &ui::App) {
        let l = app.global::<ui::Lists>();
        let [files, macros, events] = &self.listed;
        l.set_files_note(
            match files {
                Listed::NotYet => "Not listed yet.",
                Listed::Failed => "Could not be listed.",
                Listed::Done => "",
            }
            .into(),
        );
        l.set_macros_note(
            match macros {
                Listed::NotYet => "Not listed yet.",
                Listed::Failed => "The macros could not be listed.",
                Listed::Done => "",
            }
            .into(),
        );
        l.set_macros_empty(
            if *macros == Listed::Done {
                "No macros."
            } else {
                ""
            }
            .into(),
        );
        l.set_events_empty(
            match events {
                Listed::NotYet => "Not listed yet.",
                Listed::Failed => "The events could not be read.",
                Listed::Done => "No events.",
            }
            .into(),
        );
    }

    fn show_lines(&self, app: &ui::App) {
        show_lines(app, &self.lines);
    }

    fn heater_doc(&self, name: &str) -> Option<&kiseki_api::HeaterState> {
        self.doc.as_ref()?.heaters.iter().find(|h| h.name == name)
    }

    /// The pad's title, limit, why it cannot set now, the value in force and
    /// its presets.
    fn pad_spec(&self, f: &PadFor) -> PadSpec {
        let w = &self.why;
        match f {
            PadFor::Heater(h) => {
                let role = model::heater_role(h, self.extra.hotend.as_deref());
                let presets = self
                    .choices
                    .presets
                    .iter()
                    .filter_map(|p| {
                        let v = match role {
                            ui::HeaterRole::Hotend => p.hotend,
                            ui::HeaterRole::Bed => p.bed,
                            _ => return None,
                        };
                        // The value alone: the presets' names are on
                        // Home's Preheat, and do not fit four abreast.
                        Some((format!("{v:.0}"), v))
                    })
                    .take(3)
                    .collect();
                (
                    format!("{} target", cap(h)),
                    Limit {
                        min: 0.0,
                        max: self.extra.limit(h),
                        unit: "°",
                    },
                    w.heat.clone().or_else(|| {
                        self.heater_doc(h)
                            .is_none()
                            .then(|| "ks-printer has no such heater now.".into())
                    }),
                    self.heater_doc(h).map(|x| x.target),
                    presets,
                    true,
                )
            }
            PadFor::Speed | PadFor::Flow => {
                let speed = *f == PadFor::Speed;
                (
                    if speed { "Speed" } else { "Flow" }.into(),
                    // `factors.set` takes 1 to 1000 percent.
                    Limit {
                        min: 1.0,
                        max: Some(1000.0),
                        unit: "%",
                    },
                    w.factors.clone(),
                    self.extra.factors.map(|x| if speed { x.0 } else { x.1 }),
                    vec![("100".to_string(), 100.0)],
                    false,
                )
            }
            PadFor::Fan => (
                "Part fan".into(),
                Limit {
                    min: 0.0,
                    max: Some(100.0),
                    unit: "%",
                },
                w.fan.clone(),
                self.doc
                    .as_ref()
                    .and_then(|d| model::fan_percent(d, &self.extra)),
                vec![("100".to_string(), 100.0)],
                true,
            ),
        }
    }

    fn pad_slot(f: &PadFor) -> Slot {
        match f {
            PadFor::Heater(_) => Slot::Heat,
            PadFor::Speed | PadFor::Flow => Slot::Factors,
            PadFor::Fan => Slot::Fan,
        }
    }

    /// What a question about `topic` is about now: the job's identity
    /// for Cancel (its id, else its name), the halt's reason for Recover
    /// (the daemon serves no identity of a halt). `None`: there is no
    /// such subject now (no job, not halted).
    fn subject(&self, topic: Topic) -> Option<String> {
        let d = self.doc.as_ref()?;
        match topic {
            Topic::Cancel => d
                .job
                .as_ref()
                .map(|j| j.id.clone().unwrap_or_else(|| format!("name:{}", j.name))),
            Topic::AllOff | Topic::Reload => Some(String::new()),
            // Whether halted: its question says so, and is withdrawn
            // when that changes.
            Topic::Reconnect => Some(if self.halted() { "halt" } else { "" }.into()),
            // The file chosen, in the list as it is now: a list that
            // changes (a file added, gone, rewritten) withdraws it.
            Topic::Print | Topic::Delete => {
                let f = self.chosen.as_ref()?;
                self.files
                    .iter()
                    .any(|x| x == f)
                    .then(|| format!("{}:{}", self.files_gen, f.name))
            }
            Topic::Recover => (d.summary == Summary::Faulted).then(|| {
                d.machine
                    .as_ref()
                    .and_then(|m| m.reason.clone())
                    .unwrap_or_default()
            }),
            // A macro's question carries its name ([`St::arm_macro`]).
            Topic::Macro => None,
            t => self.cal_subject(t),
        }
    }

    /// The macro `name` the daemon lists, if a call by name alone can
    /// run it: `Err` says why not.
    fn runnable(&self, name: &str) -> Result<&MacroInfo, String> {
        if self.listed[1] != Listed::Done {
            return Err("the macros are not listed yet".into());
        }
        let m = self
            .macros_all
            .iter()
            .find(|m| m.name == name)
            .ok_or_else(|| format!("{name} is not a macro ks-printer lists"))?;
        match required(m) {
            Some(p) => Err(format!(
                "{name} needs {p}: from the web interface or the console"
            )),
            None => Ok(m),
        }
    }

    /// Everything that follows the state: the reasons, the pad, the
    /// questions whose subject is gone.
    fn refresh(&mut self, app: &ui::App) {
        self.why = controls::why(self.doc.as_ref(), &self.extra, self.up);
        let w = &self.why;
        let g = app.global::<ui::Why>();
        let t = |x: &Option<String>| SharedString::from(x.as_deref().unwrap_or(""));
        g.set_motion(t(&w.motion));
        g.set_jog_x(t(&w.jog[0]));
        g.set_jog_y(t(&w.jog[1]));
        g.set_jog_z(t(&w.jog[2]));
        g.set_heat(t(&w.heat));
        g.set_all_off(t(&w.all_off));
        g.set_factors(t(&w.factors));
        g.set_offset(t(&w.offset));
        g.set_fan(t(&w.fan));
        g.set_pause(t(&w.pause));
        g.set_resume(t(&w.resume));
        g.set_cancel(t(&w.cancel));
        g.set_print(t(&w.print));
        g.set_delete(t(&w.delete));
        g.set_macros(t(&w.macros));
        g.set_machine(t(&w.machine));
        model::apply_extra(self.doc.as_ref(), &self.extra, &app.global::<ui::Printer>());

        // A question whose subject changed is withdrawn: compared on
        // every state delivered, so a change between two states (another
        // job with the same name, a new halt) is caught too.
        let gone = match self.asks.open() {
            None => false,
            Some(_) if !self.up => true,
            Some((topic, subject)) => {
                let blocked = match topic {
                    Topic::Cancel => self.why.cancel.is_some(),
                    Topic::AllOff => self.why.all_off.is_some(),
                    Topic::Recover => false,
                    Topic::Print => self.why.print.is_some(),
                    Topic::Delete => self.why.delete.is_some(),
                    Topic::Reconnect | Topic::Reload => self.why.machine.is_some(),
                    Topic::Macro => self.why.macros.is_some() || self.runnable(subject).is_err(),
                    _ => false,
                };
                blocked
                    || (topic != Topic::Macro && self.subject(topic).as_deref() != Some(subject))
            }
        };
        if gone {
            self.asks.withdraw(None);
            show_ask(app, None, "");
        }

        // A heater gone (a config reload) closes its pad.
        if let Some(PadFor::Heater(h)) = &self.pad
            && self.doc.is_some()
            && self.heater_doc(h).is_none()
        {
            self.pad = None;
        }
        self.show_pad(app);
        self.show_more(app);
        self.show_home_macros(app);
        self.show_calib(app);
    }

    /// The Home macro buttons: each enabled only for a macro the daemon
    /// lists that runs by its name alone; the first reason a button is
    /// disabled is said in the line above them.
    fn show_home_macros(&self, app: &ui::App) {
        let mut note = String::new();
        let rows: Vec<ui::MacroButton> = self
            .choices
            .home_macros
            .iter()
            .map(|h| {
                let why = match self.runnable(&h.name) {
                    Ok(_) => String::new(),
                    Err(e) => {
                        if note.is_empty() {
                            note = cap(&e);
                        }
                        e
                    }
                };
                ui::MacroButton {
                    label: h.label.as_str().into(),
                    why: why.into(),
                }
            })
            .collect();
        let p = app.global::<ui::Printer>();
        let m = p.get_home_macros();
        if m.row_count() != rows.len()
            || (0..rows.len()).any(|i| m.row_data(i).as_ref() != rows.get(i))
        {
            p.set_home_macros(ModelRc::new(VecModel::from(rows)));
        }
        let note = self.why.macros.clone().unwrap_or(note);
        app.global::<ui::Lists>().set_home_macros_note(note.into());
    }

    /// What the machine page says.
    fn show_more(&self, app: &ui::App) {
        let m = app.global::<ui::More>();
        let p = app.global::<ui::Printer>();
        let halted = self.doc.as_ref().and_then(|d| {
            (d.summary == Summary::Faulted).then(|| {
                d.machine
                    .as_ref()
                    .and_then(|m| m.reason.clone())
                    .unwrap_or_default()
            })
        });
        m.set_state(
            match halted {
                Some(r) if !r.is_empty() => format!("Halted: {r}"),
                Some(_) => "Halted".into(),
                None => p.get_state_text().to_string(),
            }
            .into(),
        );
        let e = &self.extra;
        m.set_daemon(
            e.daemon
                .as_ref()
                .map_or("ks-printer: version not known".into(), |v| {
                    format!("ks-printer {v}")
                })
                .into(),
        );
        m.set_config(
            match &e.config {
                Some((f, true)) => format!("Config {f}"),
                Some((f, false)) => {
                    format!("Config {f}: has errors (the web interface shows them)")
                }
                None => "No config".into(),
            }
            .into(),
        );
        let lines: Vec<SharedString> = e
            .devices
            .iter()
            .map(|(n, b, why)| {
                match why {
                    None => format!("{n} ({b}): connected"),
                    Some(w) => format!("{n} ({b}): {w}"),
                }
                .into()
            })
            .collect();
        let down = e.devices.iter().filter(|d| d.2.is_some()).count();
        m.set_devices_short(
            match (e.devices.len(), down) {
                (0, _) => "No devices".to_string(),
                (n, 0) => format!("{n} device{}, connected", if n == 1 { "" } else { "s" }),
                (n, d) => format!("{d} of {n} devices not connected"),
            }
            .into(),
        );
        if m.get_devices().row_count() != lines.len()
            || (0..lines.len()).any(|i| m.get_devices().row_data(i).as_ref() != lines.get(i))
        {
            m.set_devices(ModelRc::new(VecModel::from(lines)));
        }
    }

    /// The rows `first..first + n` of `list`.
    fn rows(&self, list: i32, first: usize, n: usize) -> Vec<ui::RowView> {
        let row = |name: String, detail: String, enabled: bool| ui::RowView {
            name: name.into(),
            detail: detail.into(),
            enabled,
        };
        match list {
            0 => self
                .files
                .iter()
                .skip(first)
                .take(n)
                .map(|f| row(shown_name(&f.name), size_text(f.size), true))
                .collect(),
            1 => self
                .macros
                .iter()
                .skip(first)
                .take(n)
                .map(|m| match required(m) {
                    Some(p) => row(
                        m.name.clone(),
                        format!("needs {p}: from the web interface or the console"),
                        false,
                    ),
                    None => row(m.name.clone(), m.description.clone(), true),
                })
                .collect(),
            2 => self
                .events
                .iter()
                .skip(first)
                .take(n)
                .map(|e| {
                    let level = format!("{:?}", e.level).to_lowercase();
                    row(
                        e.message.clone(),
                        format!("{level} · {}", model::duration(e.t_s)),
                        true,
                    )
                })
                .collect(),
            _ => self
                .problems
                .iter()
                .skip(first)
                .take(n)
                .map(|p| row(p.clone(), String::new(), true))
                .collect(),
        }
    }

    /// Show `list`: the rows in view (again when `rows`: they
    /// changed, or when the view moved to other rows), where the first
    /// of them is, and the offset. Only the rows in view are handed to
    /// the screens, so a long list costs no more to draw or scroll than
    /// one that fills the view.
    fn show_list(&mut self, app: &ui::App, list: i32, rows: bool) {
        let Some(i) = usize::try_from(list).ok().filter(|i| *i < 4) else {
            return;
        };
        let sc = &self.scrolls[i];
        let off = sc.offset();
        // Before a touch the list's own geometry is not known: the
        // layout's row height and the window's height (at least the
        // view's) say which rows can be seen.
        let row_h = if sc.row_h() > 0.0 {
            sc.row_h()
        } else if app.get_medium() {
            ROW_H[i].0
        } else {
            ROW_H[i].1
        };
        let w = app.window();
        let view_h = w.size().to_logical(w.scale_factor()).height;
        let (first, n, _) = sc.window_for(view_h.max(1.0), row_h);
        let l = app.global::<ui::Lists>();
        if rows || self.windows[i] != (first, n) {
            self.windows[i] = (first, n);
            let all = self.rows(list, first, n);
            let model = ModelRc::new(VecModel::from(all));
            let first = i32::try_from(first).unwrap_or(i32::MAX);
            match i {
                0 => {
                    l.set_files(model);
                    l.set_files_first(first);
                }
                1 => {
                    l.set_macros(model);
                    l.set_macros_first(first);
                }
                2 => {
                    l.set_events(model);
                    l.set_events_first(first);
                }
                _ => {
                    l.set_problems(model);
                    l.set_problems_first(first);
                }
            }
        }
        match i {
            0 => l.set_files_offset(off),
            1 => l.set_macros_offset(off),
            2 => l.set_events_offset(off),
            _ => l.set_problems_offset(off),
        }
    }

    /// A touch of a list at (`x`, `y`) in the list (`kind` 0 down, 1
    /// move, 2 up, 3 cancel; `near`: the list reaches the stop's
    /// near-miss zone).
    fn pointer(
        &mut self,
        app: &ui::App,
        st: &Rc<RefCell<St>>,
        (list, kind): (i32, i32),
        (x, y): (f32, f32),
        view: (f32, f32),
        near: bool,
    ) {
        let now = self.clock.now();
        let Some(sc) = usize::try_from(list)
            .ok()
            .and_then(|i| self.scrolls.get_mut(i))
        else {
            return;
        };
        sc.set_view(view.0, view.1);
        let tap = match kind {
            0 => {
                sc.down(x, y, now);
                None
            }
            1 => {
                if sc.moved(x, y) {
                    self.show_list(app, list, false);
                }
                None
            }
            2 => sc.up(x, y),
            _ => {
                sc.cancel();
                None
            }
        };
        // Under the guard a list near the stop takes no tap.
        if let Some(t) = tap
            && !(near && self.guard)
        {
            self.tapped(app, st, list, t);
        }
    }

    /// A tap on row `t.row` of `list`.
    fn tapped(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, list: i32, t: Tap) {
        match list {
            0 => {
                let Some(f) = self.files.get(t.row).cloned() else {
                    return;
                };
                if self.chosen.as_ref() != Some(&f) {
                    self.withdraw(app);
                }
                self.chosen = Some(f);
                self.show_chosen(app);
            }
            1 => {
                // A macro runs at once: only from a press that began
                // after its page appeared (one at the same instant
                // counts as before), and IGNORE after it.
                let fresh = self
                    .sheet_at
                    .is_some_and(|at| t.down <= at || self.clock.now() < at + IGNORE);
                // While a macro's question is open the list is its Keep.
                if matches!(self.asks.open(), Some((Topic::Macro, _))) {
                    return self.withdraw(app);
                }
                let Some(m) = self.macros.get(t.row) else {
                    return;
                };
                if fresh || required(m).is_some() || self.why.macros.is_some() {
                    return;
                }
                let name = m.name.clone();
                if self.choices.confirm.macros {
                    self.arm_macro(app, st, &name);
                } else {
                    self.send(app, vec![Request::Macro(name)]);
                }
            }
            _ => {}
        }
    }

    fn show_chosen(&self, app: &ui::App) {
        let c = app.global::<ui::Chosen>();
        match &self.chosen {
            Some(f) => {
                c.set_shown(true);
                c.set_name(shown_name(&f.name).into());
                c.set_size(size_text(f.size).into());
            }
            None => {
                c.set_shown(false);
                c.set_name(SharedString::new());
                c.set_size(SharedString::new());
            }
        }
    }

    /// The daemon's file list: a change withdraws a file question (its
    /// subject carries the list's generation), and a file chosen that is
    /// gone or changed is no longer chosen.
    fn set_files(&mut self, app: &ui::App, files: Option<Vec<FileInfo>>) {
        if files.is_some() {
            self.listed[0] = Listed::Done;
        }
        self.show_notes(app);
        let files = files.unwrap_or_default();
        if files == self.files {
            return;
        }
        self.files = files;
        self.files_gen += 1;
        self.scrolls[0].set_rows(self.files.len(), true);
        if let Some(c) = &self.chosen
            && !self.files.contains(c)
        {
            self.chosen = None;
        }
        self.show_list(app, 0, true);
        self.show_chosen(app);
    }

    /// The daemon's macros: the list shows those it asks front ends to
    /// list, by name; a Home button may name any. A macro question whose
    /// macro is gone, or now needs a parameter, is withdrawn.
    fn set_macros(&mut self, app: &ui::App, mut all: Vec<MacroInfo>) {
        self.listed[1] = Listed::Done;
        self.show_notes(app);
        all.sort_by(|a, b| a.name.cmp(&b.name));
        let macros: Vec<MacroInfo> = all.iter().filter(|m| m.visible).cloned().collect();
        self.macros_all = all;
        if macros != self.macros {
            self.macros = macros;
            self.scrolls[1].set_rows(self.macros.len(), true);
            self.show_list(app, 1, true);
        }
        self.refresh(app);
    }

    /// A page of the daemon's events (oldest first; `more`: more kept
    /// events follow). The last [`EVENTS`] are kept, newest first, once
    /// every page is read: the newest are shown however many the daemon
    /// keeps.
    fn set_events(&mut self, app: &ui::App, page: Vec<Event>, more: bool) {
        let mut so_far = self.events_more.take().map(|(v, _)| v).unwrap_or_default();
        so_far.extend(page);
        let skip = so_far.len().saturating_sub(EVENTS);
        so_far.drain(..skip);
        if more && let Some(last) = so_far.last() {
            let seq = last.seq;
            self.events_more = Some((so_far, seq));
            return;
        }
        self.listed[2] = Listed::Done;
        self.show_notes(app);
        let events: Vec<Event> = so_far.into_iter().rev().collect();
        if events == self.events {
            return;
        }
        self.events = events;
        self.scrolls[2].set_rows(self.events.len(), true);
        self.show_list(app, 2, true);
    }

    /// The screen or More's page changed (seen after a frame): the lists
    /// go back to their top, and what the new one shows is asked for.
    /// Home's macro buttons wait [`IGNORE`] after Home appeared.
    fn entered(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, screen: i32, page: i32) {
        for s in &mut self.scrolls {
            s.reset();
        }
        for l in 0..4 {
            self.show_list(app, l, false);
        }
        if screen == 4 && self.seen_calib != Some(true) {
            self.cal_entered(app);
        }
        self.seen_calib = Some(screen == 4);
        if screen == 0 {
            self.home_at = Some(self.clock.now());
            app.global::<ui::Lists>().set_home_ready(false);
            self.fresh(app, st, 2, |app| {
                app.global::<ui::Lists>().set_home_ready(true);
            });
        }
        self.ask_lists(app, screen, page);
    }

    /// Ask for the lists `screen` and More's `page` show (Home: the
    /// macros, when it has macro buttons). Each list has its own slot:
    /// one waiting never keeps another from being asked.
    fn ask_lists(&mut self, app: &ui::App, screen: i32, page: i32) {
        let medium = app.get_medium();
        let r = match (screen, page) {
            (0, _) if (medium || self.home_grid) && !self.choices.home_macros.is_empty() => {
                Some(Request::ListMacros)
            }
            (1, _) => Some(Request::ListFiles),
            (5, 1) => Some(Request::ListMacros),
            (5, 0) if medium => Some(Request::ListMacros),
            (5, 3) => Some(Request::Events(None)),
            _ => None,
        };
        if let Some(r) = r {
            if matches!(r, Request::Events(_)) && self.busy(Slot::ReadEvents) {
                return;
            }
            self.events_more = None;
            self.send(app, vec![r]);
        }
    }

    /// Home's macro button `i`: as a macro of the list (one the daemon
    /// lists that runs by name alone, not during a job, [`IGNORE`] after
    /// Home appeared), asking first when the settings say so.
    fn home_macro(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, i: i32) {
        let Some(m) = usize::try_from(i)
            .ok()
            .and_then(|i| self.choices.home_macros.get(i))
            .cloned()
        else {
            return;
        };
        if self.why.macros.is_some()
            || self.runnable(&m.name).is_err()
            || !self.settled(self.home_at)
        {
            return;
        }
        if m.ask || self.choices.confirm.macros {
            self.arm_macro(app, st, &m.name);
            if matches!(self.asks.open(), Some((Topic::Macro, _))) {
                app.global::<ui::Lists>().set_home_asking(i);
            }
        } else {
            self.send(app, vec![Request::Macro(m.name)]);
        }
    }

    fn show_pad(&self, app: &ui::App) {
        let p = app.global::<ui::Pad>();
        let Some(f) = &self.pad else {
            p.set_open(false);
            p.set_heater(SharedString::new());
            p.set_text(SharedString::new());
            return;
        };
        let medium = app.get_medium();
        let (title, limit, why, now, presets, off) = self.pad_spec(f);
        p.set_open(true);
        p.set_sheet(self.sheet);
        p.set_heater(match f {
            PadFor::Heater(h) => h.as_str().into(),
            _ => SharedString::new(),
        });
        p.set_title(if medium { title.to_uppercase() } else { title }.into());
        let (note, warn) = match (&self.pad_error, &why) {
            (Some(e), _) => (e.clone(), true),
            (None, Some(w)) => (w.clone(), true),
            (None, None) if self.busy(Self::pad_slot(f)) => {
                ("Waiting for ks-printer…".into(), false)
            }
            (None, None) => (limit.text(), false),
        };
        p.set_note(note.into());
        p.set_note_warn(warn);
        p.set_text(self.entry.text().into());
        p.set_placeholder(now.map_or("–".to_string(), |v| format!("{v:.0}")).into());
        p.set_unit(limit.unit.into());
        let rows: Vec<ui::PresetView> = presets
            .iter()
            .map(|(l, _)| ui::PresetView {
                label: l.as_str().into(),
                detail: SharedString::new(),
            })
            .collect();
        if p.get_presets().row_count() != rows.len()
            || (0..rows.len()).any(|i| p.get_presets().row_data(i).as_ref() != rows.get(i))
        {
            p.set_presets(ModelRc::new(VecModel::from(rows)));
        }
        p.set_off(off);
        p.set_enabled(why.is_none() && !self.busy(Self::pad_slot(f)));
    }

    fn open_pad(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, f: PadFor, sheet: bool) {
        if self.pad.as_ref() != Some(&f) || self.sheet != sheet {
            self.entry.clear();
            self.pad_sent = false;
            // A new pad, or one that sets something else now: its
            // presets, Off and Set wait IGNORE (the second tap of the
            // tap that opened it may land on them).
            self.pad_at = Some(self.clock.now());
            app.global::<ui::Pad>().set_ready(false);
            self.fresh(app, st, 0, |app| app.global::<ui::Pad>().set_ready(true));
        }
        self.pad = Some(f);
        self.sheet = sheet;
        self.pad_error = None;
        self.show_pad(app);
    }

    /// Run `ready` on `app` IGNORE from now (on the clock), unless
    /// another pad (`kind` 0), sheet (1) or Home (2) has appeared since.
    fn fresh(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, kind: usize, ready: fn(&ui::App)) {
        self.fresh_gen[kind] += 1;
        let g = self.fresh_gen[kind];
        let (st, w) = (st.clone(), app.as_weak());
        slint::Timer::single_shot(IGNORE, move || {
            if let (Some(app), Ok(st)) = (w.upgrade(), st.try_borrow())
                && st.fresh_gen[kind] == g
            {
                ready(&app);
            }
        });
    }

    /// A sheet or page appeared (`Sheet.opened`).
    fn sheet_opened(&mut self, app: &ui::App, st: &Rc<RefCell<St>>) {
        self.sheet_at = Some(self.clock.now());
        app.global::<ui::Sheet>().set_ready(false);
        self.fresh(app, st, 1, |app| app.global::<ui::Sheet>().set_ready(true));
    }

    /// `at` is IGNORE or longer ago (or never).
    fn settled(&self, at: Option<Instant>) -> bool {
        at.is_none_or(|t| self.clock.now() >= t + IGNORE)
    }

    /// Send `v` from the pad, when it passes its limit.
    fn pad_send(&mut self, app: &ui::App, v: f64) {
        let Some(f) = self.pad.clone() else { return };
        let (_, limit, why, _, _, _) = self.pad_spec(&f);
        if why.is_some() {
            return;
        }
        match pad::check(v, &limit) {
            Err(e) => self.pad_error = Some(e),
            Ok(v) => {
                let r = match &f {
                    PadFor::Heater(h) => Request::SetTarget {
                        heater: h.clone(),
                        target: v,
                    },
                    PadFor::Speed => Request::Factors {
                        speed: Some(v),
                        flow: None,
                    },
                    PadFor::Flow => Request::Factors {
                        speed: None,
                        flow: Some(v),
                    },
                    PadFor::Fan => match &self.extra.part_fan {
                        Some(pf) => Request::Fan {
                            fan: pf.name.clone(),
                            duty: v / 100.0,
                        },
                        None => return,
                    },
                };
                if self.send(app, vec![r]) {
                    self.pad_sent = true;
                }
            }
        }
        self.show_pad(app);
    }

    fn pad_key(&mut self, app: &ui::App, k: PadKey) {
        let Some(f) = self.pad.clone() else { return };
        // The keys that send wait IGNORE after the pad appeared (checked
        // here against the clock, not only by the drawn state).
        if matches!(k, PadKey::Set | PadKey::Preset(_) | PadKey::Zero)
            && (self.pad_at.is_none() || !self.settled(self.pad_at))
        {
            return;
        }
        self.pad_error = None;
        match k {
            PadKey::Digit(d) => self.entry.key(d),
            PadKey::Back => self.entry.back(),
            PadKey::Set => {
                let (_, limit, _, _, _, _) = self.pad_spec(&f);
                match self.entry.value(&limit) {
                    Ok(v) => return self.pad_send(app, v),
                    Err(e) => self.pad_error = Some(e),
                }
            }
            PadKey::Preset(i) => {
                let (_, _, _, _, presets, _) = self.pad_spec(&f);
                if let Some((_, v)) = usize::try_from(i).ok().and_then(|i| presets.get(i)) {
                    return self.pad_send(app, *v);
                }
            }
            PadKey::Zero => return self.pad_send(app, 0.0),
            PadKey::Close => {
                self.pad = None;
                self.entry.clear();
                self.pad_sent = false;
            }
        }
        self.show_pad(app);
    }

    fn act(&mut self, app: &ui::App, a: Act) {
        // The controls a sheet or page holds wait IGNORE after it
        // appeared: the presets, and on the small layout the live tune,
        // retract and extrude. The medium layout's Z offset, factors and
        // filament are always on screen, on no sheet: they do not wait.
        let on_sheet = match a {
            Act::Preheat(_) => true,
            // Home's grid holds the medium live tune panel, on no sheet.
            Act::Tune(..) | Act::ZAdjust(_) => !app.get_medium() && !self.home_grid,
            Act::Jog(3, ..) => !app.get_medium(),
            _ => false,
        };
        if on_sheet && !self.settled(self.sheet_at) {
            return;
        }
        let c = &self.choices;
        let step = |v: &[f64], i: i32| usize::try_from(i).ok().and_then(|i| v.get(i).copied());
        let rs = match a {
            Act::Pause => vec![Request::Pause],
            Act::Resume => vec![Request::Resume],
            Act::Jog(axis, dir, i) => {
                let axis = match axis {
                    0 => Axis::X,
                    1 => Axis::Y,
                    2 => Axis::Z,
                    _ => Axis::E,
                };
                let steps = if axis == Axis::E {
                    &c.e_steps
                } else {
                    &c.jog_steps
                };
                match step(steps, i) {
                    Some(mm) => vec![Request::Jog {
                        axis,
                        mm: mm * f64::from(dir.signum()),
                    }],
                    None => vec![],
                }
            }
            // Homing would press a nozzle that rests on the bed harder.
            Act::Home(h) if h != 1 && self.flow.on_bed.is_some() => {
                self.lift_first(app);
                vec![]
            }
            Act::Home(h) => vec![Request::Home(match h {
                0 => Homing::All,
                1 => Homing::Xy,
                _ => Homing::Z,
            })],
            Act::MotorsOff => vec![Request::MotorsOff],
            Act::ZAdjust(dir) => vec![Request::ZAdjust(c.z_step * f64::from(dir.signum()))],
            Act::Tune(k, dir) => {
                let dir = f64::from(dir.signum());
                match (k, self.extra.factors) {
                    (0, Some((s, _))) => {
                        let v = (s + dir * c.speed_step).clamp(1.0, 1000.0);
                        if v == s {
                            vec![]
                        } else {
                            vec![Request::Factors {
                                speed: Some(v),
                                flow: None,
                            }]
                        }
                    }
                    (1, Some((_, f))) => {
                        let v = (f + dir * c.flow_step).clamp(1.0, 1000.0);
                        if v == f {
                            vec![]
                        } else {
                            vec![Request::Factors {
                                speed: None,
                                flow: Some(v),
                            }]
                        }
                    }
                    (2, _) => {
                        let now = self
                            .doc
                            .as_ref()
                            .and_then(|d| model::fan_percent(d, &self.extra));
                        match (now, &self.extra.part_fan) {
                            (Some(n), Some(pf)) => {
                                let v = (n + dir * c.fan_step).clamp(0.0, 100.0);
                                if v == n {
                                    vec![]
                                } else {
                                    vec![Request::Fan {
                                        fan: pf.name.clone(),
                                        duty: v / 100.0,
                                    }]
                                }
                            }
                            _ => vec![],
                        }
                    }
                    _ => vec![],
                }
            }
            Act::Preheat(i) => match self.preheat(i) {
                Ok(rs) => rs,
                Err((what, why)) => {
                    self.lines.refused = Some((format!("{what}: not done."), why));
                    self.show_lines(app);
                    vec![]
                }
            },
        };
        self.send(app, rs);
    }

    /// The targets of preset `i`: the toolhead's heater and the bed
    /// (`St::hotend_and_bed`), each checked against its limit.
    fn preheat(&self, i: i32) -> Result<Vec<Request>, (String, String)> {
        let p = usize::try_from(i)
            .ok()
            .and_then(|i| self.choices.presets.get(i))
            .ok_or_else(|| ("Preheat".to_string(), "no such preset".to_string()))?;
        let [hotend, bed] = self.hotend_and_bed();
        let mut rs = Vec::new();
        for (h, v) in [(hotend, p.hotend), (bed, p.bed)] {
            let Some(h) = h else { continue };
            let limit = Limit {
                min: 0.0,
                max: self.extra.limit(&h),
                unit: "°",
            };
            pad::check(v, &limit)
                .map_err(|e| (format!("{} preheat", p.name), format!("{h}: {e}")))?;
            rs.push(Request::SetTarget {
                heater: h,
                target: v,
            });
        }
        if rs.is_empty() {
            return Err((
                format!("{} preheat", p.name),
                "no hotend or bed heater".into(),
            ));
        }
        Ok(rs)
    }

    fn arm(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, topic: Topic) {
        let confirm = self.choices.confirm;
        let asks = match topic {
            Topic::Cancel => confirm.cancel,
            Topic::AllOff => confirm.all_off,
            // Recover always asks (user decision).
            Topic::Recover => true,
            Topic::Print => confirm.print,
            Topic::Delete => confirm.delete,
            // Reconnect may clear a halt (not a STOP's): while halted it
            // asks, whatever the settings say.
            Topic::Reconnect => confirm.reconnect || self.halted(),
            Topic::Reload => confirm.reload,
            // A macro's question is armed by `arm_macro`.
            Topic::Macro => return,
            // A calibration always asks (it moves, heats or writes), and
            // not before its page or step has settled.
            _ => {
                if !self.settled(self.cal_at) {
                    return;
                }
                true
            }
        };
        // Nothing to ask about (the job ended, the halt cleared): the
        // tap does nothing.
        let Some(subject) = self.subject(topic) else {
            return;
        };
        if !asks {
            return self.answer_with(app, topic, &subject);
        }
        let name = match topic {
            Topic::Cancel => self
                .doc
                .as_ref()
                .and_then(|d| d.job.as_ref())
                .map(|j| j.name.clone())
                .unwrap_or_default(),
            Topic::Print | Topic::Delete => self
                .chosen
                .as_ref()
                .map(|f| f.name.clone())
                .unwrap_or_default(),
            Topic::Reconnect => subject.clone(),
            _ => String::new(),
        };
        self.ask_now(app, st, topic, &subject, &name);
        // The result to apply is read again as it is asked: one that
        // changed meanwhile withdraws the question.
        if matches!(topic, Topic::ApplyX | Topic::ApplyY) {
            self.send(app, vec![Request::ResonanceLast]);
        }
    }

    /// The machine is halted.
    fn halted(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| d.summary == Summary::Faulted)
    }

    /// Ask whether to run macro `name` (its question's subject is the
    /// name; a list that drops the macro, or a job, withdraws it).
    fn arm_macro(&mut self, app: &ui::App, st: &Rc<RefCell<St>>, name: &str) {
        if self.runnable(name).is_err() || self.why.macros.is_some() {
            return;
        }
        self.ask_now(app, st, Topic::Macro, name, name);
    }

    /// Show the question about `topic` and `subject` (`name`: what it
    /// names), its answer counting after IGNORE, withdrawn after ASK_FOR.
    fn ask_now(
        &mut self,
        app: &ui::App,
        st: &Rc<RefCell<St>>,
        topic: Topic,
        subject: &str,
        name: &str,
    ) {
        self.asks.arm(topic, subject, self.clock.now());
        self.ask_gen += 1;
        let g = self.ask_gen;
        show_ask(app, Some(topic), &shown_name(name));
        if topic.calibrates() {
            let (full, short) = self.cal_question(topic);
            let a = app.global::<ui::Ask>();
            a.set_text(full.into());
            a.set_short(short.into());
        }
        // The answer counts after IGNORE; the question goes after
        // ASK_FOR. The timers run in the clock's time (virtual in the
        // tests); the answer checks the time again itself.
        let (s1, w1) = (st.clone(), app.as_weak());
        slint::Timer::single_shot(IGNORE, move || {
            if let (Some(app), Ok(st)) = (w1.upgrade(), s1.try_borrow())
                && st.ask_gen == g
                && st.asks.ready(st.clock.now())
            {
                app.global::<ui::Ask>().set_ready(true);
            }
        });
        let (s2, w2) = (st.clone(), app.as_weak());
        slint::Timer::single_shot(ASK_FOR, move || {
            if let (Some(app), Ok(mut st)) = (w2.upgrade(), s2.try_borrow_mut()) {
                let now = st.clock.now();
                if st.ask_gen == g && st.asks.tick(now) {
                    show_ask(&app, None, "");
                }
            }
        });
    }

    fn answer(&mut self, app: &ui::App, topic: Topic) {
        let Some(subject) = self.asks.answer(topic, self.clock.now()) else {
            return;
        };
        show_ask(app, None, "");
        self.answer_with(app, topic, &subject);
    }

    /// Do what `topic` asked about `subject` (a file question's subject
    /// names the file: exactly that file is printed or deleted).
    fn answer_with(&mut self, app: &ui::App, topic: Topic, subject: &str) {
        let file = || subject.split_once(':').map(|(_, f)| f.to_string());
        let r = match topic {
            Topic::Cancel => Request::Cancel,
            Topic::AllOff => Request::AllOff,
            Topic::Recover => Request::Recover,
            Topic::Reconnect => Request::Reconnect,
            Topic::Reload => Request::Reload,
            Topic::Macro => {
                if self.why.macros.is_some() || self.runnable(subject).is_err() {
                    return;
                }
                Request::Macro(subject.to_string())
            }
            Topic::Print => match file() {
                Some(f) => Request::Print(f),
                None => return,
            },
            Topic::Delete => match file() {
                Some(f) => Request::Delete(f),
                None => return,
            },
            t => match self.cal_request(t, subject) {
                Some(r) => r,
                None => return,
            },
        };
        self.send(app, vec![r]);
    }

    fn withdraw(&mut self, app: &ui::App) {
        if self.asks.withdraw(None) {
            show_ask(app, None, "");
        }
    }
}

/// What the question about `topic` asks (`name`: the job, file or
/// macro it names), in full and in short (shown where the full text
/// does not fit; empty: the full text always fits).
pub fn question(topic: Topic, name: &str) -> (String, String) {
    let (full, short) = match topic {
        Topic::Cancel if name.is_empty() => ("Cancel this print?".into(), String::new()),
        Topic::Cancel => (format!("Cancel {name}?"), "Cancel the print?".into()),
        Topic::AllOff => ("Turn every heater off?".into(), "All heaters off?".into()),
        Topic::Recover => (
            "Clear the halt? Home again after.".into(),
            "Clear the halt?".into(),
        ),
        Topic::Print => (format!("Print {name}?"), "Print it?".into()),
        Topic::Delete => (format!("Delete {name}?"), "Delete it?".into()),
        // `name` is "halt" while halted.
        Topic::Reconnect if name.is_empty() => (
            "Reconnect? Heaters off, motors released.".into(),
            "Reconnect?".into(),
        ),
        Topic::Reconnect => (
            "Reconnect? It may clear the halt (not a STOP's). Heaters off, \
             motors released."
                .into(),
            "May clear the halt.".into(),
        ),
        Topic::Reload => (
            "Reload the config? If it changed: heaters off, motors released.".into(),
            "Heaters may go off.".into(),
        ),
        Topic::Macro => (format!("Run {name}?"), "Run it?".into()),
        // Said by the view, from the state (`St::cal_question`).
        _ => (String::new(), String::new()),
    };
    (full, short)
}

/// Show the question about `topic` (none: no question); `name` is what
/// it names (the job, the file, the macro).
fn show_ask(app: &ui::App, topic: Option<Topic>, name: &str) {
    let a = app.global::<ui::Ask>();
    a.set_ready(false);
    a.set_key(topic.map_or("", Topic::key).into());
    let (full, short) = topic.map(|t| question(t, name)).unwrap_or_default();
    a.set_text(full.into());
    a.set_short(short.into());
    // Which Home macro button asks: set by `home_macro` after this.
    app.global::<ui::Lists>().set_home_asking(-1);
}

#[derive(Debug, Clone, Copy)]
enum PadKey {
    Digit(i32),
    Back,
    Set,
    Preset(i32),
    Zero,
    Close,
}

#[derive(Debug, Clone, Copy)]
enum Act {
    Pause,
    Resume,
    Jog(i32, i32, i32),
    Home(i32),
    MotorsOff,
    ZAdjust(i32),
    Tune(i32, i32),
    Preheat(i32),
}

/// A callback of the screens that runs `f` on the view's state; the
/// messages that came meanwhile are applied after it.
fn on<A: 'static>(
    app: &ui::App,
    st: &Rc<RefCell<St>>,
    q: &Backlog,
    f: impl Fn(&mut St, &ui::App, &Rc<RefCell<St>>, A) + 'static,
) -> impl Fn(A) + 'static {
    let (st, q, weak) = (st.clone(), q.clone(), app.as_weak());
    move |a| {
        let Some(app) = weak.upgrade() else { return };
        if let Ok(mut s) = st.try_borrow_mut() {
            f(&mut s, &app, &st, a);
        }
        catch_up(&app, &st, &q);
    }
}

/// [`on`] for a callback without arguments.
fn on0(
    app: &ui::App,
    st: &Rc<RefCell<St>>,
    q: &Backlog,
    f: impl Fn(&mut St, &ui::App, &Rc<RefCell<St>>) + 'static,
) -> impl Fn() + 'static {
    let g = on(app, st, q, move |s, app, st, ()| f(s, app, st));
    move || g(())
}

impl View {
    /// Connect the screens' callbacks: requests to `requests` (none: the
    /// fixture, nothing is sent), and the stop's place to `touches`. The
    /// presets, steps and questions are [`Choices::default`].
    pub fn new(
        app: &ui::App,
        clock: &Clock,
        requests: Option<Arc<Requests>>,
        touches: Option<Arc<Touches>>,
    ) -> View {
        View::configured(
            app,
            clock,
            requests,
            touches,
            Choices::default(),
            Vec::new(),
        )
    }

    /// [`View::new`] with the settings file's choices, and its problems
    /// (one line each) for the More screen.
    pub fn configured(
        app: &ui::App,
        clock: &Clock,
        requests: Option<Arc<Requests>>,
        touches: Option<Arc<Touches>>,
        choices: Choices,
        problems: Vec<String>,
    ) -> View {
        model::choices(&choices, &app.global::<ui::Printer>());
        let st = Rc::new(RefCell::new(St {
            clock: clock.clone(),
            requests,
            choices,
            lines: Lines::default(),
            doc: None,
            extra: Extra::default(),
            up: false,
            why: Why::default(),
            busy: HashMap::new(),
            asks: Asks::new(),
            ask_gen: 0,
            pad: None,
            entry: Entry::new(),
            pad_error: None,
            sheet: false,
            pad_sent: false,
            pad_at: None,
            sheet_at: None,
            fresh_gen: [0; 4],
            files: Vec::new(),
            files_gen: 0,
            chosen: None,
            macros: Vec::new(),
            macros_all: Vec::new(),
            events: Vec::new(),
            events_more: None,
            listed: Default::default(),
            windows: [(usize::MAX, 0); 4],
            // Home is the screen shown first.
            home_at: Some(clock.now()),
            problems,
            scrolls: Default::default(),
            guard: false,
            seen: (0, 0),
            cal_op: None,
            cal_line: String::new(),
            cal_asked: None,
            cal_outcome: Default::default(),
            cal_at: None,
            cal_method: None,
            seen_calib: None,
            cal_gen: Rc::default(),
            resonance: None,
            flow: cal::Flow::default(),
            home_grid: false,
            heat_target: true,
        }));
        let q: Backlog = Rc::default();
        let a = app.global::<ui::Actions>();
        a.on_recover(on0(app, &st, &q, |s, app, st| {
            s.arm(app, st, Topic::Recover)
        }));
        a.on_pause(on0(app, &st, &q, |s, app, _| s.act(app, Act::Pause)));
        a.on_resume(on0(app, &st, &q, |s, app, _| s.act(app, Act::Resume)));
        let jog = on(app, &st, &q, |s, app, _, (x, d, i)| {
            s.act(app, Act::Jog(x, d, i))
        });
        a.on_jog(move |x, d, i| jog((x, d, i)));
        a.on_home(on(app, &st, &q, |s, app, _, h| s.act(app, Act::Home(h))));
        a.on_motors_off(on0(app, &st, &q, |s, app, _| s.act(app, Act::MotorsOff)));
        a.on_z_adjust(on(app, &st, &q, |s, app, _, d| s.act(app, Act::ZAdjust(d))));
        let tune = on(app, &st, &q, |s, app, _, (k, d)| {
            s.act(app, Act::Tune(k, d))
        });
        a.on_tune(move |k, d| tune((k, d)));
        a.on_preheat(on(app, &st, &q, |s, app, _, i| s.act(app, Act::Preheat(i))));

        let p = app.global::<ui::Pad>();
        p.on_open_heater(on(app, &st, &q, |s, app, st, h: SharedString| {
            // A heater's pad is a sheet unless Heat has a place for it.
            let sheet = !(app.get_medium() && s.heat_target);
            s.open_pad(app, st, PadFor::Heater(h.to_string()), sheet);
        }));
        p.on_open_tune(on(app, &st, &q, |s, app, st, k| {
            let f = match k {
                0 => PadFor::Speed,
                1 => PadFor::Flow,
                _ => PadFor::Fan,
            };
            s.open_pad(app, st, f, true);
        }));
        app.global::<ui::Sheet>()
            .on_opened(on0(app, &st, &q, |s, app, st| s.sheet_opened(app, st)));
        p.on_key(on(app, &st, &q, |s, app, _, d| {
            s.pad_key(app, PadKey::Digit(d))
        }));
        p.on_back(on0(app, &st, &q, |s, app, _| s.pad_key(app, PadKey::Back)));
        p.on_set(on0(app, &st, &q, |s, app, _| s.pad_key(app, PadKey::Set)));
        p.on_preset(on(app, &st, &q, |s, app, _, i| {
            s.pad_key(app, PadKey::Preset(i))
        }));
        p.on_zero(on0(app, &st, &q, |s, app, _| s.pad_key(app, PadKey::Zero)));
        p.on_close(on0(app, &st, &q, |s, app, _| s.pad_key(app, PadKey::Close)));

        let ask = app.global::<ui::Ask>();
        ask.on_arm(on(app, &st, &q, |s, app, st, k: SharedString| {
            if let Some(t) = Topic::of(&k) {
                s.arm(app, st, t);
            }
        }));
        ask.on_yes(on(app, &st, &q, |s, app, _, k: SharedString| {
            if let Some(t) = Topic::of(&k) {
                s.answer(app, t);
            }
        }));
        ask.on_no(on0(app, &st, &q, |s, app, _| s.withdraw(app)));

        app.global::<ui::Notice>()
            .on_close(on0(app, &st, &q, |s, app, _| {
                if s.lines.stop.is_some() {
                    s.lines.stop = None;
                } else if s.lines.refused.is_some() {
                    s.lines.refused = None;
                } else {
                    s.lines.settings = None;
                }
                s.show_lines(app);
            }));
        let l = app.global::<ui::Lists>();
        let ptr = on(
            app,
            &st,
            &q,
            |s, app, st, (list, kind, x, y, vh, rh, near): (i32, i32, f32, f32, f32, f32, bool)| {
                s.pointer(app, st, (list, kind), (x, y), (vh, rh), near)
            },
        );
        l.on_pointer(move |a, b, c, d, e, f, g| ptr((a, b, c, d, e, f, g)));
        l.on_home_macro(on(app, &st, &q, |s, app, st, i| s.home_macro(app, st, i)));
        app.global::<ui::Chosen>()
            .on_close(on0(app, &st, &q, |s, app, _| {
                if s.chosen.take().is_some() {
                    s.withdraw(app);
                }
                s.show_chosen(app);
            }));
        let c = app.global::<ui::Calib>();
        c.on_abort(on0(app, &st, &q, |s, app, _| s.cal_abort(app)));
        c.on_z(on(app, &st, &q, |s, app, _, i| s.cal_z(app, i)));
        c.on_go(on(app, &st, &q, |s, app, _, i| s.cal_go(app, i)));
        c.on_pick(on(app, &st, &q, |s, app, _, i| s.cal_pick(app, i)));
        c.on_method(on(app, &st, &q, |s, app, _, i| s.cal_heat_method(app, i)));
        c.on_target(on(app, &st, &q, |s, app, _, i| s.cal_target(app, i)));
        c.on_choose_axis(on(app, &st, &q, |s, app, _, i| s.cal_axis(app, i)));
        c.on_opened(on0(app, &st, &q, |s, app, _| s.cal_opened(app)));
        model::waiting(&app.global::<ui::Printer>(), None);
        if let Ok(mut s) = st.try_borrow_mut() {
            // The arrangement for this display's size (the picture's,
            // after rotation): the built-in one, or a `layout` block's;
            // what of a block cannot apply is a problem on This display.
            let size = app.window().size();
            let (arr, lp) = layout::resolve(
                &s.choices.layouts,
                (size.width, size.height),
                s.choices.home_macros.len(),
            );
            s.problems.extend(lp.iter().map(crate::settings::line));
            arrange(app, &arr);
            s.home_grid = arr.home.is_some();
            s.heat_target = arr.heat_has_target();
            let n = s.problems.len();
            let slop = s.choices.drag_px;
            for sc in &mut s.scrolls {
                sc.set_slop(slop);
            }
            s.scrolls[3].set_rows(n, true);
            let m = app.global::<ui::More>();
            m.set_display(format!("ks-gui {}", env!("CARGO_PKG_VERSION")).into());
            m.set_settings(
                match n {
                    0 => "The settings file: no problems.".to_string(),
                    1 => "The settings file: 1 problem; its default is used.".to_string(),
                    n => format!("The settings file: {n} problems; their defaults are used."),
                }
                .into(),
            );
            // Said from the start on every layout (the glance and a
            // layout without a rail have no This display), until closed.
            if let Some(first) = s.problems.first() {
                s.lines.settings = Some((
                    match n {
                        1 => "The settings file has a problem; its default is used.".to_string(),
                        n => {
                            format!("The settings file has {n} problems; their defaults are used.")
                        }
                    },
                    first.clone(),
                ));
                s.show_lines(app);
            }
            let p = app.global::<ui::Printer>();
            app.global::<ui::Lists>().set_home_ready(true);
            s.show_notes(app);
            let idx = |v: Vec<i32>| ModelRc::new(VecModel::from(v));
            let screens: Vec<i32> = s.choices.screens.iter().map(|x| x.index()).collect();
            p.set_more_files(screens.contains(&1));
            p.set_more_calibrate(screens.contains(&4));
            p.set_rail_small(idx(screens
                .iter()
                .copied()
                .filter(|x| matches!(x, 0 | 2 | 3 | 5))
                .collect()));
            p.set_rail(idx(screens));
            s.show_list(app, 3, true);
            s.refresh(app);
        }
        let mut v = View {
            st,
            backlog: q,
            touches,
            area: Area::default(),
        };
        // The stop's place before the first frame: a touch thread that
        // runs before the loop draws already knows it.
        v.publish_area(app);
        v
    }

    /// Hand the stop's place to the touch thread when it changed, and
    /// the near-miss zone under it to the screens: right of a quarter of
    /// the stop's width left of it, down to one stop's height under it.
    fn publish_area(&mut self, app: &ui::App) {
        let a = Area {
            x: app.get_stop_x(),
            y: app.get_stop_y(),
            w: app.get_stop_w(),
            h: app.get_stop_h(),
        };
        if a != self.area {
            self.area = a;
            let s = app.global::<ui::Stop>();
            s.set_zone_x(a.x - a.w / 4.0);
            s.set_zone_y(a.y + 2.0 * a.h);
            if let Some(t) = &self.touches {
                t.area(a);
            }
        }
    }
}

/// The threads' messages, applied to the screens (on the loop's thread).
impl St {
    fn apply(&mut self, app: &ui::App, m: UiMsg) {
        match m {
            UiMsg::Stop(s) => self.stop(app, s),
            UiMsg::Session(s) => self.session(app, s),
        }
    }

    fn stop(&mut self, app: &ui::App, s: StopUi) {
        let st = self;
        let l = &mut st.lines;
        match s {
            StopUi::Armed(a) => app.global::<ui::Stop>().set_armed(a),
            StopUi::Guard(g) => {
                st.guard = g;
                app.global::<ui::Stop>().set_guard(g);
            }
            StopUi::Touch(up) => l.no_touch = !up,
            StopUi::Ended => {
                l.ended = true;
                let st = app.global::<ui::Stop>();
                st.set_armed(false);
                st.set_unavailable(true);
            }
            StopUi::Line { up, why } => {
                l.line_down = if up {
                    None
                } else {
                    Some(why.unwrap_or_default())
                };
            }
            StopUi::Sent => {
                l.stop = None;
                // A stop was sent: an open question is withdrawn.
                st.withdraw(app);
            }
            StopUi::NotSent { why } => {
                l.stop = Some((NOT_SENT.into(), why));
                st.withdraw(app);
            }
            StopUi::Answered(r) => {
                if !r.halted && !r.pending {
                    l.stop = Some((
                        "Emergency stop: ks-printer has no machine to halt.".into(),
                        "No device is connected.".into(),
                    ));
                }
            }
            StopUi::Refused(e) => {
                l.stop = Some(("Emergency stop refused by ks-printer.".into(), e));
            }
            StopUi::NoAnswer { lost } => {
                l.stop = Some(if lost {
                    (
                        "Emergency stop NOT received: the connection closed.".into(),
                        "The printer was NOT stopped.".into(),
                    )
                } else {
                    (
                        "Emergency stop sent, no answer from ks-printer.".into(),
                        "It acts when ks-printer reads it.".into(),
                    )
                });
            }
        }
        st.show_lines(app);
    }

    fn session(&mut self, app: &ui::App, s: SessionUi) {
        let st = self;
        let p = app.global::<ui::Printer>();
        let session = app.global::<ui::Session>();
        let ink = app.global::<ui::Ink>();
        match s {
            SessionUi::Link(link) => {
                match &link {
                    Link::Waiting { why } => {
                        session.set_link(ui::LinkState::Waiting);
                        model::waiting(&p, why.as_deref());
                        app.global::<ui::Halt>().set_shown(false);
                    }
                    Link::Up { .. } => {
                        session.set_link(ui::LinkState::Up);
                        ink.set_stale(false);
                    }
                    Link::Lost { .. } => {
                        session.set_link(ui::LinkState::Lost);
                        ink.set_stale(true);
                        model::lost(&p);
                    }
                }
                st.up = matches!(link, Link::Up { .. });
                // Without a connection nothing is waited for: the session
                // has refused every request it had (sent and not
                // answered: "it may have been done"), and their slots are
                // free whatever answer was lost on the way. The refusal
                // line stays until closed or replaced.
                if !st.up {
                    st.busy.clear();
                    st.pad_sent = false;
                    st.show_busy(app);
                }
                st.lines.link = Some(link);
                st.refresh(app);
                // Up again: the lists the screen shows are asked for
                // (nothing was while the connection was down).
                if st.up {
                    let (screen, page) = (app.get_screen(), app.global::<ui::More>().get_page());
                    st.ask_lists(app, screen, page);
                    // A measurement may have run meanwhile (any client's):
                    // the results shown, or the page about them, are read
                    // again.
                    let shaper_page =
                        app.get_screen() == 4 && app.global::<ui::Calib>().get_page() == 3;
                    if st.resonance.is_some() || shaper_page {
                        st.send(app, vec![Request::ResonanceLast]);
                    }
                    let heater_page = app.get_screen() == 4
                        && app.global::<ui::Calib>().get_page() == cal::HEATERS;
                    if st.flow.last.is_some() || heater_page {
                        st.send(app, vec![Request::HeaterLast]);
                    }
                }
            }
            SessionUi::State(doc) => {
                model::apply(&doc, st.extra.hotend.as_deref(), &p);
                let h = app.global::<ui::Halt>();
                let halted = matches!(doc.summary, Summary::Faulted);
                h.set_shown(halted);
                if halted {
                    let reason = doc
                        .machine
                        .as_ref()
                        .and_then(|m| m.reason.clone())
                        .unwrap_or_default();
                    h.set_title(
                        if reason.is_empty() {
                            "Halted".to_string()
                        } else {
                            format!("Halted: {reason}")
                        }
                        .into(),
                    );
                    h.set_detail(
                        "Heaters and motors are off. Recover clears the halt; then home again."
                            .into(),
                    );
                }
                st.doc = Some(*doc);
                st.refresh(app);
            }
            SessionUi::Extra(e) => {
                st.set_files(app, e.files.clone());
                // The heaters' roles follow the toolhead's heater.
                let roles = st.extra.hotend != e.hotend;
                st.extra = *e;
                if roles && let Some(d) = &st.doc {
                    model::apply(d, st.extra.hotend.as_deref(), &p);
                }
                st.refresh(app);
            }
            SessionUi::Macros(m) => st.set_macros(app, m),
            SessionUi::Events { events, more } => st.set_events(app, events, more),
            SessionUi::Answered { slot, token, ok } => st.answered(app, slot, token, ok),
            SessionUi::Refused { what, why } => {
                st.lines.refused = Some((format!("{what}: not done."), why));
            }
            SessionUi::Progress { op, line } => {
                st.cal_progress(op, line);
                st.refresh(app);
            }
            SessionUi::Resonance(r) => {
                let asked = st
                    .asks
                    .open()
                    .filter(|(t, _)| matches!(t, Topic::ApplyX | Topic::ApplyY))
                    .map(|(t, s)| (t, s.to_string()));
                st.resonance = Some(*r);
                // An Apply asked about a result that is no longer the
                // daemon's: withdrawn, and said.
                if let Some((t, was)) = asked
                    && st.subject(t).as_deref() != Some(was.as_str())
                {
                    let axis = if t == Topic::ApplyX { "X" } else { "Y" };
                    st.lines.refused = Some((
                        format!("Apply {axis}: withdrawn."),
                        format!("The {axis} measurement changed: look at it again."),
                    ));
                }
                st.refresh(app);
            }
            SessionUi::Said { text, detail } => {
                st.lines.refused = Some((text, detail));
            }
            SessionUi::HeaterFit(f) => {
                st.heat_answered(*f);
                st.refresh(app);
            }
            SessionUi::HeaterLast(l) => {
                st.flow.last = Some(*l);
                st.flow.no_last = false;
                st.refresh(app);
            }
            SessionUi::NoHeaterLast => {
                st.flow.no_last = true;
                st.refresh(app);
            }
            SessionUi::NozzleOnBed => {
                st.on_bed(true);
                st.refresh(app);
            }
            SessionUi::OffBed => {
                if st.flow.on_bed.is_some() {
                    st.on_bed(false);
                    // Its refusal, done with.
                    st.lines.refused = None;
                }
                st.refresh(app);
            }
            SessionUi::HeaterApplied(a) => {
                st.gains_applied(*a);
                st.refresh(app);
            }
            SessionUi::Output { what, lines } => {
                st.cal_output(&what, &lines);
                st.refresh(app);
            }
        }
        st.show_lines(app);
    }
}

/// Messages waiting for the view's state (it was borrowed when they
/// came: a callback running). None is ever dropped: each is applied, in
/// order, as soon as the state is free.
type Backlog = Rc<RefCell<VecDeque<UiMsg>>>;

/// Apply the messages waiting, while the state is free.
fn catch_up(app: &ui::App, st: &Rc<RefCell<St>>, q: &Backlog) {
    loop {
        let Ok(mut s) = st.try_borrow_mut() else {
            return;
        };
        let Some(m) = q.borrow_mut().pop_front() else {
            return;
        };
        s.apply(app, m);
    }
}

fn show_lines(app: &ui::App, l: &Lines) {
    let n = app.global::<ui::Notice>();
    let up = matches!(l.link, Some(Link::Up { .. }));
    let (kind, text, detail, closable) = if l.ended {
        (
            ui::NoticeKind::Fault,
            STOP_DEAD.to_string(),
            "Its touch handling ended. Stop the printer another way.".to_string(),
            false,
        )
    } else if let Some((t, d)) = &l.stop {
        (ui::NoticeKind::Fault, t.clone(), d.clone(), true)
    } else if l.no_touch {
        (
            ui::NoticeKind::Warn,
            NO_TOUCH.to_string(),
            "No touch screen found, or it was lost; looking for it.".to_string(),
            false,
        )
    } else if let Some((t, d)) = &l.refused {
        (ui::NoticeKind::Warn, t.clone(), d.clone(), true)
    } else if let (true, Some(why)) = (up, &l.line_down) {
        (
            ui::NoticeKind::Warn,
            "The emergency stop has no connection to ks-printer.".to_string(),
            why.clone(),
            false,
        )
    } else if let Some(Link::Lost { why }) = &l.link {
        (
            ui::NoticeKind::Warn,
            "No connection to ks-printer; trying again.".to_string(),
            why.clone(),
            false,
        )
    } else if let Some((t, d)) = &l.settings {
        (ui::NoticeKind::Warn, t.clone(), d.clone(), true)
    } else {
        (ui::NoticeKind::None, String::new(), String::new(), false)
    };
    // The glance layout's row: a short form of each warning (the red
    // lines take its whole place, in full).
    let short = if l.no_touch && !l.ended && l.stop.is_none() {
        "No touch input".to_string()
    } else if kind == ui::NoticeKind::Warn && l.refused.is_some() {
        text.clone()
    } else if kind == ui::NoticeKind::Warn
        && l.settings.is_some()
        && !(up && l.line_down.is_some())
        && !matches!(l.link, Some(Link::Lost { .. }))
    {
        "Settings: problems".to_string()
    } else if kind == ui::NoticeKind::Warn && up && l.line_down.is_some() {
        "Stop: no connection".to_string()
    } else if kind == ui::NoticeKind::Warn {
        "No connection; retrying".to_string()
    } else {
        text.clone()
    };
    n.set_short(short.into());
    n.set_kind(kind);
    n.set_text(text.into());
    n.set_detail(detail.into());
    n.set_closable(closable);
}

impl Shell for View {
    fn message(&mut self, app: &ui::App, m: UiMsg) {
        self.backlog.borrow_mut().push_back(m);
        catch_up(app, &self.st, &self.backlog);
    }

    fn drawn(&mut self, app: &ui::App) {
        self.publish_area(app);
        let now = (app.get_screen(), app.global::<ui::More>().get_page());
        if let Ok(mut s) = self.st.try_borrow_mut()
            && s.seen != now
        {
            s.seen = now;
            s.entered(app, &self.st, now.0, now.1);
        }
        catch_up(app, &self.st, &self.backlog);
    }
}

/// Hand the arrangement to the screens (`Arrange`).
pub fn arrange(app: &ui::App, a: &layout::Arrangement) {
    let g = app.global::<ui::Arrange>();
    g.set_rail(a.rail.index());
    let cells = |grid: &layout::Grid| {
        ModelRc::new(VecModel::from(
            grid.cells
                .iter()
                .map(|c| ui::Cell {
                    panel: c.panel.index(),
                    col: c.col as i32,
                    row: c.row as i32,
                    rows: c.rows as i32,
                    w: 0.0,
                    h: 0.0,
                })
                .collect::<Vec<_>>(),
        ))
    };
    match &a.home {
        Some(h) => {
            g.set_home(cells(h));
            g.set_home_cols(h.columns as i32);
            g.set_home_rows(h.rows as i32);
            g.set_home_grid(true);
        }
        None => g.set_home_grid(false),
    }
    match &a.home_lined {
        Some(h) => {
            g.set_home_lined(cells(h));
            g.set_home_lined_cols(h.columns as i32);
            g.set_home_lined_rows(h.rows as i32);
            g.set_home_lined_grid(true);
        }
        None => g.set_home_lined_grid(false),
    }
    match &a.heat {
        Some(h) => {
            g.set_heat(cells(h));
            g.set_heat_cols(h.columns as i32);
            g.set_heat_rows(h.rows as i32);
            g.set_heat_grid(true);
        }
        None => g.set_heat_grid(false),
    }
    g.set_heat_lined_grid(a.heat_lined);
    g.set_heat_target(a.heat_has_target());
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::backend::Memory;
    use crate::frame::PixelFormat;
    use crate::palette::Theme;
    use crate::platform::Gui;

    /// A message that comes while the view's state is borrowed (a
    /// callback running) is not dropped: the stop's guard, its armed
    /// state and its red line are applied, in order, once the callback
    /// is done (or at the next message).
    #[test]
    fn messages_wait_while_the_state_is_borrowed() {
        let clock = kiseki_time::World::new(1);
        let g = Gui::new(
            clock.clone(),
            Box::new(Memory::new(800, 480, PixelFormat::Xrgb8888)),
            Theme::Graphite,
        )
        .unwrap();
        let app = g.app();
        let mut v = View::new(app, &clock, None, None);
        let stop = app.global::<ui::Stop>();
        for by_callback in [true, false] {
            {
                let st = v.st.clone();
                let _held = st.borrow_mut();
                v.message(app, UiMsg::Stop(StopUi::Guard(true)));
                v.message(app, UiMsg::Stop(StopUi::Armed(true)));
                v.message(
                    app,
                    UiMsg::Stop(StopUi::NotSent {
                        why: "no connection".into(),
                    }),
                );
                assert!(!stop.get_guard() && !stop.get_armed(), "not yet");
            }
            if by_callback {
                // A callback of the screens that changes nothing here.
                app.global::<ui::Ask>().invoke_no();
            } else {
                v.message(app, UiMsg::Stop(StopUi::Touch(true)));
            }
            assert!(stop.get_guard() && stop.get_armed(), "{by_callback}");
            assert_eq!(
                app.global::<ui::Notice>().get_text().as_str(),
                NOT_SENT,
                "{by_callback}"
            );
            v.message(app, UiMsg::Stop(StopUi::Guard(false)));
            v.message(app, UiMsg::Stop(StopUi::Armed(false)));
            v.message(app, UiMsg::Stop(StopUi::Sent));
        }
    }
}
