// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Calibrate tab: Bed mesh (a half-block heat map with a cursor; zoomed,
//! the points table; measure, level Z, clear, home), Input shaper (the
//! shapers in force, the last resonance result as a braille plot with its
//! candidates; check, measure, apply), Probe (the eddy probe's calibration
//! session: start, accept, abort) and Heater models (each heater's control;
//! calibrate one). Starting anything that moves, heats or shakes asks first;
//! a long operation shows its progress in its panel and can be aborted (`x`,
//! or Ctrl-C from any tab). What the daemon does not serve is offered and
//! left to the daemon, whose refusal is shown.

use crate::ask::{Question, Target};
use crate::field::{Field, FieldUse};
use crate::numbers::{self, Empty, NumSpec, TARGET_MAX_UNKNOWN};
use crate::oper::{HALTS, MESH_LINE, Op, OpEnd, TILT_LINE};
use crate::panel::{
    Cx, Effect, KeyHint, KeyId, Panel, PanelId, Pick, Req, View, clean, dur, fit, num, pad, strong,
};
use crate::rules;
use crate::theme::{self, Theme};
use kiseki_api::{
    Call, EddyAcceptParams, ErrorCode, GcodeRunParams, HeaterCalibrateParams, HomeParams,
    MeshState, ResonanceApplyParams, ResonanceParams, ResonanceResult, Summary,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Chart, Dataset, GraphType, Paragraph, Widget, Wrap};

/// The Calibrate tab's panels, in focus order.
pub fn calibrate_tab() -> Vec<Box<dyn Panel>> {
    vec![
        Box::new(MeshPanel::default()),
        Box::new(ShaperPanel::default()),
        Box::new(ProbePanel),
        Box::new(ModelsPanel::default()),
    ]
}

fn why(cx: &Cx) -> rules::Reasons {
    rules::reasons(
        cx.blocked.as_deref(),
        cx.summary,
        cx.job().map(|j| j.state.as_str()),
    )
}

/// Why nothing long may start now: one long operation at a time (ours,
/// or the command the daemon runs).
pub fn busy_why(cx: &Cx) -> Option<String> {
    if let Some(o) = cx.op_running() {
        return Some(format!(
            "{} is running: one long operation at a time",
            clean(&o.what)
        ));
    }
    cx.queue_running()
        .map(|r| format!("{} is running", clean(r)))
}

/// Why a long operation that moves, heats or shakes cannot start: idle
/// only (not during a job), then one at a time.
fn start_why(cx: &Cx) -> Option<String> {
    why(cx).moves.or_else(|| busy_why(cx))
}

/// The axes not homed, as letters (`None`: no toolhead).
fn unhomed(cx: &Cx, axes: usize) -> Option<Vec<&'static str>> {
    let h = cx.toolhead()?.homed.to_array();
    Some(
        ["X", "Y", "Z"]
            .iter()
            .zip(h)
            .take(axes)
            .filter(|(_, h)| !*h)
            .map(|(a, _)| *a)
            .collect(),
    )
}

/// Why X, Y (and Z, `axes` 3) are not homed for `what`.
fn homed_why(cx: &Cx, axes: usize, what: &str) -> Option<String> {
    let Some(u) = unhomed(cx, axes) else {
        return Some("No toolhead: the printer serves none".into());
    };
    if u.is_empty() {
        return None;
    }
    let need = if axes == 3 { "X, Y and Z" } else { "X and Y" };
    Some(format!(
        "{} not homed: {what} needs {need} homed",
        u.join(", ")
    ))
}

/// The abort key of `panel`: listed only while an operation of the panel
/// runs ([`abort_why`] says when it is enabled).
fn abort_hint(cx: &Cx, panel: PanelId) -> Option<KeyHint> {
    let o = cx.op_running().filter(|o| o.panel == panel)?;
    Some(KeyHint::one('x', abort_label(o), abort_why(cx, o)))
}

/// An operation's name cut for a key label.
fn short_what(o: &Op) -> String {
    fit(&clean(&o.what), 24)
}

/// The abort's label for `o` (its `x` and the footer's Ctrl-C): it says
/// when the abort halts the machine; another client's (or ours whose
/// connection dropped, which may now be another client's) asks first.
pub fn abort_label(o: &Op) -> String {
    let halts = if o.abort_halts() { HALTS } else { "" };
    if o.ours() {
        format!("abort {}{halts}", short_what(o))
    } else if o.dropped {
        format!("abort… {} (may be another client's){halts}", short_what(o))
    } else {
        format!("abort… {} (another client's){halts}", short_what(o))
    }
}

/// Why ours (or ours whose connection dropped) takes no further abort:
/// one was answered already (one abort per operation: a later one could
/// end another client's command queued behind it, K-944).
fn answered_why(o: &Op) -> Option<String> {
    ((o.ours() || o.dropped) && o.abort_answered).then(|| {
        format!(
            "abort sent and answered: waiting for {} to end (if it runs on: Machine tab, abort)",
            clean(&o.what)
        )
    })
}

/// Why aborting `o` is off now: ours once an abort of it was answered;
/// during a job, or while the daemon runs no command, except for ours
/// while it is unanswered (its request may be on its way or waiting in
/// the queue: the abort may then find nothing to end, and says so).
pub fn abort_why(cx: &Cx, o: &Op) -> Option<String> {
    if let Some(w) = answered_why(o) {
        return Some(w);
    }
    let in_job = matches!(cx.summary, Some(Summary::Printing | Summary::Paused));
    if o.ours() && cx.queue_running().is_none() && !in_job {
        None
    } else {
        cx.machine_why().abort
    }
}

/// What aborting the running operation does (`x` in its panel, Ctrl-C on
/// any tab): refused with [`abort_why`]'s reason while that is off; ours
/// is aborted at once, without a question; another
/// client's, or ours while the daemon runs another command ahead of it
/// (`machine.abort` would end that one), asks first, naming the command
/// as another client's.
pub fn abort_effect(cx: &Cx) -> Effect {
    let Some(o) = cx.op_running() else {
        return Effect::None;
    };
    // Off: refused with the reason the footer and the panel show.
    if let Some(w) = abort_why(cx, o) {
        return Effect::Refuse(w);
    }
    let what = clean(&o.what);
    let running = cx.queue_running().map(str::to_string);
    let theirs = match (running, o.ours()) {
        (Some(r), true) if Some(r.as_str()) != o.method => r,
        (Some(r), false) => r,
        // Not reached ([`abort_why`] refuses it first).
        (None, false) => {
            return Effect::Refuse("the daemon shows no command running: nothing to abort".into());
        }
        (_, true) => {
            return Effect::Send {
                call: Call::MachineAbort,
                what: format!("abort: {what}"),
            };
        }
    };
    let cmd = clean(&theirs);
    let halts = if o.abort_halts() {
        " and halts the machine (recover and home after)"
    } else {
        ""
    };
    let text = if o.dropped {
        format!(
            "Abort whatever calibration is running? It may be another client's: the connection dropped during {what}, and the daemon runs {cmd}; machine.abort ends it{halts}."
        )
    } else if o.ours() {
        format!(
            "Abort {cmd}? Another client's command runs ahead of {what}, which has not started: machine.abort ends {cmd}, not {what}."
        )
    } else {
        format!(
            "Abort {what}? Another client started it (the daemon runs {cmd}); machine.abort ends it{halts}."
        )
    };
    let whose = if o.dropped {
        "may be another client's"
    } else {
        "another client's"
    };
    Effect::Ask(Question {
        panel: o.panel,
        key: 'x',
        text,
        yes: format!("abort {cmd} ({whose})"),
        no: "keep it running".into(),
        call: Req::Call(Call::MachineAbort),
        what: format!("abort: {cmd} ({whose})"),
        target: Target::Running(theirs),
        opened: cx.now,
    })
}

/// The operation of `panel` (running, or the last one, which stays until
/// the next starts).
fn op_of<'a>(cx: &'a Cx, panel: PanelId) -> Option<&'a Op> {
    cx.extra.op.as_ref().filter(|o| o.panel == panel)
}

