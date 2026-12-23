// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The panel contract: what
//! a panel declares (its title, the objects it reads, its basic and
//! zoomed drawing, its keys with labels and enable rules) and what a key
//! does ([`Effect`]). A panel's [`Panel::keys`] is the footer and the only
//! dispatch table: [`Panel::act`] is called only with a key listed there
//! as enabled; a listed key that is disabled shows its reason and sends
//! nothing; a key not listed never reaches the panel.

use crate::ask::Question;
use crate::console_tab::Model as LogModel;
use crate::field::{Field, FieldUse};
use crate::history::History;
use crate::shell::Tab;
use crate::theme::{self, Theme};
use kiseki_api::objects::{
    DeviceObj, FanObj, HeaterObj, JobObj, Model, Object, SensorObj, TOOLHEAD_VIEW, ToolheadObj,
};
use kiseki_api::{Call, Summary};
use kiseki_cli::editor::Key;
use kiseki_cli::term::TermEvent;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Widget};
use std::time::Instant;

/// Which panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PanelId {
    /// The job.
    Job,
    /// Heaters and sensors, the chart.
    Temps,
    /// Position, jog, home.
    Toolhead,
    /// Z offset, speed, flow, part fan.
    Tune,
    /// The log's last lines.
    Console,
    /// Devices (the Dashboard's summary; the Machine tab's advanced
    /// form).
    Machine,
    /// The daemon's G-code files.
    Files,
    /// The config's macros.
    Macros,
    /// The job's labelled objects.
    Objects,
    /// Fans and LEDs.
    Fans,
    /// The bed mesh (Calibrate).
    Mesh,
    /// The input shapers and the last resonance result (Calibrate).
    Shaper,
    /// The eddy probe and its calibration session (Calibrate).
    Probe,
    /// The load cell's reading and its delay (Calibrate).
    LoadCell,
    /// Each heater's control and its calibration (Calibrate).
    Models,
    /// Queued motion against the guarantee (Monitor).
    MonQueue,
    /// Toolhead speed and planning (Monitor).
    MonMotion,
    /// Segment queues per motor (Monitor).
    MonSegments,
    /// Heater traces (Monitor).
    MonHeaters,
    /// Links, clocks, host timing (Monitor).
    MonLinks,
    /// The stream's events (Monitor).
    MonEvents,
}

impl PanelId {
    /// A tool of the Calibrate tab.
    pub fn tool(self) -> bool {
        matches!(
            self,
            PanelId::Models | PanelId::Probe | PanelId::LoadCell | PanelId::Mesh | PanelId::Shaper
        )
    }

    /// A Monitor panel: it draws the monitor feed, whose staleness is its
    /// own (the session's is not).
    pub fn monitor(self) -> bool {
        matches!(
            self,
            PanelId::MonQueue
                | PanelId::MonMotion
                | PanelId::MonSegments
                | PanelId::MonHeaters
                | PanelId::MonLinks
                | PanelId::MonEvents
        )
    }
}

/// Basic or zoomed (the advanced form, the whole content area).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// In the tab's layout.
    Basic,
    /// Zoomed with `z`.
    Zoomed,
}

/// A key a panel can list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyId {
    /// A printable key.
    Char(char),
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Arrow left.
    Left,
    /// Arrow right.
    Right,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Enter.
    Enter,
}

impl KeyId {
    /// The panel key of a terminal event (`None`: not one a panel can
    /// list).
    pub fn of(e: &TermEvent) -> Option<KeyId> {
        Some(match e {
            TermEvent::Key(Key::Char(c)) => KeyId::Char(*c),
            TermEvent::Key(Key::Up) => KeyId::Up,
            TermEvent::Key(Key::Down) => KeyId::Down,
            TermEvent::Key(Key::Left) => KeyId::Left,
            TermEvent::Key(Key::Right) => KeyId::Right,
            TermEvent::Key(Key::Enter) => KeyId::Enter,
            TermEvent::PageUp => KeyId::PageUp,
            TermEvent::PageDown => KeyId::PageDown,
            _ => return None,
        })
    }

