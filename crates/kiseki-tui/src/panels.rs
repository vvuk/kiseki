// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Dashboard's panels (docs/proposals/tui-proposal.md section 6.4):
//! Job, Temperatures, Toolhead, Live tune, Console and Machine, each with
//! its basic and zoomed form and its key table (the enable rules of
//! [`crate::rules`]). What the daemon does not serve is said, not made up.

use crate::ask::{Question, Target};
use crate::field::{Field, FieldUse};
use crate::numbers::{
    self, FACTOR_MAX, FACTOR_MIN, FACTOR_STEP, JOG_STEPS, Z_STEPS, factor_spec, fan_spec,
    jog_step_spec, target_spec,
};
use crate::panel::{
    Cx, Effect, KeyHint, KeyId, Panel, PanelId, Req, View, dur, kv, num, show, strong,
};
use crate::rules::{self, all_off_blocked, jog_why};
use crate::theme::{self, Theme, Token};
use kiseki_api::objects::Object;
use kiseki_api::{
    Call, FactorsParams, FanSetParams, GcodeOffsetParams, HeaterSetTargetParams, HomeParams,
    JogParams,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Color;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Points, Rectangle};
use ratatui::widgets::{Axis, Chart, Dataset, GraphType, Paragraph, Widget, Wrap};
use std::time::Duration;

/// A token as a colour for the canvas and the chart (none without
/// colour).
fn col(th: &Theme, t: Token) -> Color {
    if th.colour { th.c(t) } else { Color::Reset }
}

/// The reasons for the panels from `cx` (the rules of `controls.ts`).
fn why(cx: &Cx) -> rules::Reasons {
    rules::reasons(
        cx.blocked.as_deref(),
        cx.summary,
        cx.job().map(|j| j.state.as_str()),
    )
}

/// The bar of `f` (0..1) in `w` cells, `█` with eighths at its edge.
fn bar(th: &Theme, f: f64, w: usize, tok: Token) -> Vec<Span<'static>> {
    let s = crate::console_tab::bar(f, w);
    let full: String = s.chars().filter(|c| *c != '░').collect();
    let rest: String = s.chars().filter(|c| *c == '░').collect();
    vec![
        Span::styled(full, th.fg(tok)),
        Span::styled(rest, th.fg(theme::SURFACE_2)),
    ]
}

// ------------------------------------------------------------------- Job

/// The job: file, bar with a plain percentage, times, layer, factors;
/// pause, resume, cancel (asks).
#[derive(Debug, Default)]
pub struct JobPanel;

impl Panel for JobPanel {
    fn id(&self) -> PanelId {
        PanelId::Job
    }
    fn title(&self) -> &'static str {
        "Job"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["job", "last_job", "factors"]
    }
    fn note(&self, cx: &Cx, _view: View) -> Option<String> {
        // The job's state is on its first row.
        cx.job().is_none().then(|| "no job".into())
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        5
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let w = area.width as usize;
        let mut v: Vec<Line> = Vec::new();
        let factors = cx.m.and_then(|m| m.factors());
        let fl = factors.map_or(String::new(), |f| {
            format!("speed {:.0}%  flow {:.0}%", f.speed, f.flow)
        });
        match cx.job() {
            Some(j) => {
                let st = match j.state.as_str() {
                    "running" => th.bold(th.fg(theme::BUSY)),
                    "paused" | "pausing" => th.bold(th.fg(theme::WARN)),
                    "failed" | "cancelling" => th.bold(th.fg(theme::FAULT)),
                    _ => strong(th),
                };
                let name = j.name.clone().unwrap_or_default();
                let pad = w.saturating_sub(name.chars().count() + j.state.chars().count());
                v.push(Line::from(vec![
                    Span::styled(name, strong(th)),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(j.state.clone(), st),
                ]));
                // U6: the bar and a plain percentage, no giant digits.
                let p = j.progress.unwrap_or(0.0).clamp(0.0, 1.0);
                let pct = format!(" {:>3.0}%", (p * 100.0).floor());
                let mut b = bar(th, p, w.saturating_sub(pct.len()), theme::ACCENT);
                b.push(Span::styled(pct, th.bold(th.fg(theme::ACCENT))));
                v.push(Line::from(b));
                v.push(Line::from(vec![
                    Span::styled("elapsed ", th.fg(theme::TEXT_3)),
                    Span::styled(format!("{:<10}", dur(j.elapsed_s)), th.fg(theme::TEXT_2)),
                    Span::styled("remaining ", th.fg(theme::TEXT_3)),
                    Span::styled(dur(j.remaining_s), strong(th)),
                ]));
                let mut l = vec![];
                if let Some(layer) = j.layer {
                    l.push(Span::styled("layer ", th.fg(theme::TEXT_3)));
                    l.push(Span::styled(format!("{layer}  "), th.fg(theme::TEXT_2)));
                }
                if let Some(z) = j.z_mm {
                    l.push(Span::styled("Z ", th.fg(theme::TEXT_3)));
                    l.push(Span::styled(format!("{z:.2}  "), th.fg(theme::TEXT_2)));
                }
                l.push(Span::styled(
                    match (j.line, j.total_lines) {
                        (Some(a), Some(t)) => format!("line {a} of {t}"),
                        (Some(a), None) => format!("line {a}"),
                        _ => String::new(),
                    },
                    th.fg(theme::TEXT_3),
                ));
                v.push(Line::from(l));
                let mut last = vec![Span::styled(fl, th.fg(theme::TEXT_3))];
                if let Some(wt) = &j.waiting {
                    last.push(Span::styled(format!("  waiting: {wt}"), th.fg(theme::WARN)));
                }
                v.push(Line::from(last));
                if view == View::Zoomed {
                    v.push(Line::raw(""));
                    v.push(kv(
                        th,
                        "bytes",
                        11,
                        vec![Span::raw(match (j.bytes, j.total_bytes) {
                            (Some(b), Some(t)) => format!("{b} of {t}"),
                            (Some(b), None) => b.to_string(),
                            _ => "—".into(),
                        })],
                    ));
                    v.push(kv(
                        th,
                        "read line",
                        11,
                        vec![Span::raw(j.read_line.map_or("—".into(), |x| x.to_string()))],
                    ));
                    v.push(kv(th, "paused", 11, vec![Span::raw(dur(j.paused_s))]));
                    if let Some(r) = &j.reason {
                        v.push(kv(
                            th,
                            "reason",
                            11,
                            vec![Span::styled(r.clone(), th.fg(theme::FAULT))],
                        ));
                    }
                    v.push(kv(
                        th,
                        "objects",
                        11,
                        vec![Span::raw(format!(
                            "{} named, {} excluded{}",
                            j.object_count.unwrap_or(0),
                            j.excluded_objects.as_ref().map_or(0, Vec::len),
                            j.current_object
                                .as_ref()
                                .map_or(String::new(), |o| format!(", printing {o}"))
                        ))],
                    ));
                    v.push(Line::styled(
                        "The running job's heater holds and output are not served (K-900); they \
                         show in the last job's report once it ends.",
                        th.dim(),
                    ));
                }
            }
            None => {
                v.push(Line::styled("no job", th.dim()));
                if let Some(s) =
                    cx.m.and_then(|m| m.last_job())
                        .and_then(|l| l.status.as_ref())
                {
                    v.push(kv(
                        th,
                        "last",
                        6,
                        vec![
                            Span::styled(s.name.clone(), th.fg(theme::TEXT_2)),
                            Span::styled(
                                format!("  {} after {}", s.state, dur(Some(s.elapsed_s))),
                                th.dim(),
                            ),
                        ],
                    ));
                }
                if !fl.is_empty() {
                    v.push(Line::styled(fl, th.fg(theme::TEXT_3)));
                }
                // Short enough for one row at 100 x 28 (a cut hint would
                // lose its FILE).
                v.push(Line::styled("start a print: `/print FILE`", th.dim()));
                if view == View::Zoomed {
                    last_report(&mut v, cx);
                }
            }
        }
        Paragraph::new(v)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let r = why(cx);
        vec![
            KeyHint::one('p', "pause", r.pause),
            KeyHint::one('r', "resume", r.resume),
            KeyHint::one('c', "cancel…", r.cancel),
        ]
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Char('p') => Effect::Send {
                call: Call::JobPause,
                what: "pause the job".into(),
            },
            KeyId::Char('r') => Effect::Send {
                call: Call::JobResume,
                what: "resume the job".into(),
            },
            KeyId::Char('c') => {
                let Some(j) = cx.job() else {
                    return Effect::None;
                };
                let name = j.name.clone().unwrap_or_else(|| "the job".into());
                Effect::Ask(Question {
                    panel: PanelId::Job,
                    key: 'c',
                    text: format!("Cancel {name}? Heaters go off; it cannot be resumed."),
                    yes: "cancel the job".into(),
                    no: "keep printing".into(),
                    call: Req::Call(Call::JobCancel),
                    what: format!("cancel {name}"),
                    target: Target::Job(job_key(cx).unwrap_or_default()),
                    opened: cx.now,
                })
            }
            _ => Effect::None,
        }
    }
}