/// An operation's rows: what, phase, elapsed; then its progress lines in
/// order (the newest last), or how it ended. At most `rows` rows.
pub fn op_lines(cx: &Cx, o: &Op, rows: usize, w: usize) -> Vec<Line<'static>> {
    let th = cx.th;
    if rows == 0 {
        return Vec::new();
    }
    let (mark, tok) = match &o.end {
        None if o.halted.is_some() => ("■", theme::FAULT),
        None if o.dropped && !o.seen_running => ("▶", theme::WARN),
        None => ("▶", theme::ACCENT),
        Some((_, OpEnd::Done(_))) => ("✓", theme::OK),
        Some((
            _,
            OpEnd::Failed {
                code: ErrorCode::Fault,
                ..
            },
        )) => ("■", theme::FAULT),
        Some(_) if o.halted.is_some() => ("■", theme::FAULT),
        Some((_, OpEnd::Failed { .. })) => ("■", theme::WARN),
        // Another client's: how it ended is not known here.
        Some((_, OpEnd::Ended)) => ("■", theme::TEXT_2),
    };
    let head = format!(
        "{} · {} · {}",
        clean(&o.what),
        o.phase(),
        dur(Some(o.elapsed(cx.now)))
    );
    let mut v = vec![Line::from(vec![
        Span::styled(format!("{mark} "), th.bold(th.fg(tok))),
        Span::styled(fit(&head, w.saturating_sub(2)), th.bold(th.fg(theme::TEXT))),
    ])];
    let body: Vec<(String, Style)> = match &o.end {
        None => {
            let mut b: Vec<(String, Style)> = o
                .lines
                .iter()
                .map(|l| (clean(l), th.fg(theme::TEXT_2)))
                .collect();
            if o.dropped && !o.seen_running {
                b.push((o.lost_text(), th.fg(theme::WARN)));
            } else if b.is_empty() {
                b.push(("no progress line yet".into(), th.dim()));
            }
            b
        }
        Some((_, OpEnd::Done(l))) => l.iter().map(|l| (clean(l), th.fg(theme::TEXT_2))).collect(),
        Some((_, OpEnd::Failed { why: w, .. })) => {
            vec![(clean(w), th.fg(theme::WARN))]
        }
        Some((_, OpEnd::Ended)) => o
            .lines
            .iter()
            .map(|l| (clean(l), th.fg(theme::TEXT_2)))
            .collect(),
    };
    // The halt the state showed, beside the answer's reason.
    let mut body = body;
    if let Some(h) = &o.halted {
        body.push((format!("machine halted: {}", clean(h)), th.fg(theme::FAULT)));
    }
    let room = rows - 1;
    let skip = body.len().saturating_sub(room);
    for (l, st) in body.into_iter().skip(skip) {
        v.push(Line::styled(fit(&format!("  {l}"), w), st));
    }
    v
}

/// Draw the operation of `panel` at the bottom of `area`, if any; the
/// area left above it.
fn draw_op(buf: &mut Buffer, area: Rect, cx: &Cx, panel: PanelId, view: View) -> Rect {
    let Some(o) = op_of(cx, panel) else {
        return area;
    };
    let want = if view == View::Zoomed { 14 } else { 5 };
    let rows = (area.height as usize / 2).clamp(1, want);
    let lines = op_lines(cx, o, rows, area.width as usize);
    let n = lines.len() as u16;
    let r = Rect::new(area.x, area.bottom() - n, area.width, n);
    Paragraph::new(lines).render(r, buf);
    Rect {
        height: area.height - n,
        ..area
    }
}

// ------------------------------------------------------------- Bed mesh

/// Rows and columns drawn at most: a larger mesh is cropped to its first
/// `GRID_MAX` points a side, each at its own coordinates (the daemon
/// measures at most 20 a side).
pub const GRID_MAX: usize = 100;

/// A mesh value beyond this (mm) is not a bed's shape: shown as invalid.
pub const MESH_ABSURD: f64 = 1000.0;

/// A mesh as drawn: its values checked, its coordinates, its figures.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid {
    /// Points along X.
    pub nx: usize,
    /// Points along Y.
    pub ny: usize,
    /// `z[j][i]`; `None`: missing, not finite or absurd.
    pub z: Vec<Vec<Option<f64>>>,
    /// X of each column, mm.
    pub xs: Vec<f64>,
    /// Y of each row, mm.
    pub ys: Vec<f64>,
    /// Lowest and highest valid value.
    pub lo: Option<f64>,
    /// Highest valid value.
    pub hi: Option<f64>,
    /// Mean of the valid values.
    pub mean: Option<f64>,
    /// Values that are not valid.
    pub bad: usize,
}

fn axis_at(lo: f64, hi: f64, n: usize, i: usize) -> f64 {
    if n <= 1 {
        lo
    } else {
        lo + (hi - lo) * i as f64 / (n - 1) as f64
    }
}

/// The mesh `m` as drawn.
pub fn grid(m: &MeshState) -> Grid {
    // The whole mesh's points a side give the coordinates; the first
    // GRID_MAX of them are kept.
    let all_y = m.z.len();
    let all_x = m.z.iter().map(Vec::len).max().unwrap_or(0);
    let ny = all_y.min(GRID_MAX);
    let nx = all_x.min(GRID_MAX);
    let mut bad = 0;
    let mut sum = 0.0;
    let mut n = 0usize;
    let (mut lo, mut hi): (Option<f64>, Option<f64>) = (None, None);
    let z: Vec<Vec<Option<f64>>> = (0..ny)
        .map(|j| {
            (0..nx)
                .map(|i| {
                    let v =
                        m.z.get(j)
                            .and_then(|r| r.get(i))
                            .copied()
                            .filter(|v| v.is_finite() && v.abs() < MESH_ABSURD);
                    match v {
                        Some(v) => {
                            sum += v;
                            n += 1;
                            lo = Some(lo.map_or(v, |l| l.min(v)));
                            hi = Some(hi.map_or(v, |h| h.max(v)));
                        }
                        None => bad += 1,
                    }
                    v
                })
                .collect()
        })
        .collect();
    Grid {
        nx,
        ny,
        xs: (0..nx)
            .map(|i| axis_at(m.min[0], m.max[0], all_x, i))
            .collect(),
        ys: (0..ny)
            .map(|j| axis_at(m.min[1], m.max[1], all_y, j))
            .collect(),
        z,
        lo,
        hi,
        mean: (n > 0).then(|| sum / n as f64),
        bad,
    }
}

impl Grid {
    /// The value at (`i`, `j`).
    pub fn at(&self, i: usize, j: usize) -> Option<f64> {
        self.z.get(j).and_then(|r| r.get(i)).copied().flatten()
    }

    /// Where `v` sits between the lowest and highest valid value, 0 to 1.
    pub fn t(&self, v: f64) -> f64 {
        match (self.lo, self.hi) {
            (Some(l), Some(h)) if h - l > 1e-12 => ((v - l) / (h - l)).clamp(0.0, 1.0),
            _ => 0.5,
        }
    }
}

/// The ramp colour at `t` (0 to 1) of the dark scheme: the five `ramp`
/// tokens interpolated ([`Theme::ramp`] for a theme's).
pub fn ramp(t: f64) -> Color {
    Theme::dark().ramp(t)
}

/// The shade of `t` without colour (one sample per cell): four visible
/// levels, the lowest value included (a blank cell would read as no data);
/// the legend is drawn from the same table.
pub fn shade(t: f64) -> &'static str {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.5
    };
    ["░", "▒", "▓", "█"][((t * 3.0).round() as usize).min(3)]
}