    /// Every key a panel could list (the dispatch property test presses
    /// each of them, and more).
    pub fn every() -> Vec<KeyId> {
        let mut v: Vec<KeyId> = (' '..='~').map(KeyId::Char).collect();
        v.extend([
            KeyId::Up,
            KeyId::Down,
            KeyId::Left,
            KeyId::Right,
            KeyId::PageUp,
            KeyId::PageDown,
            KeyId::Enter,
        ]);
        v
    }
}

/// The global keys of the shell, as panel keys: no panel
/// may list one of them (a test checks every panel's table).
pub fn global(k: KeyId) -> bool {
    matches!(k, KeyId::Char('1'..='7' | 'z' | '/' | '?' | 'q'))
}

/// One entry of a panel's key table.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyHint {
    /// The keys it takes (`←→`: two).
    pub keys: Vec<KeyId>,
    /// How the keys are shown.
    pub shown: String,
    /// What they do (ends in `…` when it asks).
    pub label: String,
    /// `Err(reason)`: shown dimmed with the reason, and sends nothing.
    pub enabled: Result<(), String>,
}

impl KeyHint {
    /// One key, shown as itself.
    pub fn one(c: char, label: impl Into<String>, why: Option<String>) -> KeyHint {
        KeyHint {
            keys: vec![KeyId::Char(c)],
            shown: c.to_string(),
            label: label.into(),
            enabled: why.map_or(Ok(()), Err),
        }
    }

    /// Several keys shown as `shown`.
    pub fn many(
        keys: &[KeyId],
        shown: &str,
        label: impl Into<String>,
        why: Option<String>,
    ) -> KeyHint {
        KeyHint {
            keys: keys.to_vec(),
            shown: shown.into(),
            label: label.into(),
            enabled: why.map_or(Ok(()), Err),
        }
    }
}

/// What a key did.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Nothing to send (the panel changed only itself).
    None,
    /// A machine request, named for the log.
    Send {
        /// The request.
        call: Call,
        /// How it is named in the log.
        what: String,
    },
    /// Open a question.
    Ask(Question),
    /// Open a number field.
    Field(Field),
    /// Show another tab.
    Goto(Tab),
    /// Open the `/` console line.
    OpenLine,
    /// Scroll the log (rows back; negative: forward, 0: follow).
    Scroll(i64),
    /// Upload the local file `local` as `name` (over the daemon's TCP
    /// port, as `ks upload`).
    Upload {
        /// The local path, as typed.
        local: String,
        /// The name on the daemon.
        name: String,
    },
    /// Stop the upload under way.
    StopUpload,
    /// The field stays open with this refusal (nothing sent).
    Refuse(String),
    /// Change the Monitor tab's display (nothing sent).
    Monitor(crate::monitor::MonAct),
}

/// A request a panel makes: a call on the session, or an upload over
/// the daemon's TCP port. Both go through the one gate (`App::send`).
#[derive(Debug, Clone, PartialEq)]
pub enum Req {
    /// A call.
    Call(Call),
    /// Upload the local file `local` as `name`.
    Upload {
        /// The local path, as typed.
        local: String,
        /// The name on the daemon, as derived (sent as it is).
        name: String,
    },
    /// Leave the TUI (the question `q` asks while an operation of ours
    /// runs); never sent to the daemon.
    Quit,
}

impl Req {
    /// The method's name (one request of each in flight).
    pub fn method(&self) -> &'static str {
        match self {
            Req::Call(c) => c.method(),
            Req::Upload { .. } => "upload",
            Req::Quit => "quit",
        }
    }
}

