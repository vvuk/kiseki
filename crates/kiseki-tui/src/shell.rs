// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shell on every screen (docs/proposals/tui-proposal.md section 5):
//! the top bar (the printer, the state pill, a chip per heater, the
//! devices, the stop's hint or note, the STOP chip), the tab strip, the
//! banner (halted, session down, a stop not sent), the tab's content and
//! the footer of the keys valid now. Drawing is a pure function of a
//! [`Screen`] and the time, so the tests and the screens example draw
//! exactly what the program draws.

use crate::console_tab::{self, Model};
use crate::theme::{self, Theme, Token};
use kiseki_api::{StateDoc, Summary, text};
use kiseki_cli::editor::Editor;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget, Wrap};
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
            Tab::Dashboard => Some((1, "K-910")),
            Tab::Tune | Tab::Files | Tab::Machine => Some((2, "K-911")),
            Tab::Calibrate => Some((3, "K-912")),
            Tab::Monitor => Some((4, "K-913")),
            Tab::Console => None,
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
        }
    }

    /// The daemon's clock (s) at the client instant `at`, as well as it is
    /// known.
    pub fn daemon_time(&self, at: Instant) -> Option<f64> {
        self.daemon_at
            .map(|(t, then)| t + at.saturating_duration_since(then).as_secs_f64())
    }

    /// The state shown is not live: the session is not up, or it has
    /// not sent its first state yet. It is drawn dimmed and marked
    /// (section 10), and not trusted for the pill and the banner.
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
    fn live_doc(&self) -> Option<&StateDoc> {
        if self.stale() {
            None
        } else {
            self.model.doc.as_ref()
        }
    }
}

/// Why the state is stale when the daemon's objects do not parse.
pub const STATE_BAD: &str = "the state does not parse (see the log)";

/// What the layout came out as (for the caller: paging, the cursor).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drawn {
    /// The log view's height (Console tab).
    pub log_rows: usize,
    /// Where the terminal cursor goes.
    pub cursor: Option<Position>,
}

/// The shell (full) from this size; smaller terminals get the compact
/// view (section 5.2: below 80x24).
pub const FULL: (u16, u16) = (80, 24);

/// The STOP chip's text.
pub fn stop_chip_text(s: &StopView) -> &'static str {
    if s.link {
        " STOP ^\\^\\ "
    } else {
        " STOP (no link) "
    }
}

/// The hint while armed.
pub const ARMED_HINT: &str = "press Ctrl-\\ again to stop";