/// The heat map of `g` in `area`, seen from above (max Y at the top):
/// in colour `▀` per cell, the upper sample in its foreground and the
/// lower in its background (two samples per text row); without colour a
/// shade per cell. An invalid sample is the fault colour (`×` without
/// colour). The cursor's sample is marked `◆`. Returns the map's width.
pub fn heat(
    buf: &mut Buffer,
    area: Rect,
    g: &Grid,
    cur: Option<(usize, usize)>,
    th: &Theme,
) -> u16 {
    if g.nx == 0 || g.ny == 0 || area.width == 0 || area.height == 0 {
        return 0;
    }
    let w = area.width as usize;
    let mw = if w >= g.nx {
        g.nx * (w / g.nx).clamp(1, 6)
    } else {
        w
    };
    let cw = (mw / g.nx).max(1);
    // Pixels down: half rows in colour, rows without.
    let per = if th.colour && !th.ascii { 2 } else { 1 };
    let h = area.height as usize * per;
    let mh = if h >= g.ny {
        g.ny * (h / g.ny).clamp(1, cw.max(1) * per / 2 + usize::from(per == 1))
    } else {
        h
    };
    let sample = |px: usize, py: usize| -> (usize, usize) {
        let i = (px * g.nx / mw).min(g.nx - 1);
        let jt = (py * g.ny / mh).min(g.ny - 1);
        (i, g.ny - 1 - jt)
    };
    let colour_of = |s: (usize, usize)| match g.at(s.0, s.1) {
        Some(v) => th.ramp(g.t(v)),
        None => th.c(theme::FAULT),
    };
    let rows = mh.div_ceil(per);
    for r in 0..rows.min(area.height as usize) {
        for px in 0..mw {
            let Some(cell) = buf.cell_mut((area.x + px as u16, area.y + r as u16)) else {
                continue;
            };
            if th.colour && per == 1 {
                // ASCII in colour: one sample per cell, its colour the
                // cell's background (no half block to split it).
                let s = sample(px, r);
                let st = Style::new().bg(colour_of(s));
                cell.set_symbol(if g.at(s.0, s.1).is_some() { " " } else { "x" })
                    .set_style(st);
            } else if th.colour {
                let up = sample(px, r * 2);
                let st = if r * 2 + 1 < mh {
                    Style::new()
                        .fg(colour_of(up))
                        .bg(colour_of(sample(px, r * 2 + 1)))
                } else {
                    Style::new().fg(colour_of(up))
                };
                cell.set_symbol("▀").set_style(st);
            } else {
                let s = sample(px, r);
                let sym = g.at(s.0, s.1).map_or("×", |v| shade(g.t(v)));
                cell.set_symbol(sym).set_style(Style::new());
            }
        }
    }
    // The cursor: the middle of the pixels whose sample is its point (the
    // same mapping as the samples); when the map is sampled and no pixel
    // takes that point, the pixel nearest to it. Always inside the map.
    if let Some((ci, cj)) = cur.filter(|c| c.0 < g.nx && c.1 < g.ny) {
        let jt = g.ny - 1 - cj;
        let mid = |n: usize, len: usize, want: usize| -> usize {
            let of = |p: usize| (p * len / n).min(len - 1);
            let hit: Vec<usize> = (0..n).filter(|&p| of(p) == want).collect();
            match (hit.first(), hit.last()) {
                (Some(a), Some(b)) => (a + b) / 2,
                _ => (want * n / len).min(n - 1),
            }
        };
        let x = mid(mw, g.nx, ci);
        let rows_drawn = rows.min(area.height as usize).max(1);
        let y = (mid(mh, g.ny, jt) / per).min(rows_drawn - 1);
        if let Some(cell) = buf.cell_mut((area.x + x as u16, area.y + y as u16)) {
            let bg = g.at(ci, cj).map_or(th.c(theme::FAULT), |v| th.ramp(g.t(v)));
            let st = if th.colour {
                Style::new()
                    .fg(th.c(theme::BG))
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            };
            cell.set_symbol("◆").set_style(st);
        }
    }
    mw as u16
}

/// The cells [`heat`] draws the map of `g` in, within `area`.
pub fn heat_cells(area: Rect, g: &Grid, th: &Theme) -> Rect {
    if g.nx == 0 || g.ny == 0 || area.width == 0 || area.height == 0 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    let w = area.width as usize;
    let mw = if w >= g.nx {
        g.nx * (w / g.nx).clamp(1, 6)
    } else {
        w
    };
    let cw = (mw / g.nx).max(1);
    let per = if th.colour && !th.ascii { 2 } else { 1 };
    let h = area.height as usize * per;
    let mh = if h >= g.ny {
        g.ny * (h / g.ny).clamp(1, cw.max(1) * per / 2 + usize::from(per == 1))
    } else {
        h
    };
    let rows = mh.div_ceil(per).min(area.height as usize);
    Rect::new(area.x, area.y, mw as u16, rows as u16)
}

/// Ask for the heat map of `g` as an image over the cells [`heat`] drew
/// in `area` (graphics on): the same samples and cursor, the ramp
/// smooth.
pub fn heat_image(cx: &Cx, area: Rect, g: &Grid, cur: Option<(usize, usize)>) {
    if !cx.graphics() {
        return;
    }
    let th = cx.th;
    let rgb = |c: ratatui::style::Color| match c {
        ratatui::style::Color::Rgb(r, g, b) => (r, g, b),
        _ => (128, 128, 128),
    };
    let mut t = Vec::with_capacity(g.nx * g.ny);
    for j in 0..g.ny {
        for i in 0..g.nx {
            t.push(g.at(i, j).map(|v| g.t(v) as f32));
        }
    }
    let pic = crate::gfx::Picture::Heat {
        nx: g.nx,
        ny: g.ny,
        t,
        cur,
        ramp: (0..64).map(|k| rgb(th.ramp(f64::from(k) / 63.0))).collect(),
        fault: th.rgb(theme::FAULT),
        mark: (th.rgb(theme::TEXT), th.rgb(theme::BG)),
    };
    cx.want(crate::gfx::Slot::Mesh, heat_cells(area, g, th), pic);
}

/// The point the cursor is on, kept by its coordinates (by its row and
/// column when the mesh's corners are not numbers).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshCur {
    /// Column.
    pub i: usize,
    /// Row (Y index).
    pub j: usize,
    /// X, mm.
    pub x: f64,
    /// Y, mm.
    pub y: f64,
}

impl MeshCur {
    fn of(g: &Grid, i: usize, j: usize) -> MeshCur {
        MeshCur {
            i,
            j,
            x: g.xs.get(i).copied().unwrap_or(f64::NAN),
            y: g.ys.get(j).copied().unwrap_or(f64::NAN),
        }
    }

    /// Its point in `g` (`None`: no point there any more).
    pub fn find(&self, g: &Grid) -> Option<(usize, usize)> {
        if self.x.is_finite() && self.y.is_finite() {
            let i = g.xs.iter().position(|x| (x - self.x).abs() < 1e-6)?;
            let j = g.ys.iter().position(|y| (y - self.y).abs() < 1e-6)?;
            Some((i, j))
        } else {
            (self.i < g.nx && self.j < g.ny).then_some((self.i, self.j))
        }
    }
}

/// Bed mesh: the heat map with a cursor, the figures; zoomed, the points
/// table.
#[derive(Debug, Default)]
pub struct MeshPanel {
    /// The cursor (`None`: not placed yet).
    pub cur: Option<MeshCur>,
}

fn mm(v: Option<f64>) -> String {
    v.filter(|v| v.is_finite())
        .map_or("—".into(), |v| format!("{v:+.3}"))
}

fn pos(v: f64) -> String {
    num(Some(v), 1)
}

impl MeshPanel {
    fn grid(cx: &Cx) -> Option<Grid> {
        cx.mesh()
            .flatten()
            .map(grid)
            .filter(|g| g.nx > 0 && g.ny > 0)
    }

    fn picked(&self, g: &Grid) -> Option<(usize, usize)> {
        self.cur.and_then(|c| c.find(g))
    }

    fn readout(&self, g: &Grid) -> String {
        match (self.cur, self.picked(g)) {
            (_, Some((i, j))) => format!(
                "X {}  Y {}  {} mm",
                pos(g.xs[i]),
                pos(g.ys[j]),
                g.at(i, j).map_or("invalid".into(), |v| format!("{v:+.3}"))
            ),
            (Some(c), None) => format!(
                "the point at X {}, Y {} is not in this mesh: arrows pick",
                pos(c.x),
                pos(c.y)
            ),
            (None, None) => "arrows move the cursor".into(),
        }
    }