/// What the TUI read from the daemon beside the objects (calls that are
/// not objects), and the upload under way: the panels read it.
#[derive(Debug, Clone, Default)]
pub struct Extra {
    /// `macros.list` of this session (`Err`: why it failed; `None`: not
    /// read yet).
    pub macros: Option<Result<Vec<kiseki_api::MacroInfo>, String>>,
    /// `job.objects` of the running job, with the job key and object
    /// count it was read for.
    pub plate: Option<Plate>,
    /// The upload under way.
    pub upload: Option<UploadView>,
    /// The long operation under way, or the last one (TUI stage 3).
    pub op: Option<crate::oper::Op>,
    /// `resonance.last` of this session (`Err`: why it failed; `None`:
    /// not read yet).
    pub resonance: Option<Result<kiseki_api::ResonanceLastResult, String>>,
    /// `heater.last` (`Err`: why it failed, an older daemon has none;
    /// `None`: not read yet).
    pub heat_last: Option<Result<kiseki_api::HeaterLastResult, String>>,
    /// The heater calibration this TUI asked for last, and its answer.
    pub heat_asked: Option<(
        kiseki_api::HeaterCalibrateParams,
        Option<kiseki_api::HeaterCalibrateResult>,
    )>,
    /// The daemon refused to bring Z down because the nozzle may rest on
    /// the bed (its words). It refuses only once: until Z is lifted, the
    /// next try presses harder.
    pub bed_press: Option<BedPress>,
    /// Counts the daemon's restarts: what a panel kept of the one before
    /// is over.
    pub instance: u64,
    /// The last `resonance.check`: its axis and its lines (or why not).
    pub check: Option<(String, Result<Vec<String>, String>)>,
    /// The monitor feed as the Monitor tab knows it.
    pub mon: crate::monitor::Mon,
}

/// The daemon's refusal that says the nozzle may rest on the bed.
#[derive(Debug, Clone, PartialEq)]
pub struct BedPress {
    /// Its words.
    pub text: String,
    /// The state showed Z not homed since: homed then means homed again.
    pub z_lost: bool,
}

/// The running job's labelled objects as `job.objects` gave them.
#[derive(Debug, Clone, PartialEq)]
pub struct Plate {
    /// The job (its id, else its name) and its object count when read.
    pub key: (String, u32),
    /// The answer (`Err`: why it failed).
    pub got: Result<kiseki_api::JobObjectsResult, String>,
}

/// An upload under way: the name on the daemon, bytes sent of total.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadView {
    /// The name on the daemon.
    pub name: String,
    /// Bytes sent.
    pub sent: u64,
    /// Bytes in all.
    pub total: u64,
    /// Still connecting to this address: nothing sent yet.
    pub connecting: Option<String>,
}

/// What a panel reads to draw and decide.
pub struct Cx<'a> {
    /// The typed objects of the last state (stale or live).
    pub m: Option<&'a Model>,
    /// Why the state cannot be acted on now (`rules::state_why`).
    pub blocked: Option<String>,
    /// The summary while live (`None` when [`Cx::blocked`]).
    pub summary: Option<Summary>,
    /// The look.
    pub th: &'a Theme,
    /// Now (the TUI's clock).
    pub now: Instant,
    /// The temperatures seen.
    pub hist: &'a History,
    /// The Console's log.
    pub log: &'a LogModel,
    /// The console line running.
    pub busy: Option<&'a str>,
    /// The state is stale: drawn dimmed.
    pub stale: bool,
    /// Calls read beside the objects, the upload under way.
    pub extra: &'a Extra,
    /// The panel and key whose field or question is open (for drawing
    /// only; `None` while keys are handled).
    pub asking: Option<(PanelId, char)>,
    /// Where images are asked for, when graphics are on
    /// ([`crate::gfx`]).
    pub pics: Option<&'a std::cell::RefCell<Vec<crate::gfx::Want>>>,
}

