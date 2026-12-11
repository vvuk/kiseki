// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-cli tui`: the console as a full-screen terminal interface. A
//! status panel fed by `objects.subscribe`, a scrollback log of typed
//! lines, answers and events, the console's input line (the same editor,
//! history and completion) and a footer. It is a [`Front`] of the
//! console's runner: the same line semantics, immediate words and Ctrl-C
//! as `kiseki-cli console`. Leaving it changes nothing on the printer.

use crate::client::{Fail, Res};
use crate::console::{Front, Input, Kind};
use crate::editor::{self, Action, ConsoleCompleter, Editor, Key};
use crate::term::{self, PROMPT, TermEvent, TermEvents};
use kiseki_api::{Event, Level, StateDoc, Summary, text};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Log entries kept (oldest dropped first).
pub const LOG_MAX: usize = 5000;

/// One log entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// What it is.
    pub kind: Kind,
    /// Daemon time, s (events: their own; other lines: the latest known).
    pub t_s: Option<f64>,
    /// The text (may hold several lines).
    pub text: String,
}

/// What the TUI shows.
#[derive(Debug, Default)]
pub struct Model {
    /// The printer's name (hello).
    pub printer: String,
    /// The last state document.
    pub doc: Option<StateDoc>,
    /// The log, oldest first.
    pub log: VecDeque<Entry>,
    /// Rows scrolled back from the bottom (0: following).
    pub scroll: usize,
    /// The running line.
    pub busy: Option<String>,
    /// Colours on.
    pub colour: bool,
}

impl Model {
    /// A model for `printer`.
    pub fn new(printer: &str, colour: bool) -> Model {
        Model {
            printer: printer.into(),
            colour,
            ..Model::default()
        }
    }

    /// Add a log entry; a scrolled-back view stays where it is.
    pub fn push(&mut self, kind: Kind, t_s: Option<f64>, text: &str, width: usize) {
        let t_s = t_s.or(self.doc.as_ref().map(|d| d.t_s));
        // Daemon text may carry control characters (a G-code line, a
        // job's output): kept readable, escaped, never raw (`\n` stays and
        // wraps; see `draw` for the rest of the screen).
        let e = Entry {
            kind,
            t_s,
            text: text::escape_controls(text),
        };
        if self.scroll > 0 {
            self.scroll += entry_rows(&e, width).len();
        }
        self.log.push_back(e);
        while self.log.len() > LOG_MAX {
            self.log.pop_front();
        }
    }

    fn st(&self, s: Style) -> Style {
        if self.colour { s } else { Style::default() }
    }

    fn halted(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| {
            matches!(d.summary, Summary::Faulted | Summary::Shutdown)
                || d.machine
                    .as_ref()
                    .is_some_and(|m| m.state == "faulted" || m.state == "shutdown")
        })
    }
}

impl Model {
    /// The footer's word and colour, from the state document the panel
    /// shows: green `ready` only when the session is up, the machine
    /// ready and nothing halted.
    fn footer_status(&self) -> (String, Style) {
        let red = Style::new().fg(Color::Red).add_modifier(Modifier::BOLD);
        let yellow = Style::new().fg(Color::Yellow);
        let Some(d) = &self.doc else {
            return ("no state".into(), DIM);
        };
        if self.halted() {
            return ("HALTED".into(), red);
        }
        match (d.summary, d.machine.as_ref()) {
            (Summary::ConfigError, _) => ("config error".into(), red),
            (Summary::Idle | Summary::Printing | Summary::Paused, Some(x))
                if x.state == "ready" =>
            {
                ("ready".into(), Style::new().fg(Color::Green))
            }
            (_, Some(x)) => (format!("not ready ({})", x.state), yellow),
            (sum, None) => (format!("not ready ({sum})"), yellow),
        }
    }
}

const DIM: Style = Style::new().fg(Color::DarkGray);
const LABEL: Style = Style::new().fg(Color::Gray);
const STAMP: usize = 9;

fn width_of(s: &str) -> usize {
    Span::raw(s).width()
}

/// Hard-wrap `s` to `width` columns (display width).
fn wrap(s: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for l in s.split('\n') {
        let mut cur = String::new();
        let mut w = 0;
        for c in l.chars() {
            let cw = width_of(&c.to_string());
            if w + cw > width && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                w = 0;
            }
            cur.push(c);
            w += cw;
        }
        out.push(cur);
    }
    out
}

