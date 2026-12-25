// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Dashboard tab: its panels in three columns from 140 x 32, two from
//! 100 x 28, one at a time from 80 x 24 (smaller terminals get the shell's
//! compact view), focus with Tab and Shift-Tab, `z` zooms the focused panel
//! to its advanced form and Esc goes back. A key goes to the focused panel only when that panel's
//! table lists it ([`press`]); the question line and the number field are
//! drawn on the focused panel's last rows.

use crate::ask::Question;
use crate::field::{Field, FieldKind};
use crate::mouse::{Hit, Hits};
use crate::panel::{self, Cx, Effect, KeyHint, KeyId, Panel, PanelId, View};
use crate::panels;
use crate::shell::Tab;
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
/// One panel at a time, under a strip naming the tab's panels, from this
/// size (below it the shell's compact view).
pub const ONE: (u16, u16) = (80, 24);

/// How a tab's panels sit: bands from top to bottom, each a row of
/// columns. A hidden panel's share goes to the others of its column; a
/// band with no panel shown gives its share to the other bands.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrange {
    /// The bands, top to bottom.
    pub bands: Vec<Band>,
}

/// One band of an [`Arrange`]: grid columns of relative widths, and its
/// columns, each spanning one or more grid columns (so that the edges of
/// bands with the same widths line up).
#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    /// The band's relative height.
    pub height: u32,
    /// The grid columns' relative widths.
    pub widths: Vec<u32>,
    /// Each column: the grid columns it spans, and its panels (index,
    /// relative height).
    pub cols: Vec<(usize, Vec<(usize, u32)>)>,
}

/// A tab of panels: its panels, the focus and the zoom.
pub struct Dash {
    /// The tab.
    pub tab: Tab,
    /// In focus order (three-column order).
    pub panels: Vec<Box<dyn Panel>>,
    /// The focused panel.
    pub focus: usize,
    /// The focused panel fills the content area in its advanced form.
    pub zoom: bool,
    /// Panels drawn in their advanced form in the tab's layout too (the
    /// Tune tab's Live tune, the Machine tab's Machine).
    pub advanced: Vec<PanelId>,
    /// Which panels were shown at the last [`Dash::sync`] (focus skips
    /// the hidden ones).
    pub shown: Vec<bool>,
    /// One panel at a time at every size, in its full form (the Calibrate
    /// tab's tools): no zoom.
    pub single: bool,
    /// The tab was just opened: the next [`Dash::sync`] with objects shows
    /// the tool in which something runs or is open. After that only the
    /// user moves.
    pub opening: bool,
    /// The tool shown before it went from the list (its object left the
    /// state): shown again when it is back, unless a key moved first.
    left: Option<usize>,
    three: Arrange,
    two: Arrange,
}

impl Default for Dash {
    fn default() -> Dash {
        Dash::of(Tab::Dashboard)
    }
}

/// One band of columns of one grid column each.
fn arr(widths: &[u32], cols: &[&[(usize, u32)]]) -> Arrange {
    Arrange {
        bands: vec![band(
            1,
            widths,
            &cols.iter().map(|c| (1, *c)).collect::<Vec<_>>(),
        )],
    }
}

fn band(height: u32, widths: &[u32], cols: &[(usize, &[(usize, u32)])]) -> Band {
    Band {
        height,
        widths: widths.to_vec(),
        cols: cols.iter().map(|(s, c)| (*s, c.to_vec())).collect(),
    }
}