impl Cx<'_> {
    /// Images can be asked for: graphics are on and the state is live (a
    /// stale panel is dimmed, which an image could not show).
    pub fn graphics(&self) -> bool {
        self.pics.is_some() && !self.stale
    }

    /// Ask for an image over cells this panel drew its cell form in.
    pub fn want(&self, slot: crate::gfx::Slot, area: Rect, pic: crate::gfx::Picture) {
        if let Some(p) = self.pics.filter(|_| !self.stale) {
            p.borrow_mut().push(crate::gfx::Want { slot, area, pic });
        }
    }

    /// The job object, when there is a job.
    pub fn job(&self) -> Option<&JobObj> {
        self.m?.job().filter(|j| j.state != "none")
    }

    /// The active toolhead.
    pub fn toolhead(&self) -> Option<&ToolheadObj> {
        match self.m?.get(TOOLHEAD_VIEW)? {
            Object::Toolhead(t) => Some(t),
            _ => None,
        }
    }

    /// The toolheads' heaters ([`tool_heaters`]).
    pub fn tool_heaters(&self) -> Vec<String> {
        tool_heaters(self.m)
    }

    /// The heaters, by name, in the daemon's order.
    pub fn heaters(&self) -> Vec<(&str, &HeaterObj)> {
        coll(self.m, "heaters.", |o| match o {
            Object::Heater(h) => Some(h),
            _ => None,
        })
    }

    /// The sensors without a heater.
    pub fn sensors(&self) -> Vec<(&str, &SensorObj)> {
        coll(self.m, "sensors.", |o| match o {
            Object::Sensor(s) => Some(s),
            _ => None,
        })
    }

    /// The fans.
    pub fn fans(&self) -> Vec<(&str, &FanObj)> {
        coll(self.m, "fans.", |o| match o {
            Object::Fan(f) => Some(f),
            _ => None,
        })
    }

    /// The devices.
    pub fn devices(&self) -> Vec<(&str, &DeviceObj)> {
        coll(self.m, "devices.", |o| match o {
            Object::Device(d) => Some(d),
            _ => None,
        })
    }

    /// The LEDs.
    pub fn leds(&self) -> Vec<(&str, &kiseki_api::objects::LedObj)> {
        coll(self.m, "leds.", |o| match o {
            Object::Led(l) => Some(l),
            _ => None,
        })
    }

    /// The steppers.
    pub fn steppers(&self) -> Vec<(&str, &kiseki_api::objects::StepperObj)> {
        coll(self.m, "steppers.", |o| match o {
            Object::Stepper(l) => Some(l),
            _ => None,
        })
    }

    /// The Machine actions' reasons now (the queue from the daemon
    /// object).
    pub fn machine_why(&self) -> crate::rules::MachineReasons {
        let d = self.m.and_then(|m| m.daemon());
        crate::rules::machine_reasons(
            self.blocked.as_deref(),
            self.summary,
            d.and_then(|d| d.queue_running.as_deref()),
            d.map_or(0, |d| d.queue_pending),
        )
    }

    /// The `files` object.
    pub fn files(&self) -> Option<&kiseki_api::objects::FilesObj> {
        match self.m?.get("files")? {
            Object::Files(f) => Some(f),
            _ => None,
        }
    }

    /// The bed mesh held (`None`: no `mesh` object; `Some(None)`: none
    /// held).
    pub fn mesh(&self) -> Option<Option<&kiseki_api::MeshState>> {
        match self.m?.get("mesh")? {
            Object::Mesh(m) => Some(m.mesh.as_ref()),
            _ => None,
        }
    }

    /// Why the daemon's config cannot do `name` (a field of the
    /// `capabilities` object, e.g. `bed_mesh`): `None` while it can, and
    /// while it is not known (no such object, an older daemon; a `null`
    /// field, the config does not load): then the daemon's own refusal
    /// stands.
    pub fn cap_why(&self, name: &str) -> Option<String> {
        let Object::Capabilities(c) = self.m?.get("capabilities")? else {
            return None;
        };
        let c = match name {
            "probe" => &c.probe,
            "bed_mesh" => &c.bed_mesh,
            "z_tilt" => &c.z_tilt,
            "eddy_calibration" => &c.eddy_calibration,
            "resonance_x" => &c.resonance_x,
            "resonance_y" => &c.resonance_y,
            _ => return None,
        };
        let c = c.as_ref().filter(|c| !c.available)?;
        Some(
            c.reason
                .as_deref()
                .map_or_else(|| "The printer config does not allow it.".into(), clean),
        )
    }

    /// The shapers in force.
    pub fn shaper(&self) -> Option<&kiseki_api::objects::ShaperObj> {
        match self.m?.get("shaper")? {
            Object::Shaper(s) => Some(s),
            _ => None,
        }
    }

    /// The eddy probe's calibration state (`None`: no eddy probe).
    pub fn eddy(&self) -> Option<&kiseki_api::objects::EddyCalibrationObj> {
        match self.m?.get("calibration.eddy")? {
            Object::EddyCalibration(e) => Some(e),
            _ => None,
        }
    }

    /// The long operation running now.
    pub fn op_running(&self) -> Option<&crate::oper::Op> {
        self.extra.op.as_ref().filter(|o| o.running())
    }

    /// The kinds of the probes the config has (`None`: no objects yet).
    pub fn probe_kinds(&self) -> Option<Vec<&str>> {
        self.m?;
        Some(
            coll(self.m, "probes.", |o| match o {
                Object::Probe(p) => Some(p),
                _ => None,
            })
            .into_iter()
            .map(|(_, p)| p.kind.as_str())
            .collect(),
        )
    }

    /// The Calibrate tool in which something runs: the operation
    /// followed, else what the daemon's running command tells.
    pub fn tool_running(&self) -> Option<PanelId> {
        if let Some(o) = self.op_running() {
            return o.panel.tool().then_some(o.panel);
        }
        crate::oper::of_method(self.queue_running()?).map(|l| l.panel)
    }

    /// The eddy probe's calibration session is open.
    pub fn eddy_open(&self) -> bool {
        self.eddy().is_some_and(|e| e.session.is_some())
    }

    /// The command the daemon runs now (`queue_running`).
    pub fn queue_running(&self) -> Option<&str> {
        self.m?
            .daemon()?
            .queue_running
            .as_deref()
            .filter(|r| !r.is_empty())
    }

    /// The object `id` as a fan.
    pub fn fan(&self, id: &str) -> Option<&FanObj> {
        match self.m?.get(id)? {
            Object::Fan(f) => Some(f),
            _ => None,
        }
    }
}