/// What identifies the running job (its id, else its name).
pub fn job_key(cx: &Cx) -> Option<String> {
    let j = cx.job()?;
    j.id.clone().or_else(|| j.name.clone())
}

fn last_report(v: &mut Vec<Line<'static>>, cx: &Cx) {
    let th = cx.th;
    let Some(l) = cx.m.and_then(|m| m.last_job()) else {
        return;
    };
    v.push(Line::raw(""));
    v.push(Line::styled("the last job's report", strong(th)));
    if let Some(hs) = &l.heaters {
        for h in hs {
            v.push(kv(
                th,
                &h.name,
                11,
                vec![Span::raw(format!(
                    "held {} to {} at target {}",
                    num(h.min, 1),
                    num(h.max, 1),
                    num(h.target, 0)
                ))],
            ));
        }
    }
    if let Some(out) = &l.output {
        for o in out.iter().rev().take(6).rev() {
            v.push(Line::styled(o.clone(), th.fg(theme::TEXT_2)));
        }
    }
}

// ----------------------------------------------------------- Temperatures

/// The chart spans of the zoomed view.
pub const SPANS: [Duration; 3] = [
    Duration::from_secs(5 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(30 * 60),
];

/// Heaters and sensors now, a power bar, and the braille chart of what
/// the TUI has seen; set a target (a number field), all heaters off
/// (asks).
#[derive(Debug, Default)]
pub struct TempsPanel {
    /// The heater picked (↑↓).
    pub sel: usize,
    /// The zoomed chart's span (index into [`SPANS`]).
    pub span: usize,
}

impl TempsPanel {
    fn picked<'a>(&self, cx: &'a Cx) -> Option<(&'a str, &'a kiseki_api::objects::HeaterObj)> {
        let hs = cx.heaters();
        let i = self.sel.min(hs.len().saturating_sub(1));
        hs.get(i).copied()
    }

    /// The header and the heater and sensor rows at `w` columns, at most
    /// `rows` rows in all: when they do not fit, a window that holds the
    /// picked heater and a last row saying how many more there are.
    fn rows_lines(
        &self,
        cx: &Cx,
        w: usize,
        focused_marks: bool,
        rows: usize,
    ) -> Vec<Line<'static>> {
        let th = cx.th;
        let hs = cx.heaters();
        let ss = cx.sensors();
        let hot = cx.tool_heaters();
        // The name column: wide enough for the longest name when the panel
        // is, at least 8; a name cut keeps its end, so that names alike
        // (`extruder-1`, `extruder-2`) stay apart.
        let longest = hs
            .iter()
            .map(|(n, _)| n.chars().count())
            .chain(ss.iter().map(|(n, _)| n.chars().count()))
            .max()
            .unwrap_or(0);
        let nw = longest.clamp(8, w.saturating_sub(1 + 2 + 7 + 10 + 5 + 6).max(8));
        let mut v = vec![Line::styled(
            format!("  {:<nw$}{:>7}  {:>6}  power", "heater", "now", "target"),
            th.fg(theme::TEXT_3),
        )];
        let pw = w.saturating_sub(1 + 2 + nw + 7 + 10 + 5).max(4);
        let sel = self.sel.min(hs.len().saturating_sub(1));
        let mut all: Vec<Line<'static>> = Vec::new();
        for (i, (name, h)) in hs.iter().enumerate() {
            let tok = theme::heater_token(name, i, &hot);
            let mark = if focused_marks && i == sel {
                "▸"
            } else {
                " "
            };
            let duty = h.duty.unwrap_or(0.0).clamp(0.0, 1.0);
            let mut s = vec![
                Span::styled(mark, th.fg(theme::ACCENT)),
                Span::styled("■ ", th.fg(tok)),
                Span::styled(format!("{:<nw$}", cut_mid(name, nw)), th.fg(theme::TEXT)),
                Span::styled(format!("{:>6}°", num(h.temp, 1)), th.bold(th.fg(tok))),
                Span::styled(
                    format!("  {:>5}°  ", num(h.target, 0)),
                    th.fg(theme::TEXT_2),
                ),
            ];
            s.extend(bar(th, duty, pw, tok));
            s.push(Span::styled(
                format!("{:>4.0}%", duty * 100.0),
                th.fg(theme::TEXT_3),
            ));
            all.push(Line::from(s));
        }
        for (name, x) in &ss {
            let mut s = vec![
                Span::raw(" "),
                Span::styled("■ ", th.fg(theme::TEXT_3)),
                Span::styled(format!("{:<nw$}", cut_mid(name, nw)), th.fg(theme::TEXT)),
                Span::styled(
                    format!("{:>6}°", num(x.temp, 1)),
                    th.bold(th.fg(theme::TEXT_2)),
                ),
                Span::styled("  sensor", th.fg(theme::TEXT_3)),
            ];
            if let Some(f) = &x.fault {
                s.push(Span::styled(format!("  {f}"), th.fg(theme::FAULT)));
            }
            all.push(Line::from(s));
        }
        let room = rows.saturating_sub(1);
        if all.len() <= room {
            v.extend(all);
            return v;
        }
        // A window of `room - 1` rows holding the picked heater, then the
        // count of the rows left out.
        let win = room.saturating_sub(1).max(1);
        let start = sel.saturating_sub(win - 1).min(all.len() - win);
        let more = all.len() - win;
        v.extend(all.into_iter().skip(start).take(win));
        if room > 1 {
            v.push(Line::styled(
                format!("  +{more} more (↑↓ scrolls)"),
                th.fg(theme::TEXT_3),
            ));
        }
        v
    }

    /// The zoomed chart as an image over its plot area (graphics on): the
    /// same series, bounds and colours as [`Self::chart`] drew.
    fn chart_image(&self, buf: &Buffer, area: Rect, cx: &Cx, span: Duration) {
        if !cx.graphics() || cx.hist.series.is_empty() {
            return;
        }
        let Some(plot) = crate::gfx::plot_area(buf, area) else {
            return;
        };
        let th = cx.th;
        let (data, top) = self.chart_data(cx, span.as_secs_f64());
        let mut series = Vec::new();
        for (_, _, g) in &data {
            series.push(crate::gfx::Series {
                rgb: th.rgb(theme::TEXT_3),
                pts: g.clone(),
                dots: true,
            });
        }
        for (tok, t, _) in &data {
            series.push(crate::gfx::Series {
                rgb: th.rgb(*tok),
                pts: t.clone(),
                dots: false,
            });
        }
        // Ticks beside the cell form's labels: the Y labels' rows, the X
        // labels at the axis's ends (the span's start and now).
        let ticks = crate::gfx::Ticks {
            rgb: th.rgb(theme::BORDER),
            x: vec![0.0, 1.0],
            y: crate::gfx::label_rows(buf, area, plot),
        };
        let pic = crate::gfx::Picture::Lines {
            bg: th.rgb(theme::SURFACE),
            x: (-span.as_secs_f64(), 0.0),
            y: (0.0, top),
            series,
            ticks,
        };
        cx.want(crate::gfx::Slot::Temps, plot, pic);
    }

    /// Each heater's series over the last `secs` and the chart's top.
    fn chart_data(&self, cx: &Cx, secs: f64) -> (Vec<Series>, f64) {
        let now = cx.now;
        let hot = cx.tool_heaters();
        let mut data: Vec<Series> = Vec::new();
        let mut hi: f64 = 50.0;
        for (i, (name, s)) in cx.hist.series.iter().enumerate() {
            let idx = cx
                .heaters()
                .iter()
                .position(|(n, _)| n == name)
                .unwrap_or(i);
            let tok = theme::heater_token(name, idx, &hot);
            let mut t = Vec::new();
            let mut g = Vec::new();
            for x in s {
                let age = now.saturating_duration_since(x.at).as_secs_f64();
                if age > secs {
                    continue;
                }
                // A value that is not finite is left out; an absurd one is
                // drawn at the chart's limit (the bounds stay finite).
                if let Some(v) = x.temp.filter(|v| v.is_finite()) {
                    let v = v.clamp(-CHART_MAX, CHART_MAX);
                    t.push((-age, v));
                    hi = hi.max(v);
                }
                if x.target.is_finite() && x.target > 0.0 {
                    let v = x.target.min(CHART_MAX);
                    g.push((-age, v));
                    hi = hi.max(v);
                }
            }
            data.push((tok, t, g));
        }
        (data, ((hi * 1.1) / 50.0).ceil() * 50.0)
    }

    fn chart(&self, buf: &mut Buffer, area: Rect, cx: &Cx, span: Duration) {
        let th = cx.th;
        if area.height < 3 || area.width < 12 {
            return;
        }
        let secs = span.as_secs_f64();
        let (data, top) = self.chart_data(cx, secs);
        let mut sets = Vec::new();
        for (_, _, g) in &data {
            sets.push(
                Dataset::default()
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Scatter)
                    .style(th.fg(theme::TEXT_3))
                    .data(g),
            );
        }
        let marks = th.line_markers(&data.iter().map(|(tok, _, _)| *tok).collect::<Vec<_>>());
        for ((tok, t, _), m) in data.iter().zip(marks) {
            sets.push(
                Dataset::default()
                    .marker(m)
                    .graph_type(GraphType::Line)
                    .style(th.fg(*tok))
                    .data(t),
            );
        }
        let m = (secs / 60.0).round() as u64;
        let xl = vec![
            Span::styled(format!("-{m}m"), th.dim()),
            Span::styled("now", th.dim()),
        ];
        let yl = vec![
            Span::styled("0", th.dim()),
            Span::styled(format!("{:.0}", top / 2.0), th.dim()),
            Span::styled(format!("{top:.0}"), th.dim()),
        ];
        Chart::new(sets)
            .style(th.on(theme::TEXT, theme::SURFACE))
            .x_axis(
                Axis::default()
                    .bounds([-secs, 0.0])
                    .labels(xl)
                    .style(th.fg(theme::BORDER)),
            )
            .y_axis(
                Axis::default()
                    .bounds([0.0, top])
                    .labels(yl)
                    .style(th.fg(theme::BORDER)),
            )
            .render(area, buf);
    }
}