fn kind_style(k: Kind) -> Style {
    match k {
        Kind::Out => Style::new(),
        Kind::Echo => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        Kind::Info => DIM,
        Kind::Error => Style::new().fg(Color::Red),
        Kind::Event(Level::Error) => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        Kind::Event(Level::Warn) => Style::new().fg(Color::Yellow),
        Kind::Event(Level::Info) => Style::new().fg(Color::Blue),
        Kind::Progress => Style::new().fg(Color::Cyan),
    }
}

/// An entry's rows at `width` (stamp column included): (stamp, text).
fn entry_rows(e: &Entry, width: usize) -> Vec<(String, String)> {
    let text = match e.kind {
        Kind::Echo => format!("{PROMPT}{}", e.text),
        _ => e.text.clone(),
    };
    let mut rows = Vec::new();
    for (i, r) in wrap(&text, width.saturating_sub(STAMP))
        .into_iter()
        .enumerate()
    {
        let stamp = match (i, e.t_s) {
            (0, Some(t)) => format!("{:>8} ", text::hms(t)),
            _ => " ".repeat(STAMP),
        };
        rows.push((stamp, r));
    }
    rows
}

fn log_lines(m: &Model, width: usize) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    for e in &m.log {
        let s = m.st(kind_style(e.kind));
        for (stamp, r) in entry_rows(e, width) {
            v.push(Line::from(vec![
                Span::styled(stamp, m.st(DIM)),
                Span::styled(r, s),
            ]));
        }
    }
    v
}

/// The rows the log has at `width`.
pub fn log_height(m: &Model, width: usize) -> usize {
    m.log.iter().map(|e| entry_rows(e, width).len()).sum()
}

fn summary_style(s: Summary) -> Style {
    match s {
        Summary::Idle => Style::new().fg(Color::Green),
        Summary::Printing => Style::new().fg(Color::Cyan),
        Summary::Paused | Summary::Connecting | Summary::NoDevice => Style::new().fg(Color::Yellow),
        Summary::Faulted | Summary::Shutdown | Summary::ConfigError => {
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
        }
    }
}

fn kv(m: &Model, k: &str, v: Vec<Span<'static>>) -> Line<'static> {
    let mut s = vec![Span::styled(format!("{k:<8}"), m.st(LABEL))];
    s.extend(v);
    Line::from(s)
}

fn printer_lines(m: &Model, d: &StateDoc) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    if m.halted() {
        let why = d
            .machine
            .as_ref()
            .and_then(|x| x.reason.clone())
            .unwrap_or_else(|| d.summary.to_string());
        v.push(Line::from(vec![
            Span::styled(
                " HALTED ",
                m.st(Style::new()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD)),
            ),
            Span::styled(format!(" {why}"), m.st(Style::new().fg(Color::Red))),
        ]));
        v.push(Line::styled("`recover` once the cause is fixed", m.st(DIM)));
    }
    v.push(kv(
        m,
        "state",
        vec![Span::styled(
            d.summary.to_string(),
            m.st(summary_style(d.summary)),
        )],
    ));
    if let Some(x) = &d.machine {
        let mut s = vec![Span::raw(x.state.clone())];
        if let Some(r) = &x.reason
            && !m.halted()
        {
            s.push(Span::styled(format!(" ({r})"), m.st(DIM)));
        }
        v.push(kv(m, "machine", s));
        let mut pos = Vec::new();
        for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
            let st = if x.homed[i] {
                Style::new().fg(Color::Green)
            } else {
                DIM
            };
            pos.push(Span::styled(format!("{a} "), m.st(st)));
            pos.push(Span::raw(match x.position[i] {
                Some(p) => format!("{p:.3}  "),
                None => "--  ".into(),
            }));
        }
        v.push(kv(m, "pos", pos));
        let o = &d.gcode_offset;
        if o.x != 0.0 || o.y != 0.0 || o.z != 0.0 {
            v.push(kv(
                m,
                "offset",
                vec![Span::raw(format!(
                    "X {:+.3}  Y {:+.3}  Z {:+.3}",
                    o.x, o.y, o.z
                ))],
            ));
        }
        for dev in &x.devices {
            if let Some(e) = &dev.link_failed {
                v.push(Line::styled(
                    format!("{}: link lost ({e})", dev.name),
                    m.st(Style::new().fg(Color::Red)),
                ));
            }
        }
    }
    if let Some(e) = &d.last_error {
        v.push(Line::styled(e.clone(), m.st(Style::new().fg(Color::Red))));
    }
    if let Some(e) = &d.eddy
        && let Some(s) = &e.session
    {
        v.push(kv(
            m,
            "eddy",
            vec![Span::raw(format!("session {}", s.step))],
        ));
    }
    if d.queue.running.is_some() || d.queue.pending > 0 {
        v.push(kv(
            m,
            "queue",
            vec![Span::raw(format!(
                "{} (+{})",
                d.queue.running.as_deref().unwrap_or("-"),
                d.queue.pending
            ))],
        ));
    }
    v
}

