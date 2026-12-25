// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shell on every screen:
//! the top bar (the printer, the state pill, a chip per heater, the
//! devices, the stop's hint or note, the STOP chip), the tab strip, the
//! banner (halted, session down, a stop not sent), the tab's content and
//! the footer of the keys valid now. Drawing is a pure function of a
//! [`Screen`] and the time, so the tests and the screens example draw
//! exactly what the program draws.

use crate::ask::Question;
use crate::console_tab::{self, Model};
use crate::dashboard::{self, Dash, Over};
use crate::field::Field;
use crate::history::History;
use crate::mouse::{Hit, Hits};
use crate::panel::{Cx, Extra, PanelId};
use crate::rules;
use crate::theme::{self, Theme, Token};
use kiseki_api::objects::Model as Objects;
use kiseki_api::{StateDoc, Summary, text};
use kiseki_cli::editor::{Editor, Key};
use kiseki_cli::term::TermEvent;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The seven tabs, on keys 1 to 7 (numbers never change).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// 1.
    Dashboard,
    /// 2.
    Tune,
    /// 3.
    Files,
    /// 4.
    Calibrate,
    /// 5.
    Monitor,
    /// 6.
    Console,
    /// 7.
    Machine,
}

impl Tab {
    /// Every tab in key order.
    pub const ALL: [Tab; 7] = [
        Tab::Dashboard,
        Tab::Tune,
        Tab::Files,
        Tab::Calibrate,
        Tab::Monitor,
        Tab::Console,
        Tab::Machine,
    ];

    /// The tab of key `1`..`7`.
    pub fn of_key(c: char) -> Option<Tab> {
        let i = c.to_digit(10)? as usize;
        Tab::ALL.get(i.checked_sub(1)?).copied()
    }

    /// Its key, 1 to 7.
    pub fn key(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0) + 1
    }

    /// Its name, and the short one below 100 columns.
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Tab::Dashboard => ("Dashboard", "Dash"),
            Tab::Tune => ("Tune", "Tune"),
            Tab::Files => ("Files", "Files"),
            Tab::Calibrate => ("Calibrate", "Calib"),
            Tab::Monitor => ("Monitor", "Mon"),
            Tab::Console => ("Console", "Cons"),
            Tab::Machine => ("Machine", "Mach"),
        }
    }

    /// The `--tab` word.
    pub fn word(self) -> &'static str {
        match self {
            Tab::Dashboard => "dashboard",
            Tab::Tune => "tune",
            Tab::Files => "files",
            Tab::Calibrate => "calibrate",
            Tab::Monitor => "monitor",
            Tab::Console => "console",
            Tab::Machine => "machine",
        }
    }

    /// Not built yet: the stage and issue that build it.
    pub fn not_built(self) -> Option<(u8, &'static str)> {
        match self {
            Tab::Dashboard
            | Tab::Console
            | Tab::Tune
            | Tab::Files
            | Tab::Calibrate
            | Tab::Monitor
            | Tab::Machine => None,
        }
    }
}

/// The session connection (the console runner's).
#[derive(Debug, Clone, PartialEq)]
pub enum Session {
    /// Not connected yet (or connecting again after a loss).
    Connecting,
    /// Connected.
    Up,
    /// Lost or refused; why. Reconnected every second.
    Down(String),
}

/// A note of the stop for the top bar or the banner.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    /// The text.
    pub text: String,
    /// Red (an alarm) or the stop's colour.
    pub alarm: bool,
    /// Shown until then (`None`: until replaced).
    pub until: Option<Instant>,
}

impl Note {
    fn live(&self, now: Instant) -> bool {
        self.until.is_none_or(|u| now < u)
    }
}

/// What the stop shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StopView {
    /// The stop line is up.
    pub link: bool,
    /// Armed by a first press until then.
    pub armed_until: Option<Instant>,
    /// Armed by a first click on the STOP chip until then.
    pub chip_armed_until: Option<Instant>,
    /// The top bar's note (sent, answered, no answer).
    pub note: Option<Note>,
    /// The banner's alarm (NOT sent, refused).
    pub alarm: Option<Note>,
}

/// Everything the screen shows; drawn by [`draw`].
pub struct Screen {
    /// The Console tab's model (status, log, running line).
    pub model: Model,
    /// The console line's editor.
    pub ed: Editor,
    /// The tab shown.
    pub tab: Tab,
    /// The console line has the keyboard (Console tab).
    pub line_focus: bool,
    /// The session connection.
    pub session: Session,
    /// The daemon's version (from its hello).
    pub daemon: Option<String>,
    /// The stop's state.
    pub stop: StopView,
    /// The look.
    pub theme: Theme,
    /// The daemon's clock (s) at a client instant: for stamps of notes.
    pub daemon_at: Option<(f64, Instant)>,
    /// The state document came in this session (after a reconnect, the
    /// old one stays drawn, marked stale, until the new session's first).
    pub state_fresh: bool,
    /// The daemon's objects stopped parsing in this session: the state
    /// shown is the last that did (stale) until one parses again.
    pub state_bad: bool,
    /// The typed objects of the last state (the panels read them).
    pub objs: Option<Objects>,
    /// The temperatures seen since the TUI started.
    pub hist: History,
    /// The Dashboard's panels, focus and zoom.
    pub dash: Dash,
    /// The other tabs of panels (Tune, Files, Machine).
    pub others: Vec<Dash>,
    /// Calls read beside the objects, the upload under way.
    pub extra: Extra,
    /// The open question (one at a time).
    pub question: Option<Question>,
    /// The open number field.
    pub field: Option<Field>,
    /// The `/` console line is open over a tab other than the Console.
    pub line_open: bool,
    /// The completion popup over the console line.
    pub popup: Option<Popup>,
    /// The key reference (`?`) is shown.
    pub help: bool,
    /// A panel's last refusal, shown in its title until then.
    pub notes: BTreeMap<PanelId, (String, Instant)>,
    /// A note in the footer until the next key (a disabled key's reason,
    /// a withdrawn question).
    pub flash: Option<String>,
    /// The footer shows the newest log line until the next key (after a
    /// line run from the `/` line).
    pub flash_log: bool,
    /// The mouse is on (the key reference says what it does).
    pub mouse: bool,
    /// The settings file's problems, one line (the banner shows it until
    /// the next key).
    pub settings_note: Option<String>,
    /// Graphics are on: panels ask for images ([`crate::gfx`]).
    pub gfx_on: bool,
    /// The images asked for while drawing.
    pub pics: std::cell::RefCell<Vec<crate::gfx::Want>>,
}

/// The completion popup: the candidates for the word before the cursor,
/// each with its help and, where an enable rule maps to the word, why it
/// would be refused now.
#[derive(Debug, Clone, PartialEq)]
pub struct Popup {
    /// (word, its one-line help, why refused now).
    pub cands: Vec<(String, String, Option<String>)>,
    /// The one picked.
    pub sel: usize,
}