    fn side(&self, cx: &Cx, m: &MeshState, g: &Grid, view: View) -> Vec<Line<'static>> {
        let th = cx.th;
        let lab = |s: &str| Span::styled(format!("{s:<8}"), th.fg(theme::TEXT_3));
        let mut v = vec![
            Line::from(vec![
                lab("range"),
                Span::styled(
                    match (g.lo, g.hi) {
                        (Some(l), Some(h)) => format!("{} mm", num(Some(h - l), 3)),
                        _ => "—".into(),
                    },
                    strong(th),
                ),
            ]),
            Line::from(vec![lab("highest"), Span::raw(format!("{} mm", mm(g.hi)))]),
            Line::from(vec![lab("lowest"), Span::raw(format!("{} mm", mm(g.lo)))]),
            Line::from(vec![lab("mean"), Span::raw(format!("{} mm", mm(g.mean)))]),
            Line::from(vec![
                lab("points"),
                Span::raw(format!("{} × {}", g.nx, g.ny)),
            ]),
        ];
        if g.bad > 0 {
            v.push(Line::styled(
                format!("{} invalid value(s)", g.bad),
                th.fg(theme::FAULT),
            ));
        }
        v.push(if m.active {
            Line::styled("in force", th.fg(theme::OK))
        } else {
            Line::styled(
                "held, not in force: an axis is not homed",
                th.fg(theme::WARN),
            )
        });
        if view == View::Zoomed {
            v.push(Line::from(vec![
                lab("RMS"),
                Span::raw(format!(
                    "{} mm from plane",
                    num(Some(m.stats.rms_from_plane), 3)
                )),
            ]));
            v.push(Line::from(vec![
                lab("fade"),
                Span::raw(format!("Z {} to {} mm", pos(m.fade[0]), pos(m.fade[1]))),
            ]));
            v.push(Line::from(vec![
                lab("zero at"),
                Span::raw(format!(
                    "X {}, Y {} ({} mm)",
                    pos(m.reference[0]),
                    pos(m.reference[1]),
                    mm(Some(m.shift))
                )),
            ]));
        }
        v
    }

    /// The points table, a window around the cursor when it does not fit.
    fn table(&self, cx: &Cx, g: &Grid, area: Rect) -> Vec<Line<'static>> {
        let th = cx.th;
        let cw = 8;
        let fit_x = ((area.width as usize).saturating_sub(8) / cw)
            .max(1)
            .min(g.nx);
        let fit_y = (area.height as usize).saturating_sub(1).max(1).min(g.ny);
        let (ci, cj) = self.picked(g).unwrap_or((0, g.ny - 1));
        let x0 = ci.saturating_sub(fit_x / 2).min(g.nx - fit_x);
        let jt = g.ny - 1 - cj;
        let y0 = jt.saturating_sub(fit_y / 2).min(g.ny - fit_y);
        let mut head = vec![Span::styled(
            format!("{:>7} ", "Y \\ X"),
            th.fg(theme::TEXT_3),
        )];
        for i in x0..x0 + fit_x {
            head.push(Span::styled(
                format!("{:>7} ", fit(&pos(g.xs[i]), 7)),
                th.fg(theme::TEXT_3),
            ));
        }
        let mut v = vec![Line::from(head)];
        for jt in y0..y0 + fit_y {
            let j = g.ny - 1 - jt;
            let mut s = vec![Span::styled(
                format!("{:>7} ", fit(&pos(g.ys[j]), 7)),
                th.fg(theme::TEXT_3),
            )];
            for i in x0..x0 + fit_x {
                let on = Some((i, j)) == self.picked(g);
                let (t, st) = match g.at(i, j) {
                    Some(z) => (format!("{z:+.3}"), th.fg(theme::TEXT)),
                    None => ("bad".into(), th.fg(theme::FAULT)),
                };
                let st = if on {
                    th.bold(th.on(theme::TEXT, theme::ACCENT_SOFT))
                } else {
                    st
                };
                s.push(Span::styled(format!("{:>7}", fit(&t, 7)), st));
                s.push(Span::raw(" "));
            }
            v.push(Line::from(s));
        }
        v
    }

    fn mesh_why(cx: &Cx, what: &str, cap: &str) -> Option<String> {
        cx.cap_why(cap)
            .or_else(|| start_why(cx))
            .or_else(|| homed_why(cx, 3, what))
    }
}

impl Panel for MeshPanel {
    fn id(&self) -> PanelId {
        PanelId::Mesh
    }
    fn title(&self) -> &'static str {
        "Bed mesh"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["mesh", "toolhead", "machine", "daemon", "capabilities"]
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        16
    }
    fn note(&self, cx: &Cx, _view: View) -> Option<String> {
        let g = Self::grid(cx)?;
        Some(format!("{} × {} · measured — (K-897)", g.nx, g.ny))
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let area = draw_op(buf, area, cx, PanelId::Mesh, view);
        let msg = |buf: &mut Buffer, l: Vec<Line<'static>>| {
            Paragraph::new(l)
                .wrap(Wrap { trim: true })
                .render(area, buf);
        };
        let Some(held) = cx.mesh() else {
            return msg(
                buf,
                vec![Line::styled(
                    cx.blocked.as_deref().map_or(
                        "The bed mesh is not served: waiting for the daemon's values".into(),
                        |b| format!("Bed mesh: {b}"),
                    ),
                    th.dim(),
                )],
            );
        };
        let (Some(m), Some(g)) = (held, Self::grid(cx)) else {
            return msg(
                buf,
                vec![
                    Line::styled(
                        if held.is_some() {
                            "The mesh held has no points"
                        } else {
                            "No bed mesh held"
                        },
                        strong(th),
                    ),
                    Line::styled(
                        "m measures it: the toolhead probes the config's mesh points and the result is applied; until then moves are not corrected for the bed's shape.",
                        th.fg(theme::TEXT_2),
                    ),
                    Line::styled(
                        "What the config cannot do is shown beside its key; the daemon refuses it and says why.",
                        th.dim(),
                    ),
                ],
            );
        };
        if view == View::Zoomed {
            let side = self.side(cx, m, &g, view);
            let sh = side.len() as u16 + 1;
            let top = Rect {
                height: sh.min(area.height),
                ..area
            };
            Paragraph::new(side).render(top, buf);
            let rest = Rect {
                y: area.y + top.height,
                height: area.height - top.height,
                ..area
            };
            // The table, and the map beside it when there is room.
            let tw = (8 + 8 * g.nx) as u16;
            if area.width >= tw + 26 {
                let t = Rect { width: tw, ..rest };
                Paragraph::new(self.table(cx, &g, t)).render(t, buf);
                let m = Rect::new(
                    rest.x + tw + 2,
                    area.y,
                    area.width - tw - 2,
                    area.height.saturating_sub(1),
                );
                heat(buf, m, &g, self.picked(&g), th);
                heat_image(cx, m, &g, self.picked(&g));
            } else {
                Paragraph::new(self.table(cx, &g, rest)).render(rest, buf);
            }
            return;
        }
        // The map on the left, the figures on the right, the readout and
        // the corners below.
        let side_w = 26u16.min(area.width / 2);
        let map = Rect {
            width: area.width.saturating_sub(side_w + 1),
            height: area.height.saturating_sub(2),
            ..area
        };
        let mapw = heat(buf, map, &g, self.picked(&g), th);
        heat_image(cx, map, &g, self.picked(&g));
        let below = Rect::new(area.x, map.bottom(), area.width, area.height - map.height);
        let corners = format!(
            "X {} → {} · Y {} (bottom) → {}",
            pos(m.min[0]),
            pos(m.max[0]),
            pos(m.min[1]),
            pos(m.max[1])
        );
        Paragraph::new(vec![
            Line::styled(fit(&self.readout(&g), below.width as usize), strong(th)),
            Line::styled(fit(&corners, below.width as usize), th.fg(theme::TEXT_3)),
        ])
        .render(below, buf);
        let sx = area.x + mapw.max(map.width.min(mapw)) + 1;
        let side = Rect::new(
            sx.min(area.right()),
            area.y,
            area.right().saturating_sub(sx),
            map.height,
        );
        // The legend: the ramp from lowest to highest.
        let mut lines = vec![Line::from(vec![
            Span::styled(mm(g.lo), th.fg(theme::TEXT_3)),
            Span::raw(" "),
        ])];
        if let Some(l) = lines.last_mut() {
            let n = 10usize;
            for k in 0..n {
                let t = k as f64 / (n - 1) as f64;
                l.spans.push(if th.colour {
                    Span::styled("█", Style::new().fg(th.ramp(t)))
                } else {
                    Span::raw(shade(t))
                });
            }
            l.spans
                .push(Span::styled(format!(" {}", mm(g.hi)), th.fg(theme::TEXT_3)));
        }
        lines.push(Line::raw(""));
        lines.extend(self.side(cx, m, &g, view));
        Paragraph::new(lines).render(side, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let mut v = Vec::new();
        if Self::grid(cx).is_some() {
            v.push(KeyHint::many(
                &[KeyId::Left, KeyId::Right, KeyId::Up, KeyId::Down],
                "←→↑↓",
                "point",
                None,
            ));
        }
        v.push(KeyHint::one(
            'm',
            "measure…",
            Self::mesh_why(cx, "measuring", "bed_mesh"),
        ));
        v.push(KeyHint::one(
            'l',
            "level Z…",
            Self::mesh_why(cx, "levelling", "z_tilt"),
        ));
        let w = why(cx);
        v.push(KeyHint::one(
            'c',
            "clear",
            w.moves
                .clone()
                .or_else(|| busy_why(cx))
                .or_else(|| (cx.mesh().flatten().is_none()).then(|| "No mesh is held".to_string())),
        ));
        if unhomed(cx, 3).is_some_and(|u| !u.is_empty()) {
            v.push(KeyHint::one(
                'h',
                "home all",
                w.moves.or_else(|| busy_why(cx)),
            ));
        }
        v.extend(abort_hint(cx, PanelId::Mesh));
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Char('c' | 'h' | 'x'))
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        if self.cur.is_none()
            && let Some(g) = Self::grid(cx)
        {
            self.cur = Some(MeshCur::of(&g, g.nx / 2, g.ny / 2));
        }
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Left | KeyId::Right | KeyId::Up | KeyId::Down => {
                let Some(g) = Self::grid(cx) else {
                    return Effect::None;
                };
                let (i, j) = match (self.picked(&g), self.cur) {
                    (Some(p), _) => p,
                    // The point went: start again from where it was.
                    (None, Some(c)) => (c.i.min(g.nx - 1), c.j.min(g.ny - 1)),
                    (None, None) => (g.nx / 2, g.ny / 2),
                };
                let (i, j) = match key {
                    KeyId::Left => (i.saturating_sub(1), j),
                    KeyId::Right => ((i + 1).min(g.nx - 1), j),
                    KeyId::Up => (i, (j + 1).min(g.ny - 1)),
                    _ => (i, j.saturating_sub(1)),
                };
                self.cur = Some(MeshCur::of(&g, i, j));
                Effect::None
            }
            KeyId::Char('m') => {
                let pts = Self::grid(cx)
                    .map(|g| format!(" (the mesh held has {} × {})", g.nx, g.ny))
                    .unwrap_or_default();
                Effect::Ask(Question {
                    panel: PanelId::Mesh,
                    key: 'm',
                    text: format!(
                        "Measure the bed mesh? The toolhead moves over the whole bed and probes every point of the config's mesh{pts}; the new mesh replaces the one held. x or Ctrl-C stops it and halts the machine (recover and home after)."
                    ),
                    yes: "measure".into(),
                    no: "keep".into(),
                    call: Req::Call(Call::GcodeRun(GcodeRunParams {
                        line: MESH_LINE.into(),
                    })),
                    what: "measure the bed mesh".into(),
                    target: Target::Machine,
                    opened: cx.now,
                })
            }
            KeyId::Char('l') => Effect::Ask(Question {
                panel: PanelId::Mesh,
                key: 'l',
                text: "Level Z? The Z motors move to level the bed, each by its own correction, then Z is homed again. x or Ctrl-C stops it and halts the machine (recover and home after).".into(),
                yes: "level".into(),
                no: "keep".into(),
                call: Req::Call(Call::GcodeRun(GcodeRunParams {
                    line: TILT_LINE.into(),
                })),
                what: "level Z".into(),
                target: Target::Machine,
                opened: cx.now,
            }),
            KeyId::Char('c') => Effect::Send {
                call: Call::GcodeRun(GcodeRunParams {
                    line: "BED_MESH_CLEAR".into(),
                }),
                what: "clear the bed mesh".into(),
            },
            KeyId::Char('h') => Effect::Send {
                call: Call::MachineHome(HomeParams { axes: Vec::new() }),
                what: "home all axes".into(),
            },
            KeyId::Char('x') => abort_effect(cx),
            _ => Effect::None,
        }
    }
}