/// The objects whose id starts with `prefix`, by the rest of their id.
/// The heaters (config names) that melt a toolhead's filament: each
/// `toolheads.t<n>`'s `heater` relation.
pub fn tool_heaters(m: Option<&Model>) -> Vec<String> {
    coll(m, "toolheads.", |o| match o {
        Object::Toolhead(t) => t.heater.as_ref(),
        _ => None,
    })
    .into_iter()
    .filter_map(|(_, h)| Some(h.strip_prefix("heaters.")?.to_string()))
    .collect()
}

fn coll<'a, T>(
    m: Option<&'a Model>,
    prefix: &str,
    f: impl Fn(&'a Object) -> Option<&'a T>,
) -> Vec<(&'a str, &'a T)> {
    let Some(m) = m else { return Vec::new() };
    m.objects
        .iter()
        .filter_map(|(id, o)| Some((id.strip_prefix(prefix)?, f(o)?)))
        .collect()
}

/// A panel of a tab.
pub trait Panel {
    /// Which.
    fn id(&self) -> PanelId;
    /// Its title.
    fn title(&self) -> &'static str;
    /// The object ids (or id prefixes) it reads.
    fn reads(&self) -> &'static [&'static str];
    /// The right-hand note of its title.
    fn note(&self, _cx: &Cx, _view: View) -> Option<String> {
        None
    }
    /// Draw its content in `area` (inside the frame, above its key rows).
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View);
    /// Its keys now: the footer and the only dispatch table.
    fn keys(&self, cx: &Cx, view: View) -> Vec<KeyHint>;
    /// A key listed by [`Panel::keys`] as enabled.
    fn act(&mut self, key: KeyId, cx: &Cx, view: View) -> Effect;
    /// Whether `key` moves or adjusts something (a jog, the Z offset, a
    /// factor, a fan): such a key acts once per run of its events, so
    /// once while held ([`crate::held`]).
    fn held(&self, _key: KeyId) -> bool {
        false
    }
    /// The other way to a larger change than one step of the held `key`
    /// (the end of the note on a dropped event): the number field for the
    /// same value and its key. Empty: none to suggest.
    fn held_alt(&self, _key: KeyId) -> &'static str {
        "type the value"
    }
    /// The mm the held `key` moves the nozzle by, for one that can be
    /// tapped at fine steps ([`crate::held::FINE`]); `None`: one act a run.
    fn held_mm(&self, _key: KeyId) -> Option<f64> {
        None
    }
    /// A number field it opened was entered (`v`: the number).
    fn field(&mut self, _what: &FieldUse, _v: Option<f64>, _cx: &Cx) -> Effect {
        Effect::None
    }
    /// A text field or form it opened was entered (`text`: the text, a
    /// form's call line).
    fn text(&mut self, _what: &FieldUse, _text: &str, _cx: &Cx) -> Effect {
        Effect::None
    }
    /// A search it opened was edited (`text` now; empty: none).
    fn live(&mut self, _what: &FieldUse, _text: &str) {}
    /// Whether it is shown now (the Dashboard's Objects only while the
    /// job has labelled objects). A hidden panel takes no key.
    fn shown(&self, _cx: &Cx) -> bool {
        true
    }
    /// Rows it wants in the basic view (content only).
    fn rows(&self, cx: &Cx) -> u16;
    /// The state as it is now, before keys and drawing (a list with
    /// actions pins the row it shows picked by name: [`Pick`]).
    fn sync(&mut self, _cx: &Cx, _view: View) {}
}