impl Screen {
    /// A fresh screen for `printer` (empty before the first hello).
    pub fn new(printer: &str, theme: Theme, tab: Tab) -> Screen {
        Screen {
            model: Model::new(printer),
            ed: Editor::new(Vec::new()),
            tab,
            line_focus: tab == Tab::Console,
            session: Session::Connecting,
            daemon: None,
            stop: StopView::default(),
            theme,
            daemon_at: None,
            state_fresh: false,
            state_bad: false,
            objs: None,
            hist: History::default(),
            dash: Dash::default(),
            others: vec![
                Dash::of(Tab::Tune),
                Dash::of(Tab::Files),
                Dash::of(Tab::Calibrate),
                Dash::of(Tab::Monitor),
                Dash::of(Tab::Machine),
            ],
            extra: Extra::default(),
            question: None,
            field: None,
            line_open: false,
            popup: None,
            help: false,
            notes: BTreeMap::new(),
            flash: None,
            flash_log: false,
            mouse: false,
            settings_note: None,
            gfx_on: false,
            pics: std::cell::RefCell::new(Vec::new()),
        }
    }

    /// Why the state cannot be acted on now (`rules::state_why`).
    pub fn blocked(&self) -> Option<String> {
        rules::state_why(self.session == Session::Up, self.stale_why())
    }

    /// What the panels read, at `now`.
    pub fn cx(&self, now: Instant) -> Cx<'_> {
        cx_of(self, now)
    }

    /// The panels of the tab shown (`None`: a tab without panels).
    pub fn board(&self) -> Option<&Dash> {
        self.board_of(self.tab)
    }

    /// The panels of tab `t`.
    pub fn board_of(&self, t: Tab) -> Option<&Dash> {
        if t == Tab::Dashboard {
            Some(&self.dash)
        } else {
            self.others.iter().find(|d| d.tab == t)
        }
    }

    /// The panels of the tab shown, to change.
    pub fn board_mut(&mut self) -> Option<&mut Dash> {
        board_in(&mut self.dash, &mut self.others, self.tab)
    }

    /// The daemon's clock (s) at the client instant `at`, as well as it is
    /// known.
    pub fn daemon_time(&self, at: Instant) -> Option<f64> {
        self.daemon_at
            .map(|(t, then)| t + at.saturating_duration_since(then).as_secs_f64())
    }

    /// The state shown is not live: the session is not up, or it has
    /// not sent its first state yet. It is drawn dimmed and marked,
    /// and not trusted for the pill and the banner.
    pub fn stale(&self) -> bool {
        self.session != Session::Up || !self.state_fresh
    }

    /// Why the state shown is stale (`None`: it is live).
    pub fn stale_why(&self) -> Option<&'static str> {
        match self.session {
            _ if !self.stale() => None,
            Session::Down(_) => Some("no connection"),
            Session::Connecting => Some("connecting"),
            Session::Up if self.state_bad => Some(STATE_BAD),
            Session::Up => Some("waiting for the new state"),
        }
    }

    /// The state document shown, when it is live.
    pub fn live_doc(&self) -> Option<&StateDoc> {
        if self.stale() {
            None
        } else {
            self.model.doc.as_ref()
        }
    }
}

/// The panels' view of a screen (the fields it borrows, so that a
/// caller can hold the Dashboard's panels mutably beside it).
pub fn cx_of(s: &Screen, now: Instant) -> Cx<'_> {
    let mut cx = cx_parts(
        s.blocked(),
        s.live_doc().map(|d| d.summary),
        s.stale(),
        s.objs.as_ref(),
        &s.theme,
        now,
        &s.hist,
        &s.model,
        &s.extra,
    );
    cx.pics = s.gfx_on.then_some(&s.pics);
    cx.asking = match (&s.question, &s.field) {
        (Some(q), _) => Some((q.panel, q.key)),
        (None, Some(f)) => match f.origin {
            Some(crate::panel::KeyId::Char(c)) => Some((f.panel, c)),
            _ => None,
        },
        _ => None,
    };
    cx
}

/// The panels of tab `t` among the Dashboard's and the others' (the
/// screen's fields, borrowed apart from the rest).
pub fn board_in<'a>(dash: &'a mut Dash, others: &'a mut [Dash], t: Tab) -> Option<&'a mut Dash> {
    if t == Tab::Dashboard {
        Some(dash)
    } else {
        others.iter_mut().find(|d| d.tab == t)
    }
}

/// A [`Cx`] from its parts.
#[allow(clippy::too_many_arguments)]
pub fn cx_parts<'a>(
    blocked: Option<String>,
    summary: Option<Summary>,
    stale: bool,
    objs: Option<&'a Objects>,
    th: &'a Theme,
    now: Instant,
    hist: &'a History,
    log: &'a Model,
    extra: &'a Extra,
) -> Cx<'a> {
    let summary = if blocked.is_some() { None } else { summary };
    Cx {
        m: objs,
        busy: objs
            .and_then(|m| m.daemon())
            .and_then(|d| d.queue_running.as_deref()),
        blocked,
        summary,
        th,
        now,
        hist,
        log,
        stale,
        extra,
        asking: None,
        pics: None,
    }
}

/// Why the state is stale when the daemon's objects do not parse.
pub const STATE_BAD: &str = "the state does not parse (see the log)";

/// What the layout came out as (for the caller: paging, the cursor).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawn {
    /// The log view's height (Console tab).
    pub log_rows: usize,
    /// Where the terminal cursor goes.
    pub cursor: Option<Position>,
    /// What each cell is, for the mouse.
    pub hits: Hits,
    /// Where images may go: the content area of a tab with panels.
    pub room: Rect,
    /// What is drawn over the panels there (overlays): no image under.
    pub covers: Vec<Rect>,
}

/// The shell (full) from this size; smaller terminals get the compact
/// view.
pub const FULL: (u16, u16) = (80, 24);

/// Below this many columns nothing is drawn (the state pill and the STOP
/// chip no longer fit side by side); Ctrl-\ twice stops as ever.
pub const MIN_WIDTH: u16 = 20;

/// Below this many columns the STOP chip is its short form.
pub const NARROW: u16 = 40;

/// What the stop is armed by at `now`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmedBy {
    /// Not armed.
    No,
    /// One Ctrl-\.
    Keys,
    /// One click on the STOP chip.
    Chip,
}

/// What the stop is armed by at `now`.
pub fn armed_by(s: &StopView, now: Instant) -> ArmedBy {
    if s.armed_until.is_some_and(|u| now <= u) {
        ArmedBy::Keys
    } else if s.chip_armed_until.is_some_and(|u| now <= u) {
        ArmedBy::Chip
    } else {
        ArmedBy::No
    }
}