/// The chart's highest value, °C: anything above is drawn here (a sensor
/// reading this is broken; the rows show the number).
pub const CHART_MAX: f64 = 1000.0;

/// One heater's chart data: its colour, its temperatures and targets.
type Series = (Token, Vec<(f64, f64)>, Vec<(f64, f64)>);

/// `s` in at most `n` characters, cut in the middle ("extr…r-2") so that
/// names alike stay apart.
fn cut_mid(s: &str, n: usize) -> String {
    let len = s.chars().count();
    if len <= n {
        return s.to_string();
    }
    let n = n.max(2);
    let tail = (n - 1) / 2;
    let head = n - 1 - tail;
    let h: String = s.chars().take(head).collect();
    let t: String = s.chars().skip(len - tail).collect();
    h + "…" + &t
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).collect::<String>() + "…"
    }
}

fn eddy_session(cx: &Cx) -> bool {
    cx.m.is_some_and(|m| {
        m.objects
            .iter()
            .any(|(_, o)| matches!(o, Object::EddyCalibration(e) if e.session.is_some()))
    })
}

impl Panel for TempsPanel {
    fn id(&self) -> PanelId {
        PanelId::Temps
    }
    fn title(&self) -> &'static str {
        "Temperatures"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["heaters.", "sensors.", "fans.", "calibration.eddy"]
    }
    fn note(&self, cx: &Cx, view: View) -> Option<String> {
        let seen = cx.hist.span(cx.now).as_secs() / 60;
        Some(match view {
            View::Basic => format!("seen {seen}m"),
            View::Zoomed => format!(
                "span {}m · seen {seen}m since ks-tui started",
                SPANS[self.span.min(2)].as_secs() / 60
            ),
        })
    }
    fn rows(&self, cx: &Cx) -> u16 {
        (1 + cx.heaters().len() + cx.sensors().len()) as u16 + 6
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        match view {
            View::Basic => {
                let lines = self.rows_lines(cx, area.width as usize, true, area.height as usize);
                let n = (lines.len() as u16).min(area.height);
                Paragraph::new(lines).render(Rect { height: n, ..area }, buf);
                let rest = Rect::new(
                    area.x,
                    area.y + n + 1,
                    area.width,
                    area.height.saturating_sub(n + 1),
                );
                if cx.hist.series.is_empty() {
                    if rest.height > 0 {
                        Paragraph::new(Line::styled(
                            "the chart starts when ks-tui does (the daemon keeps no history: K-892)",
                            th.dim(),
                        ))
                        .wrap(Wrap { trim: false })
                        .render(rest, buf);
                    }
                } else {
                    // What has been seen, up to 10 minutes, whole minutes.
                    let seen = cx.hist.span(cx.now).as_secs().div_ceil(60).clamp(1, 10);
                    self.chart(buf, rest, cx, Duration::from_secs(seen * 60));
                }
            }
            View::Zoomed => {
                let cols = Layout::horizontal([Constraint::Fill(3), Constraint::Length(46)])
                    .spacing(2)
                    .split(area);
                self.chart(buf, cols[0], cx, SPANS[self.span.min(2)]);
                self.chart_image(buf, cols[0], cx, SPANS[self.span.min(2)]);
                // Room for the picked heater's details and the note below.
                let rows = (cols[1].height as usize).saturating_sub(12).max(4);
                let mut v = self.rows_lines(cx, 46, true, rows);
                if let Some((name, h)) = self.picked(cx) {
                    v.push(Line::raw(""));
                    v.push(Line::styled(name.to_string(), strong(th)));
                    v.push(kv(
                        th,
                        "control",
                        11,
                        vec![Span::raw(h.control.clone().unwrap_or("—".into()))],
                    ));
                    v.push(kv(
                        th,
                        "limit",
                        11,
                        vec![Span::raw(format!("{}°", num(h.max_target, 0)))],
                    ));
                    let fans: Vec<String> = cx
                        .fans()
                        .into_iter()
                        .filter(|(_, f)| f.heater.as_deref() == Some(name))
                        .map(|(n, f)| {
                            format!(
                                "{n} {}",
                                if f.forced == Some(true) {
                                    "(held on)"
                                } else {
                                    ""
                                }
                            )
                        })
                        .collect();
                    v.push(kv(
                        th,
                        "fan link",
                        11,
                        vec![Span::raw(if fans.is_empty() {
                            "none".into()
                        } else {
                            fans.join(", ")
                        })],
                    ));
                }
                v.push(Line::raw(""));
                v.push(Line::styled(
                    "History: what ks-tui has seen since it started, one sample a second, \
                     30 minutes kept (the daemon serves none: K-892). No presets yet (K-891 \
                     on the daemon).",
                    th.dim(),
                ));
                Paragraph::new(v)
                    .wrap(Wrap { trim: false })
                    .render(cols[1], buf);
            }
        }
    }

    fn keys(&self, cx: &Cx, view: View) -> Vec<KeyHint> {
        let r = why(cx);
        let hs = cx.heaters();
        let mut v = Vec::new();
        if hs.len() > 1 {
            v.push(KeyHint::many(
                &[KeyId::Up, KeyId::Down],
                "↑↓",
                "heater",
                None,
            ));
        }
        let t = match self.picked(cx) {
            Some(_) => ("set target".to_string(), r.heat.clone()),
            None => ("set target".into(), Some("No heater".to_string())),
        };
        v.push(KeyHint::one('t', t.0, t.1));
        v.push(KeyHint::one(
            'o',
            "all off…",
            all_off_blocked(cx.summary, cx.busy, eddy_session(cx)),
        ));
        if view == View::Zoomed {
            v.push(KeyHint::many(
                &[KeyId::Char('['), KeyId::Char(']')],
                "[ ]",
                "span",
                None,
            ));
        }
        v
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        let n = cx.heaters().len();
        match key {
            KeyId::Up => self.sel = self.sel.min(n.saturating_sub(1)).saturating_sub(1),
            KeyId::Down => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            KeyId::Char('[') => self.span = self.span.saturating_sub(1),
            KeyId::Char(']') => self.span = (self.span + 1).min(SPANS.len() - 1),
            KeyId::Char('t') => {
                if let Some((name, h)) = self.picked(cx) {
                    return Effect::Field(Field::new(
                        PanelId::Temps,
                        target_spec(name, h.max_target),
                        FieldUse::Target(name.to_string()),
                        "",
                    ));
                }
            }
            KeyId::Char('o') => {
                let names: Vec<String> = cx.heaters().iter().map(|(n, _)| n.to_string()).collect();
                return Effect::Ask(Question {
                    panel: PanelId::Temps,
                    key: 'o',
                    text: format!("Turn every heater off ({})?", names.join(", ")),
                    yes: "turn all off".into(),
                    no: "keep heating".into(),
                    call: Req::Call(Call::HeaterOffAll),
                    what: "all heaters off".into(),
                    target: Target::Heaters(names),
                    opened: cx.now,
                });
            }
            _ => {}
        }
        Effect::None
    }

    fn field(&mut self, what: &FieldUse, v: Option<f64>, _cx: &Cx) -> Effect {
        let FieldUse::Target(h) = what else {
            return Effect::None;
        };
        let t = v.unwrap_or(0.0);
        Effect::Send {
            call: Call::HeaterSetTarget(HeaterSetTargetParams {
                heater: h.clone(),
                target: t,
            }),
            what: format!("{h} target {} °C", numbers::show(t)),
        }
    }
}