/// The row picked in a list that has actions (files, macros, objects,
/// fans), kept by its name, never by its row (review finding 3 of TUI
/// stage 2): when the list changes under it, the same item stays picked;
/// when that item goes, nothing is picked (the panel says so, and its
/// actions are off) until the user picks again with the arrows. Nothing
/// picked yet (a new panel, a new search): the first row, pinned by name
/// at the next [`Panel::sync`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick(pub Option<String>);

impl Pick {
    /// The picked row in `names` (`None`: none, or the picked item went).
    pub fn idx<S: AsRef<str>>(&self, names: &[S]) -> Option<usize> {
        match &self.0 {
            None => (!names.is_empty()).then_some(0),
            Some(n) => names.iter().position(|x| x.as_ref() == n),
        }
    }

    /// The picked item is no longer in `names`.
    pub fn gone<S: AsRef<str>>(&self, names: &[S]) -> bool {
        self.0.is_some() && self.idx(names).is_none()
    }

    /// The name picked (also when it went).
    pub fn name(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// Pin the first row while nothing is picked yet.
    pub fn pin<S: AsRef<str>>(&mut self, names: &[S]) {
        if self.0.is_none() {
            self.0 = names.first().map(|n| n.as_ref().to_string());
        }
    }

    /// Pick again from the first row (a new search: the list the user
    /// types is what is picked from).
    pub fn reset(&mut self) {
        self.0 = None;
    }

    /// Move by `d` rows (from a picked item that went: to the first row).
    pub fn step<S: AsRef<str>>(&mut self, names: &[S], d: isize) {
        if names.is_empty() {
            return;
        }
        let i = match self.idx(names) {
            Some(i) => (i as isize + d).clamp(0, names.len() as isize - 1) as usize,
            None => 0,
        };
        self.0 = names.get(i).map(|n| n.as_ref().to_string());
    }
}

/// The key a panel's table maps `k` to: its entry, if listed.
pub fn find(keys: &[KeyHint], k: KeyId) -> Option<&KeyHint> {
    keys.iter().find(|h| h.keys.contains(&k))
}

/// Draw a panel's frame: a rounded border (the accent when focused, the
/// fault colour when `alarm`), the title and its note. Returns the inside.
pub fn frame(
    buf: &mut Buffer,
    area: Rect,
    th: &Theme,
    title: &str,
    note: Option<&str>,
    focused: bool,
) -> Rect {
    let border = if focused {
        th.fg(theme::ACCENT)
    } else {
        th.fg(theme::BORDER)
    };
    let tstyle = if focused {
        th.bold(th.fg(theme::ACCENT_TEXT))
    } else {
        th.bold(th.fg(theme::TEXT_2))
    };
    let tstyle = if focused && !th.colour {
        tstyle.add_modifier(Modifier::REVERSED)
    } else {
        tstyle
    };
    let mut b = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(format!(" {title} "), tstyle));
    if let Some(n) = fit_note(area.width, title, note) {
        b = b.title_top(Line::from(Span::styled(format!(" {n} "), th.dim())).right_aligned());
    }
    let inner = b.inner(area);
    buf.set_style(area, th.on(theme::TEXT, theme::SURFACE));
    b.render(area, buf);
    inner
}