/// The STOP chip's text. While armed it says so in the same cells (the
/// width never changes, so the second click lands where the first did).
pub fn stop_chip_text(s: &StopView, a: ArmedBy) -> &'static str {
    match (s.link, a) {
        (true, ArmedBy::No) => " STOP ^\\^\\ ",
        (true, ArmedBy::Keys) => " ^\\ AGAIN? ",
        (true, ArmedBy::Chip) => "  AGAIN?   ",
        (false, ArmedBy::No) => " STOP (no link) ",
        (false, ArmedBy::Keys) => " ^\\ AGAIN? down ",
        (false, ArmedBy::Chip) => "  AGAIN?   down ",
    }
}

/// The STOP chip's text in a narrow terminal (below [`NARROW`]), armed
/// or not, in the same cells.
pub fn stop_chip_short(s: &StopView, a: ArmedBy) -> &'static str {
    match (s.link, a == ArmedBy::No) {
        (true, true) => " STOP ",
        (true, false) => "AGAIN?",
        (false, true) => " STOP down ",
        (false, false) => "AGAIN? down",
    }
}

/// The hint while armed.
pub const ARMED_HINT: &str = "press Ctrl-\\ again to stop";

/// The hint while the STOP chip is armed by a first click.
pub const CHIP_ARMED_HINT: &str = "click STOP again to stop";

/// Draw the whole screen into `buf`.
pub fn draw(buf: &mut Buffer, s: &Screen, now: Instant) -> Drawn {
    let area = buf.area;
    if area.width == 0 || area.height == 0 {
        return Drawn::default();
    }
    let th = &s.theme;
    buf.set_style(area, th.base());
    if area.width < MIN_WIDTH {
        theme::finish(buf, th);
        return Drawn::default();
    }
    let d = if area.width >= FULL.0 && area.height >= FULL.1 {
        draw_full(buf, s, now, area)
    } else {
        draw_compact(buf, s, now, area)
    };
    scrub_controls(buf);
    theme::finish(buf, th);
    d
}

/// Replace every cell symbol holding a control character (audit finding
/// 18: daemon text is drawn into cells as it is, never raw to the
/// terminal) or a character that reorders or hides text: the bidi
/// embeddings, overrides, isolates and marks, the zero-width ones and
/// the line and paragraph separators (a printer or file name with U+202E
/// would read backwards on a bidi terminal).
pub fn scrub_controls(b: &mut Buffer) {
    let a = b.area;
    for y in a.top()..a.bottom() {
        for x in a.left()..a.right() {
            let c = &mut b[(x, y)];
            if c.symbol().chars().any(unsafe_char) {
                c.set_symbol("\u{fffd}");
            }
        }
    }
}

/// A character never drawn: a control character, or one of the format
/// characters that reorder or hide text.
pub fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

fn row(area: Rect, y: u16) -> Rect {
    Rect::new(area.x, area.y + y, area.width, 1)
}

fn draw_full(buf: &mut Buffer, s: &Screen, now: Instant, area: Rect) -> Drawn {
    let th = &s.theme;
    let mut drawn = Drawn::default();
    let mut in_panel = None;
    let chip = top_bar(buf, s, now, row(area, 0));
    drawn.hits.add(chip, Hit::Stop);
    tab_strip(buf, s, row(area, 1), &mut drawn.hits);
    let banners = banners(s, now);
    let nb = banners.len().min(2) as u16;
    for (i, (line, st)) in banners.into_iter().take(2).enumerate() {
        let r = row(area, 2 + i as u16);
        buf.set_style(r, st);
        // The last column stays free, as in every shell row.
        let r = Rect {
            width: r.width.saturating_sub(1),
            ..r
        };
        Paragraph::new(line).render(r, buf);
    }
    let content = Rect::new(
        area.x,
        area.y + 2 + nb,
        area.width,
        area.height.saturating_sub(3 + nb),
    );
    match s.tab {
        Tab::Console => {
            drawn.hits.add(content, Hit::Log);
            let (h, cur) = console_tab::draw(
                buf,
                content,
                &s.model,
                &s.ed,
                th,
                s.line_focus,
                console_tab::Panel::on(s.stale_why()),
            );
            drawn.log_rows = h;
            drawn.cursor = cur;
        }
        t if s.board_of(t).is_some() => {
            let cx = s.cx(now);
            let over = Over {
                question: s.question.as_ref(),
                field: s.field.as_ref(),
                notes: &s.notes,
                line: s.line_open.then_some(&s.ed),
            };
            if let Some(b) = s.board() {
                let (cur, row) = dashboard::draw(buf, content, b, &cx, &over, &mut drawn.hits);
                drawn.cursor = cur;
                in_panel = row;
                drawn.room = content;
            }
        }
        t => {
            if let Some((stage, issue)) = t.not_built() {
                not_built(buf, s, content, stage, issue);
            }
        }
    }
    if content.height > 0 {
        // The open line is the Console panel's prompt row when the tab
        // shows that panel, else over the content's last row.
        let line_row = in_panel.unwrap_or_else(|| row(content, content.height - 1));
        if s.line_open && s.tab != Tab::Console && in_panel.is_none() {
            drawn.cursor = Some(line_overlay(buf, th, &s.ed, line_row));
            drawn.covers.push(line_row);
        }
        if let Some(p) = &s.popup
            && (s.line_open || (s.tab == Tab::Console && s.line_focus))
        {
            let r = popup(buf, s, p, content, line_row);
            drawn.hits.add(r, Hit::Overlay);
            drawn.covers.push(r);
        }
        if s.help {
            let r = help(buf, s, content, now);
            drawn.hits.add(r, Hit::Overlay);
            drawn.covers.push(r);
        }
    }
    footer(buf, s, now, row(area, area.height - 1), &mut drawn.hits);
    drawn
}

/// The `/` console line in row `r` (the Console panel's prompt row, else
/// the content's last row): where the cursor goes.
pub fn line_overlay(buf: &mut Buffer, th: &Theme, ed: &Editor, r: Rect) -> Position {
    ratatui::widgets::Clear.render(r, buf);
    buf.set_style(r, th.on(theme::TEXT, theme::SURFACE_2));
    let p = ed
        .search_prompt()
        .unwrap_or_else(|| kiseki_cli::term::PROMPT.to_string());
    let pw = Span::raw(p.as_str()).width();
    let (v, col) = ed.view((r.width as usize).saturating_sub(pw + 1));
    Paragraph::new(Line::from(vec![
        Span::styled(p, th.bold(th.fg(theme::ACCENT))),
        Span::styled(v, th.fg(theme::TEXT)),
    ]))
    .render(r, buf);
    let x = (r.x as usize + pw + col).min(r.right().saturating_sub(1) as usize) as u16;
    Position::new(x, r.y)
}

