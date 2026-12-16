// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Dashboard tab (docs/proposals/tui-proposal.md sections 5.2, 5.3
//! and 6): its panels in three columns from 140 x 32, two from 100 x 28
//! (smaller terminals keep stage 0's behaviour until stage 5), focus with
//! Tab and Shift-Tab, `z` zooms the focused panel to its advanced form
//! and Esc goes back. A key goes to the focused panel only when that
//! panel's table lists it ([`press`]); the question line and the number
//! field are drawn on the focused panel's last rows.

use crate::ask::Question;
use crate::field::Field;
use crate::panel::{self, Cx, Effect, KeyHint, KeyId, Panel, PanelId, View};
use crate::panels;
use crate::theme::{self, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};
use std::collections::BTreeMap;
use std::time::Instant;

/// Three columns from this size.
pub const THREE: (u16, u16) = (140, 32);
/// Two columns from this size.
pub const TWO: (u16, u16) = (100, 28);

/// The Dashboard's panels, the focus and the zoom.
pub struct Dash {
    /// In focus order (three-column order).
    pub panels: Vec<Box<dyn Panel>>,
    /// The focused panel.
    pub focus: usize,
    /// The focused panel fills the content area in its advanced form.
    pub zoom: bool,
}

impl Default for Dash {
    fn default() -> Dash {
        Dash {
            panels: panels::dashboard(),
            focus: 0,
            zoom: false,
        }
    }
}

impl Dash {
    /// The focused panel's view.
    pub fn view(&self) -> View {
        if self.zoom { View::Zoomed } else { View::Basic }
    }

    /// The focused panel.
    pub fn focused(&self) -> Option<&dyn Panel> {
        self.panels.get(self.focus).map(|p| &**p)
    }

    /// The panel `id`.
    pub fn panel_mut(&mut self, id: PanelId) -> Option<&mut Box<dyn Panel>> {
        self.panels.iter_mut().find(|p| p.id() == id)
    }

    /// Focus the next (`+1`) or previous (`-1`) panel.
    pub fn step(&mut self, d: isize) {
        let n = self.panels.len() as isize;
        if n > 0 {
            self.focus = (self.focus as isize + d).rem_euclid(n) as usize;
        }
    }

    /// Focus the panel `id`.
    pub fn focus_on(&mut self, id: PanelId) {
        if let Some(i) = self.panels.iter().position(|p| p.id() == id) {
            self.focus = i;
        }
    }
}

/// What a key did to the focused panel.
#[derive(Debug, Clone, PartialEq)]
pub enum Press {
    /// Listed and enabled: the panel acted.
    Acted(Box<Effect>),
    /// Listed and disabled: the reason, nothing done.
    Disabled(String),
    /// Not listed: the panel never saw it.
    NotListed,
}

/// The footer is the dispatch: `k` goes to the focused panel only when
/// its table lists it, and acts only when enabled.
pub fn press(d: &mut Dash, k: KeyId, cx: &Cx) -> Press {
    let view = d.view();
    let Some(p) = d.panels.get_mut(d.focus) else {
        return Press::NotListed;
    };
    let keys = p.keys(cx, view);
    match panel::find(&keys, k) {
        None => Press::NotListed,
        Some(KeyHint {
            enabled: Err(why),
            label,
            ..
        }) => Press::Disabled(format!("{}: {why}", label.trim_end_matches('…'))),
        Some(_) => Press::Acted(Box::new(p.act(k, cx, view))),
    }
}

/// The panels' rectangles in `area` of a terminal of `term` columns and
/// rows, in the panels' order (`None`: the terminal is too small for a
/// layout this stage builds).
pub fn layout(area: Rect, term: (u16, u16), n: usize) -> Option<Vec<Rect>> {
    let three = term.0 >= THREE.0 && term.1 >= THREE.1;
    let two = term.0 >= TWO.0 && term.1 >= TWO.1;
    if n != 6 || !(three || two) {
        return None;
    }
    let thirds = [Constraint::Ratio(1, 3); 3];
    if three {
        let c = Layout::horizontal([
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
        ])
        .split(area);
        let left = Layout::vertical(thirds).split(c[0]);
        let right =
            Layout::vertical([Constraint::Ratio(3, 5), Constraint::Ratio(2, 5)]).split(c[2]);
        Some(vec![left[0], left[1], left[2], c[1], right[0], right[1]])
    } else {
        let c = Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).split(area);
        let left = Layout::vertical(thirds).split(c[0]);
        let right = Layout::vertical([
            Constraint::Percentage(45),
            Constraint::Percentage(30),
            Constraint::Percentage(25),
        ])
        .split(c[1]);
        Some(vec![
            left[0], left[1], left[2], right[0], right[1], right[2],
        ])
    }
}