// --------------------------------------------------------------- Toolhead

/// Position with homed marks, a map of the bed, jog with a step, home.
#[derive(Debug)]
pub struct ToolheadPanel {
    /// The jog step, mm.
    pub step: f64,
}

impl Default for ToolheadPanel {
    fn default() -> ToolheadPanel {
        ToolheadPanel { step: 1.0 }
    }
}

fn homed(cx: &Cx) -> Option<[bool; 3]> {
    cx.toolhead().map(|t| t.homed.to_array())
}

impl ToolheadPanel {
    fn jog(&self, axis: usize, sign: f64) -> Effect {
        let d = Some(sign * self.step);
        let mut p = JogParams::default();
        match axis {
            0 => p.x = d,
            1 => p.y = d,
            _ => p.z = d,
        }
        Effect::Send {
            call: Call::MachineJog(p),
            what: format!(
                "jog {} {}{} mm",
                ["X", "Y", "Z"][axis.min(2)],
                if sign < 0.0 { "-" } else { "+" },
                numbers::show(self.step)
            ),
        }
    }
}

impl Panel for ToolheadPanel {
    fn id(&self) -> PanelId {
        PanelId::Toolhead
    }
    fn title(&self) -> &'static str {
        "Toolhead"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["toolhead", "config", "machine", "heaters", "fans"]
    }
    fn note(&self, _cx: &Cx, _view: View) -> Option<String> {
        Some(format!("step {} mm", numbers::show(self.step)))
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        5
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let t = cx.toolhead();
        let mut v = Vec::new();
        for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
            let p = t.and_then(|t| t.live_position.to_array()[i]);
            let h = t.is_some_and(|t| t.homed.to_array()[i]);
            v.push(Line::from(vec![
                Span::styled(format!("{a} "), th.bold(th.fg(theme::TEXT_3))),
                Span::styled(format!("{:>8}  ", num(p, 2)), strong(th)),
                Span::styled(
                    if h { "●" } else { "○" },
                    th.fg(if h { theme::OK } else { theme::WARN }),
                ),
                Span::styled(
                    if h { " homed" } else { " not homed" },
                    th.fg(theme::TEXT_3),
                ),
            ]));
        }
        let mut steps = vec![Span::styled("step ", th.fg(theme::TEXT_3))];
        let mut shown = false;
        for s in JOG_STEPS {
            let on = (s - self.step).abs() < 1e-9;
            shown |= on;
            steps.push(Span::styled(
                format!(" {} ", numbers::show(s)),
                if on {
                    th.bold(th.on(theme::ACCENT_TEXT, theme::ACCENT_SOFT))
                } else {
                    th.on(theme::TEXT_2, theme::SURFACE_2)
                },
            ));
            steps.push(Span::raw(" "));
        }
        if !shown {
            steps.push(Span::styled(
                format!(" {} ", numbers::show(self.step)),
                th.bold(th.on(theme::ACCENT_TEXT, theme::ACCENT_SOFT)),
            ));
        }
        // The blank row goes first when the panel is short (100 x 28),
        // so that the step row stays.
        if area.height > 4 {
            v.push(Line::raw(""));
        }
        v.push(Line::from(steps));
        if view == View::Zoomed {
            v.push(Line::raw(""));
            if let Some(line) = t.and_then(|t| toolhead_line(cx, t)) {
                v.push(kv(th, "tool", 8, vec![Span::raw(line)]));
            }
            if let Some(m) = cx.m.and_then(|m| m.machine()) {
                let mp = m.motor_position.to_array();
                v.push(kv(
                    th,
                    "motors",
                    8,
                    vec![Span::raw(format!(
                        "X {}  Y {}  Z {}",
                        num(mp[0], 3),
                        num(mp[1], 3),
                        num(mp[2], 3)
                    ))],
                ));
                if let Some(c) = &m.mesh_correction {
                    v.push(kv(
                        th,
                        "mesh",
                        8,
                        vec![Span::raw(format!(
                            "Z {:+.3} mm here",
                            c.motor_z - c.logical_z
                        ))],
                    ));
                }
            }
            v.push(Line::styled(
                "Per-axis home, the endstops and extrude are on the Machine and Tune \
                 tabs; whether the motors are enabled is not served (K-896).",
                th.dim(),
            ));
        }
        let map_w = if area.width >= 38 {
            area.width.saturating_sub(25).min(40)
        } else {
            0
        };
        let text = Rect {
            width: area.width - map_w,
            ..area
        };
        Paragraph::new(v)
            .wrap(Wrap { trim: false })
            .render(text, buf);
        if map_w >= 12 && area.height >= 4 {
            let r = Rect::new(
                area.right() - map_w,
                area.y,
                map_w,
                area.height.min(if view == View::Zoomed {
                    20
                } else {
                    area.height
                }),
            );
            self.map(buf, r, cx);
        }
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let r = why(cx);
        let h = homed(cx);
        let s = numbers::show(self.step);
        vec![
            KeyHint::many(
                &[KeyId::Left, KeyId::Right],
                "←→",
                format!("X ±{s}"),
                jog_why(&r, 0, h),
            ),
            KeyHint::many(
                &[KeyId::Up, KeyId::Down],
                "↑↓",
                format!("Y ±{s}"),
                jog_why(&r, 1, h),
            ),
            KeyHint::many(
                &[KeyId::PageUp, KeyId::PageDown],
                "PgUp/Dn",
                format!("Z ±{s}"),
                jog_why(&r, 2, h),
            ),
            KeyHint::one('h', "home", r.moves.clone()),
            KeyHint::many(&[KeyId::Char('['), KeyId::Char(']')], "[ ]", "step", None),
            KeyHint::one('s', "type step", None),
        ]
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(
            key,
            KeyId::Left | KeyId::Right | KeyId::Up | KeyId::Down | KeyId::PageUp | KeyId::PageDown
        )
    }

    fn held_alt(&self, _key: KeyId) -> &'static str {
        "type a longer step (s)"
    }

    fn act(&mut self, key: KeyId, _cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Left => self.jog(0, -1.0),
            KeyId::Right => self.jog(0, 1.0),
            KeyId::Up => self.jog(1, 1.0),
            KeyId::Down => self.jog(1, -1.0),
            KeyId::PageUp => self.jog(2, 1.0),
            KeyId::PageDown => self.jog(2, -1.0),
            KeyId::Char('h') => Effect::Send {
                call: Call::MachineHome(HomeParams { axes: Vec::new() }),
                what: "home all axes".into(),
            },
            KeyId::Char('[') => {
                self.step = JOG_STEPS
                    .iter()
                    .rev()
                    .copied()
                    .find(|s| *s < self.step - 1e-9)
                    .unwrap_or(JOG_STEPS[0]);
                Effect::None
            }
            KeyId::Char(']') => {
                self.step = JOG_STEPS
                    .iter()
                    .copied()
                    .find(|s| *s > self.step + 1e-9)
                    .unwrap_or(JOG_STEPS[JOG_STEPS.len() - 1]);
                Effect::None
            }
            KeyId::Char('s') => Effect::Field(Field::new(
                PanelId::Toolhead,
                jog_step_spec(),
                FieldUse::JogStep,
                "",
            )),
            _ => Effect::None,
        }
    }

    fn field(&mut self, what: &FieldUse, v: Option<f64>, _cx: &Cx) -> Effect {
        if *what == FieldUse::JogStep
            && let Some(s) = v
        {
            self.step = s;
        }
        Effect::None
    }
}