fn bar(f: f64, width: usize) -> String {
    let f = f.clamp(0.0, 1.0);
    let full = (f * width as f64).round() as usize;
    format!(
        "{}{}",
        "█".repeat(full),
        "░".repeat(width - full.min(width))
    )
}

fn job_lines(m: &Model, d: &StateDoc, width: usize) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    let Some(j) = &d.job else {
        v.push(Line::styled("no job", m.st(DIM)));
        if let Some(l) = &d.last_job {
            v.push(kv(m, "last", vec![Span::raw(l.status.name.clone())]));
            v.push(Line::styled(
                format!("{} after {}", l.status.state, text::hms(l.status.elapsed_s)),
                m.st(DIM),
            ));
        }
        return v;
    };
    v.push(kv(m, "file", vec![Span::raw(j.name.clone())]));
    let st = match j.state.as_str() {
        "running" => Style::new().fg(Color::Cyan),
        "paused" | "pausing" => Style::new().fg(Color::Yellow),
        "failed" | "cancelling" => Style::new().fg(Color::Red),
        _ => Style::new(),
    };
    let mut s = vec![Span::styled(j.state.clone(), m.st(st))];
    if let Some(w) = &j.waiting {
        s.push(Span::styled(format!("  {w}"), m.st(DIM)));
    }
    v.push(kv(m, "state", s));
    let p = j.progress.unwrap_or(0.0);
    let bw = width.saturating_sub(8 + 7).clamp(4, 40);
    v.push(kv(
        m,
        "",
        vec![
            Span::styled(bar(p, bw), m.st(Style::new().fg(Color::Cyan))),
            Span::raw(format!(" {:5.1}%", p * 100.0)),
        ],
    ));
    let mut l = match j.total_lines {
        Some(t) => format!("{}/{t}", j.line),
        None => j.line.to_string(),
    };
    if let Some(layer) = j.layer {
        l += &format!("  layer {layer}");
    }
    if let Some(z) = j.z_mm {
        l += &format!("  Z {z:.2}");
    }
    v.push(kv(m, "line", vec![Span::raw(l)]));
    let mut t = text::hms(j.elapsed_s);
    if let Some(r) = j.remaining_s {
        t += &format!("  left ~{}", text::hms(r));
    }
    if j.paused_s > 0.0 {
        t += &format!("  paused {}", text::hms(j.paused_s));
    }
    v.push(kv(m, "time", vec![Span::raw(t)]));
    v
}

fn thermal_lines(m: &Model, d: &StateDoc) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    let temp = |t: Option<f64>| t.map_or("   --".into(), |t| format!("{t:>5.1}"));
    for h in &d.heaters {
        let hot = h.target > 0.0;
        let mut s = vec![
            Span::raw(temp(h.temp)),
            Span::styled(
                format!(" / {:>3.0} °C", h.target),
                m.st(if hot {
                    Style::new().fg(Color::Yellow)
                } else {
                    DIM
                }),
            ),
        ];
        if h.duty > 0.0 {
            s.push(Span::styled(
                format!("  {:>3.0}%", h.duty * 100.0),
                m.st(DIM),
            ));
        }
        v.push(kv(m, &h.name, s));
    }
    for x in &d.sensors {
        let mut s = vec![Span::raw(temp(x.temp)), Span::raw(" °C")];
        if let Some(f) = &x.fault {
            s.push(Span::styled(
                format!("  {f}"),
                m.st(Style::new().fg(Color::Red)),
            ));
        }
        v.push(kv(m, &x.name, s));
    }
    let fans: Vec<String> = d
        .fans
        .iter()
        .map(|f| {
            format!(
                "{} {:.0}%{}",
                f.name,
                f.duty * 100.0,
                match (f.forced, &f.heater) {
                    (true, Some(h)) => format!(" ({h})"),
                    (true, None) => " (held)".to_string(),
                    _ => String::new(),
                }
            )
        })
        .collect();
    if !fans.is_empty() {
        v.push(kv(m, "fans", vec![Span::raw(fans.join("  "))]));
    }
    v
}