/// The completion popup above the console line.
fn popup(buf: &mut Buffer, s: &Screen, p: &Popup, content: Rect, line: Rect) -> Rect {
    let th = &s.theme;
    let n = p.cands.len().min(10) as u16;
    let h = (n + 2).min(line.y.saturating_sub(content.y));
    if h < 3 {
        return Rect::default();
    }
    // From the line's own column (the Console panel's prompt row on the
    // Dashboard), within the content.
    let x = line.x.max(content.x);
    let w = content.right().saturating_sub(x).min(72);
    let area = Rect::new(x + 1, line.y - h, w.saturating_sub(1), h);
    ratatui::widgets::Clear.render(area, buf);
    let inner = crate::panel::frame(buf, area, th, "completions", Some("↑↓ Tab Esc"), true);
    buf.set_style(inner, th.on(theme::TEXT, theme::SURFACE_2));
    let first = p
        .sel
        .saturating_sub(inner.height.saturating_sub(1) as usize);
    let mut lines = Vec::new();
    for (i, (word, about, why)) in p
        .cands
        .iter()
        .enumerate()
        .skip(first)
        .take(inner.height as usize)
    {
        let on = i == p.sel;
        let st = if on {
            th.bold(th.on(theme::ACCENT_TEXT, theme::ACCENT_SOFT))
        } else {
            th.fg(theme::TEXT)
        };
        let mut v = vec![Span::styled(format!(" {word:<16} "), st)];
        let room = (inner.width as usize).saturating_sub(19);
        let cut = |t: &str| -> String {
            if t.chars().count() > room {
                t.chars().take(room.saturating_sub(1)).collect::<String>() + "…"
            } else {
                t.to_string()
            }
        };
        match why {
            Some(w) => v.push(Span::styled(
                format!(" {}", cut(&format!("off: {w}"))),
                th.fg(theme::WARN),
            )),
            None => v.push(Span::styled(format!(" {}", cut(about)), th.dim())),
        }
        lines.push(Line::from(v));
    }
    Paragraph::new(lines).render(inner, buf);
    area
}

/// The key reference (`?`); its area.
fn help(buf: &mut Buffer, s: &Screen, content: Rect, now: Instant) -> Rect {
    let th = &s.theme;
    let w = content.width.min(80);
    let h = content.height.min(30);
    let area = Rect::new(
        content.x + (content.width - w) / 2,
        content.y + (content.height - h) / 2,
        w,
        h,
    );
    ratatui::widgets::Clear.render(area, buf);
    let inner = crate::panel::frame(buf, area, th, "Keys", Some("any key closes"), true);
    buf.set_style(inner, th.base());
    const KW: usize = 17;
    let tw = (inner.width as usize).saturating_sub(KW + 1);
    let mut v: Vec<Line<'static>> = Vec::new();
    let mut k = |a: &str, b: &str, st: Style| {
        for (i, l) in crate::panel::wrap_words(b, tw).into_iter().enumerate() {
            let key = if i == 0 { a } else { "" };
            v.push(Line::from(vec![
                Span::styled(format!(" {key:<KW$}"), th.bold(th.fg(theme::TEXT))),
                Span::styled(l, st),
            ]));
        }
    };
    let t2 = th.fg(theme::TEXT_2);
    k(
        "Ctrl-\\ Ctrl-\\",
        "emergency stop, from every screen, fields and questions included",
        t2,
    );
    k(
        "1 to 7",
        "tabs (Alt-1 to Alt-7 also from the console line)",
        t2,
    );
    if s.board().is_some_and(|b| b.single) {
        k("Tab, Shift-Tab", "next, previous calibration tool", t2);
    } else {
        k("Tab, Shift-Tab", "next, previous panel", t2);
        k("z, Esc", "zoom the focused panel; back", t2);
    }
    k("/", "the console line (Tab completes; Esc closes it)", t2);
    k("?", "this reference", t2);
    k("q", "leave (changes nothing on the printer)", t2);
    k(
        "",
        "A panel's keys act only in the focused panel and only when the footer shows \
         them; a dimmed key says why it is off. Keys ending in … ask a question: only y \
         acts, after half a second; any other key keeps things as they are; the question \
         goes after 10 s.",
        th.dim(),
    );
    if s.mouse {
        k(
            "mouse",
            "click a tab, a panel (twice: zoom) or a footer key that changes the view; the \
             wheel scrolls the Console's log; the STOP chip clicked twice within 1.5 s \
             stops (the first click only arms it). \
             Shift + drag selects text (the terminal's own selection).",
            t2,
        );
    }
    if let Some(b) = s.board()
        && let Some(p) = b.focused()
    {
        let cx = s.cx(now);
        k("", "", t2);
        k(p.title(), "", th.bold(th.fg(theme::ACCENT_TEXT)));
        for h in p.keys(&cx, b.view()) {
            match &h.enabled {
                Ok(()) => k(&h.shown, &h.label, t2),
                Err(r) => k(
                    &h.shown,
                    &format!("{} (off: {r})", h.label),
                    th.fg(theme::WARN),
                ),
            }
        }
    }
    Paragraph::new(v).render(inner, buf);
    area
}

/// The compact view: one status line with the STOP chip at its right, the
/// log, the input line, the footer (what fits).
fn draw_compact(buf: &mut Buffer, s: &Screen, now: Instant, area: Rect) -> Drawn {
    let th = &s.theme;
    let h = area.height;
    let mut drawn = Drawn::default();
    let chip = status_line(buf, s, now, row(area, 0));
    drawn.hits.add(chip, Hit::Stop);
    let mut top = 1;
    if h >= 8
        && let Some((line, st)) = banners(s, now).into_iter().next()
    {
        let r = row(area, 1);
        buf.set_style(r, st);
        Paragraph::new(line).render(r, buf);
        top = 2;
    }
    let footer_rows = u16::from(h >= 4);
    if h >= 2 {
        let content = Rect::new(area.x, area.y + top, area.width, h - top - footer_rows);
        match s.tab.not_built() {
            None if s.board().is_some() => {
                let name = if s.tab == Tab::Dashboard {
                    "The Dashboard".to_string()
                } else {
                    format!("The {} tab", s.tab.names().0)
                };
                Paragraph::new(vec![
                    Line::styled(
                        format!(
                            "{name} needs at least {} x {} (this terminal: {} x {}).",
                            FULL.0, FULL.1, area.width, area.height
                        ),
                        th.bold(th.fg(theme::TEXT)),
                    ),
                    Line::styled(
                        "6: the Console works at any size; Ctrl-\\ twice stops.",
                        th.fg(theme::TEXT_2),
                    ),
                ])
                .wrap(Wrap { trim: true })
                .render(content, buf);
            }
            None => {
                drawn.hits.add(content, Hit::Log);
                let (rows, cur) = console_tab::draw(
                    buf,
                    content,
                    &s.model,
                    &s.ed,
                    th,
                    s.line_focus,
                    console_tab::Panel::Off,
                );
                drawn.log_rows = rows;
                drawn.cursor = cur;
            }
            Some((stage, issue)) => not_built(buf, s, content, stage, issue),
        }
    }
    if footer_rows == 1 {
        footer(buf, s, now, row(area, h - 1), &mut drawn.hits);
    }
    drawn
}