impl ToolheadPanel {
    /// The bed from the config's X and Y limits with the nozzle on it.
    fn map(&self, buf: &mut Buffer, area: Rect, cx: &Cx) {
        let th = cx.th;
        let Some(c) = cx.m.and_then(|m| m.config()) else {
            return;
        };
        let (Some(x0), Some(x1), Some(y0), Some(y1)) =
            (c.axes.x.min, c.axes.x.max, c.axes.y.min, c.axes.y.max)
        else {
            return;
        };
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let p = cx.toolhead().map(|t| t.live_position.to_array());
        let here = p.and_then(|p| Some((p[0]?, p[1]?)));
        let border = col(th, theme::BORDER);
        let grid = col(th, theme::GRID);
        let acc = col(th, theme::ACCENT);
        Canvas::default()
            .marker(Marker::Braille)
            .background_color(col(th, theme::SURFACE))
            .x_bounds([x0, x1])
            .y_bounds([y0, y1])
            .paint(move |ctx| {
                let mut g = Vec::new();
                let (dx, dy) = ((x1 - x0) / 8.0, (y1 - y0) / 6.0);
                for i in 1..8 {
                    for j in 1..6 {
                        g.push((x0 + dx * i as f64, y0 + dy * j as f64));
                    }
                }
                ctx.draw(&Points {
                    coords: &g,
                    color: grid,
                });
                ctx.draw(&Rectangle {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                    color: border,
                });
                if let Some((x, y)) = here {
                    let (sx, sy) = ((x1 - x0) / 40.0, (y1 - y0) / 20.0);
                    let mut c = Vec::new();
                    for k in -2..=2 {
                        c.push((x + sx * k as f64, y));
                        c.push((x, y + sy * k as f64));
                    }
                    ctx.draw(&Points {
                        coords: &c,
                        color: acc,
                    });
                }
            })
            .render(area, buf);
    }
}

// -------------------------------------------------------------- Live tune

/// The rows of Live tune.
const TUNE_ROWS: [&str; 4] = ["Z offset", "speed", "flow", "part fan"];

/// Z offset with a step, speed, flow and the part fan; arrows pick and
/// adjust, `e` types a value.
#[derive(Debug, Default)]
pub struct TunePanel {
    /// The row picked.
    pub sel: usize,
    /// The Z step (index into [`Z_STEPS`]).
    pub zstep: usize,
}

/// The active toolhead by its config name and tool number, with its
/// heater's temperature, its part fan and its extruder's steppers, all
/// from its relations: `left (T2) · melt 201/210 · fan blower 50% ·
/// extruder feed`. `None` for a toolhead the config does not declare.
pub fn toolhead_line(cx: &Cx, t: &kiseki_api::objects::ToolheadObj) -> Option<String> {
    let member = |id: &str| id.split_once('.').map_or(id, |(_, n)| n).to_string();
    let mut s = t.name.clone()?;
    if let Some(n) = t.tool {
        s += &format!(" (T{n})");
    }
    if let Some(id) = t.heater.as_deref() {
        let name = member(id);
        let h = cx
            .heaters()
            .into_iter()
            .find(|(n, _)| *n == name)
            .map(|x| x.1);
        let temp = h
            .and_then(|h| h.temp)
            .map_or("–".into(), |x| format!("{x:.0}"));
        let target = h
            .and_then(|h| h.target)
            .map_or("–".into(), |x| format!("{x:.0}"));
        s += &format!(" · {name} {temp}/{target}");
    }
    if let Some(id) = t.part_fan.as_deref() {
        let duty = cx
            .fan(id)
            .and_then(|f| f.duty)
            .map_or("–".into(), |d| format!("{:.0}%", d * 100.0));
        s += &format!(" · fan {} {duty}", member(id));
    }
    if let Some(x) = t.extruder_steppers.as_ref().filter(|x| !x.is_empty()) {
        let names: Vec<String> = x.iter().map(|i| member(i)).collect();
        s += &format!(" · extruder {}", names.join(", "));
    }
    Some(s)
}

/// The active toolhead's part fan: its name and object.
fn part_fan<'a>(cx: &'a Cx) -> Option<(String, &'a kiseki_api::objects::FanObj)> {
    let id = cx.toolhead()?.part_fan.as_deref()?;
    Some((
        id.strip_prefix("fans.").unwrap_or(id).to_string(),
        cx.fan(id)?,
    ))
}

impl TunePanel {
    /// The Z offset step, mm.
    pub fn z_step(&self) -> f64 {
        Z_STEPS[self.zstep.min(Z_STEPS.len() - 1)]
    }

    /// Why the picked row cannot be adjusted.
    fn row_why(&self, cx: &Cx) -> Option<String> {
        let r = why(cx);
        match self.sel {
            0 => r.offset,
            1 | 2 => r.factors.or_else(|| {
                cx.m.and_then(|m| m.factors())
                    .is_none()
                    .then(|| "No factors served".into())
            }),
            _ => r.heat.or_else(|| match part_fan(cx) {
                None => Some("No part fan on the active toolhead".into()),
                Some((_, f)) => f.rule.as_ref().map(|x| format!("Set by its rule ({x})")),
            }),
        }
    }

