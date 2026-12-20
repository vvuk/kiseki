// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Console tab: what `ks tui` was before `ks-tui` (moved here from
//! `kiseki-cli`'s `tui.rs`). A status panel fed by the object model, a
//! scrollback log of typed lines, answers and events, and the console's
//! input line (the same editor, history and completion as `ks console`).
//! The shell around it (`shell.rs`) draws the top bar, the tabs, the
//! banner and the footer.

use crate::theme::{self, Theme};
use kiseki_api::Level;
use kiseki_api::{StateDoc, Summary, text};
use kiseki_cli::console::Kind;
use kiseki_cli::editor::Editor;
use kiseki_cli::term::PROMPT;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};
use std::collections::VecDeque;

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

/// What the Console tab shows.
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
    /// The toolheads' heaters (the hotend colour), from the objects.
    pub hotends: Vec<String>,
}

impl Model {
    /// A model for `printer`.
    pub fn new(printer: &str) -> Model {
        Model {
            printer: printer.into(),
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

    /// The machine is halted: faulted or shut down.
    pub fn halted(&self) -> bool {
        self.doc.as_ref().is_some_and(halted)
    }
}

/// A state document says the machine is halted (faulted or shut down).
pub fn halted(d: &StateDoc) -> bool {
    matches!(d.summary, Summary::Faulted | Summary::Shutdown)
        || d.machine
            .as_ref()
            .is_some_and(|m| m.state == "faulted" || m.state == "shutdown")
}

/// The halted reason: the machine's, else the summary.
pub fn halted_reason(d: &StateDoc) -> String {
    d.machine
        .as_ref()
        .and_then(|x| x.reason.clone())
        .unwrap_or_else(|| d.summary.to_string())
}

const STAMP: usize = 9;

fn width_of(s: &str) -> usize {
    Span::raw(s).width()
}

/// Hard-wrap `s` to `width` columns (display width).
pub fn wrap(s: &str, width: usize) -> Vec<String> {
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

fn kind_style(th: &Theme, k: Kind) -> Style {
    match k {
        Kind::Out => th.fg(theme::TEXT),
        Kind::Echo => th.bold(th.fg(theme::ACCENT_TEXT)),
        Kind::Info => th.dim(),
        Kind::Error => th.fg(theme::FAULT),
        Kind::Event(Level::Error) => th.bold(th.fg(theme::FAULT)),
        Kind::Event(Level::Warn) => th.fg(theme::WARN),
        Kind::Event(Level::Info) => th.fg(theme::ACCENT),
        Kind::Progress => th.fg(theme::SER_2),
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

fn log_lines(m: &Model, th: &Theme, width: usize) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    for e in &m.log {
        let s = kind_style(th, e.kind);
        for (stamp, r) in entry_rows(e, width) {
            v.push(Line::from(vec![
                Span::styled(stamp, th.dim()),
                Span::styled(r, s),
            ]));
        }
    }
    v
}

/// The log's last rows (or scrolled back) in `area`, no frame (the
/// Dashboard's Console panel).
pub fn draw_log(buf: &mut Buffer, area: Rect, m: &Model, th: &Theme) {
    let lines = log_lines(m, th, area.width as usize);
    let total = lines.len();
    let h = area.height as usize;
    let scroll = m.scroll.min(total.saturating_sub(h));
    let end = total - scroll;
    let start = end.saturating_sub(h);
    Paragraph::new(lines[start..end].to_vec()).render(area, buf);
}

/// The rows the log has at `width`.
pub fn log_height(m: &Model, width: usize) -> usize {
    m.log.iter().map(|e| entry_rows(e, width).len()).sum()
}

fn summary_style(th: &Theme, s: Summary) -> Style {
    match s {
        Summary::Idle => th.fg(theme::OK),
        Summary::Printing => th.fg(theme::BUSY),
        Summary::Paused | Summary::Connecting | Summary::NoDevice => th.fg(theme::WARN),
        Summary::Faulted | Summary::Shutdown | Summary::ConfigError => th.bold(th.fg(theme::FAULT)),
    }
}

fn kv(th: &Theme, k: &str, v: Vec<Span<'static>>) -> Line<'static> {
    let mut s = vec![Span::styled(format!("{k:<8}"), th.fg(theme::TEXT_3))];
    s.extend(v);
    Line::from(s)
}

fn printer_lines(m: &Model, th: &Theme, d: &StateDoc) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    v.push(kv(
        th,
        "state",
        vec![Span::styled(
            d.summary.to_string(),
            summary_style(th, d.summary),
        )],
    ));
    if let Some(x) = &d.machine {
        let mut s = vec![Span::raw(x.state.clone())];
        if let Some(r) = &x.reason
            && !m.halted()
        {
            s.push(Span::styled(format!(" ({r})"), th.dim()));
        }
        v.push(kv(th, "machine", s));
        let mut pos = Vec::new();
        for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
            let st = if x.homed[i] {
                th.fg(theme::OK)
            } else {
                th.dim()
            };
            pos.push(Span::styled(format!("{a} "), st));
            pos.push(Span::raw(match x.position[i] {
                Some(p) => format!("{p:.3}  "),
                None => "--  ".into(),
            }));
        }
        v.push(kv(th, "pos", pos));
        let o = &d.gcode_offset;
        if o.x != 0.0 || o.y != 0.0 || o.z != 0.0 {
            v.push(kv(
                th,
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
                    th.fg(theme::FAULT),
                ));
            }
        }
    }
    if let Some(e) = &d.last_error {
        v.push(Line::styled(e.clone(), th.fg(theme::FAULT)));
    }
    if let Some(e) = &d.eddy
        && let Some(s) = &e.session
    {
        v.push(kv(
            th,
            "eddy",
            vec![Span::raw(format!("session {}", s.step))],
        ));
    }
    if d.queue.running.is_some() || d.queue.pending > 0 {
        v.push(kv(
            th,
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

/// The job bar: `█` / `░` with eighths at its edge (section 7).
pub fn bar(f: f64, width: usize) -> String {
    const EIGHTHS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let f = if f.is_finite() {
        f.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cells = f * width as f64;
    let full = (cells.floor() as usize).min(width);
    let part = ((cells - full as f64) * 8.0).floor() as usize;
    let mut s = "█".repeat(full);
    let mut used = full;
    if used < width && part > 0 {
        s += EIGHTHS[part.min(7)];
        used += 1;
    }
    s + &"░".repeat(width - used)
}

fn job_lines(th: &Theme, d: &StateDoc, width: usize) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    let Some(j) = &d.job else {
        v.push(Line::styled("no job", th.dim()));
        if let Some(l) = &d.last_job {
            v.push(kv(th, "last", vec![Span::raw(l.status.name.clone())]));
            v.push(Line::styled(
                format!("{} after {}", l.status.state, text::hms(l.status.elapsed_s)),
                th.dim(),
            ));
        }
        return v;
    };
    v.push(kv(th, "file", vec![Span::raw(j.name.clone())]));
    let st = match j.state.as_str() {
        "running" => th.fg(theme::BUSY),
        "paused" | "pausing" => th.fg(theme::WARN),
        "failed" | "cancelling" => th.fg(theme::FAULT),
        _ => th.fg(theme::TEXT),
    };
    let mut s = vec![Span::styled(j.state.clone(), st)];
    if let Some(w) = &j.waiting {
        s.push(Span::styled(format!("  {w}"), th.dim()));
    }
    v.push(kv(th, "state", s));
    let p = j.progress.unwrap_or(0.0);
    let bw = width.saturating_sub(8 + 7).clamp(4, 40);
    v.push(kv(
        th,
        "",
        vec![
            Span::styled(bar(p, bw), th.fg(theme::ACCENT)),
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
    v.push(kv(th, "line", vec![Span::raw(l)]));
    let mut t = text::hms(j.elapsed_s);
    if let Some(r) = j.remaining_s {
        t += &format!("  left ~{}", text::hms(r));
    }
    if j.paused_s > 0.0 {
        t += &format!("  paused {}", text::hms(j.paused_s));
    }
    v.push(kv(th, "time", vec![Span::raw(t)]));
    v
}

fn thermal_lines(th: &Theme, d: &StateDoc, hotends: &[String]) -> Vec<Line<'static>> {
    let mut v = Vec::new();
    let temp = |t: Option<f64>| t.map_or("   --".into(), |t| format!("{t:>5.1}"));
    for (i, h) in d.heaters.iter().enumerate() {
        let hot = h.target > 0.0;
        let mut s = vec![
            Span::styled(
                temp(h.temp),
                th.fg(theme::heater_token(&h.name, i, hotends)),
            ),
            Span::styled(
                format!(" / {:>3.0} °C", h.target),
                if hot { th.fg(theme::TEXT) } else { th.dim() },
            ),
        ];
        if h.duty > 0.0 {
            s.push(Span::styled(
                format!("  {:>3.0}%", h.duty * 100.0),
                th.dim(),
            ));
        }
        v.push(kv(th, &h.name, s));
    }
    for x in &d.sensors {
        let mut s = vec![Span::raw(temp(x.temp)), Span::raw(" °C")];
        if let Some(f) = &x.fault {
            s.push(Span::styled(format!("  {f}"), th.fg(theme::FAULT)));
        }
        v.push(kv(th, &x.name, s));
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
        v.push(kv(th, "fans", vec![Span::raw(fans.join("  "))]));
    }
    v
}

/// Whether the Console tab draws its status panel, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel<'a> {
    /// No panel (the compact view).
    Off,
    /// The panel, of a live state.
    Live,
    /// The panel of a stale state (why: "no connection", ...), dimmed.
    Stale(&'a str),
}

impl<'a> Panel<'a> {
    /// The panel, live or stale.
    pub fn on(stale: Option<&'a str>) -> Panel<'a> {
        stale.map_or(Panel::Live, Panel::Stale)
    }
}

/// The status panel. `stale`: the state is not live (why); the panel is
/// then drawn dimmed, its first title saying "last known" and why.
fn panel(buf: &mut Buffer, m: &Model, th: &Theme, area: Rect, stale: Option<&str>) {
    let Some(d) = &m.doc else {
        Paragraph::new(Line::styled("waiting for the state…", th.dim())).render(area, buf);
        return;
    };
    let border = if m.halted() {
        th.fg(theme::FAULT)
    } else {
        th.fg(theme::BORDER)
    };
    let block = |t: &str| {
        Block::default()
            .borders(Borders::TOP)
            .border_style(border)
            .title(Span::styled(
                format!(" {t} "),
                th.bold(th.fg(theme::TEXT_2)),
            ))
    };
    let first = match stale {
        // The mark first: a long printer name is cut, the mark is not.
        Some(why) => format!("last known, {why} · {}", m.printer),
        None => m.printer.clone(),
    };
    if area.width >= 90 {
        let cols = Layout::horizontal([
            Constraint::Percentage(36),
            Constraint::Percentage(36),
            Constraint::Percentage(28),
        ])
        .spacing(2)
        .split(area);
        Paragraph::new(printer_lines(m, th, d))
            .block(block(&first))
            .render(cols[0], buf);
        Paragraph::new(job_lines(th, d, cols[1].width as usize))
            .block(block("job"))
            .render(cols[1], buf);
        Paragraph::new(thermal_lines(th, d, &m.hotends))
            .block(block("thermal"))
            .render(cols[2], buf);
    } else {
        let cols = Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
            .spacing(1)
            .split(area);
        let mut left = printer_lines(m, th, d);
        left.extend(job_lines(th, d, cols[0].width as usize));
        Paragraph::new(left)
            .block(block(&first))
            .render(cols[0], buf);
        Paragraph::new(thermal_lines(th, d, &m.hotends))
            .block(block("thermal"))
            .render(cols[1], buf);
    }
    if stale.is_some() {
        // Every colour of the panel goes: nothing in it reads as live.
        buf.set_style(area, th.dim());
    }
}

fn panel_height(m: &Model, th: &Theme, width: u16) -> u16 {
    let Some(d) = &m.doc else { return 2 };
    let n = if width >= 90 {
        printer_lines(m, th, d)
            .len()
            .max(job_lines(th, d, 30).len())
            .max(thermal_lines(th, d, &m.hotends).len())
    } else {
        (printer_lines(m, th, d).len() + job_lines(th, d, 30).len())
            .max(thermal_lines(th, d, &m.hotends).len())
    };
    (n as u16 + 1).min(14)
}

/// The Console tab in `area`: the status panel (when there is room), the
/// log, the input line. Returns the log view's height (for paging) and
/// where the cursor goes (`None`: the line does not have the focus).
pub fn draw(
    buf: &mut Buffer,
    area: Rect,
    m: &Model,
    ed: &Editor,
    th: &Theme,
    line_focus: bool,
    show: Panel<'_>,
) -> (usize, Option<Position>) {
    let (panel_on, stale) = match show {
        Panel::Off => (false, None),
        Panel::Live => (true, None),
        Panel::Stale(why) => (true, Some(why)),
    };
    if area.height == 0 || area.width == 0 {
        return (0, None);
    }
    let input = 1u16;
    let rest = area.height - input;
    let full = panel_on && area.width >= 50 && rest >= 14;
    let ph = if full {
        panel_height(m, th, area.width).min(rest / 2)
    } else {
        0
    };
    let rows = Layout::vertical([
        Constraint::Length(ph),
        Constraint::Min(0),
        Constraint::Length(input),
    ])
    .split(area);
    if full {
        panel(buf, m, th, rows[0], stale);
    }
    // The log, its last rows (or scrolled back).
    let la = rows[1];
    let lh = la.height as usize;
    if lh > 0 {
        let title_row = usize::from(full);
        let view_h = lh - title_row;
        let lines = log_lines(m, th, la.width as usize);
        let total = lines.len();
        let scroll = m.scroll.min(total.saturating_sub(view_h));
        let end = total - scroll;
        let start = end.saturating_sub(view_h);
        let mut block = Block::default();
        if full {
            let mut title = vec![Span::styled(" log ", th.bold(th.fg(theme::TEXT_2)))];
            if scroll > 0 {
                title.push(Span::styled(
                    format!(" ↑ {scroll} rows back · End follows "),
                    th.filled(theme::WARN),
                ));
            }
            block = block
                .borders(Borders::TOP)
                .border_style(th.fg(theme::BORDER))
                .title(Line::from(title));
        }
        Paragraph::new(lines[start..end].to_vec())
            .block(block)
            .render(la, buf);
    }
    // The input line.
    let ia = rows[2];
    let p = ed.search_prompt().unwrap_or_else(|| PROMPT.to_string());
    let pw = width_of(&p);
    let (v, col) = ed.view((ia.width as usize).saturating_sub(pw + 1));
    let ps = if m.busy.is_some() || !line_focus {
        th.fg(theme::ACCENT).add_modifier(Modifier::DIM)
    } else {
        th.bold(th.fg(theme::ACCENT))
    };
    Paragraph::new(Line::from(vec![Span::styled(p, ps), Span::raw(v)])).render(ia, buf);
    let cursor = line_focus.then(|| {
        let cx = (ia.x as usize + pw + col).min(ia.right().saturating_sub(1) as usize) as u16;
        Position::new(cx, ia.y)
    });
    (lh.saturating_sub(usize::from(full)), cursor)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn wrap_counts_columns() {
        assert_eq!(wrap("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap("a\nb", 4), ["a", "b"]);
        assert_eq!(wrap("日本語", 4), ["日本", "語"]);
        assert_eq!(wrap("", 4), [""]);
    }

    #[test]
    fn log_is_bounded() {
        let mut m = Model::new("p");
        for i in 0..LOG_MAX + 10 {
            m.push(Kind::Out, None, &i.to_string(), 80);
        }
        assert_eq!(m.log.len(), LOG_MAX);
        assert_eq!(m.log[0].text, "10");
    }

    #[test]
    fn the_bar_has_eighths_and_its_width() {
        assert_eq!(bar(0.0, 4), "░░░░");
        assert_eq!(bar(1.0, 4), "████");
        assert_eq!(bar(0.5, 4), "██░░");
        assert_eq!(bar(0.55, 4), "██▏░");
        assert_eq!(bar(f64::NAN, 3), "░░░");
        for i in 0..=100 {
            assert_eq!(bar(i as f64 / 100.0, 7).chars().count(), 7);
        }
    }

    #[test]
    fn scrolled_back_view_stays() {
        let mut m = Model::new("p");
        for i in 0..40 {
            m.push(Kind::Out, None, &format!("line {i}"), 80);
        }
        m.scroll = 5;
        m.push(Kind::Out, None, "new", 80);
        assert_eq!(m.scroll, 6);
    }
}