/// The state pill's text and colours.
pub fn pill(s: &Screen) -> (String, Token, Token) {
    let busy = (theme::ACCENT_FG, theme::BUSY);
    let warn = (theme::ACCENT_FG, theme::WARN);
    let fault = (theme::TEXT, theme::FAULT);
    if let Session::Down(_) = s.session {
        let (f, b) = warn;
        return ("no connection".into(), f, b);
    }
    let Some(d) = s.live_doc() else {
        let (f, b) = warn;
        let t = if s.state_bad {
            "state unreadable"
        } else {
            "connecting"
        };
        return (t.into(), f, b);
    };
    let ((f, b), t) = match d.summary {
        Summary::Faulted => (fault, "HALTED".to_string()),
        Summary::Shutdown => (fault, "shutdown".to_string()),
        Summary::ConfigError => (fault, "config error".to_string()),
        Summary::NoDevice => (warn, "no device".to_string()),
        Summary::Connecting => (warn, "connecting".to_string()),
        Summary::Paused => (warn, "paused".to_string()),
        Summary::Idle if console_tab::halted(d) => (fault, "HALTED".to_string()),
        Summary::Idle => ((theme::ACCENT_FG, theme::OK), "idle".to_string()),
        Summary::Printing => {
            let mut t = "printing".to_string();
            if let Some(j) = &d.job {
                if let Some(p) = j.progress {
                    t += &format!(" {:.0}%", (p * 100.0).clamp(0.0, 100.0).floor());
                }
                if let Some(r) = j.remaining_s {
                    t += &format!(" · {} left", left(r));
                }
            }
            (busy, t)
        }
    };
    (t, f, b)
}

/// A time left: `1h 03m`, `12m`, `40s`.
pub fn left(secs: f64) -> String {
    let s = if secs.is_finite() && secs > 0.0 {
        secs.round() as u64
    } else {
        0
    };
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        _ => format!("{}h {:02}m", s / 3600, s / 60 % 60),
    }
}

/// One heater chip: name, now, target.
struct Chip {
    name: String,
    now: String,
    target: String,
    tok: Token,
}

/// The heater chips; `hot`: the toolheads' heaters
/// ([`crate::panel::tool_heaters`]).
fn chips(d: Option<&StateDoc>, hot: &[String]) -> Vec<Chip> {
    let Some(d) = d else { return Vec::new() };
    d.heaters
        .iter()
        .enumerate()
        .map(|(i, h)| Chip {
            name: h.name.clone(),
            now: h.temp.map_or("—".into(), |t| format!("{t:.0}")),
            target: format!("/{:.0}", h.target),
            tok: theme::heater_token(&h.name, i, hot),
        })
        .collect()
}

/// The stop's text left of the chip: the hint while armed, else the
/// note.
fn stop_text(s: &Screen, now: Instant) -> Option<(String, Style)> {
    let th = &s.theme;
    if let Some(n) = s.stop.note.as_ref().filter(|n| n.live(now)) {
        // The stop's red as text is the lighter `--fault` (the darker
        // `--estop` reads at 3.2:1 on the bar).
        let st = if n.alarm {
            th.alarm()
        } else {
            th.bold(th.fg(theme::FAULT))
        };
        return Some((n.text.clone(), st));
    }
    if s.stop.armed_until.is_some_and(|u| now <= u) {
        return Some((ARMED_HINT.into(), th.bold(th.fg(theme::FAULT))));
    }
    if s.stop.chip_armed_until.is_some_and(|u| now <= u) {
        return Some((CHIP_ARMED_HINT.into(), th.bold(th.fg(theme::FAULT))));
    }
    None
}

#[derive(Clone, Copy)]
struct Fit {
    devices: bool,
    extra_chips: bool,
    name_max: Option<usize>,
    targets: bool,
    chips: bool,
    name: bool,
}

/// The top bar; the STOP chip's cells.
fn top_bar(buf: &mut Buffer, s: &Screen, now: Instant, r: Rect) -> Rect {
    let th = &s.theme;
    buf.set_style(r, th.bar());
    let doc = s.live_doc().or(s.model.doc.as_ref());
    let (ptext, pf, pb) = pill(s);
    let chips = chips(doc, &crate::panel::tool_heaters(s.objs.as_ref()));
    let devs = doc.and_then(|d| d.machine.as_ref()).map(|m| {
        let up = m.devices.iter().filter(|d| d.link_failed.is_none()).count();
        (up, m.devices.len())
    });
    let chip = stop_chip_text(&s.stop, armed_by(&s.stop, now));
    let stop = stop_text(s, now);
    let build = |f: Fit| -> Vec<Span<'static>> {
        let mut v = vec![Span::styled(
            " KISEKI ",
            th.pill(theme::ACCENT_FG, theme::ACCENT),
        )];
        if f.name && !s.model.printer.is_empty() {
            let mut n = s.model.printer.clone();
            if let Some(m) = f.name_max
                && n.chars().count() > m
            {
                n = n.chars().take(m.saturating_sub(1)).collect::<String>() + "…";
            }
            v.push(Span::raw(" "));
            v.push(Span::styled(n, th.bold(th.fg(theme::TEXT))));
        }
        v.push(Span::raw(" "));
        v.push(Span::styled(format!(" ● {ptext} "), th.pill(pf, pb)));
        if f.chips {
            let n = if f.extra_chips { chips.len() } else { 2 };
            for c in chips.iter().take(n) {
                v.push(Span::raw("  "));
                v.push(Span::styled(format!("{} ", c.name), th.fg(theme::TEXT_3)));
                let val = if f.targets {
                    format!("{}{}", c.now, c.target)
                } else {
                    c.now.clone()
                };
                // A stale state (session down, or no state yet from this
                // session) is drawn dimmed.
                let st = if s.stale() {
                    th.dim()
                } else {
                    th.bold(th.fg(c.tok))
                };
                v.push(Span::styled(val, st));
            }
        }
        if f.devices
            && let Some((up, all)) = devs
        {
            let tok = if up == all { theme::OK } else { theme::FAULT };
            let st = if s.stale() {
                th.dim()
            } else {
                th.bold(th.fg(tok))
            };
            v.push(Span::raw("  "));
            v.push(Span::styled("devices ", th.fg(theme::TEXT_3)));
            v.push(Span::styled(format!("{up}/{all}"), st));
        }
        v
    };
    let chip_w = chip.chars().count();
    let stop_w = stop.as_ref().map_or(0, |(t, _)| t.chars().count() + 2);
    let room = (r.width as usize).saturating_sub(chip_w + stop_w + 1);
    let fits = [
        Fit {
            devices: true,
            extra_chips: true,
            name_max: None,
            targets: true,
            chips: true,
            name: true,
        },
        Fit {
            devices: false,
            extra_chips: true,
            name_max: None,
            targets: true,
            chips: true,
            name: true,
        },
        Fit {
            devices: false,
            extra_chips: false,
            name_max: None,
            targets: true,
            chips: true,
            name: true,
        },
        Fit {
            devices: false,
            extra_chips: false,
            name_max: Some(12),
            targets: true,
            chips: true,
            name: true,
        },
        Fit {
            devices: false,
            extra_chips: false,
            name_max: Some(12),
            targets: false,
            chips: true,
            name: true,
        },
        Fit {
            devices: false,
            extra_chips: false,
            name_max: Some(12),
            targets: false,
            chips: false,
            name: true,
        },
        Fit {
            devices: false,
            extra_chips: false,
            name_max: None,
            targets: false,
            chips: false,
            name: false,
        },
    ];
    let mut left = build(fits[fits.len() - 1]);
    for f in fits {
        let v = build(f);
        if Line::from(v.clone()).width() <= room {
            left = v;
            break;
        }
    }
    let left_w = Line::from(left.clone()).width() as u16;
    Paragraph::new(Line::from(left)).render(r, buf);
    // Right: the chip, never dropped; the stop's text left of it, cut to
    // the room the left part leaves (the pill is never written over).
    let chip_x = r.right().saturating_sub(chip_w as u16);
    let chip_r = Rect::new(chip_x.max(r.x), r.y, (chip_w as u16).min(r.width), 1);
    Paragraph::new(Span::styled(chip, th.stop_chip())).render(chip_r, buf);
    if let Some((t, st)) = stop {
        stop_text_at(buf, s, r, chip_r.x, r.x + left_w, &t, st);
    }
    chip_r
}

