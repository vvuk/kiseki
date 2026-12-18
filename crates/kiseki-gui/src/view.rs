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
//! 6. the session's connection lost (amber).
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

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use kiseki_api::{StateDoc, Summary};
use kiseki_time::Clock;
use slint::{ComponentHandle as _, Model as _, ModelRc, SharedString, VecModel};

use crate::ask::{ASK_FOR, Asks, IGNORE, Topic};
use crate::controls::{self, Why};
use crate::defaults::Choices;
use crate::model;
use crate::msg::{Axis, Extra, Homing, Link, Request, SessionUi, Slot, StopUi, UiMsg};
use crate::pad::{self, Entry, Limit};
use crate::platform::Shell;
use crate::session::Requests;
use crate::taps::Area;
use crate::touch::Touches;
use crate::ui;

/// The text of a stop that was not sent (proposal section 8).
pub const NOT_SENT: &str = "Emergency stop NOT sent. The printer was NOT stopped.";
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
    /// Counts the pads (0) and the sheets (1) opened: a timer of an
    /// earlier one does nothing.
    fresh_gen: [u64; 2],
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
        self.refresh(app);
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
                let role = model::heater_role(h);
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
            Topic::AllOff => Some(String::new()),
            Topic::Recover => (d.summary == Summary::Faulted).then(|| {
                d.machine
                    .as_ref()
                    .and_then(|m| m.reason.clone())
                    .unwrap_or_default()
            }),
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
                };
                blocked || self.subject(topic).as_deref() != Some(subject)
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
    /// another pad (`kind` 0) or sheet (1) has appeared since.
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
            Act::Tune(..) | Act::ZAdjust(_) | Act::Jog(3, ..) => !app.get_medium(),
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

    /// The targets of preset `i`: the toolhead's heater (else the first
    /// hotend) and the first bed, each checked against its limit.
    fn preheat(&self, i: i32) -> Result<Vec<Request>, (String, String)> {
        let p = usize::try_from(i)
            .ok()
            .and_then(|i| self.choices.presets.get(i))
            .ok_or_else(|| ("Preheat".to_string(), "no such preset".to_string()))?;
        let heaters = self
            .doc
            .as_ref()
            .map(|d| d.heaters.as_slice())
            .unwrap_or(&[]);
        let hotend = self
            .extra
            .hotend
            .clone()
            .filter(|h| heaters.iter().any(|x| &x.name == h))
            .or_else(|| {
                heaters
                    .iter()
                    .find(|h| model::heater_role(&h.name) == ui::HeaterRole::Hotend)
                    .map(|h| h.name.clone())
            });
        let bed = heaters
            .iter()
            .find(|h| model::heater_role(&h.name) == ui::HeaterRole::Bed)
            .map(|h| h.name.clone());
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
            Topic::Recover => confirm.recover,
        };
        // Nothing to ask about (the job ended, the halt cleared): the
        // tap does nothing.
        let Some(subject) = self.subject(topic) else {
            return;
        };
        if !asks {
            return self.answer_with(app, topic);
        }
        let name = match topic {
            Topic::Cancel => self
                .doc
                .as_ref()
                .and_then(|d| d.job.as_ref())
                .map(|j| j.name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        self.asks.arm(topic, &subject, self.clock.now());
        self.ask_gen += 1;
        let g = self.ask_gen;
        show_ask(app, Some(topic), &name);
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
        if self.asks.answer(topic, self.clock.now()).is_none() {
            return;
        }
        show_ask(app, None, "");
        self.answer_with(app, topic);
    }

    fn answer_with(&mut self, app: &ui::App, topic: Topic) {
        let r = match topic {
            Topic::Cancel => Request::Cancel,
            Topic::AllOff => Request::AllOff,
            Topic::Recover => Request::Recover,
        };
        self.send(app, vec![r]);
    }

    fn withdraw(&mut self, app: &ui::App) {
        if self.asks.withdraw(None) {
            show_ask(app, None, "");
        }
    }
}

/// Show the question about `topic` (none: no question); `name` is the
/// job's name for Cancel.
fn show_ask(app: &ui::App, topic: Option<Topic>, name: &str) {
    let a = app.global::<ui::Ask>();
    a.set_ready(false);
    a.set_key(topic.map_or("", Topic::key).into());
    a.set_text(
        match topic {
            None => String::new(),
            Some(Topic::Cancel) if name.is_empty() => "Cancel this print?".into(),
            Some(Topic::Cancel) => format!("Cancel {name}?"),
            Some(Topic::AllOff) => "Turn every heater off?".into(),
            Some(Topic::Recover) => "Clear the halt? Home again after.".into(),
        }
        .into(),
    );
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
    /// presets, steps and questions are [`Choices::default`] until the
    /// settings file exists.
    pub fn new(
        app: &ui::App,
        clock: &Clock,
        requests: Option<Arc<Requests>>,
        touches: Option<Arc<Touches>>,
    ) -> View {
        let choices = Choices::default();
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
            fresh_gen: [0; 2],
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
            let sheet = !app.get_medium();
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
                } else {
                    s.lines.refused = None;
                }
                s.show_lines(app);
            }));
        model::waiting(&app.global::<ui::Printer>(), None);
        if let Ok(mut s) = st.try_borrow_mut() {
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
            StopUi::Guard(g) => app.global::<ui::Stop>().set_guard(g),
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
            }
            SessionUi::State(doc) => {
                model::apply(&doc, &p);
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
                st.extra = *e;
                st.refresh(app);
            }
            SessionUi::Answered { slot, token, ok } => st.answered(app, slot, token, ok),
            SessionUi::Refused { what, why } => {
                st.lines.refused = Some((format!("{what}: not done."), why));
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
    } else {
        (ui::NoticeKind::None, String::new(), String::new(), false)
    };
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
    }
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