/// The one-line status of a small terminal.
fn compact_line(m: &Model, d: &StateDoc) -> Line<'static> {
    let mut s = vec![Span::styled(
        d.summary.to_string(),
        m.st(summary_style(d.summary)),
    )];
    if m.halted() {
        s.insert(
            0,
            Span::styled(
                "HALTED ",
                m.st(Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)),
            ),
        );
    }
    if let Some(j) = &d.job {
        s.push(Span::raw(format!(
            "  {} {:.1}%",
            j.name,
            j.progress.unwrap_or(0.0) * 100.0
        )));
    }
    for h in &d.heaters {
        s.push(Span::styled(
            format!(
                "  {} {}/{:.0}",
                h.name,
                h.temp.map_or("--".into(), |t| format!("{t:.0}")),
                h.target
            ),
            m.st(DIM),
        ));
    }
    Line::from(s)
}

fn panel(f: &mut Frame, m: &Model, area: Rect) {
    let Some(d) = &m.doc else {
        f.render_widget(
            Paragraph::new(Line::styled("waiting for the state…", m.st(DIM))),
            area,
        );
        return;
    };
    let border = if m.halted() {
        Style::new().fg(Color::Red)
    } else {
        DIM
    };
    let block = |t: &str| {
        Block::default()
            .borders(Borders::TOP)
            .border_style(m.st(border))
            .title(Span::styled(
                format!(" {t} "),
                m.st(Style::new().add_modifier(Modifier::BOLD)),
            ))
    };
    if area.width >= 90 {
        let cols = Layout::horizontal([
            Constraint::Percentage(36),
            Constraint::Percentage(36),
            Constraint::Percentage(28),
        ])
        .spacing(2)
        .split(area);
        f.render_widget(
            Paragraph::new(printer_lines(m, d)).block(block(&m.printer)),
            cols[0],
        );
        f.render_widget(
            Paragraph::new(job_lines(m, d, cols[1].width as usize)).block(block("job")),
            cols[1],
        );
        f.render_widget(
            Paragraph::new(thermal_lines(m, d)).block(block("thermal")),
            cols[2],
        );
    } else {
        let cols = Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
            .spacing(1)
            .split(area);
        let mut left = printer_lines(m, d);
        left.extend(job_lines(m, d, cols[0].width as usize));
        f.render_widget(Paragraph::new(left).block(block(&m.printer)), cols[0]);
        f.render_widget(
            Paragraph::new(thermal_lines(m, d)).block(block("thermal")),
            cols[1],
        );
    }
}

fn panel_height(m: &Model, width: u16) -> u16 {
    let Some(d) = &m.doc else { return 2 };
    let n = if width >= 90 {
        printer_lines(m, d)
            .len()
            .max(job_lines(m, d, 30).len())
            .max(thermal_lines(m, d).len())
    } else {
        (printer_lines(m, d).len() + job_lines(m, d, 30).len()).max(thermal_lines(m, d).len())
    };
    (n as u16 + 1).min(14)
}

/// Draw the whole screen; the log view's height is returned (for paging).
/// No control character reaches the terminal: daemon text (a fault
/// reason, a job name, a G-code line) is drawn into cells as it is, and
/// any cell left holding one is replaced by `�` afterwards (the log's own
/// entries are escaped readably on the way in, [`Model::push`]).
pub fn draw(f: &mut Frame, m: &Model, ed: &Editor) -> usize {
    let h = draw_screen(f, m, ed);
    scrub_controls(f.buffer_mut());
    h
}

/// Replace every cell symbol holding a control character.
fn scrub_controls(b: &mut ratatui::buffer::Buffer) {
    let a = b.area;
    for y in a.top()..a.bottom() {
        for x in a.left()..a.right() {
            let c = &mut b[(x, y)];
            if c.symbol().chars().any(char::is_control) {
                c.set_symbol("\u{fffd}");
            }
        }
    }
}