/// The stop's text `t` right-aligned against the chip at `chip_x`, in the
/// columns from `from` (what is left of it is the pill's): cut with `…`
/// when it does not fit, left out when not even 6 columns are free.
fn stop_text_at(buf: &mut Buffer, s: &Screen, r: Rect, chip_x: u16, from: u16, t: &str, st: Style) {
    let room = chip_x.saturating_sub(from + 1) as usize;
    let n = t.chars().count();
    let text = if n < room {
        format!("{t} ")
    } else if room >= 6 {
        t.chars().take(room - 2).collect::<String>() + "… "
    } else {
        return;
    };
    let w = text.chars().count() as u16;
    let sr = Rect::new(chip_x - w, r.y, w, 1);
    buf.set_style(sr, s.theme.bar());
    Paragraph::new(Span::styled(text, st)).render(sr, buf);
}

/// The compact view's status line: the pill, the job, the heaters, and
/// the STOP chip with the stop's text at the right.
fn status_line(buf: &mut Buffer, s: &Screen, now: Instant, r: Rect) -> Rect {
    let th = &s.theme;
    buf.set_style(r, th.bar());
    let (ptext, pf, pb) = pill(s);
    let chip = if r.width < NARROW {
        stop_chip_short(&s.stop, armed_by(&s.stop, now))
    } else {
        stop_chip_text(&s.stop, armed_by(&s.stop, now))
    };
    let chip_w = (chip.chars().count() as u16).min(r.width);
    // The pill never runs under the chip: cut with "…" to the room left.
    let room = r.width.saturating_sub(chip_w + 1) as usize;
    let pill_text = crate::panel::fit(&format!(" {ptext} "), room);
    let pill_w = Line::from(pill_text.as_str()).width() as u16;
    let mut v = vec![Span::styled(pill_text, th.pill(pf, pb))];
    for c in chips(
        s.model.doc.as_ref(),
        &crate::panel::tool_heaters(s.objs.as_ref()),
    ) {
        v.push(Span::styled(format!(" {} ", c.name), th.fg(theme::TEXT_3)));
        // A stale state is drawn dimmed.
        let st = if s.stale() { th.dim() } else { th.fg(c.tok) };
        v.push(Span::styled(format!("{}{}", c.now, c.target), st));
    }
    Paragraph::new(Line::from(v)).render(r, buf);
    let chip_r = Rect::new(r.right() - chip_w, r.y, chip_w, 1);
    Paragraph::new(Span::styled(chip, th.stop_chip())).render(chip_r, buf);
    // The stop's text over the heaters, never over the pill.
    if let Some((t, st)) = stop_text(s, now) {
        stop_text_at(buf, s, r, chip_r.x, r.x + pill_w, &t, st);
    }
    chip_r
}

fn tab_strip(buf: &mut Buffer, s: &Screen, r: Rect, hits: &mut Hits) {
    let th = &s.theme;
    let short = r.width < 100;
    let mut v = vec![Span::raw(" ")];
    let mut x = r.x + 1;
    for t in Tab::ALL {
        let (long, sh) = t.names();
        let w = (format!(" {} ", t.key()).chars().count()
            + if short { sh } else { long }.chars().count()
            + 1) as u16;
        let cut = w.min(r.right().saturating_sub(x));
        hits.add(Rect::new(x, r.y, cut, 1), Hit::Tab(t));
        x = x.saturating_add(w + u16::from(!short));
        let (long, sh) = t.names();
        let name = if short { sh } else { long };
        let on = t == s.tab;
        let (ks, ns) = if on {
            let st = th.bold(th.on(theme::ACCENT_TEXT, theme::ACCENT_SOFT));
            let st = if th.colour {
                st
            } else {
                st.add_modifier(ratatui::style::Modifier::REVERSED)
            };
            (st, st)
        } else if t.not_built().is_some() {
            (th.dim(), th.dim())
        } else {
            (th.fg(theme::TEXT_3), th.fg(theme::TEXT_2))
        };
        v.push(Span::styled(format!(" {} ", t.key()), ks));
        v.push(Span::styled(format!("{name} "), ns));
        v.push(Span::raw(if short { "" } else { " " }));
    }
    let left = Line::from(v);
    let lw = left.width();
    Paragraph::new(left).render(r, buf);
    // Right: how the TUI is connected (the mock-ups' place for it); on
    // the Monitor tab, the feed's address (a credential sent in clear to
    // another computer is said here).
    let rights = match (s.tab, s.extra.mon.conn_text()) {
        (Tab::Monitor, Some((long, short))) => vec![long, short],
        _ => vec![match &s.daemon {
            Some(d) => format!("unix socket · daemon {d} "),
            None => "unix socket ".to_string(),
        }],
    };
    if let Some(right) = rights
        .into_iter()
        .find(|t| lw + t.chars().count() < r.width as usize)
    {
        let rw = right.chars().count();
        let rr = Rect::new(r.right() - rw as u16, r.y, rw as u16, 1);
        Paragraph::new(Span::styled(right, th.dim())).render(rr, buf);
    }
}