/// The title's right-hand note cut to the width the title leaves (with
/// "…" at its end), never over the title (`None`: no room).
pub fn fit_note(width: u16, title: &str, note: Option<&str>) -> Option<String> {
    let n = note?;
    // Two corners, the title with its two spaces, one rule cell between,
    // the note's two spaces.
    let room = (width as usize).saturating_sub(2 + title.chars().count() + 2 + 1 + 2);
    if room < 2 {
        return None;
    }
    Some(if n.chars().count() <= room {
        n.to_string()
    } else {
        n.chars().take(room - 1).collect::<String>() + "…"
    })
}

/// A key chip and its label, as the panels draw them.
pub fn hint_spans(h: &KeyHint, th: &Theme, focused: bool) -> Vec<Span<'static>> {
    let on = h.enabled.is_ok();
    let kst = if on && focused {
        th.bold(th.on(theme::TEXT, theme::SURFACE_2))
    } else if on {
        th.on(theme::TEXT_2, theme::SURFACE_2)
    } else {
        th.dim().add_modifier(Modifier::CROSSED_OUT)
    };
    let lst = if on { th.fg(theme::TEXT_3) } else { th.dim() };
    vec![
        Span::styled(format!(" {} ", h.shown), kst),
        Span::styled(format!(" {}  ", h.label), lst),
    ]
}