fn draw_screen(f: &mut Frame, m: &Model, ed: &Editor) -> usize {
    let area = f.area();
    if area.height == 0 || area.width == 0 {
        return 0;
    }
    let (input, footer) = (1u16, u16::from(area.height >= 2));
    let rest = area.height - input - footer;
    let full = area.width >= 50 && rest >= 14;
    let ph = if full {
        panel_height(m, area.width).min(rest / 2)
    } else {
        u16::from(rest >= 4 && m.doc.is_some())
    };
    let rows = Layout::vertical([
        Constraint::Length(ph),
        Constraint::Min(0),
        Constraint::Length(input),
        Constraint::Length(footer),
    ])
    .split(area);
    if full {
        panel(f, m, rows[0]);
    } else if ph == 1
        && let Some(d) = &m.doc
    {
        f.render_widget(Paragraph::new(compact_line(m, d)), rows[0]);
    }
    // The log, its last rows (or scrolled back).
    let la = rows[1];
    let lh = la.height as usize;
    if lh > 0 {
        let title_row = usize::from(full);
        let view_h = lh - title_row;
        let lines = log_lines(m, la.width as usize);
        let total = lines.len();
        let scroll = m.scroll.min(total.saturating_sub(view_h));
        let end = total - scroll;
        let start = end.saturating_sub(view_h);
        let mut block = Block::default();
        if full {
            let mut title = vec![Span::styled(
                " log ",
                m.st(Style::new().add_modifier(Modifier::BOLD)),
            )];
            if scroll > 0 {
                title.push(Span::styled(
                    format!(" ↑ {scroll} rows back · End follows "),
                    m.st(Style::new().fg(Color::Black).bg(Color::Yellow)),
                ));
            }
            block = block
                .borders(Borders::TOP)
                .border_style(m.st(DIM))
                .title(Line::from(title));
        }
        f.render_widget(Paragraph::new(lines[start..end].to_vec()).block(block), la);
    }
    // The input line.
    let ia = rows[2];
    let p = ed.search_prompt().unwrap_or_else(|| PROMPT.to_string());
    let pw = width_of(&p);
    let (v, col) = ed.view((ia.width as usize).saturating_sub(pw + 1));
    let ps = if m.busy.is_some() {
        Style::new().fg(Color::Cyan).add_modifier(Modifier::DIM)
    } else {
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![Span::styled(p, m.st(ps)), Span::raw(v)])),
        ia,
    );
    let cx = (ia.x as usize + pw + col).min(ia.right().saturating_sub(1) as usize) as u16;
    f.set_cursor_position((cx, ia.y));
    // The footer.
    if footer == 1 {
        let (word, wst) = m.footer_status();
        let mut s = vec![
            Span::styled("● ", m.st(wst)),
            Span::raw(m.printer.clone()),
            Span::styled("  │  ", m.st(DIM)),
        ];
        match &m.busy {
            Some(l) => {
                s.push(Span::styled(
                    "running ",
                    m.st(Style::new().fg(Color::Yellow)),
                ));
                s.push(Span::raw(l.clone()));
                s.push(Span::styled(
                    "  Ctrl-C aborts · estop/pause/cancel go at once",
                    m.st(DIM),
                ));
            }
            None => {
                s.push(Span::styled(word, m.st(wst)));
                s.push(Span::styled(
                    "  PgUp/PgDn scroll · Tab completes · Ctrl-R searches · `help` · `quit` leaves",
                    m.st(DIM),
                ));
            }
        }
        f.render_widget(Paragraph::new(Line::from(s)), rows[3]);
    }
    lh.saturating_sub(usize::from(full))
}

/// The TUI as a console front end, on any ratatui back end.
pub struct TuiFront<B: Backend> {
    term: Terminal<B>,
    /// What is shown.
    pub model: Model,
    ed: Editor,
    comp: ConsoleCompleter,
    events: Box<dyn TermEvents>,
    sig: Option<Arc<AtomicBool>>,
    hist: Option<PathBuf>,
    /// The log view's height at the last draw.
    view_h: usize,
    /// Put the real terminal back on drop.
    real: bool,
}

impl<B: Backend> TuiFront<B> {
    /// Over a terminal and an event source (tests: a `TestBackend`).
    pub fn with(term: Terminal<B>, events: Box<dyn TermEvents>, model: Model) -> TuiFront<B> {
        TuiFront {
            term,
            model,
            ed: Editor::new(Vec::new()),
            comp: term::completer(),
            events,
            sig: None,
            hist: None,
            view_h: 1,
            real: false,
        }
    }