    fn adjust(&self, cx: &Cx, sign: f64) -> Effect {
        match self.sel {
            0 => {
                let d = sign * self.z_step();
                Effect::Send {
                    call: Call::GcodeOffsetAdjust(GcodeOffsetParams {
                        x: None,
                        y: None,
                        z: Some(d),
                    }),
                    what: format!(
                        "Z offset {}{} mm",
                        if d < 0.0 { "-" } else { "+" },
                        numbers::show(d.abs())
                    ),
                }
            }
            1 | 2 => {
                let Some(f) = cx.m.and_then(|m| m.factors()) else {
                    return Effect::None;
                };
                let speed = self.sel == 1;
                let v = if speed { f.speed } else { f.flow };
                // As the web's slider: steps of 5 % within 10..300 %
                // (wider when the value in force is outside it).
                let lo = FACTOR_MIN.min(v);
                let hi = FACTOR_MAX.max(v);
                let n = ((v + sign * FACTOR_STEP) / FACTOR_STEP).round() * FACTOR_STEP;
                let n = n.clamp(lo, hi);
                if (n - v).abs() < 1e-9 {
                    return Effect::None;
                }
                factor(speed, n)
            }
            _ => {
                let Some((name, f)) = part_fan(cx) else {
                    return Effect::None;
                };
                let d = f.set_duty.or(f.duty).unwrap_or(0.0);
                let n = (((d * 10.0).round() + sign) / 10.0).clamp(0.0, 1.0);
                if (n - d).abs() < 1e-9 {
                    return Effect::None;
                }
                fan(&name, n)
            }
        }
    }
}

fn factor(speed: bool, v: f64) -> Effect {
    let which = if speed { "speed" } else { "flow" };
    Effect::Send {
        call: Call::FactorsSet(FactorsParams {
            speed: speed.then_some(v),
            flow: (!speed).then_some(v),
        }),
        what: format!("{which} {} %", numbers::show(v)),
    }
}

fn fan(name: &str, duty: f64) -> Effect {
    Effect::Send {
        call: Call::FanSet(FanSetParams {
            fan: name.to_string(),
            duty,
        }),
        what: format!("{name} fan {} %", numbers::show((duty * 100.0).round())),
    }
}

impl Panel for TunePanel {
    fn id(&self) -> PanelId {
        PanelId::Tune
    }
    fn title(&self) -> &'static str {
        "Live tune"
    }
    fn reads(&self) -> &'static [&'static str] {
        &["gcode_offset", "factors", "toolhead", "fans."]
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        4
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let w = area.width as usize;
        let bw = w.saturating_sub(2 + 10 + 10 + 2).max(4);
        let mut v = Vec::new();
        let off = cx.m.and_then(|m| m.gcode_offset()).map(|o| o.z);
        let f = cx.m.and_then(|m| m.factors());
        for (i, name) in TUNE_ROWS.iter().enumerate() {
            let sel = i == self.sel;
            let mut s = vec![
                Span::styled(if sel { "▸ " } else { "  " }, th.fg(theme::ACCENT)),
                Span::styled(
                    format!("{name:<10}"),
                    if sel {
                        strong(th)
                    } else {
                        th.fg(theme::TEXT_2)
                    },
                ),
            ];
            let tok = if sel { theme::ACCENT } else { theme::TEXT_3 };
            match i {
                0 => {
                    s.push(Span::styled(
                        format!("{:>+7.3} mm", off.unwrap_or(0.0)),
                        strong(th),
                    ));
                    s.push(Span::styled(
                        format!("   step {:.2}", self.z_step()),
                        th.fg(theme::TEXT_3),
                    ));
                }
                1 | 2 => {
                    let v = f.map(|f| if i == 1 { f.speed } else { f.flow });
                    s.push(Span::styled(format!("{:>7} % ", num(v, 0)), strong(th)));
                    s.push(Span::raw(" "));
                    let frac = v.map_or(0.0, |v| (v - FACTOR_MIN) / (FACTOR_MAX - FACTOR_MIN));
                    s.extend(bar(th, frac, bw, tok));
                }
                _ => match part_fan(cx) {
                    Some((_, fo)) => {
                        let d = fo.duty.unwrap_or(0.0);
                        s.push(Span::styled(format!("{:>7.0} % ", d * 100.0), strong(th)));
                        s.push(Span::raw(" "));
                        s.extend(bar(th, d, bw, tok));
                        if let Some(r) = &fo.rule {
                            s.push(Span::styled(format!(" {r}"), th.dim()));
                        }
                    }
                    None => s.push(Span::styled("      —   no part fan", th.dim())),
                },
            }
            v.push(Line::from(s));
        }
        if view == View::Zoomed {
            v.push(Line::raw(""));
            v.push(Line::styled(
                "Minus is closer to the bed. Changes apply from the next planned move, also \
                 while printing; a job sets speed and flow to 100 % when it starts and ends.",
                th.dim(),
            ));
            v.push(Line::styled(
                "Pressure advance in force is not served (K-893): set it on the console line, \
                 `:SET_PRESSURE_ADVANCE ADVANCE=0.04` (idle only).",
                th.dim(),
            ));
        }
        Paragraph::new(v)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn keys(&self, cx: &Cx, _view: View) -> Vec<KeyHint> {
        let mut v = vec![
            KeyHint::many(&[KeyId::Up, KeyId::Down], "↑↓", "row", None),
            KeyHint::many(
                &[KeyId::Left, KeyId::Right],
                "←→",
                format!("{} −/+", TUNE_ROWS[self.sel.min(3)]),
                self.row_why(cx),
            ),
        ];
        if self.sel == 0 {
            v.push(KeyHint::many(
                &[KeyId::Char('['), KeyId::Char(']')],
                "[ ]",
                "Z step",
                None,
            ));
        } else {
            v.push(KeyHint::one('e', "type value", self.row_why(cx)));
        }
        v
    }

    fn held(&self, key: KeyId) -> bool {
        matches!(key, KeyId::Left | KeyId::Right)
    }

    fn held_alt(&self, _key: KeyId) -> &'static str {
        // The Z offset has no field here; the others have `e`.
        if self.sel == 0 {
            "pick a larger step ([ ])"
        } else {
            "type the value (e)"
        }
    }

    fn act(&mut self, key: KeyId, cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Up => self.sel = self.sel.saturating_sub(1),
            KeyId::Down => self.sel = (self.sel + 1).min(TUNE_ROWS.len() - 1),
            KeyId::Left => return self.adjust(cx, -1.0),
            KeyId::Right => return self.adjust(cx, 1.0),
            KeyId::Char('[') => self.zstep = self.zstep.min(Z_STEPS.len() - 1).saturating_sub(1),
            KeyId::Char(']') => self.zstep = (self.zstep + 1).min(Z_STEPS.len() - 1),
            KeyId::Char('e') => {
                return match self.sel {
                    1 => Effect::Field(Field::new(
                        PanelId::Tune,
                        factor_spec("speed"),
                        FieldUse::Factor(true),
                        "",
                    )),
                    2 => Effect::Field(Field::new(
                        PanelId::Tune,
                        factor_spec("flow"),
                        FieldUse::Factor(false),
                        "",
                    )),
                    3 => match part_fan(cx) {
                        Some((n, _)) => Effect::Field(Field::new(
                            PanelId::Tune,
                            fan_spec(&n),
                            FieldUse::Fan(n),
                            "",
                        )),
                        None => Effect::None,
                    },
                    _ => Effect::None,
                };
            }
            _ => {}
        }
        Effect::None
    }

    fn field(&mut self, what: &FieldUse, v: Option<f64>, _cx: &Cx) -> Effect {
        match (what, v) {
            (FieldUse::Factor(speed), Some(v)) => factor(*speed, v),
            (FieldUse::Fan(n), Some(v)) => fan(n, v / 100.0),
            _ => Effect::None,
        }
    }
}