// --------------------------------------------------------- Input shaper

/// The axis's last result (`resonance.last`; a failed latest run keeps an
/// earlier result).
pub fn last_result<'a>(cx: &'a Cx, axis: &str) -> Option<&'a ResonanceResult> {
    let l = cx.extra.resonance.as_ref()?.as_ref().ok()?;
    match axis {
        "x" => l.x.result.as_ref(),
        "y" => l.y.result.as_ref(),
        _ => None,
    }
}

/// Input shaper: the shapers in force, the last result's plot and
/// candidates; check, measure, apply.
#[derive(Debug)]
pub struct ShaperPanel {
    /// The axis shown, `x` or `y`.
    pub axis: String,
    /// The candidate picked, by its shaper name.
    pub sel: Pick,
}

impl Default for ShaperPanel {
    fn default() -> ShaperPanel {
        ShaperPanel {
            axis: "x".into(),
            sel: Pick::default(),
        }
    }
}

/// A result's numbers made safe to plot: (frequency, gain) pairs of
/// finite values, the gain at least 0 and at most `PLOT_MAX`.
pub const PLOT_MAX: f64 = 1e9;

fn series(f: &[f64], g: &[f64]) -> Vec<(f64, f64)> {
    f.iter()
        .zip(g)
        .filter(|(f, g)| f.is_finite() && g.is_finite() && f.abs() < 1e6)
        .map(|(f, g)| (*f, g.clamp(0.0, PLOT_MAX)))
        .collect()
}

fn pct(v: f64) -> String {
    if v.is_finite() {
        format!("{:.1}%", (v * 100.0).clamp(-1e6, 1e6))
    } else {
        "—".into()
    }
}

impl ShaperPanel {
    fn names(r: Option<&ResonanceResult>) -> Vec<String> {
        r.map(|r| r.candidates.iter().map(|c| c.shaper.clone()).collect())
            .unwrap_or_default()
    }

    fn in_force(cx: &Cx, axis: &str) -> String {
        let s = cx.shaper().map(|s| if axis == "x" { &s.x } else { &s.y });
        match s.and_then(|s| s.kind.as_deref()) {
            None => "—".into(),
            Some("none") => "none".into(),
            Some(k) => format!(
                "{} {} Hz",
                clean(&k.to_uppercase()),
                num(s.and_then(|s| s.frequency), 1)
            ),
        }
    }

    fn uses(cx: &Cx, axis: &str, c: &kiseki_api::ResonanceCandidate) -> bool {
        let s = cx.shaper().map(|s| if axis == "x" { &s.x } else { &s.y });
        s.is_some_and(|s| {
            s.kind.as_deref() == Some(c.shaper.as_str())
                && s.frequency.is_some_and(|f| (f - c.frequency).abs() < 0.05)
        })
    }

    fn state_line(&self, cx: &Cx) -> String {
        let a = self.axis.to_uppercase();
        let Some(l) = cx.extra.resonance.as_ref() else {
            return format!("{a}: reading the last measurement…");
        };
        let l = match l {
            Err(e) => return format!("{a}: the last measurement could not be read: {}", clean(e)),
            Ok(l) => l,
        };
        let s = if self.axis == "x" { &l.x } else { &l.y };
        match (&s.result, &s.error, s.cleared) {
            (_, Some(e), _) => format!("{a}: the latest run gave no result: {}", clean(e)),
            (Some(r), None, _) => format!(
                "{a}: measured at {} on the daemon's clock, {}–{} Hz",
                dur(Some(r.t_s)),
                num(Some(r.check.band[0]), 0),
                num(Some(r.check.band[1]), 0)
            ),
            (None, None, true) => {
                format!("{a}: the measurement was cleared by a reload or a reconnect")
            }
            (None, None, false) => format!("{a}: no measurement since the daemon started"),
        }
    }