impl Dash {
    /// The panels of tab `t` (none for a tab without panels).
    pub fn of(t: Tab) -> Dash {
        let (panels, advanced, three, two) = match t {
            Tab::Tune => (
                panels::tune_tab(),
                vec![PanelId::Tune],
                arr(&[1, 1, 1], &[&[(0, 1), (1, 1)], &[(2, 1)], &[(3, 1)]]),
                arr(&[1, 1], &[&[(0, 1), (1, 1)], &[(2, 1), (3, 1)]]),
            ),
            Tab::Files => (
                panels::files_tab(),
                vec![],
                arr(&[3, 2, 2], &[&[(0, 1)], &[(1, 1)], &[(2, 1)]]),
                arr(&[1, 1], &[&[(0, 1)], &[(1, 3), (2, 2)]]),
            ),
            Tab::Machine => (
                panels::machine_tab(),
                vec![PanelId::Machine],
                arr(&[2, 1], &[&[(0, 1)], &[(1, 1)]]),
                arr(&[3, 2], &[&[(0, 1)], &[(1, 1)]]),
            ),
            Tab::Calibrate => (
                crate::calib::calibrate_tab(),
                vec![
                    PanelId::Models,
                    PanelId::Probe,
                    PanelId::LoadCell,
                    PanelId::Mesh,
                    PanelId::Shaper,
                ],
                // One tool at a time: never laid out in columns.
                arr(&[], &[]),
                arr(&[], &[]),
            ),
            Tab::Monitor => (
                crate::monitor::monitor_tab(),
                vec![],
                // Queue health and Toolhead speed left; Segment queues and
                // Heaters in the middle; Links and clocks and Events right.
                arr(
                    &[5, 4, 4],
                    &[&[(0, 1), (1, 1)], &[(2, 1), (3, 1)], &[(4, 1), (5, 1)]],
                ),
                arr(
                    &[1, 1],
                    &[&[(0, 1), (1, 1), (3, 1)], &[(2, 1), (4, 1), (5, 1)]],
                ),
            ),
            Tab::Dashboard => (
                panels::dashboard(),
                vec![],
                // A 3 x 3 grid: Job, Toolhead and Temperatures along the
                // top; Console the 2 x 2 below them (Objects under it, as
                // wide, while a print has objects); Live tune above
                // Machine on the right.
                Arrange {
                    bands: vec![
                        band(
                            1,
                            &[1, 1, 1],
                            &[(1, &[(0, 1)]), (1, &[(1, 1)]), (1, &[(2, 1)])],
                        ),
                        band(
                            2,
                            &[1, 1, 1],
                            &[(2, &[(3, 3), (4, 1)]), (1, &[(5, 1), (6, 1)])],
                        ),
                    ],
                },
                arr(
                    &[1, 1],
                    &[
                        &[(0, 1), (1, 1), (5, 1)],
                        &[(2, 45), (3, 30), (4, 30), (6, 25)],
                    ],
                ),
            ),
            _ => (Vec::new(), vec![], arr(&[], &[]), arr(&[], &[])),
        };
        let n = panels.len();
        Dash {
            tab: t,
            panels,
            focus: 0,
            zoom: false,
            advanced,
            shown: vec![true; n],
            single: t == Tab::Calibrate,
            opening: t == Tab::Calibrate,
            left: None,
            three,
            two,
        }
    }

    /// The panels are one at a time at a terminal of `term`.
    pub fn one_at_a_time(&self, term: (u16, u16)) -> bool {
        term.0 >= ONE.0 && term.1 >= ONE.1 && (self.single || !(term.0 >= TWO.0 && term.1 >= TWO.1))
    }

    /// The view of panel `i`: zoomed when it is focused and zoomed, or
    /// drawn advanced on this tab.
    pub fn view_of(&self, i: usize) -> View {
        let adv = self
            .panels
            .get(i)
            .is_some_and(|p| self.advanced.contains(&p.id()));
        if (self.zoom && i == self.focus) || adv {
            View::Zoomed
        } else {
            View::Basic
        }
    }

    /// The focused panel's view.
    pub fn view(&self) -> View {
        self.view_of(self.focus)
    }

    /// The view of the panel `id` (basic when it is not on this tab).
    pub fn view_of_id(&self, id: PanelId) -> View {
        self.panels
            .iter()
            .position(|p| p.id() == id)
            .map_or(View::Basic, |i| self.view_of(i))
    }

    /// The focused panel.
    pub fn focused(&self) -> Option<&dyn Panel> {
        self.panels.get(self.focus).map(|p| &**p)
    }