    /// The terminal (tests read its buffer).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn terminal(&self) -> &Terminal<B> {
        &self.term
    }

    fn width(&self) -> usize {
        self.term.size().map_or(80, |s| s.width as usize)
    }

    /// Draw now.
    pub fn draw(&mut self) {
        let (m, ed) = (&self.model, &self.ed);
        let mut h = self.view_h;
        let _ = self.term.draw(|f| h = draw(f, m, ed));
        self.view_h = h.max(1);
        let total = log_height(&self.model, self.width());
        self.model.scroll = self.model.scroll.min(total.saturating_sub(self.view_h));
    }

    fn push(&mut self, kind: Kind, t_s: Option<f64>, text: &str) {
        let w = self.width();
        self.model.push(kind, t_s, text, w);
    }

    fn handle(&mut self, e: TermEvent) -> Option<Input> {
        let page = self.view_h.saturating_sub(1).max(1);
        match e {
            TermEvent::PageUp => self.model.scroll += page,
            TermEvent::PageDown => self.model.scroll = self.model.scroll.saturating_sub(page),
            TermEvent::ShiftUp => self.model.scroll += 1,
            TermEvent::ShiftDown => self.model.scroll = self.model.scroll.saturating_sub(1),
            TermEvent::Resize => {
                let _ = self.term.autoresize();
            }
            TermEvent::Key(k) => {
                if self.model.busy.is_some() && k == Key::Ctrl('c') {
                    return Some(Input::Interrupt);
                }
                if k == Key::End {
                    self.model.scroll = 0;
                }
                match self.ed.key(k, &self.comp) {
                    Action::None => {}
                    Action::Submit(l) => {
                        self.model.scroll = 0;
                        // Echoed when it runs (`busy`), so that a line
                        // typed ahead appears after the answer before it;
                        // an immediate word goes at once, and so its echo.
                        let w = l.split_whitespace().next().unwrap_or("");
                        if self.model.busy.is_some() {
                            if crate::client::IMMEDIATE.contains(&w) {
                                self.push(Kind::Echo, None, &l);
                            } else if !l.trim().is_empty() {
                                self.push(Kind::Info, None, &format!("queued: {l}"));
                            }
                        }
                        editor::append_history(self.hist.as_deref(), &l);
                        return Some(Input::Line(l));
                    }
                    Action::Eof => return Some(Input::Eof),
                    Action::Interrupt => return Some(Input::Interrupt),
                    Action::Redraw => {
                        let _ = self.term.clear();
                    }
                    Action::Candidates(c) => self.push(Kind::Info, None, &c.join("  ")),
                }
            }
        }
        None
    }
}

/// The TUI on the process's terminal.
pub type RealTui = TuiFront<ratatui::backend::CrosstermBackend<std::io::Stdout>>;

impl RealTui {
    /// The alternate screen and raw mode on, the history loaded.
    pub fn open(printer: &str) -> Res<RealTui> {
        term::restore_on_panic();
        let sig = term::signal_flag();
        let hist = editor::history_path();
        let t = ratatui::try_init().map_err(|e| Fail::failed(format!("terminal: {e}")))?;
        let mut f = TuiFront::with(
            t,
            Box::new(term::Crossterm),
            Model::new(printer, term::colour_wanted()),
        );
        f.ed = Editor::new(editor::load_history(hist.as_deref()));
        f.hist = hist;
        f.sig = Some(sig);
        f.real = true;
        Ok(f)
    }
}

impl<B: Backend> Drop for TuiFront<B> {
    fn drop(&mut self) {
        if self.real {
            ratatui::restore();
        }
    }
}

impl<B: Backend> Front for TuiFront<B> {
    fn poll(&mut self) -> Option<Input> {
        if self
            .sig
            .as_ref()
            .is_some_and(|s| s.swap(false, Ordering::SeqCst))
        {
            return Some(Input::Terminate);
        }
        let mut got = None;
        while got.is_none()
            && let Some(e) = self.events.next()
        {
            got = self.handle(e);
        }
        self.draw();
        got
    }

    fn line(&mut self, kind: Kind, text: &str) {
        self.push(kind, None, text);
    }

    fn event(&mut self, e: &Event) {
        let k = match e.progress {
            Some(_) => Kind::Progress,
            None => Kind::Event(e.level),
        };
        self.push(k, Some(e.t_s), &text::event_line(e));
    }