/// What the Dashboard draws over its panels.
pub struct Over<'a> {
    /// The open question.
    pub question: Option<&'a Question>,
    /// The open number field.
    pub field: Option<&'a Field>,
    /// A refusal shown in a panel's title, until then.
    pub notes: &'a BTreeMap<PanelId, (String, Instant)>,
}

/// Draw the Dashboard in `area`; where the cursor goes (a field).
pub fn draw(buf: &mut Buffer, area: Rect, d: &Dash, cx: &Cx, over: &Over) -> Option<Position> {
    let th = cx.th;
    let term = (buf.area.width, buf.area.height);
    if d.zoom
        && layout(area, term, d.panels.len()).is_some()
        && let Some(p) = d.focused()
    {
        return draw_panel(buf, area, p, cx, View::Zoomed, true, over);
    }
    let Some(rects) = layout(area, term, d.panels.len()) else {
        too_small(buf, area, th);
        return None;
    };
    let mut cur = None;
    for (i, (p, r)) in d.panels.iter().zip(rects).enumerate() {
        let c = draw_panel(buf, r, &**p, cx, View::Basic, i == d.focus, over);
        cur = cur.or(c);
    }
    cur
}

fn too_small(buf: &mut Buffer, area: Rect, th: &Theme) {
    let inner = panel::frame(buf, area, th, "Dashboard", None, false);
    Paragraph::new(vec![
        Line::raw(""),
        Line::styled(
            format!(
                "The Dashboard needs a terminal of at least {} x {}.",
                TWO.0, TWO.1
            ),
            th.bold(th.fg(theme::TEXT)),
        ),
        Line::styled(
            "One panel at a time for smaller terminals comes with TUI stage 5 (K-914).",
            th.fg(theme::TEXT_2),
        ),
        Line::raw(""),
        Line::styled(
            "The Console (6) works at any size: every ks command, G-code, and the stop.",
            th.fg(theme::TEXT_2),
        ),
    ])
    .alignment(ratatui::layout::Alignment::Center)
    .wrap(Wrap { trim: true })
    .render(inner, buf);
}

/// One panel: frame, content, its key rows, or the question or field
/// over them when it has one.
fn draw_panel(
    buf: &mut Buffer,
    area: Rect,
    p: &dyn Panel,
    cx: &Cx,
    view: View,
    focused: bool,
    over: &Over,
) -> Option<Position> {
    let th = cx.th;
    let id = p.id();
    let refusal = over
        .notes
        .get(&id)
        .filter(|(_, until)| cx.now < *until)
        .map(|(t, _)| t.clone());
    let note = refusal.clone().or_else(|| p.note(cx, view));
    let inner = panel::frame(buf, area, th, p.title(), note.as_deref(), focused);
    if refusal.is_some() {
        // The refusal in the title, in the fault colour (cut as the frame
        // cut it; the full text is in the log).
        let shown = panel::fit_note(area.width, p.title(), note.as_deref());
        let w = shown.as_deref().map_or(0, |n| n.chars().count() as u16 + 2);
        let x = area.right().saturating_sub(w + 1);
        buf.set_style(Rect::new(x, area.y, w, 1), th.fg(theme::FAULT));
    }
    if inner.height == 0 || inner.width == 0 {
        return None;
    }
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    let q = over.question.filter(|q| q.panel == id && focused);
    let f = over.field.filter(|f| f.panel == id && focused);
    let keys = p.keys(cx, view);
    let w = inner.width as usize;
    // Reasons take at most two rows in a basic panel, six zoomed.
    let max_why = if view == View::Zoomed { 6 } else { 2 };
    let bottom = if let Some(q) = q {
        question_lines(q, th, cx.now, w).len() as u16
    } else if let Some(f) = f {
        field_lines(f, th, w).len() as u16
    } else {
        panel::key_lines_max(&keys, th, focused, w, max_why).len() as u16
    };
    let bottom = bottom.min(inner.height.saturating_sub(1));
    let content = Rect {
        height: inner.height - bottom,
        ..inner
    };
    p.draw(buf, content, cx, view);
    if cx.stale {
        buf.set_style(content, th.dim());
    }
    let low = Rect::new(inner.x, inner.bottom() - bottom, inner.width, bottom);
    if let Some(q) = q {
        draw_question(buf, low, q, th, cx.now);
        None
    } else if let Some(f) = f {
        Some(draw_field(buf, low, f, th))
    } else {
        let lines = panel::key_lines_max(&keys, th, focused, w, max_why);
        let skip = lines.len().saturating_sub(low.height as usize);
        Paragraph::new(lines[skip..].to_vec()).render(low, buf);
        None
    }
}