// ---------------------------------------------------------------- Console

/// The log's last lines; Enter opens the console line, zoom is the
/// Console tab.
#[derive(Debug, Default)]
pub struct ConsolePanel;

impl Panel for ConsolePanel {
    fn id(&self) -> PanelId {
        PanelId::Console
    }
    fn title(&self) -> &'static str {
        "Console"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _view: View) -> Option<String> {
        Some(if cx.log.scroll > 0 {
            format!("{} rows back", cx.log.scroll)
        } else if let Some(b) = cx.log.busy.as_deref() {
            // The console line running (not the daemon's queue).
            format!("running {}", cut(b, 20))
        } else {
            "following".into()
        })
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        6
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, _view: View) {
        if area.height == 0 {
            return;
        }
        let th = cx.th;
        let log = Rect {
            height: area.height - 1,
            ..area
        };
        crate::console_tab::draw_log(buf, log, cx.log, th);
        let r = Rect::new(area.x, area.bottom() - 1, area.width, 1);
        buf.set_style(r, th.on(theme::TEXT, theme::SURFACE_2));
        Paragraph::new(Line::from(vec![
            Span::styled(kiseki_cli::term::PROMPT, th.bold(th.fg(theme::ACCENT))),
            Span::styled("/ or Enter types a command", th.dim()),
        ]))
        .render(r, buf);
    }

    fn keys(&self, _cx: &Cx, _view: View) -> Vec<KeyHint> {
        vec![
            KeyHint::many(&[KeyId::Enter], "Enter", "console line", None),
            KeyHint::many(&[KeyId::PageUp, KeyId::PageDown], "PgUp/Dn", "scroll", None),
            KeyHint::one('f', "follow", None),
        ]
    }

    fn act(&mut self, key: KeyId, _cx: &Cx, _view: View) -> Effect {
        match key {
            KeyId::Enter => Effect::OpenLine,
            KeyId::PageUp => Effect::Scroll(5),
            KeyId::PageDown => Effect::Scroll(-5),
            KeyId::Char('f') => Effect::Scroll(0),
            _ => Effect::None,
        }
    }
}

// ---------------------------------------------------------------- Machine

/// The devices with their link, the machine, homed axes and the queue;
/// recover and reconnect (both ask). Zoomed (and on the Machine tab, where
/// it is drawn advanced): every device's details, the steppers, the config
/// and its errors, the daemon, and every Machine action (reload, abort,
/// clear the queue ask; skip dwell, enable the motors do not; release the
/// motors asks).
#[derive(Debug, Default)]
pub struct MachinePanel;

/// A Machine action: key, label, what it sends and its question (`None`:
/// it does not ask).
struct Act {
    key: char,
    label: &'static str,
    call: Call,
    what: &'static str,
    ask: Option<(&'static str, &'static str)>,
}

fn machine_acts(full: bool) -> Vec<Act> {
    let mut v = vec![
        Act {
            key: 'r',
            label: "recover…",
            call: Call::MachineRecover,
            what: "recover",
            ask: Some((
                "Recover the machine? The fault latch is cleared; homing is lost and heaters stay off.",
                "recover",
            )),
        },
        Act {
            key: 'n',
            label: "reconnect…",
            call: Call::SessionReconnect,
            what: "reconnect",
            ask: Some((
                "End the session and bring the machine up again on new links? Heaters go off, motors are released.",
                "reconnect",
            )),
        },
    ];
    if full {
        v.extend([
            Act {
                key: 'l',
                label: "reload config…",
                call: Call::ConfigReload,
                what: "reload the config",
                ask: Some((
                    "Reload the config? If the file changed, the session ends (heaters off, motors released, homing lost) and comes up with the new config; if it has errors, nothing changes.",
                    "reload",
                )),
            },
            Act {
                key: 'a',
                label: "abort…",
                call: Call::MachineAbort,
                what: "abort the running command",
                ask: Some((
                    "Abort the running command? It ends at its next check and the rest of its lines are dropped; the emergency stop is the reliable stop.",
                    "abort",
                )),
            },
            Act {
                key: 'c',
                label: "clear queue…",
                call: Call::QueueClear,
                what: "clear the queue",
                ask: Some((
                    "Drop every waiting command? Each is answered cancelled; the running one goes on.",
                    "clear the queue",
                )),
            },
            Act {
                key: 'k',
                label: "skip dwell",
                call: Call::MachineSkipDwell,
                what: "skip the dwell",
                ask: None,
            },
            Act {
                key: 'e',
                label: "motors on",
                call: Call::MachineEnable,
                what: "motors on",
                ask: None,
            },
            Act {
                key: 'm',
                label: "release motors…",
                call: Call::MachineDisable,
                what: "release the motors",
                ask: Some((
                    "Release the motors? Homing is lost, and an axis nothing holds (a Z without a brake) may drop.",
                    "release",
                )),
            },
        ]);
    }
    v
}

fn act_why(cx: &Cx, k: char) -> Option<String> {
    let m = cx.machine_why();
    match k {
        'r' => m.recover,
        'n' => m.reconnect,
        'l' => m.reload,
        'a' => m.abort,
        'c' => m.clear,
        'k' => m.skip,
        _ => why(cx).moves,
    }
}

fn homed_line(cx: &Cx, full: bool) -> Line<'static> {
    let th = cx.th;
    let mut s = vec![Span::styled("homed   ", th.fg(theme::TEXT_3))];
    match homed(cx) {
        Some(h) => {
            for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
                s.push(Span::styled(
                    format!("{a}{} ", if h[i] { "●" } else { "○" }),
                    th.fg(if h[i] { theme::OK } else { theme::WARN }),
                ));
            }
        }
        None => s.push(Span::styled("—", th.dim())),
    }
    if full {
        s.push(Span::styled(" motors on/off: not served (K-896)", th.dim()));
    }
    Line::from(s)
}