    /// The panel `id`.
    pub fn panel_mut(&mut self, id: PanelId) -> Option<&mut Box<dyn Panel>> {
        self.panels.iter_mut().find(|p| p.id() == id)
    }

    /// The panel `id`.
    pub fn panel(&self, id: PanelId) -> Option<&dyn Panel> {
        self.panels.iter().find(|p| p.id() == id).map(|p| &**p)
    }

    /// Focus the next (`+1`) or previous (`-1`) shown panel.
    pub fn step(&mut self, d: isize) {
        self.opening = false;
        self.left = None;
        let n = self.panels.len() as isize;
        let mut f = self.focus as isize;
        for _ in 0..n {
            f = (f + d).rem_euclid(n);
            if self.shown.get(f as usize).copied().unwrap_or(true) {
                self.focus = f as usize;
                return;
            }
        }
    }

    /// The focused panel's place among the shown ones (from 0).
    pub fn focus_rank(&self) -> usize {
        (0..self.focus)
            .filter(|i| self.shown.get(*i).copied().unwrap_or(true))
            .count()
    }

    /// Focus the panel `id`.
    pub fn focus_on(&mut self, id: PanelId) {
        self.opening = false;
        self.left = None;
        if let Some(i) = self.panels.iter().position(|p| p.id() == id) {
            self.focus = i;
        }
    }

    /// Note which panels are shown now; a hidden focused panel gives the
    /// focus to the next shown one (and its zoom ends).
    pub fn sync(&mut self, cx: &Cx) {
        for i in 0..self.panels.len() {
            let v = self.view_of(i);
            if let Some(p) = self.panels.get_mut(i) {
                p.sync(cx, v);
            }
        }
        self.shown = self.panels.iter().map(|p| p.shown(cx)).collect();
        // The tool that went from under the user is back.
        if let Some(i) = self.left.filter(|i| self.shown.get(*i) == Some(&true)) {
            self.focus = i;
            self.left = None;
        }
        if self.opening && self.single && cx.m.is_some() && cx.blocked.is_none() {
            self.opening = false;
            let open = cx.eddy_open().then_some(PanelId::Probe);
            if let Some(id) = cx.tool_running().or(open) {
                self.focus_on(id);
            }
        }
        if !self.shown.get(self.focus).copied().unwrap_or(true) {
            self.zoom = false;
            let (opening, left) = (self.opening, self.left.unwrap_or(self.focus));
            self.step(1);
            self.opening = opening;
            self.left = self.single.then_some(left);
        }
    }