    fn busy(&mut self, running: Option<&str>) {
        if let Some(l) = running.filter(|l| !l.is_empty()) {
            self.push(Kind::Echo, None, l);
        }
        self.model.busy = running.map(String::from);
    }

    fn state(&mut self, d: &StateDoc) {
        self.model.doc = Some(d.clone());
    }

    fn wants_state(&self) -> bool {
        true
    }
}

/// `kiseki-cli tui`: refused (exit 64) without a terminal.
pub fn main(sock: &std::path::Path) -> Res<u8> {
    if !crate::console::editor_terminal() {
        return Err(Fail::usage(
            "tui: needs a terminal on stdin and stdout (and TERM other than dumb); \
             use `kiseki-cli console` instead",
        ));
    }
    let c = crate::client::Conn::open(sock)?;
    let printer = c.hello.printer.clone();
    let front = RealTui::open(&printer)?;
    crate::console::run_front(c, Box::new(front), true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    /// The screen as text, one string per row.
    pub(crate) fn screen(t: &Terminal<TestBackend>) -> Vec<String> {
        let b = t.backend().buffer();
        (0..b.area.height)
            .map(|y| {
                (0..b.area.width)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn wrap_counts_columns() {
        assert_eq!(wrap("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap("a\nb", 4), ["a", "b"]);
        assert_eq!(wrap("日本語", 4), ["日本", "語"]);
        assert_eq!(wrap("", 4), [""]);
    }

    #[test]
    fn tiny_terminals_do_not_panic() {
        for (w, h) in [
            (1, 1),
            (5, 1),
            (10, 2),
            (20, 3),
            (30, 6),
            (49, 20),
            (200, 3),
        ] {
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut m = Model::new("p", true);
            for i in 0..50 {
                m.push(
                    Kind::Out,
                    Some(i as f64),
                    "a fairly long line of text",
                    w as usize,
                );
            }
            m.scroll = 1000;
            let ed = Editor::new(vec![]);
            t.draw(|f| {
                draw(f, &m, &ed);
            })
            .unwrap();
        }
    }

    #[test]
    fn scrolled_back_view_stays_and_shows_the_indicator() {
        let mut m = Model::new("p", false);
        for i in 0..40 {
            m.push(Kind::Out, None, &format!("line {i}"), 80);
        }
        m.scroll = 5;
        m.push(Kind::Out, None, "new", 80);
        assert_eq!(m.scroll, 6);
        let mut t = Terminal::new(TestBackend::new(80, 10)).unwrap();
        let ed = Editor::new(vec![]);
        t.draw(|f| {
            draw(f, &m, &ed);
        })
        .unwrap();
        let s = screen(&t).join("\n");
        assert!(s.contains("line 34"), "{s}");
        assert!(!s.contains("new"), "{s}");
    }

    /// Audit finding 18: no control character from daemon text reaches a
    /// terminal cell, neither from the log (escaped readably) nor from the
    /// status panel (scrubbed).
    #[test]
    fn control_characters_never_reach_the_terminal() {
        let mut m = Model::new("p", false);
        m.push(Kind::Out, None, "a\u{1b}[2Jb\u{7}c\u{9b}d\te", 80);
        let mut t = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let ed = Editor::new(vec![]);
        t.draw(|f| {
            draw(f, &m, &ed);
        })
        .unwrap();
        let b = t.backend().buffer();
        for y in 0..b.area.height {
            for x in 0..b.area.width {
                let s = b[(x, y)].symbol();
                assert!(!s.chars().any(char::is_control), "{x},{y}: {s:?}");
            }
        }
        let s = screen(&t).join("\n");
        assert!(s.contains("a\\x1b[2Jb\\x07c"), "{s}");
        // The status panel's strings are drawn raw; the scrub catches them.
        let mut b = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 1));
        b[(3, 0)].set_symbol("\u{1b}");
        b[(4, 0)].set_symbol("\u{9b}");
        scrub_controls(&mut b);
        assert_eq!(b[(3, 0)].symbol(), "\u{fffd}");
        assert_eq!(b[(4, 0)].symbol(), "\u{fffd}");
    }

    #[test]
    fn log_is_bounded() {
        let mut m = Model::new("p", false);
        for i in 0..LOG_MAX + 10 {
            m.push(Kind::Out, None, &i.to_string(), 80);
        }
        assert_eq!(m.log.len(), LOG_MAX);
        assert_eq!(m.log[0].text, "10");
    }
}