/// The banner's rows, most urgent first: a stop alarm (NOT sent,
/// refused), halted, the session down.
fn banners(s: &Screen, now: Instant) -> Vec<(Line<'static>, Style)> {
    let th = &s.theme;
    let mut v = Vec::new();
    if let Some(a) = s.stop.alarm.as_ref().filter(|a| a.live(now)) {
        let mut l = vec![
            Span::raw(" "),
            Span::styled(format!(" {} ", a.text), th.halted_label()),
        ];
        if s.session == Session::Up {
            l.push(Span::styled(
                "  type `estop` on the console line to try again",
                th.halted_banner(),
            ));
        }
        v.push((Line::from(l), th.halted_banner()));
    }
    if let Some(d) = s.live_doc()
        && console_tab::halted(d)
    {
        v.push((
            Line::from(vec![
                Span::raw(" "),
                Span::styled(" HALTED ", th.halted_label()),
                Span::styled(
                    format!(" {}", console_tab::halted_reason(d)),
                    th.bold(th.halted_banner()),
                ),
                Span::styled(
                    " · type `recover` once the cause is fixed",
                    th.halted_banner(),
                ),
            ]),
            th.halted_banner(),
        ));
    }
    if let Some(l) = op_line(s, now) {
        v.push(l);
    }
    if let Session::Down(why) = &s.session {
        v.push((
            Line::from(vec![
                Span::styled(
                    format!(" no connection to the daemon: {why}"),
                    th.bold(th.warn_banner()),
                ),
                Span::styled(
                    " · reconnecting every second; lines typed now are not sent",
                    th.warn_banner(),
                ),
            ]),
            th.warn_banner(),
        ));
    }
    if let Some(n) = &s.settings_note {
        v.push((
            Line::from(vec![
                Span::styled(" settings: ", th.bold(th.warn_banner())),
                Span::styled(n.clone(), th.warn_banner()),
            ]),
            th.warn_banner(),
        ));
    }
    v
}

/// The long operation as a shell line wherever its own panel is not shown
/// (every tab but Calibrate, and Calibrate with another tool open): what, phase, elapsed, the daemon's last
/// progress line, and the abort key while it runs; once ended, for
/// [`NOTE_FOR`].
fn op_line(s: &Screen, now: Instant) -> Option<(Line<'static>, Style)> {
    let th = &s.theme;
    let shown = |id| {
        s.tab == Tab::Calibrate
            && s.board()
                .and_then(|b| b.focused())
                .is_some_and(|p| p.id() == id)
    };
    let st = th.on(theme::TEXT, theme::ACCENT_SOFT);
    // An open eddy session is no operation: it holds Z until it ends.
    let session = |s: &Screen| {
        let cx = s.cx(now);
        (s.tab == Tab::Calibrate && cx.eddy_open() && !shown(PanelId::Probe)).then(|| {
            let t = " ● An eddy probe calibration is open: Tab to Eddy probe, d ends it";
            (Line::styled(t, th.bold(st)), st)
        })
    };
    let Some(o) = s.extra.op.as_ref() else {
        return session(s);
    };
    if shown(o.panel) || o.end.as_ref().is_some_and(|e| now >= e.0 + NOTE_FOR) {
        return session(s);
    }
    let mut l = vec![Span::styled(
        format!(
            " {} {} · {} · {}",
            if o.running() { "▶" } else { "■" },
            crate::panel::clean(&o.what),
            o.phase(),
            crate::panel::dur(Some(o.elapsed(now)))
        ),
        th.bold(st),
    )];
    let abort = o
        .running()
        .then(|| format!(" · Ctrl-C {}", crate::calib::abort_label(o)));
    let last = o.last().map(|t| format!(" · {}", crate::panel::clean(&t)));
    // On the Calibrate tab the abort comes first: a narrow row cuts the
    // progress, not the way out.
    let parts = if s.tab == Tab::Calibrate {
        [abort, last]
    } else {
        [last, abort.map(|a| a + " · 4 Calibrate")]
    };
    l.extend(parts.into_iter().flatten().map(|t| Span::styled(t, st)));
    Some((Line::from(l), st))
}

fn not_built(buf: &mut Buffer, s: &Screen, area: Rect, stage: u8, issue: &str) {
    let th = &s.theme;
    let name = s.tab.names().0;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(th.fg(theme::BORDER))
        .title(Span::styled(
            format!(" {name} "),
            th.bold(th.fg(theme::TEXT_2)),
        ));
    let lines = vec![
        Line::raw(""),
        Line::styled(
            format!("{name} is not built yet."),
            th.bold(th.fg(theme::TEXT)),
        ),
        Line::styled(
            format!("It comes with TUI stage {stage} ({issue})."),
            th.fg(theme::TEXT_2),
        ),
        Line::raw(""),
        Line::styled(
            "The Console (6) works now: every ks command, G-code, and the stop.",
            th.fg(theme::TEXT_2),
        ),
    ];
    Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block)
        .render(area, buf);
}

/// One entry of the footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FKey {
    /// The key as shown.
    pub key: String,
    /// What it does.
    pub what: String,
    /// Enabled (a disabled key is dimmed; pressed or clicked, it says why).
    pub on: bool,
    /// The key a click on it presses (`None`: a click does nothing): only
    /// keys that change the view, never a machine key or an answer.
    pub press: Option<TermEvent>,
}

fn fk(k: &str, w: &str) -> FKey {
    FKey {
        key: k.into(),
        what: w.into(),
        on: true,
        press: None,
    }
}

/// A footer key a click presses (`press`).
fn fkp(k: &str, w: &str, press: TermEvent) -> FKey {
    FKey {
        press: Some(press),
        ..fk(k, w)
    }
}

/// The tab's panels are drawn and take keys (a tab of panels, the
/// terminal large enough).
pub fn dash_live(s: &Screen, term: (u16, u16)) -> bool {
    s.board().is_some()
        && term.0 >= dashboard::ONE.0
        && term.1 >= dashboard::ONE.1
        && !s.line_open
        && !s.help
}