    /// The panels' rectangles in `area` of a terminal of `term` columns
    /// and rows, by panel index (`None`: hidden); `None` when the terminal
    /// is too small for a layout this stage builds.
    pub fn layout(&self, area: Rect, term: (u16, u16), cx: &Cx) -> Option<Vec<Option<Rect>>> {
        let three = term.0 >= THREE.0 && term.1 >= THREE.1;
        let two = term.0 >= TWO.0 && term.1 >= TWO.1;
        let one = term.0 >= ONE.0 && term.1 >= ONE.1;
        if self.panels.is_empty() || !(three || two || one) {
            return None;
        }
        let shown: Vec<bool> = self.panels.iter().map(|p| p.shown(cx)).collect();
        let mut out = vec![None; self.panels.len()];
        if self.one_at_a_time(term) {
            // One panel at a time: the focused one under the strip that
            // names the tab's panels.
            if shown.get(self.focus).copied().unwrap_or(false)
                && let Some(o) = out.get_mut(self.focus)
            {
                *o = Some(Rect {
                    y: area.y.saturating_add(1).min(area.bottom()),
                    height: area.height.saturating_sub(1),
                    ..area
                });
            }
            return Some(out);
        }
        let a = if three { &self.three } else { &self.two };
        let is_shown = |i: usize| shown.get(i).copied().unwrap_or(false);
        let bands: Vec<&Band> = a
            .bands
            .iter()
            .filter(|b| {
                b.cols
                    .iter()
                    .any(|(_, c)| c.iter().any(|(i, _)| is_shown(*i)))
            })
            .collect();
        let bh: u32 = bands.iter().map(|b| b.height).sum();
        let band_rects =
            Layout::vertical(bands.iter().map(|b| Constraint::Ratio(b.height, bh.max(1))))
                .split(area);
        for (b, br) in bands.iter().zip(band_rects.iter()) {
            let tw: u32 = b.widths.iter().sum();
            let grid =
                Layout::horizontal(b.widths.iter().map(|w| Constraint::Ratio(*w, tw.max(1))))
                    .split(*br);
            let mut g = 0;
            for (span, col) in &b.cols {
                let cells = grid.get(g..(g + span).min(grid.len())).unwrap_or(&[]);
                g += span;
                let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
                    continue;
                };
                let c = first.union(*last);
                let vis: Vec<(usize, u32)> =
                    col.iter().copied().filter(|(i, _)| is_shown(*i)).collect();
                let th: u32 = vis.iter().map(|x| x.1).sum();
                let rows =
                    Layout::vertical(vis.iter().map(|(_, h)| Constraint::Ratio(*h, th.max(1))))
                        .split(c);
                for ((i, _), r) in vis.iter().zip(rows.iter()) {
                    if let Some(o) = out.get_mut(*i) {
                        *o = Some(*r);
                    }
                }
            }
        }
        Some(out)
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
/// its table lists it, and acts only when enabled. A hidden panel takes
/// no key.
pub fn press(d: &mut Dash, k: KeyId, cx: &Cx) -> Press {
    let view = d.view();
    let Some(p) = d.panels.get_mut(d.focus) else {
        return Press::NotListed;
    };
    if !p.shown(cx) {
        return Press::NotListed;
    }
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

/// What the Dashboard draws over its panels.
pub struct Over<'a> {
    /// The open question.
    pub question: Option<&'a Question>,
    /// The open number field.
    pub field: Option<&'a Field>,
    /// A refusal shown in a panel's title, until then.
    pub notes: &'a BTreeMap<PanelId, (String, Instant)>,
    /// The open console line: drawn in the Console panel's prompt row
    /// when the tab shows that panel.
    pub line: Option<&'a kiseki_cli::editor::Editor>,
}

/// Draw the Dashboard in `area`; where the cursor goes (a field, or the
/// open line), and the row the open line took in the Console panel.
pub fn draw(
    buf: &mut Buffer,
    area: Rect,
    d: &Dash,
    cx: &Cx,
    over: &Over,
    hits: &mut Hits,
) -> (Option<Position>, Option<Rect>) {
    let th = cx.th;
    let term = (buf.area.width, buf.area.height);
    let rects = d.layout(area, term, cx);
    if d.zoom
        && !d.single
        && rects.is_some()
        && let Some(p) = d.focused().filter(|p| p.shown(cx))
    {
        hits.add(area, Hit::Panel(d.tab, p.id()));
        return draw_panel(buf, area, p, cx, View::Zoomed, true, over);
    }
    let Some(rects) = rects else {
        too_small(buf, area, th, d.tab);
        return (None, None);
    };
    if d.one_at_a_time(term) && area.height > 0 {
        strip(buf, Rect { height: 1, ..area }, d, cx, hits);
    }
    let mut cur = None;
    let mut line = None;
    for (i, (p, r)) in d.panels.iter().zip(rects).enumerate() {
        let Some(r) = r else { continue };
        hits.add(r, Hit::Panel(d.tab, p.id()));
        let (c, l) = draw_panel(buf, r, &**p, cx, d.view_of(i), i == d.focus, over);
        cur = cur.or(c);
        line = line.or(l);
    }
    (cur, line)
}

/// The one-panel layout's strip: the tab's shown panels by name, the
/// focused one marked (`[Name]`, in the accent), Tab and Shift-Tab move.
fn strip(buf: &mut Buffer, r: Rect, d: &Dash, cx: &Cx, hits: &mut Hits) {
    let th = cx.th;
    buf.set_style(r, th.base());
    let mut x = r.x;
    let mut put = |buf: &mut Buffer, t: &str, st: ratatui::style::Style| -> Rect {
        let w = (panel::width(t) as u16).min(r.right().saturating_sub(x));
        let a = Rect::new(x, r.y, w, 1);
        if w > 0 {
            Paragraph::new(Span::styled(panel::fit(t, w as usize), st)).render(a, buf);
        }
        x = x.saturating_add(w);
        a
    };
    let shown: Vec<usize> = (0..d.panels.len())
        .filter(|i| d.shown.get(*i).copied().unwrap_or(true))
        .collect();
    let n = shown.len();
    let items: Vec<(usize, String)> = shown
        .iter()
        .filter_map(|i| {
            let p = d.panels.get(*i)?;
            // What runs or is open in a tool of the Calibrate tab.
            let mark = if !d.single {
                ""
            } else if cx.tool_running() == Some(p.id()) {
                "▶ "
            } else if p.id() == PanelId::Probe && cx.eddy_open() {
                "● "
            } else {
                ""
            };
            let t = if *i == d.focus {
                format!("[{mark}{}]", p.title())
            } else {
                format!(" {mark}{} ", p.title())
            };
            Some((*i, t))
        })
        .collect();
    // The names from the first one, or, when the focused one would not
    // fit, from the first that lets it fit whole (`<` says some are
    // left out on the left).
    let fits = |from: usize| -> bool {
        let w: usize = 1 + items
            .iter()
            .skip(from)
            .take_while(|(i, _)| *i != d.focus)
            .chain(items.iter().filter(|(i, _)| *i == d.focus))
            .map(|(_, t)| panel::width(t))
            .sum::<usize>();
        w <= r.width as usize
    };
    let first = (0..items.len()).find(|f| fits(*f)).unwrap_or(0);
    put(buf, if first > 0 { "<" } else { " " }, th.dim());
    for (i, t) in items.iter().skip(first) {
        let Some(p) = d.panels.get(*i) else { continue };
        let st = if *i == d.focus {
            let st = th.bold(th.on(theme::ACCENT_TEXT, theme::ACCENT_SOFT));
            if th.colour {
                st
            } else {
                st.add_modifier(ratatui::style::Modifier::REVERSED)
            }
        } else {
            th.fg(theme::TEXT_2)
        };
        let a = put(buf, t, st);
        if a.width > 0 {
            hits.add(a, Hit::Strip(d.tab, p.id()));
        }
    }
    let hint = format!("{}/{} · Tab moves ", d.focus_rank() + 1, n);
    let hw = hint.chars().count() as u16;
    if x + hw + 1 < r.right() {
        Paragraph::new(Span::styled(hint, th.dim()))
            .render(Rect::new(r.right() - hw, r.y, hw, 1), buf);
    }
}

fn too_small(buf: &mut Buffer, area: Rect, th: &Theme, tab: Tab) {
    let inner = panel::frame(buf, area, th, tab.names().0, None, false);
    Paragraph::new(vec![
        Line::raw(""),
        Line::styled(
            format!(
                "The {} needs a terminal of at least {} x {}.",
                if tab == Tab::Dashboard {
                    "Dashboard".to_string()
                } else {
                    format!("{} tab", tab.names().0)
                },
                ONE.0,
                ONE.1
            ),
            th.bold(th.fg(theme::TEXT)),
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

/// The mark in the title of a panel a running job locks.
const LOCKED: &str = "locked";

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
) -> (Option<Position>, Option<Rect>) {
    let th = cx.th;
    let id = p.id();
    let refusal = over
        .notes
        .get(&id)
        .filter(|(_, until)| cx.now < *until)
        .map(|(t, _)| t.clone());
    let note = refusal.clone().or_else(|| p.note(cx, view));
    let locked = crate::rules::locked(id, cx.summary);
    let title = if locked {
        format!("{} · {LOCKED}", p.title())
    } else {
        p.title().to_string()
    };
    let inner = panel::frame(buf, area, th, &title, note.as_deref(), focused);
    if locked {
        // The mark in the warning colour: after the corner, a space, the
        // title and " · ".
        let at = area.x + 2 + p.title().chars().count() as u16 + 3;
        let r = Rect::new(at, area.y, LOCKED.len() as u16, 1).intersection(area);
        buf.set_style(r, th.fg(theme::WARN));
    }
    if refusal.is_some() {
        // The refusal in the title, in the fault colour (cut as the frame
        // cut it; the full text is in the log).
        let shown = panel::fit_note(area.width, &title, note.as_deref());
        let w = shown.as_deref().map_or(0, |n| n.chars().count() as u16 + 2);
        let x = area.right().saturating_sub(w + 1);
        buf.set_style(Rect::new(x, area.y, w, 1), th.fg(theme::FAULT));
    }
    if inner.height == 0 || inner.width == 0 {
        return (None, None);
    }
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    // Any open question: one about an operation of another panel (Ctrl-C,
    // quit) is asked in the focused one.
    let q = over.question.filter(|_| focused);
    let f = over.field.filter(|f| f.panel == id && focused);
    let keys = p.keys(cx, view);
    let w = inner.width as usize;
    // Reasons take at most two rows in a basic panel, six zoomed.
    let max_why = if view == View::Zoomed { 6 } else { 2 };
    let bottom = if let Some(q) = q {
        question_lines(q, th, cx.now, w).len() as u16
    } else if let Some(f) = f {
        field_lines(f, th, w).0.len() as u16
    } else {
        panel::key_lines_max(&keys, th, focused, w, max_why).len() as u16
    };
    let bottom = bottom.min(inner.height.saturating_sub(1));
    let content = Rect {
        height: inner.height - bottom,
        ..inner
    };
    p.draw(buf, content, cx, view);
    // A Monitor panel dims its own stale data (the feed's, not the
    // session's).
    if cx.stale && !id.monitor() {
        buf.set_style(content, th.dim());
    }
    // The open console line takes the Console panel's prompt row.
    let mut line = None;
    if id == PanelId::Console
        && content.height > 0
        && let Some(ed) = over.line
    {
        let r = Rect::new(content.x, content.bottom() - 1, content.width, 1);
        line = Some((crate::shell::line_overlay(buf, th, ed, r), r));
    }
    let low = Rect::new(inner.x, inner.bottom() - bottom, inner.width, bottom);
    let cur = if let Some(q) = q {
        draw_question(buf, low, q, th, cx.now);
        None
    } else if let Some(f) = f {
        Some(draw_field(buf, low, f, th))
    } else {
        let lines = panel::key_lines_max(&keys, th, focused, w, max_why);
        let skip = lines.len().saturating_sub(low.height as usize);
        Paragraph::new(lines[skip..].to_vec()).render(low, buf);
        None
    };
    match line {
        Some((pos, r)) => (Some(pos), Some(r)),
        None => (cur, None),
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
    let yes = th.on_fault();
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
    match &f.kind {
        FieldKind::Number => format!(
            "{} ({}): ",
            f.spec.label,
            crate::numbers::range_text(&f.spec)
        ),
        FieldKind::Text { .. } => format!("{}: ", f.spec.label),
        FieldKind::Form { .. } => String::new(),
    }
}

/// The last columns of `t` that fit in `w` (a long path shows its end,
/// where the cursor is), with "…" first when cut.
fn tail(t: &str, w: usize) -> String {
    if panel::width(t) <= w {
        return t.to_string();
    }
    let mut out: Vec<char> = Vec::new();
    let mut used = 1;
    for c in t.chars().rev() {
        let cw = panel::width(c.encode_utf8(&mut [0; 4]));
        if used + cw > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    std::iter::once('…').chain(out.into_iter().rev()).collect()
}

/// A form row: the parameter, its kind and range or default, its value.
fn param_row(
    p: &kiseki_api::MacroParamInfo,
    v: &str,
    on: bool,
    th: &Theme,
    w: usize,
) -> Line<'static> {
    let mut about = p.ty.clone();
    if p.required {
        about += ", required";
    } else if let Some(d) = &p.default {
        about += &format!(", default {d}");
    }
    if p.ty == "number" {
        let spec = crate::macros::macro_spec(p);
        about += &format!(", {}", crate::numbers::range_text(&spec));
    }
    let name = panel::show(&p.name, 14);
    let head = format!("{} {:<14} ", if on { "▸" } else { " " }, name);
    let hw = panel::width(&head);
    let room = w.saturating_sub(hw);
    let val = if on {
        tail(v, room.saturating_sub(1))
    } else {
        panel::fit(v, room)
    };
    let mut spans = vec![
        Span::styled(
            head,
            if on {
                th.bold(th.fg(theme::ACCENT_TEXT))
            } else {
                th.fg(theme::TEXT_2)
            },
        ),
        Span::styled(val.clone(), th.bold(th.fg(theme::TEXT))),
    ];
    if v.is_empty() {
        spans.push(Span::styled(panel::show(&about, room), th.dim()));
    }
    Line::from(spans)
}

/// The field's rows at `w` columns (the label and the text; a form: its
/// heading and a row per parameter), then the refusal (word-wrapped), the
/// stale note or the keys; and where the cursor goes (row, column).
fn field_lines(f: &Field, th: &Theme, w: usize) -> (Vec<Line<'static>>, (usize, usize)) {
    let mut lines = Vec::new();
    let mut cur = (0, 0);
    match &f.kind {
        FieldKind::Form { m, .. } => {
            lines.push(Line::styled(
                panel::show(&format!("run {} with:", m.name), w),
                th.bold(th.fg(theme::TEXT)),
            ));
            for (i, (p, v)) in f.rows().into_iter().enumerate() {
                let on = i == f.cur();
                lines.push(param_row(p, v, on, th, w));
                if on {
                    let name_w = 2 + 15;
                    let room = w.saturating_sub(name_w + 1);
                    cur = (lines.len() - 1, name_w + panel::width(&tail(v, room)));
                    if let Some(d) = &p.description {
                        lines.push(Line::styled(
                            format!("    {}", panel::show(d, w.saturating_sub(4))),
                            th.dim(),
                        ));
                    }
                }
            }
        }
        _ => {
            let label = field_label(f);
            let lw = panel::width(&label);
            let shown = tail(&f.text, w.saturating_sub(lw + 1));
            cur = (0, lw + panel::width(&shown));
            lines.push(Line::from(vec![
                Span::styled(label, th.fg(theme::TEXT_2)),
                Span::styled(shown, th.bold(th.fg(theme::TEXT))),
            ]));
        }
    }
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
            None => lines.push(Line::styled(
                match &f.kind {
                    FieldKind::Form { .. } => {
                        "↑↓ parameter · empty: its default · Enter runs · Esc leaves it"
                    }
                    FieldKind::Text { live: true, .. } => {
                        "filters as you type · Enter keeps it · Esc clears it"
                    }
                    FieldKind::Text { .. } => "Enter sends · Esc leaves it",
                    FieldKind::Number => "Enter sets · Esc leaves it",
                },
                th.dim(),
            )),
        },
    }
    (lines, cur)
}

fn draw_field(buf: &mut Buffer, r: Rect, f: &Field, th: &Theme) -> Position {
    buf.set_style(r, th.on(theme::TEXT, theme::SURFACE_2));
    let (lines, (cy, cx)) = field_lines(f, th, r.width as usize);
    // The rows that do not fit: from the top, but never the edited one.
    let skip = lines.len().saturating_sub(r.height as usize).min(cy);
    Paragraph::new(lines[skip..].to_vec()).render(r, buf);
    let x = (r.x as usize + cx).min(r.right().saturating_sub(1) as usize) as u16;
    let y = (r.y as usize + cy - skip).min(r.bottom().saturating_sub(1) as usize) as u16;
    Position::new(x, y)
}