/// Word-wrap `s` to `w` columns (a word longer than a row is cut).
pub fn wrap_words(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split(' ') {
        let n = cur.chars().count();
        let wl = word.chars().count();
        if n > 0 && n + 1 + wl > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
        while cur.chars().count() > w {
            let head: String = cur.chars().take(w).collect();
            cur = cur.chars().skip(w).collect();
            out.push(head);
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

/// Groups of spans packed into rows of `w` columns, a group never split.
pub fn pack(groups: Vec<Vec<Span<'static>>>, w: usize) -> Vec<Line<'static>> {
    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for g in groups {
        let gw: usize = g.iter().map(Span::width).sum();
        if used > 0 && used + gw > w {
            rows.push(Vec::new());
            used = 0;
        }
        used += gw;
        if let Some(r) = rows.last_mut() {
            r.extend(g);
        }
    }
    rows.into_iter().map(Line::from).collect()
}

/// The rows of a panel's keys at `w` columns: the reasons of its disabled
/// keys (word-wrapped, at most three rows), then its keys (at most two).
pub fn key_lines(keys: &[KeyHint], th: &Theme, focused: bool, w: usize) -> Vec<Line<'static>> {
    key_lines_max(keys, th, focused, w, 3)
}

/// [`key_lines`] with at most `max_why` rows of reasons (the full reason
/// is in the key reference and flashed when the key is pressed).
pub fn key_lines_max(
    keys: &[KeyHint],
    th: &Theme,
    focused: bool,
    w: usize,
    max_why: usize,
) -> Vec<Line<'static>> {
    let rs = reasons(keys);
    let one = rs.len() == 1;
    let mut why: Vec<Line<'static>> = Vec::new();
    for (r, labels) in &rs {
        let text = if one {
            format!("off: {r}")
        } else {
            format!("{}: {r}", labels.join(", "))
        };
        for l in wrap_words(&text, w) {
            why.push(Line::styled(l, th.fg(theme::WARN)));
        }
    }
    if why.len() > max_why {
        why.truncate(max_why.max(1));
        if let Some(l) = why.last_mut() {
            let t: String = l.to_string().chars().take(w.saturating_sub(1)).collect();
            *l = Line::styled(t + "…", th.fg(theme::WARN));
        }
    }
    let mut k = pack(keys.iter().map(|h| hint_spans(h, th, focused)).collect(), w);
    k.truncate(2);
    why.extend(k);
    why
}

/// The rows [`key_lines`] takes.
pub fn key_rows(keys: &[KeyHint], th: &Theme, w: usize) -> u16 {
    key_lines(keys, th, false, w).len() as u16
}

/// The distinct reasons of the disabled keys, each with the labels it
/// disables.
pub fn reasons(keys: &[KeyHint]) -> Vec<(String, Vec<String>)> {
    let mut v: Vec<(String, Vec<String>)> = Vec::new();
    for h in keys {
        if let Err(r) = &h.enabled {
            let label = h.label.trim_end_matches('…').to_string();
            match v.iter_mut().find(|(x, _)| x == r) {
                Some((_, ls)) => ls.push(label),
                None => v.push((r.clone(), vec![label])),
            }
        }
    }
    v
}

/// Draw the key rows at the bottom of `area`: a disabled action is shown
/// with its reason, never hidden.
pub fn draw_keys(buf: &mut Buffer, area: Rect, keys: &[KeyHint], th: &Theme, focused: bool) {
    let lines = key_lines(keys, th, focused, area.width as usize);
    let n = (lines.len() as u16).min(area.height);
    let skip = lines.len() - n as usize;
    let r = Rect::new(area.x, area.bottom() - n, area.width, n);
    Paragraph::new(lines[skip..].to_vec()).render(r, buf);
}

/// `label` in the dim colour, then `value`: one row of a panel.
pub fn kv(th: &Theme, label: &str, w: usize, value: Vec<Span<'static>>) -> Line<'static> {
    let mut s = vec![Span::styled(format!("{label:<w$}"), th.fg(theme::TEXT_3))];
    s.extend(value);
    Line::from(s)
}

/// A value's style: bold text.
pub fn strong(th: &Theme) -> Style {
    th.bold(th.fg(theme::TEXT))
}

/// A number or a dash; an absurd one (a million or more either way) in
/// short scientific form, so that it never fills a row.
pub fn num(v: Option<f64>, decimals: usize) -> String {
    v.filter(|x| x.is_finite()).map_or_else(
        || "—".to_string(),
        |x| {
            if x.abs() >= 1e6 {
                format!("{x:.1e}")
            } else {
                format!("{x:.decimals$}")
            }
        },
    )
}

/// A duration as `1h 03m`, `12m 05s`, `40s`.
pub fn dur(secs: Option<f64>) -> String {
    let Some(s) = secs.filter(|s| s.is_finite() && *s >= 0.0) else {
        return "—".into();
    };
    let s = s.round() as u64;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, s / 60 % 60),
    }
}

/// The columns `s` takes on a terminal (wide characters two).
pub fn width(s: &str) -> usize {
    Span::raw(s).width()
}

/// `s` cut to at most `w` columns, with "…" at its end when cut (wide
/// characters counted as two; never split).
pub fn fit(s: &str, w: usize) -> String {
    if width(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = width(c.encode_utf8(&mut [0; 4]));
        if used + cw > w - 1 {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}

/// `s` padded with spaces (or cut) to exactly `w` columns.
pub fn pad(s: &str, w: usize) -> String {
    let t = fit(s, w);
    let n = width(&t);
    t + &" ".repeat(w.saturating_sub(n))
}

/// Daemon text for a cell: every control or reordering character (as
/// [`crate::shell::unsafe_char`]) shown as U+FFFD, so it can neither
/// break a row nor reorder it. For drawing only: what is sent is the
/// daemon's text as it came.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if crate::shell::unsafe_char(c) {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

/// [`clean`], then [`fit`].
pub fn show(s: &str, w: usize) -> String {
    fit(&clean(s), w)
}