/// Draw the whole screen into `buf`.
pub fn draw(buf: &mut Buffer, s: &Screen, now: Instant) -> Drawn {
    let area = buf.area;
    if area.width == 0 || area.height == 0 {
        return Drawn::default();
    }
    let th = &s.theme;
    buf.set_style(area, th.base());
    let d = if area.width >= FULL.0 && area.height >= FULL.1 {
        draw_full(buf, s, now, area)
    } else {
        draw_compact(buf, s, now, area)
    };
    scrub_controls(buf);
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
    top_bar(buf, s, now, row(area, 0));
    tab_strip(buf, s, row(area, 1));
    let banners = banners(s, now);
    let nb = banners.len().min(2) as u16;
    for (i, (line, st)) in banners.into_iter().take(2).enumerate() {
        let r = row(area, 2 + i as u16);
        buf.set_style(r, st);
        Paragraph::new(line).render(r, buf);
    }
    let content = Rect::new(
        area.x,
        area.y + 2 + nb,
        area.width,
        area.height.saturating_sub(3 + nb),
    );
    let mut drawn = Drawn::default();
    match s.tab.not_built() {
        None => {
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
        Some((stage, issue)) => not_built(buf, s, content, stage, issue),
    }
    footer(buf, s, row(area, area.height - 1));
    drawn
}

/// The compact view: one status line with the STOP chip at its right, the
/// log, the input line, the footer (what fits).
fn draw_compact(buf: &mut Buffer, s: &Screen, now: Instant, area: Rect) -> Drawn {
    let th = &s.theme;
    let h = area.height;
    status_line(buf, s, now, row(area, 0));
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
    let mut drawn = Drawn::default();
    if h >= 2 {
        let content = Rect::new(area.x, area.y + top, area.width, h - top - footer_rows);
        match s.tab.not_built() {
            None => {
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
        footer(buf, s, row(area, h - 1));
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

fn chips(d: Option<&StateDoc>) -> Vec<Chip> {
    let Some(d) = d else { return Vec::new() };
    d.heaters
        .iter()
        .enumerate()
        .map(|(i, h)| Chip {
            name: h.name.clone(),
            now: h.temp.map_or("—".into(), |t| format!("{t:.0}")),
            target: format!("/{:.0}", h.target),
            tok: theme::heater_token(&h.name, i),
        })
        .collect()
}

/// The stop's text left of the chip: the hint while armed, else the
/// note.
fn stop_text(s: &Screen, now: Instant) -> Option<(String, Style)> {
    let th = &s.theme;
    if let Some(n) = s.stop.note.as_ref().filter(|n| n.live(now)) {
        let st = if n.alarm {
            th.alarm()
        } else {
            th.bold(th.fg(theme::ESTOP))
        };
        return Some((n.text.clone(), st));
    }
    if s.stop.armed_until.is_some_and(|u| now <= u) {
        return Some((ARMED_HINT.into(), th.bold(th.fg(theme::FAULT))));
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

fn top_bar(buf: &mut Buffer, s: &Screen, now: Instant, r: Rect) {
    let th = &s.theme;
    buf.set_style(r, th.bar());
    let doc = s.live_doc().or(s.model.doc.as_ref());
    let (ptext, pf, pb) = pill(s);
    let chips = chips(doc);
    let devs = doc.and_then(|d| d.machine.as_ref()).map(|m| {
        let up = m.devices.iter().filter(|d| d.link_failed.is_none()).count();
        (up, m.devices.len())
    });
    let chip = stop_chip_text(&s.stop);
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
fn status_line(buf: &mut Buffer, s: &Screen, now: Instant, r: Rect) {
    let th = &s.theme;
    buf.set_style(r, th.bar());
    let (ptext, pf, pb) = pill(s);
    let pill_text = format!(" {ptext} ");
    let pill_w = Line::from(pill_text.as_str()).width() as u16;
    let mut v = vec![Span::styled(pill_text, th.pill(pf, pb))];
    for c in chips(s.model.doc.as_ref()) {
        v.push(Span::styled(format!(" {} ", c.name), th.fg(theme::TEXT_3)));
        // A stale state is drawn dimmed.
        let st = if s.stale() { th.dim() } else { th.fg(c.tok) };
        v.push(Span::styled(format!("{}{}", c.now, c.target), st));
    }
    Paragraph::new(Line::from(v)).render(r, buf);
    let chip = stop_chip_text(&s.stop);
    let chip_w = (chip.chars().count() as u16).min(r.width);
    let chip_r = Rect::new(r.right() - chip_w, r.y, chip_w, 1);
    Paragraph::new(Span::styled(chip, th.stop_chip())).render(chip_r, buf);
    // The stop's text over the heaters, never over the pill.
    if let Some((t, st)) = stop_text(s, now) {
        stop_text_at(buf, s, r, chip_r.x, r.x + pill_w, &t, st);
    }
}

fn tab_strip(buf: &mut Buffer, s: &Screen, r: Rect) {
    let th = &s.theme;
    let short = r.width < 100;
    let mut v = vec![Span::raw(" ")];
    for t in Tab::ALL {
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
    // Right: how the TUI is connected (the mock-ups' place for it).
    let right = match &s.daemon {
        Some(d) => format!("unix socket · daemon {d} "),
        None => "unix socket ".to_string(),
    };
    let rw = right.chars().count();
    if lw + rw < r.width as usize {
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
    v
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
    let mut lines = vec![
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
    if s.tab == Tab::Monitor {
        lines.push(Line::styled(
            "`ks monitor` shows the full-screen monitor today.",
            th.fg(theme::TEXT_2),
        ));
    }
    Paragraph::new(lines)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
        .block(block)
        .render(area, buf);
}

/// The keys valid now, as (key, what).
pub fn keys(s: &Screen) -> Vec<(&'static str, &'static str)> {
    let mut v = Vec::new();
    match (s.tab, s.line_focus, s.model.busy.is_some()) {
        (Tab::Console, true, true) => {
            v.push(("Ctrl-C", "abort the line"));
            v.push(("Enter", "queue a line"));
            v.push(("estop pause cancel", "go at once"));
            v.push(("PgUp/PgDn", "scroll"));
        }
        (Tab::Console, true, false) => {
            v.push(("Enter", "run"));
            v.push(("Tab", "complete"));
            v.push(("↑↓", "history"));
            v.push(("Ctrl-R", "search"));
            v.push(("PgUp/PgDn", "scroll"));
            v.push(("Esc", "leave the line"));
            v.push(("Alt-1..7", "tabs"));
        }
        (Tab::Console, false, _) => {
            v.push(("Enter", "console line"));
            v.push(("1-7", "tabs"));
            v.push(("PgUp/PgDn", "scroll"));
            v.push(("q", "quit"));
        }
        _ => {
            v.push(("6", "console"));
            v.push(("1-7", "tabs"));
            v.push(("q", "quit"));
        }
    }
    v.push(("^\\ ^\\", "stop"));
    v
}

fn footer(buf: &mut Buffer, s: &Screen, r: Rect) {
    let th = &s.theme;
    buf.set_style(r, th.base());
    let span = |k: &str, what: &str| {
        vec![
            Span::styled(format!(" {k} "), th.bold(th.bar())),
            Span::styled(format!(" {what}  "), th.dim()),
        ]
    };
    let width = |v: &[(&str, &str)]| -> usize {
        1 + v
            .iter()
            .map(|(k, w)| k.chars().count() + w.chars().count() + 5)
            .sum::<usize>()
    };
    // The stop's key is last and never dropped; others go from the end
    // until the row fits.
    let mut ks = keys(s);
    let stop = ks.pop();
    while !ks.is_empty() && width(&ks) + stop.map_or(0, |k| width(&[k]) - 1) > r.width as usize {
        ks.pop();
    }
    ks.extend(stop);
    let mut v = vec![Span::raw(" ")];
    for (k, what) in &ks {
        v.extend(span(k, what));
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