    /// The resonance plot; `image`: also asked for as an image (zoomed).
    fn plot(&self, buf: &mut Buffer, area: Rect, cx: &Cx, r: &ResonanceResult, image: bool) {
        let th = cx.th;
        let meas = series(&r.plot.frequency, &r.plot.gain);
        if meas.len() < 2 || area.height < 3 || area.width < 12 {
            Paragraph::new(Line::styled("no plot data", th.dim())).render(area, buf);
            return;
        }
        let idx = self
            .sel
            .idx(&Self::names(Some(r)))
            .unwrap_or(r.suggested.min(r.candidates.len().saturating_sub(1)));
        let shaped = r
            .plot
            .shaped
            .get(idx)
            .map(|s| series(&r.plot.frequency, s))
            .unwrap_or_default();
        let (mut f0, mut f1) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut top: f64 = 0.0;
        for (f, g) in meas.iter().chain(&shaped) {
            f0 = f0.min(*f);
            f1 = f1.max(*f);
            top = top.max(*g);
        }
        if f1 - f0 <= 0.0 {
            f1 = f0 + 1.0;
        }
        let top = if top > 0.0 { top * 1.05 } else { 1.0 };
        // The strongest resonance, marked by a dotted line.
        let peak: Vec<(f64, f64)> = r
            .modes
            .first()
            .map(|m| m.frequency)
            .filter(|f| f.is_finite() && *f >= f0 && *f <= f1)
            .map(|f| (0..24).map(|k| (f, top * k as f64 / 23.0)).collect())
            .unwrap_or_default();
        let mut sets = vec![
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Scatter)
                .style(th.fg(theme::TEXT_3))
                .data(&peak),
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(th.fg(theme::OK))
                .data(&shaped),
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(th.fg(theme::ACCENT))
                .data(&meas),
        ];
        if peak.is_empty() {
            sets.remove(0);
        }
        let mid = (f0 + f1) / 2.0;
        Chart::new(sets)
            .style(th.on(theme::TEXT, theme::SURFACE))
            .x_axis(
                Axis::default()
                    .bounds([f0, f1])
                    .labels(vec![
                        Span::styled(num(Some(f0), 0), th.dim()),
                        Span::styled(num(Some(mid), 0), th.dim()),
                        Span::styled(format!("{} Hz", num(Some(f1), 0)), th.dim()),
                    ])
                    .style(th.fg(theme::BORDER)),
            )
            .y_axis(
                Axis::default()
                    .bounds([0.0, top])
                    .style(th.fg(theme::BORDER)),
            )
            .render(area, buf);
        if image
            && cx.graphics()
            && let Some(p) = crate::gfx::plot_area(buf, area)
        {
            use crate::gfx::Series;
            let s = |tok, pts: &[(f64, f64)], dots| Series {
                rgb: th.rgb(tok),
                pts: pts.to_vec(),
                dots,
            };
            let pic = crate::gfx::Picture::Lines {
                bg: th.rgb(theme::SURFACE),
                x: (f0, f1),
                y: (0.0, top),
                series: vec![
                    s(theme::TEXT_3, &peak, true),
                    s(theme::OK, &shaped, false),
                    s(theme::ACCENT, &meas, false),
                ],
                // The X labels are at the axis's ends (no Y axis).
                ticks: crate::gfx::Ticks {
                    rgb: th.rgb(theme::BORDER),
                    x: vec![0.0, 1.0],
                    y: Vec::new(),
                },
            };
            cx.want(crate::gfx::Slot::Psd, p, pic);
        }
    }

    fn table(&self, cx: &Cx, r: &ResonanceResult, w: usize) -> Vec<Line<'static>> {
        let th = cx.th;
        let names = Self::names(Some(r));
        let sel = self.sel.idx(&names);
        let mut v = vec![Line::styled(
            fit(
                "    shaper  freq Hz   left   worst  length    corner  ★ suggested ● in use",
                w,
            ),
            th.fg(theme::TEXT_3),
        )];
        for (i, c) in r.candidates.iter().enumerate() {
            let on = Some(i) == sel;
            let mut tags = String::new();
            if i == r.suggested {
                tags.push_str(" ★");
            }
            if Self::uses(cx, &self.axis, c) {
                tags.push_str(" ●");
            }
            let row = format!(
                "{} {:<6} {:>8} {:>6} {:>7} {:>6} ms {:>6} mm{}",
                if on { "▸" } else { " " },
                fit(&clean(&c.shaper), 6),
                num(Some(c.frequency), 1),
                pct(c.remaining),
                pct(c.worst),
                num(Some(c.length_ms), 1),
                num(Some(c.corner_cut_mm), 3),
                tags
            );
            let st = if on {
                th.bold(th.on(theme::TEXT, theme::ACCENT_SOFT))
            } else if c.passes {
                th.fg(theme::TEXT)
            } else {
                th.fg(theme::TEXT_2)
            };
            v.push(Line::styled(fit(&row, w), st));
        }
        if r.candidates.is_empty() {
            v.push(Line::styled("  no candidates in this result", th.dim()));
        }
        if r.flagged {
            v.push(Line::styled(
                fit(
                    "  nothing passes the 10 % target: the least bad is suggested",
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        if r.unresolved {
            v.push(Line::styled(
                fit(
                    "  the resonances are poorly resolved: what is left is uncertain",
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        v
    }
}

impl Panel for ShaperPanel {
    fn id(&self) -> PanelId {
        PanelId::Shaper
    }
    fn title(&self) -> &'static str {
        "Input shaper"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["shaper", "daemon", "capabilities"]
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        16
    }
    fn note(&self, _cx: &Cx, _view: View) -> Option<String> {
        Some(format!("{} · ←→ axis", self.axis.to_uppercase()))
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let area = draw_op(buf, area, cx, PanelId::Shaper, view);
        let w = area.width as usize;
        let mut top = vec![
            Line::from(vec![
                Span::styled("in force  ", th.fg(theme::TEXT_3)),
                Span::styled(format!("X {}", Self::in_force(cx, "x")), strong(th)),
                Span::raw("  "),
                Span::styled(format!("Y {}", Self::in_force(cx, "y")), strong(th)),
            ]),
            Line::styled(fit(&self.state_line(cx), w), th.fg(theme::TEXT_2)),
        ];
        if let Some((a, c)) = &cx.extra.check
            && *a == self.axis
        {
            match c {
                Ok(l) => {
                    let n = if view == View::Zoomed { l.len() } else { 1 };
                    for l in l.iter().take(n) {
                        top.push(Line::styled(
                            fit(&format!("check: {}", clean(l)), w),
                            th.fg(theme::TEXT_3),
                        ));
                    }
                }
                Err(e) => top.push(Line::styled(
                    fit(&format!("check: {}", clean(e)), w),
                    th.fg(theme::WARN),
                )),
            }
        }
        let th_rows = top.len() as u16;
        Paragraph::new(top).render(
            Rect {
                height: th_rows.min(area.height),
                ..area
            },
            buf,
        );
        let rest = Rect {
            y: area.y + th_rows.min(area.height),
            height: area.height.saturating_sub(th_rows),
            ..area
        };
        let Some(r) = last_result(cx, &self.axis) else {
            Paragraph::new(vec![
                Line::raw(""),
                Line::styled(
                    "r measures this axis (about a minute, the toolhead shakes); k checks first and moves nothing.",
                    th.fg(theme::TEXT_2),
                ),
                Line::styled(
                    "What the config cannot do is shown beside its key; the daemon refuses it and says why.",
                    th.dim(),
                ),
            ])
            .wrap(Wrap { trim: true })
            .render(rest, buf);
            return;
        };
        let table = self.table(cx, r, w);
        let tn = (table.len() as u16).min(rest.height / 2 + 1);
        let plot_h = rest.height.saturating_sub(tn + 1);
        let legend = Line::from(vec![
            Span::styled("━ ", th.fg(theme::ACCENT)),
            Span::styled("measured  ", th.fg(theme::TEXT_2)),
            Span::styled("━ ", th.fg(theme::OK)),
            Span::styled("with the picked shaper  ", th.fg(theme::TEXT_2)),
            Span::styled("┊ ", th.fg(theme::TEXT_3)),
            Span::styled(
                format!("peak {} Hz", num(r.modes.first().map(|m| m.frequency), 1)),
                th.fg(theme::TEXT_2),
            ),
        ]);
        Paragraph::new(legend).render(
            Rect {
                height: 1.min(rest.height),
                ..rest
            },
            buf,
        );
        if plot_h > 0 {
            self.plot(
                buf,
                Rect::new(rest.x, rest.y + 1, rest.width, plot_h),
                cx,
                r,
                view == View::Zoomed,
            );
        }
        let ty = rest.y + 1 + plot_h;
        Paragraph::new(table).render(
            Rect::new(
                rest.x,
                ty.min(rest.bottom()),
                rest.width,
                rest.bottom().saturating_sub(ty),
            ),
            buf,
        );
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let r = last_result(cx, &self.axis);
        let names = Self::names(r);
        let mut v = vec![KeyHint::many(
            &[KeyId::Left, KeyId::Right],
            "←→",
            "axis",
            None,
        )];
        if names.len() > 1 {
            v.push(KeyHint::many(
                &[KeyId::Up, KeyId::Down],
                "↑↓",
                "shaper",
                None,
            ));
        }
        let w = why(cx);
        let cap = cx.cap_why(if self.axis == "x" {
            "resonance_x"
        } else {
            "resonance_y"
        });
        v.push(KeyHint::one(
            'k',
            "check",
            cap.clone()
                .or_else(|| w.heat.clone())
                .or_else(|| busy_why(cx)),
        ));
        v.push(KeyHint::one('r', "measure…", cap.or_else(|| start_why(cx))));
        let apply = w.moves.or_else(|| busy_why(cx)).or_else(|| match r {
            None => Some(format!(
                "No result for {}: measure it first",
                self.axis.to_uppercase()
            )),
            Some(_) if names.is_empty() => Some("The result has no candidates".into()),
            Some(_) if self.sel.idx(&names).is_none() => Some(format!(
                "{} is not a candidate of this result: pick one (↑↓)",
                clean(self.sel.name().unwrap_or("the picked shaper"))
            )),
            Some(_) => None,
        });
        v.push(KeyHint::one('a', "apply…", apply));
        v.extend(abort_hint(cx, PanelId::Shaper));
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Char('k' | 'x'))
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        let r = last_result(cx, &self.axis);
        if self.sel.name().is_none()
            && let Some(r) = r
            && let Some(c) = r.candidates.get(r.suggested).or(r.candidates.first())
        {
            self.sel = Pick(Some(c.shaper.clone()));
        }
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        let names = Self::names(last_result(cx, &self.axis));
        match key {
            KeyId::Left | KeyId::Right => {
                self.axis = if self.axis == "x" {
                    "y".into()
                } else {
                    "x".into()
                };
                self.sel = Pick::default();
                self.sync(cx, View::Basic);
            }
            KeyId::Up => self.sel.step(&names, -1),
            KeyId::Down => self.sel.step(&names, 1),
            KeyId::Char('k') => {
                return Effect::Send {
                    call: Call::ResonanceCheck(ResonanceParams {
                        axis: self.axis.clone(),
                        ..ResonanceParams::default()
                    }),
                    what: format!("check {}", self.axis.to_uppercase()),
                };
            }
            KeyId::Char('r') => {
                let a = self.axis.to_uppercase();
                return Effect::Ask(Question {
                    panel: PanelId::Shaper,
                    key: 'r',
                    text: format!(
                        "Measure the {a} axis's resonances? The toolhead shakes along {a} for about a minute; keep clear of it. x or Ctrl-C stops it."
                    ),
                    yes: format!("measure {a}"),
                    no: "keep still".into(),
                    call: Req::Call(Call::ResonanceMeasure(ResonanceParams {
                        axis: self.axis.clone(),
                        ..ResonanceParams::default()
                    })),
                    what: format!("measure {a} resonances"),
                    target: Target::Axis(self.axis.clone()),
                    opened: cx.now,
                });
            }
            KeyId::Char('a') => {
                let Some(r) = last_result(cx, &self.axis) else {
                    return Effect::None;
                };
                let Some(c) = self.sel.idx(&names).and_then(|i| r.candidates.get(i)) else {
                    return Effect::None;
                };
                let a = self.axis.to_uppercase();
                let s = clean(&c.shaper.to_uppercase());
                return Effect::Ask(Question {
                    panel: PanelId::Shaper,
                    key: 'a',
                    text: format!(
                        "Apply {s} at {} Hz to {a} now? It is in force until a restart or a config reload; it is not written to the config.",
                        num(Some(c.frequency), 1)
                    ),
                    yes: format!("apply {s}"),
                    no: "keep".into(),
                    call: Req::Call(Call::ResonanceApply(ResonanceApplyParams {
                        axis: self.axis.clone(),
                        shaper: Some(c.shaper.clone()),
                    })),
                    what: format!("apply {s} to {a}"),
                    target: Target::Candidate {
                        axis: self.axis.clone(),
                        shaper: c.shaper.clone(),
                        result: r.t_s.to_bits(),
                    },
                    opened: cx.now,
                });
            }
            KeyId::Char('x') => return abort_effect(cx),
            _ => {}
        }
        Effect::None
    }
}

// ----------------------------------------------------------------- Probe

/// Probe: the eddy probe's calibration and its session.
#[derive(Debug, Default)]
pub struct ProbePanel;

impl ProbePanel {
    fn base_why(cx: &Cx) -> Option<String> {
        let Some(e) = cx.eddy() else {
            return Some("No eddy probe in this config".into());
        };
        e.problem
            .as_ref()
            .map(|p| format!("The eddy probe is not working: {}", clean(p)))
    }
}

impl Panel for ProbePanel {
    fn id(&self) -> PanelId {
        PanelId::Probe
    }
    fn title(&self) -> &'static str {
        "Probe"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["calibration.eddy", "probes.", "capabilities"]
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        10
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let area = draw_op(buf, area, cx, PanelId::Probe, view);
        let w = area.width as usize;
        let lab = |s: &str| Span::styled(format!("{s:<12}"), th.fg(theme::TEXT_3));
        let row = |l: &str, v: String, st: Style| {
            Line::from(vec![
                lab(l),
                Span::styled(fit(&v, w.saturating_sub(12)), st),
            ])
        };
        let Some(e) = cx.eddy() else {
            Paragraph::new(vec![
                Line::styled("No eddy probe in this config.", th.fg(theme::TEXT_2)),
                Line::styled(
                    "A switch probe has no panel; probe-at is a console word.",
                    th.dim(),
                ),
            ])
            .wrap(Wrap { trim: true })
            .render(area, buf);
            return;
        };
        let mut v = vec![row(
            "probe",
            format!(
                "eddy{}",
                e.probe
                    .as_deref()
                    .map(|p| format!(" ({})", clean(p)))
                    .unwrap_or_default()
            ),
            strong(th),
        )];
        if let Some(p) = &e.problem {
            v.push(row("problem", clean(p), th.fg(theme::FAULT)));
        }
        v.push(match (&e.calibrated, &e.uncalibrated) {
            (Some(c), _) => row(
                "calibration",
                format!(
                    "{} points, {}–{} mm, RMS {} mm",
                    c.points,
                    num(Some(c.range_mm[0]), 1),
                    num(Some(c.range_mm[1]), 1),
                    num(Some(c.rms_mm), 4)
                ),
                th.fg(theme::OK),
            ),
            (None, Some(u)) => row(
                "calibration",
                format!("none: {}", clean(u)),
                th.fg(theme::WARN),
            ),
            (None, None) => row("calibration", "—".into(), th.dim()),
        });
        match (&e.session, &e.sweep) {
            (Some(s), Some(sw)) => {
                let f = if sw.total > 0 {
                    sw.index as f64 / sw.total as f64
                } else {
                    0.0
                };
                v.push(row(
                    "session",
                    format!(
                        "#{} sweeping {}/{} at Z {} mm ({:.0}%)",
                        s.id,
                        sw.index,
                        sw.total,
                        num(Some(sw.z), 3),
                        f.clamp(0.0, 1.0) * 100.0
                    ),
                    th.fg(theme::ACCENT),
                ));
            }
            (Some(s), None) => v.push(row(
                "session",
                format!("#{} {}", s.id, clean(&s.step)),
                th.fg(theme::ACCENT),
            )),
            (None, _) => v.push(row("session", "none".into(), th.fg(theme::TEXT_2))),
        }
        if let Some(r) = &e.last_reading {
            v.push(row("reading", clean(&r.text), th.fg(theme::TEXT_2)));
        }
        if let Some(r) = &e.last_result {
            v.push(row(
                "last result",
                clean(&r.message),
                th.fg(if r.ok { theme::OK } else { theme::WARN }),
            ));
        }
        if let Some(c) = &e.closed {
            v.push(row("closed", clean(c), th.fg(theme::TEXT_3)));
        }
        let hint = match &e.session {
            None => "e starts a session: the toolhead goes to the calibration X/Y (X and Y homed).",
            Some(s) if s.step == "open" => {
                "Lower the nozzle until it touches the bed (`/` force-move z=-0.05, repeated), then s sets that height as Z = 0; d ends the session."
            }
            Some(_) => "The probe sweeps Z through its range; x stops it.",
        };
        v.push(Line::raw(""));
        v.push(Line::styled(hint, th.fg(theme::TEXT_3)));
        Paragraph::new(v)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let base = Self::base_why(cx);
        let cap = cx.cap_why("eddy_calibration");
        let e = cx.eddy();
        let session = e.and_then(|e| e.session.as_ref());
        let mut v = vec![KeyHint::one(
            'e',
            "start…",
            cap.or_else(|| base.clone())
                .or_else(|| session.map(|_| "A calibration session is open".to_string()))
                .or_else(|| start_why(cx))
                .or_else(|| homed_why(cx, 2, "the calibration")),
        )];
        v.push(KeyHint::one(
            's',
            "set Z = 0 here…",
            base.clone().or_else(|| match session {
                None => Some("No calibration session is open: e starts one".into()),
                Some(s) if s.step != "open" => Some("The sweep runs".into()),
                // The sweep moves Z: idle only, one at a time.
                Some(_) => start_why(cx),
            }),
        ));
        match (
            cx.op_running().filter(|o| o.panel == PanelId::Probe),
            session,
        ) {
            (Some(_), _) => v.extend(abort_hint(cx, PanelId::Probe)),
            (None, Some(s)) => v.push(KeyHint::one(
                'd',
                "end the session (abort)",
                (s.step != "open").then(|| "The sweep runs: machine abort stops it".to_string()),
            )),
            (None, None) => {}
        }
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Char('x' | 'd'))
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Char('e') => Effect::Ask(Question {
                panel: PanelId::Probe,
                key: 'e',
                text: "Start the eddy probe calibration? The toolhead moves to the calibration X/Y; Z counts as not homed until the session ends.".into(),
                yes: "start".into(),
                no: "keep".into(),
                call: Req::Call(Call::EddyStart),
                what: "start the eddy calibration".into(),
                target: Target::Machine,
                opened: cx.now,
            }),
            KeyId::Char('s') => {
                let Some(s) = cx.eddy().and_then(|e| e.session.as_ref()) else {
                    return Effect::None;
                };
                Effect::Ask(Question {
                    panel: PanelId::Probe,
                    key: 's',
                    text: format!(
                        "Does the nozzle touch the bed (this height is Z = 0)? The probe then sweeps Z through its range and writes the calibration file (session #{}).",
                        s.id
                    ),
                    yes: "accept".into(),
                    no: "not yet".into(),
                    call: Req::Call(Call::EddyAccept(EddyAcceptParams { session: s.id })),
                    what: "eddy calibration sweep".into(),
                    target: Target::Eddy(s.id),
                    opened: cx.now,
                })
            }
            KeyId::Char('x') => abort_effect(cx),
            KeyId::Char('d') => Effect::Send {
                call: Call::EddyAbort,
                what: "abort the eddy session".into(),
            },
            _ => Effect::None,
        }
    }
}

// --------------------------------------------------------- Heater models

/// Heater models: each heater's control; calibrate one.
#[derive(Debug, Default)]
pub struct ModelsPanel {
    /// The heater picked, by name.
    pub sel: Pick,
}

/// The calibration target field of `heater`.
pub fn calibrate_spec(heater: &str, max: Option<f64>) -> NumSpec {
    NumSpec {
        label: format!("{heater} calibration target"),
        unit: "°C",
        min: 0.0,
        max: max.filter(|m| m.is_finite()).unwrap_or(TARGET_MAX_UNKNOWN),
        min_exclusive: true,
        signed: false,
        empty: Empty::Required,
    }
}

impl ModelsPanel {
    fn names<'a>(cx: &'a Cx) -> Vec<&'a str> {
        cx.heaters().iter().map(|(n, _)| *n).collect()
    }

    fn picked<'a>(&self, cx: &'a Cx) -> Option<(&'a str, &'a kiseki_api::objects::HeaterObj)> {
        cx.heaters().get(self.sel.idx(&Self::names(cx))?).copied()
    }
}