fn draw_question(buf: &mut Buffer, r: Rect, q: &Question, th: &Theme, now: Instant) {
    buf.set_style(r, th.on(theme::TEXT, theme::SURFACE_2));
    let lines = question_lines(q, th, now, r.width as usize);
    let skip = lines.len().saturating_sub(r.height as usize);
    Paragraph::new(lines[skip..].to_vec()).render(r, buf);
}

/// The question's rows at `w` columns: its text, then its keys.
fn question_lines(q: &Question, th: &Theme, now: Instant, w: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = panel::wrap_words(&q.text, w)
        .into_iter()
        .map(|l| Line::styled(l, th.bold(th.fg(theme::TEXT))))
        .collect();
    let yes = if th.colour {
        ratatui::style::Style::new()
            .fg(theme::STOP_TEXT)
            .bg(theme::FAULT.color())
            .add_modifier(ratatui::style::Modifier::BOLD)
    } else {
        th.bold(ratatui::style::Style::new().add_modifier(ratatui::style::Modifier::REVERSED))
    };
    lines.extend(panel::pack(
        vec![
            vec![
                Span::styled(" y ", yes),
                Span::styled(format!(" {}   ", q.yes), th.fg(theme::TEXT)),
            ],
            vec![
                Span::styled(" n ", th.bold(th.on(theme::TEXT, theme::BORDER))),
                Span::styled(
                    format!(" or any other key: {}   ", q.no),
                    th.fg(theme::TEXT),
                ),
            ],
            vec![Span::styled(
                format!("withdrawn in {} s", q.left_s(now)),
                th.dim(),
            )],
        ],
        w,
    ));
    lines
}

fn field_label(f: &Field) -> String {
    format!(
        "{} ({}): ",
        f.spec.label,
        crate::numbers::range_text(&f.spec)
    )
}

/// The field's rows at `w` columns: the label and the text, then the
/// refusal (word-wrapped) or the keys.
fn field_lines(f: &Field, th: &Theme, w: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        Span::styled(field_label(f), th.fg(theme::TEXT_2)),
        Span::styled(f.text.clone(), th.bold(th.fg(theme::TEXT))),
    ])];
    match &f.error {
        Some(e) => {
            for l in panel::wrap_words(&format!("refused, nothing sent: {e}"), w) {
                lines.push(Line::styled(l, th.bold(th.fg(theme::FAULT))));
            }
        }
        None => match &f.stale {
            Some(why) => {
                for l in panel::wrap_words(why, w) {
                    lines.push(Line::styled(l, th.bold(th.fg(theme::WARN))));
                }
            }
            None => lines.push(Line::styled("Enter sets · Esc leaves it", th.dim())),
        },
    }
    lines
}

fn draw_field(buf: &mut Buffer, r: Rect, f: &Field, th: &Theme) -> Position {
    buf.set_style(r, th.on(theme::TEXT, theme::SURFACE_2));
    let lw = field_label(f).chars().count() as u16;
    let lines = field_lines(f, th, r.width as usize);
    let skip = lines.len().saturating_sub(r.height as usize);
    Paragraph::new(lines[skip..].to_vec()).render(r, buf);
    let x = (r.x + lw + f.text.chars().count() as u16).min(r.right().saturating_sub(1));
    Position::new(x, r.y)
}