/// The keys valid now, in a terminal of `term` columns and rows; the
/// stop's key last. On the Dashboard the focused panel's table comes
/// first: it is the only dispatch of a panel's keys.
pub fn keys(s: &Screen, now: Instant, term: (u16, u16)) -> Vec<FKey> {
    let mut v = Vec::new();
    let esc = TermEvent::Key(Key::Esc);
    let busy = s.model.busy.is_some();
    if let Some(q) = &s.question {
        v.push(fk("y", &q.yes));
        v.push(fk("any other key", &q.no));
    } else if let Some(f) = &s.field {
        use crate::field::{FieldKind, FieldUse};
        match (&f.kind, &f.what) {
            (FieldKind::Form { .. }, _) => {
                v.push(fk("Enter", "run"));
                v.push(fk("↑↓", "parameter"));
                v.push(fkp("Esc", "leave it", esc));
            }
            (_, FieldUse::Search) => {
                v.push(fk("Enter", "keep"));
                v.push(fkp("Esc", "clear", esc));
            }
            (_, FieldUse::Upload) => {
                v.push(fk("Enter", "upload"));
                v.push(fkp("Esc", "leave it", esc));
            }
            _ => {
                v.push(fk("Enter", "set"));
                v.push(fkp("Esc", "leave it", esc));
            }
        }
    } else if s.help {
        v.push(fkp("any key", "close", esc));
    } else if s.popup.is_some() {
        v.push(fk("↑↓", "choose"));
        v.push(fk("Tab/Enter", "insert"));
        v.push(fkp("Esc", "close", esc));
    } else if s.line_open && s.tab != Tab::Console {
        if busy {
            v.push(fk("Ctrl-C", "abort the line"));
            v.push(fk("Enter", "queue a line"));
        } else {
            v.push(fk("Enter", "run"));
        }
        v.push(fk("Tab", "complete"));
        v.push(fk("↑↓", "history"));
        v.push(fkp("Esc", "close the line", esc));
        v.push(fk("Alt-1..7", "tabs"));
    } else {
        match (s.tab, s.line_focus, busy) {
            (Tab::Console, true, true) => {
                v.push(fk("Ctrl-C", "abort the line"));
                v.push(fk("Enter", "queue a line"));
                v.push(fk("estop pause cancel", "go at once"));
                v.push(fk("PgUp/PgDn", "scroll"));
            }
            (Tab::Console, true, false) => {
                v.push(fk("Enter", "run"));
                v.push(fk("Tab", "complete"));
                v.push(fk("↑↓", "history"));
                v.push(fk("Ctrl-R", "search"));
                v.push(fk("PgUp/PgDn", "scroll"));
                v.push(fkp("Esc", "leave the line", esc));
                v.push(fk("Alt-1..7", "tabs"));
            }
            (Tab::Console, false, _) => {
                v.push(fkp("Enter", "console line", TermEvent::Key(Key::Enter)));
                v.push(fk("1-7", "tabs"));
                v.push(fk("PgUp/PgDn", "scroll"));
                v.push(fk("q", "quit"));
            }
            (_, _, _) if dash_live(s, term) => {
                let cx = s.cx(now);
                let b = s.board();
                if let Some(b) = b
                    && let Some(p) = b.focused().filter(|p| p.shown(&cx))
                {
                    for h in p.keys(&cx, b.view()) {
                        v.push(FKey {
                            key: h.shown.clone(),
                            what: h.label.clone(),
                            on: h.enabled.is_ok(),
                            press: None,
                        });
                    }
                }
                if busy {
                    v.push(fk("Ctrl-C", "abort the line"));
                }
                if b.is_some_and(|b| b.single) {
                    v.push(fkp("Tab", "next tool", TermEvent::Key(Key::Tab)));
                } else if b.is_some_and(|b| b.zoom) {
                    v.push(fkp("Esc", "back", esc));
                } else {
                    v.push(fkp("Tab", "next panel", TermEvent::Key(Key::Tab)));
                    v.push(fkp("z", "zoom", TermEvent::Key(Key::Char('z'))));
                }
                v.push(fkp("/", "command", TermEvent::Key(Key::Char('/'))));
                v.push(fk("1-7", "tabs"));
                v.push(fkp("?", "keys", TermEvent::Key(Key::Char('?'))));
                v.push(fk("q", "quit"));
            }
            _ => {
                v.push(fkp("/", "command", TermEvent::Key(Key::Char('/'))));
                v.push(fkp("6", "console", TermEvent::Key(Key::Char('6'))));
                v.push(fk("1-7", "tabs"));
                v.push(fk("q", "quit"));
            }
        }
    }
    // A long operation runs: Ctrl-C aborts it from every tab and mode (a
    // console line running takes Ctrl-C first, and aborts that line);
    // another client's asks first. First, so a narrow footer keeps it;
    // not beside the question Ctrl-C opened.
    let asked = s.question.as_ref().is_some_and(|q| q.key == 'x');
    if !busy
        && !asked
        && let Some(o) = s.extra.op.as_ref().filter(|o| o.running())
    {
        let cx = s.cx(now);
        let mut k = fk("Ctrl-C", &crate::calib::abort_label(o));
        k.on = crate::calib::abort_why(&cx, o).is_none();
        v.insert(0, k);
    }
    v.push(fk("^\\ ^\\", "stop"));
    v
}

fn footer(buf: &mut Buffer, s: &Screen, now: Instant, r: Rect, hits: &mut Hits) {
    let th = &s.theme;
    buf.set_style(r, th.base());
    let span = |k: &FKey| {
        if k.on {
            vec![
                Span::styled(format!(" {} ", k.key), th.bold(th.bar())),
                Span::styled(format!(" {}  ", k.what), th.dim()),
            ]
        } else {
            vec![
                Span::styled(
                    format!(" {} ", k.key),
                    th.dim().add_modifier(ratatui::style::Modifier::CROSSED_OUT),
                ),
                Span::styled(format!(" {}  ", k.what), th.dim()),
            ]
        }
    };
    let width = |v: &[FKey]| -> usize {
        1 + v
            .iter()
            .map(|k| k.key.chars().count() + k.what.chars().count() + 5)
            .sum::<usize>()
    };
    // The stop's key is last and never dropped; others go from the end
    // until the row fits.
    let mut ks = keys(s, now, (buf.area.width, buf.area.height));
    let stop = ks.pop();
    // A note until the next key takes the keys' place (not the stop's).
    let note = s.flash.clone().or_else(|| {
        s.flash_log
            .then(|| s.model.log.back().map(|e| e.text.replace('\n', " ")))
            .flatten()
    });
    if note.is_some() {
        ks.clear();
    }
    let sw = stop
        .as_ref()
        .map_or(0, |k| width(std::slice::from_ref(k)) - 1);
    while !ks.is_empty() && width(&ks) + sw > r.width as usize {
        ks.pop();
    }
    let mut v = vec![Span::raw(" ")];
    if let Some(n) = note {
        let room = (r.width as usize).saturating_sub(sw + 3);
        let n: String = n.chars().take(room).collect();
        let pad = room.saturating_sub(n.chars().count());
        v.push(Span::styled(n, th.fg(theme::WARN)));
        v.push(Span::raw(" ".repeat(pad + 1)));
    }
    let mut x = r.x + Line::from(v.clone()).width() as u16;
    for k in ks.iter().chain(stop.as_ref()) {
        let sp = span(k);
        let w = Line::from(sp.clone()).width() as u16;
        // The key and its label, without the two spaces after it.
        let cells = Rect::new(x, r.y, w.saturating_sub(2), 1).intersection(r);
        match (&k.press, k.on) {
            (Some(e), true) => hits.add(cells, Hit::Key(k.key.clone(), *e)),
            (_, false) => hits.add(cells, Hit::Off(k.key.clone())),
            (None, true) => {}
        }
        x = x.saturating_add(w);
        v.extend(sp);
    }
    Paragraph::new(Line::from(v)).render(r, buf);
}

/// How long a stop note or alarm stays (answered, refused, no answer, NOT
/// sent).
pub const NOTE_FOR: Duration = Duration::from_secs(10);

/// The stamp of a note: the daemon's clock, as the log shows it.
pub fn stamp(s: &Screen, at: Instant) -> String {
    s.daemon_time(at).map_or_else(String::new, text::hms)
}