impl Panel for ModelsPanel {
    fn id(&self) -> PanelId {
        PanelId::Models
    }
    fn title(&self) -> &'static str {
        "Heater models"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["heaters."]
    }
    fn rows(&self, cx: &Cx) -> u16 {
        cx.heaters().len() as u16 + 4
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let area = draw_op(buf, area, cx, PanelId::Models, view);
        let w = area.width as usize;
        let hs = cx.heaters();
        let hot = cx.tool_heaters();
        let nw = hs
            .iter()
            .map(|(n, _)| crate::panel::width(&clean(n)))
            .max()
            .unwrap_or(0)
            .clamp(6, 16);
        let sel = self.sel.idx(&Self::names(cx));
        let mut v = Vec::new();
        if hs.is_empty() {
            v.push(Line::styled("no heaters", th.dim()));
        }
        if self.sel.gone(&Self::names(cx)) {
            v.push(Line::styled(
                fit(
                    &format!(
                        "{} is not listed any more: ↑↓ picks",
                        clean(self.sel.name().unwrap_or(""))
                    ),
                    w,
                ),
                th.fg(theme::WARN),
            ));
        }
        for (i, (name, h)) in hs.iter().enumerate() {
            let on = Some(i) == sel;
            let (kind, tok) = match h.control.as_deref() {
                Some("model") => ("model", theme::OK),
                Some("calibration") => ("calibrating", theme::WARN),
                Some("pid") => ("PID", theme::OK),
                Some("bang-bang") => ("bang-bang", theme::TEXT_2),
                Some(k) => (k, theme::TEXT_2),
                None => ("—", theme::TEXT_3),
            };
            let tokh = theme::heater_token(name, i, &hot);
            // While it calibrates the daemon drives the duty and its target
            // stays 0: the calibration's target is shown (ours; another
            // client's is not known here).
            let target = if h.control.as_deref() == Some("calibration") {
                cx.extra
                    .op
                    .as_ref()
                    .filter(|o| o.running())
                    .and_then(|o| o.heater.as_ref())
                    .filter(|(n, _)| n == name)
                    .map(|(_, t)| *t)
            } else {
                h.target
            };
            v.push(Line::from(vec![
                Span::styled(if on { "▸ " } else { "  " }, th.fg(theme::ACCENT)),
                Span::styled("■ ", th.fg(tokh)),
                Span::styled(
                    pad(&clean(name), nw + 1),
                    if on { strong(th) } else { th.fg(theme::TEXT) },
                ),
                Span::styled(format!("{:<12}", fit(&clean(kind), 11)), th.fg(tok)),
                Span::styled(
                    format!(
                        "{} / {} °C  max {}",
                        num(h.temp, 1),
                        num(target, 0),
                        num(h.max_target, 0)
                    ),
                    th.fg(theme::TEXT_3),
                ),
            ]));
        }
        v.push(Line::raw(""));
        v.push(Line::styled(
            "t calibrates the picked heater: it heats to the target typed and holds for several minutes; the result is the control \"model\" text for its config. When a model was made is not served.",
            th.fg(theme::TEXT_3),
        ));
        Paragraph::new(v)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let mut v = Vec::new();
        if cx.heaters().len() > 1 {
            v.push(KeyHint::many(
                &[KeyId::Up, KeyId::Down],
                "↑↓",
                "heater",
                None,
            ));
        }
        let w = match self.picked(cx) {
            None if self.sel.gone(&Self::names(cx)) => {
                Some("The picked heater is not listed any more: pick one (↑↓)".to_string())
            }
            None => Some("No heater".to_string()),
            Some(_) => start_why(cx),
        };
        v.push(KeyHint::one('t', "calibrate…", w));
        v.extend(abort_hint(cx, PanelId::Models));
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Char('x'))
    }

    fn sync(&mut self, cx: &Cx, _view: View) {
        self.sel.pin(&Self::names(cx));
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        let names = Self::names(cx);
        match key {
            KeyId::Up => self.sel.step(&names, -1),
            KeyId::Down => self.sel.step(&names, 1),
            KeyId::Char('t') => {
                if let Some((name, h)) = self.picked(cx) {
                    return Effect::Field(Field::new(
                        PanelId::Models,
                        calibrate_spec(&clean(name), h.max_target),
                        FieldUse::Calibrate(name.to_string()),
                        "",
                    ));
                }
            }
            KeyId::Char('x') => return abort_effect(cx),
            _ => {}
        }
        Effect::None
    }

    fn field(&mut self, what: &FieldUse, v: Option<f64>, cx: &Cx) -> Effect {
        let (FieldUse::Calibrate(h), Some(t)) = (what, v) else {
            return Effect::None;
        };
        let n = clean(h);
        Effect::Ask(Question {
            panel: PanelId::Models,
            key: 't',
            text: format!(
                "Calibrate {n} at {} °C? It heats to {} °C and holds there for several minutes (watched by its runaway check); x or Ctrl-C ends it with the heater off.",
                numbers::show(t),
                numbers::show(t)
            ),
            yes: "calibrate".into(),
            no: "keep".into(),
            call: Req::Call(Call::HeaterCalibrate(HeaterCalibrateParams {
                heater: h.clone(),
                target: t,
                fan: None,
                method: kiseki_api::HeaterCalibrateMethod::Model,
            })),
            what: format!("calibrate {n} at {} °C", numbers::show(t)),
            target: Target::Heater(h.clone()),
            opened: cx.now,
        })
    }
}