impl Panel for MachinePanel {
    fn id(&self) -> PanelId {
        PanelId::Machine
    }
    fn title(&self) -> &'static str {
        "Machine"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[
            "devices.",
            "machine",
            "daemon",
            "config",
            "toolhead",
            "steppers.",
        ]
    }
    fn note(&self, cx: &Cx, _view: View) -> Option<String> {
        let d = cx.devices();
        let up = d.iter().filter(|(_, x)| x.link_failed.is_none()).count();
        Some(format!("devices {up}/{}", d.len()))
    }
    fn rows(&self, cx: &Cx) -> u16 {
        cx.devices().len() as u16 + 3
    }

    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let th = cx.th;
        let w = area.width as usize;
        let mut v = Vec::new();
        let nw = cx
            .devices()
            .iter()
            .map(|(n, _)| crate::panel::width(&crate::panel::clean(n)))
            .max()
            .unwrap_or(0)
            .clamp(4, 16);
        for (name, d) in cx.devices() {
            let ok = d.link_failed.is_none();
            let mut s = vec![
                Span::styled("● ", th.fg(if ok { theme::OK } else { theme::FAULT })),
                Span::styled(
                    crate::panel::pad(&crate::panel::clean(name), nw + 1),
                    strong(th),
                ),
                Span::styled(
                    crate::panel::pad(&crate::panel::clean(&d.board), 22),
                    th.fg(theme::TEXT_2),
                ),
            ];
            match &d.link_failed {
                Some(e) => s.push(Span::styled(
                    show(&format!("link lost: {e}"), w.saturating_sub(nw + 25)),
                    th.fg(theme::FAULT),
                )),
                None => s.push(Span::styled(
                    d.image_id
                        .as_ref()
                        .map_or(String::new(), |i| show(&format!("image {i}"), 16)),
                    th.fg(theme::TEXT_3),
                )),
            }
            v.push(Line::from(s));
        }
        if let Some(m) = cx.m.and_then(|m| m.machine()) {
            let st = m.state.clone().unwrap_or_else(|| "no machine".into());
            let tok = match st.as_str() {
                "ready" => theme::OK,
                "faulted" | "shutdown" => theme::FAULT,
                _ => theme::WARN,
            };
            let mut s = vec![
                Span::styled("machine ", th.fg(theme::TEXT_3)),
                Span::styled(show(&st, 16), th.bold(th.fg(tok))),
            ];
            if let Some(r) = &m.reason {
                s.push(Span::styled(
                    format!("  {}", crate::panel::clean(r)),
                    th.fg(theme::TEXT_2),
                ));
            }
            v.push(Line::from(s));
        }
        v.push(homed_line(cx, view == View::Zoomed));
        if let Some(d) = cx.m.and_then(|m| m.daemon()) {
            v.push(Line::from(vec![
                Span::styled("queue   ", th.fg(theme::TEXT_3)),
                Span::raw(format!(
                    "{} (+{} waiting)",
                    show(d.queue_running.as_deref().unwrap_or("idle"), 24),
                    d.queue_pending
                )),
            ]));
            if view == View::Zoomed {
                v.push(kv(
                    th,
                    "daemon",
                    8,
                    vec![Span::raw(format!(
                        "{} · instance {}",
                        show(&d.version, 24),
                        show(&d.instance, 20)
                    ))],
                ));
                if let Some(e) = &d.last_error {
                    v.push(kv(
                        th,
                        "last error",
                        11,
                        vec![Span::styled(crate::panel::clean(e), th.fg(theme::WARN))],
                    ));
                }
                if d.estop_latched {
                    v.push(kv(
                        th,
                        "latch",
                        8,
                        vec![Span::styled("emergency stop latched", th.fg(theme::FAULT))],
                    ));
                }
            }
        }
        if view == View::Zoomed {
            if let Some(c) = cx.m.and_then(|m| m.config()) {
                v.push(kv(
                    th,
                    "config",
                    8,
                    vec![Span::raw(crate::panel::clean(&c.file))],
                ));
                if c.errors.is_empty() {
                    v.push(Line::styled("  no errors or warnings", th.dim()));
                }
                for e in c.errors.iter().take(8) {
                    for l in e.lines() {
                        v.push(Line::styled(
                            format!("  {}", crate::panel::clean(l)),
                            th.fg(if c.ok { theme::WARN } else { theme::FAULT }),
                        ));
                    }
                }
                if c.errors.len() > 8 {
                    v.push(Line::styled(
                        format!("  +{} more (`/config` on the console)", c.errors.len() - 8),
                        th.dim(),
                    ));
                }
            }
            v.push(Line::raw(""));
            v.push(Line::styled("devices", strong(th)));
            for (name, d) in cx.devices() {
                v.push(Line::from(vec![Span::styled(
                    format!("  {}", show(name, 24)),
                    th.bold(th.fg(theme::TEXT)),
                )]));
                v.push(Line::styled(
                    format!(
                        "    clock {} ppm ±{} µs, {} samples; drivers {}",
                        num(d.clock_ppm, 1),
                        num(d.clock_uncertainty_us, 1),
                        d.clock_samples.map_or("—".into(), |s| s.to_string()),
                        match d.drivers_unreleased {
                            Some(true) => "release not yet confirmed",
                            Some(false) => "released or holding",
                            None => "—",
                        }
                    ),
                    th.fg(theme::TEXT_2),
                ));
                if let Some(l) = &d.link {
                    v.push(Line::styled(
                        format!(
                            "    link {}",
                            show(
                                &serde_json::to_string(l).unwrap_or_default(),
                                w.saturating_sub(9)
                            )
                        ),
                        th.fg(theme::TEXT_3),
                    ));
                }
            }
            let st = cx.steppers();
            if !st.is_empty() {
                v.push(Line::styled("steppers", strong(th)));
                for (name, x) in st {
                    v.push(Line::styled(
                        format!(
                            "  {:<12} {} #{}  {} mm",
                            show(name, 12),
                            show(
                                x.device
                                    .as_deref()
                                    .map_or("—", |d| d.strip_prefix("devices.").unwrap_or(d)),
                                12
                            ),
                            x.index.map_or("—".into(), |i| i.to_string()),
                            num(x.mm, 3)
                        ),
                        th.fg(theme::TEXT_2),
                    ));
                }
            }
        }
        Paragraph::new(v)
            .wrap(Wrap { trim: false })
            .render(area, buf);
    }

    fn keys(&self, cx: &Cx, view: View) -> Vec<KeyHint> {
        machine_acts(view == View::Zoomed)
            .into_iter()
            .map(|a| KeyHint::one(a.key, a.label, act_why(cx, a.key)))
            .collect()
    }

    fn act(&mut self, key: KeyId, cx: &Cx, view: View) -> Effect {
        let KeyId::Char(k) = key else {
            return Effect::None;
        };
        let Some(a) = machine_acts(view == View::Zoomed)
            .into_iter()
            .find(|a| a.key == k)
        else {
            return Effect::None;
        };
        match a.ask {
            None => Effect::Send {
                call: a.call,
                what: a.what.into(),
            },
            Some((text, yes)) => {
                // Abort names the command and is bound to it.
                let running =
                    cx.m.and_then(|m| m.daemon())
                        .and_then(|d| d.queue_running.clone());
                let (text, target) = match (k, running) {
                    ('a', Some(r)) => (
                        format!(
                            "Abort the running command ({})? It ends at its next check and the \
                             rest of its lines are dropped; the emergency stop is the reliable \
                             stop.",
                            crate::panel::show(&r, 60)
                        ),
                        Target::Running(r),
                    ),
                    _ => (text.to_string(), Target::Machine),
                };
                Effect::Ask(Question {
                    panel: PanelId::Machine,
                    key: k,
                    text,
                    yes: yes.into(),
                    no: "leave it".into(),
                    call: Req::Call(a.call),
                    what: a.what.into(),
                    target,
                    opened: cx.now,
                })
            }
        }
    }
}

/// The Dashboard's panels in their order (the three-column grid's, the
/// top row left to right, then Console and Objects, then the right
/// column).
pub fn dashboard() -> Vec<Box<dyn Panel>> {
    vec![
        Box::new(JobPanel),
        Box::new(ToolheadPanel::default()),
        Box::new(TempsPanel::default()),
        Box::new(ConsolePanel),
        Box::new(crate::panels2::ObjectsPanel::default()),
        Box::new(TunePanel::default()),
        Box::new(MachinePanel),
    ]
}

/// The Tune tab's panels: Live tune (advanced), Fans and outputs,
/// Temperatures, Objects.
pub fn tune_tab() -> Vec<Box<dyn Panel>> {
    vec![
        Box::new(TunePanel::default()),
        Box::new(crate::panels2::FansPanel::default()),
        Box::new(TempsPanel::default()),
        Box::new(crate::panels2::ObjectsPanel {
            always: true,
            ..Default::default()
        }),
    ]
}

/// The Files tab's panels: Files, Macros, Job.
pub fn files_tab() -> Vec<Box<dyn Panel>> {
    vec![
        Box::new(crate::panels2::FilesPanel::default()),
        Box::new(crate::panels2::MacrosPanel::default()),
        Box::new(JobPanel),
    ]
}

/// The Machine tab's panels: Machine (advanced), Fans and outputs.
pub fn machine_tab() -> Vec<Box<dyn Panel>> {
    vec![
        Box::new(MachinePanel),
        Box::new(crate::panels2::FansPanel::default()),
    ]
}
