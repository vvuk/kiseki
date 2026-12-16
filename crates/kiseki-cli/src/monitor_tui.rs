// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Terminal UI: charts over a time window of the history.
//!
//! Keys: `space`/`p` pause (freeze the window; data keeps arriving),
//! `+`/`-` (or `]`/`[`) widen / narrow the window, `tab`/`d` next device
//! (the per-motor heat strip), `q`/`esc` quit.

use kiseki_monitor::history::History;
use kiseki_telemetry::{Hello, Snapshot};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Block, Cell, Chart, Dataset, Gauge, GraphType, LegendPosition, Paragraph, Row, Sparkline,
    Table,
};

/// Window spans the keys step through, s.
pub const SPANS: [f64; 6] = [10.0, 30.0, 60.0, 120.0, 300.0, 1800.0];

const PALETTE: [Color; 6] = [
    Color::Cyan,
    Color::Magenta,
    Color::Yellow,
    Color::Green,
    Color::LightBlue,
    Color::LightRed,
];

/// What the TUI shows.
#[derive(Debug, Clone)]
pub struct App {
    /// The stream so far.
    pub hist: History,
    /// Connection / replay status.
    pub status: String,
    /// Paused at this stream time.
    pub paused_at: Option<f64>,
    /// Index into [`SPANS`].
    pub span: usize,
    /// Device of the heat strip.
    pub device: usize,
    /// A replay ended.
    pub ended: bool,
}

impl Default for App {
    fn default() -> Self {
        Self {
            hist: History::default(),
            status: String::new(),
            paused_at: None,
            span: 2,
            device: 0,
            ended: false,
        }
    }
}

/// A key the app understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Pause / resume the display.
    Pause,
    /// Widen the window.
    Wider,
    /// Narrow the window.
    Narrower,
    /// Next device.
    NextDevice,
    /// Quit.
    Quit,
}

impl App {
    /// Handle a key; `true`: quit.
    pub fn key(&mut self, k: Key) -> bool {
        match k {
            Key::Pause => {
                self.paused_at = match self.paused_at {
                    Some(_) => None,
                    None => self.hist.latest().map(|s| s.t_s),
                }
            }
            Key::Wider => self.span = (self.span + 1).min(SPANS.len() - 1),
            Key::Narrower => self.span = self.span.saturating_sub(1),
            Key::NextDevice => {
                let n = self
                    .hist
                    .hello
                    .as_ref()
                    .map_or(1, |h| h.devices.len().max(1));
                self.device = (self.device + 1) % n;
            }
            Key::Quit => return true,
        }
        false
    }

    /// End of the displayed window (stream time).
    pub fn end_t(&self) -> f64 {
        self.paused_at
            .or_else(|| self.hist.latest().map(|s| s.t_s))
            .unwrap_or(0.0)
    }

    /// Window span, s.
    pub fn span_s(&self) -> f64 {
        SPANS[self.span.min(SPANS.len() - 1)]
    }
}

/// The job line of the header. `waiting` is display text (`heating
/// hotend`) and is printed as given.
fn job_line(j: &kiseki_telemetry::JobSnap) -> String {
    let mut s = format!(" {}  {}", j.name, j.state);
    match j.total_lines {
        Some(t) => s += &format!("  line {}/{t}", j.line),
        None => s += &format!("  line {}", j.line),
    }
    if let Some(l) = j.layer {
        s += &format!("  layer {l}");
    }
    if let Some(z) = j.z_mm {
        s += &format!("  Z{z:.2}");
    }
    s += &format!("  elapsed {}", fmt_s(j.elapsed_s));
    if let Some(r) = j.remaining_s {
        s += &format!("  left ~{}", fmt_s(r));
    }
    if let Some(w) = &j.waiting {
        s += &format!("  ({w})");
    }
    s
}

/// Draw everything.
pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let end = app.end_t();
    let span = app.span_s();
    let win = app.hist.window(end, span);
    let cur = win.last().copied();
    let hello = app.hist.hello.clone().unwrap_or_default();
    let v = View {
        hello: &hello,
        win: &win,
        cur,
        end,
        span,
        app,
    };
    let large = area.width >= 120 && area.height >= 40;
    if large {
        let [head, a, b, c] = Layout::vertical([
            Constraint::Length(4),
            Constraint::Percentage(32),
            Constraint::Percentage(30),
            Constraint::Fill(1),
        ])
        .areas(area);
        v.header(f, head);
        let [qa, qb] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Fill(1)]).areas(a);
        v.queue_chart(f, qa);
        v.heat(f, qb);
        let [ma, mb] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Fill(1)]).areas(b);
        v.speed_chart(f, ma);
        v.motion_side(f, mb);
        let [la, ta, ea] = Layout::horizontal([
            Constraint::Percentage(42),
            Constraint::Percentage(28),
            Constraint::Fill(1),
        ])
        .areas(c);
        v.links(f, la);
        v.thermal_chart(f, ta);
        v.events(f, ea);
    } else {
        let wide = area.width >= 80;
        let [head, a, m, t, e] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Percentage(45),
            Constraint::Length(4),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .areas(area);
        v.header(f, head);
        if wide {
            let [qa, qb] =
                Layout::horizontal([Constraint::Percentage(60), Constraint::Fill(1)]).areas(a);
            v.queue_chart(f, qa);
            v.heat(f, qb);
        } else {
            v.queue_chart(f, a);
        }
        v.motion_compact(f, m);
        v.thermal_line(f, t);
        v.events(f, e);
    }
}

struct View<'a> {
    hello: &'a Hello,
    win: &'a [&'a Snapshot],
    cur: Option<&'a Snapshot>,
    end: f64,
    span: f64,
    app: &'a App,
}

fn fmt_s(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// `s` cut to `w` characters (an ellipsis marks the cut).
fn fit(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(w.saturating_sub(1)).collect();
        if w > 0 {
            t.push('…');
        }
        t
    }
}

fn rate(x: Option<f64>) -> String {
    match x {
        None => "-".into(),
        Some(v) if v.abs() >= 1e6 => format!("{:.1}M", v / 1e6),
        Some(v) if v.abs() >= 1e4 => format!("{:.0}k", v / 1e3),
        Some(v) if v.abs() >= 1e3 => format!("{:.1}k", v / 1e3),
        Some(v) => format!("{v:.0}"),
    }
}

fn axis_labels(span: f64) -> Vec<Line<'static>> {
    vec![
        Line::from(format!("-{span:.0}s")),
        Line::from(format!("-{:.0}s", span / 2.0)),
        Line::from("now"),
    ]
}

/// Red (0) to green (1).
fn ramp(x: f64) -> Color {
    let x = x.clamp(0.0, 1.0);
    let (r, g) = if x < 0.5 {
        (230.0, 60.0 + 340.0 * x)
    } else {
        (230.0 - 380.0 * (x - 0.5), 230.0)
    };
    Color::Rgb(r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, 70)
}

impl View<'_> {
    /// Rate of a counter over the last `over` seconds of the window
    /// (segments come in bursts as credit returns; one interval is noisy).
    fn avg_rate(&self, over: f64, f: impl Fn(&Snapshot) -> Option<u64>) -> Option<f64> {
        let last = self.win.last()?;
        let first = self.win.iter().find(|s| s.t_s >= last.t_s - over)?;
        let dt = last.t_s - first.t_s;
        (dt > 0.0).then(|| f(last)?.checked_sub(f(first)?).map(|d| d as f64 / dt))?
    }

    fn series(&self, f: impl Fn(&Snapshot) -> Option<f64>) -> Vec<(f64, f64)> {
        self.win
            .iter()
            .filter_map(|s| f(s).map(|y| (s.t_s - self.end, y)))
            .collect()
    }

    fn header(&self, f: &mut Frame, a: Rect) {
        let app = self.app;
        let state = self.cur.map_or("-", |s| s.state.as_str());
        // Pieces in priority order; one that does not fit the width is left
        // out (an 80-column terminal loses the replay path first).
        let width = a.width as usize;
        let name = if self.hello.printer.is_empty() {
            "kiseki"
        } else {
            &self.hello.printer
        };
        let mut used = name.chars().count() + 3;
        let mut l1 = vec![
            Span::styled(
                format!(" {name} "),
                Style::new()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                fit(state, width.saturating_sub(used)),
                if state.starts_with("faulted") {
                    Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(Color::Green)
                },
            ),
        ];
        used += state.chars().count();
        let mut add = |l1: &mut Vec<Span<'static>>, text: String, style: Style| {
            let n = text.chars().count();
            if used + n <= width {
                used += n;
                l1.push(Span::styled(text, style));
            }
        };
        add(
            &mut l1,
            format!("  t {}  window {:.0}s", fmt_s(self.end), self.span),
            Style::new(),
        );
        if app.paused_at.is_some() {
            add(
                &mut l1,
                "  PAUSED".into(),
                Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            );
        }
        if app.hist.dropped > 0 {
            add(
                &mut l1,
                format!("  {} dropped", app.hist.dropped),
                Style::new().fg(Color::Yellow),
            );
        }
        if self.hello.virtual_time {
            add(
                &mut l1,
                " [sim, virtual time]".into(),
                Style::new().fg(Color::DarkGray),
            );
        }
        add(
            &mut l1,
            format!("  {}", app.status),
            Style::new().fg(Color::DarkGray),
        );
        let job = self.cur.and_then(|s| s.job.as_ref());
        let jl = match job {
            Some(j) => job_line(j),
            None => " no job".into(),
        };
        let rows = if a.height >= 4 {
            Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(a)
        } else {
            Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(a)
        };
        f.render_widget(Paragraph::new(Line::from(l1)), rows[0]);
        f.render_widget(Paragraph::new(fit(&jl, a.width as usize)), rows[1]);
        let p = job.and_then(|j| j.progress).unwrap_or(0.0);
        f.render_widget(
            Gauge::default()
                .gauge_style(Style::new().fg(Color::Cyan).bg(Color::Black))
                .use_unicode(true)
                .ratio(p.clamp(0.0, 1.0))
                .label(format!("{:.1}%", p * 100.0)),
            rows[2],
        );
    }

    fn queue_chart(&self, f: &mut Frame, a: Rect) {
        let g = self.hello.min_queue_time_s;
        let series: Vec<Vec<(f64, f64)>> = (0..self.hello.devices.len())
            .map(|i| {
                // The least queued motion of each interval (every feed
                // counts, not only the sampled instant).
                self.series(|s| {
                    s.devices
                        .get(i)
                        .and_then(|d| d.queued_min_interval_s.or(d.queued_s))
                })
            })
            .collect();
        let ymax = series
            .iter()
            .flatten()
            .map(|p| p.1)
            .fold(g * 2.0, f64::max)
            .max(0.05);
        let guar = vec![(-self.span, g), (0.0, g)];
        let mut ds: Vec<Dataset> = series
            .iter()
            .enumerate()
            .map(|(i, d)| {
                Dataset::default()
                    .name(self.hello.devices[i].name.clone())
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Style::new().fg(PALETTE[i % PALETTE.len()]))
                    .data(d)
            })
            .collect();
        ds.push(
            Dataset::default()
                .name(format!("guarantee {:.0} ms", g * 1e3))
                .marker(Marker::Dot)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(Color::Red))
                .data(&guar),
        );
        let least: Vec<String> = self
            .cur
            .map(|s| {
                s.devices
                    .iter()
                    .zip(&self.hello.devices)
                    .map(|(d, h)| {
                        let ms =
                            |q: Option<f64>| q.map_or("-".into(), |q| format!("{:.0}", q * 1e3));
                        format!("{} {}/{}", h.name, ms(d.queued_s), ms(d.min_queued_s))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let c = Chart::new(ds)
            .block(Block::bordered().title(fit(
                &format!(
                    " queued ms{}: {} ",
                    if a.width >= 100 {
                        " (now/least ever)"
                    } else {
                        ""
                    },
                    least.join("  ")
                ),
                (a.width as usize).saturating_sub(2),
            )))
            .x_axis(
                Axis::default()
                    .bounds([-self.span, 0.0])
                    .labels(axis_labels(self.span))
                    .style(Style::new().fg(Color::DarkGray)),
            )
            .y_axis(
                Axis::default()
                    .bounds([0.0, ymax])
                    .labels(vec![Line::from("0"), Line::from(format!("{ymax:.2}"))])
                    .style(Style::new().fg(Color::DarkGray)),
            )
            .legend_position(Some(LegendPosition::TopLeft))
            .hidden_legend_constraints((Constraint::Percentage(60), Constraint::Percentage(60)));
        f.render_widget(c, a);
    }

    /// Per-motor queue fill (outstanding / depth) over the window, one
    /// row per motor of the selected device.
    fn heat(&self, f: &mut Frame, a: Rect) {
        let di = self
            .app
            .device
            .min(self.hello.devices.len().saturating_sub(1));
        let Some(dev) = self.hello.devices.get(di) else {
            f.render_widget(Block::bordered().title(" queue fill "), a);
            return;
        };
        let block = Block::bordered().title(format!(
            " {} queue fill per motor (depth {}; tab: next device) ",
            dev.name, dev.queue_depth
        ));
        let inner = block.inner(a);
        f.render_widget(block, a);
        let name_w = dev
            .motors
            .iter()
            .map(|m| m.name.len())
            .max()
            .unwrap_or(1)
            .min(12) as u16
            + 1;
        let cols = inner.width.saturating_sub(name_w + 5) as usize;
        if cols == 0 {
            return;
        }
        let depth = f64::from(dev.queue_depth.max(1));
        let mut lines = Vec::new();
        for (mi, m) in dev.motors.iter().enumerate().take(inner.height as usize) {
            // Least fill per column (the worst moment in the bucket).
            let mut cells: Vec<Option<f64>> = vec![None; cols];
            for s in self.win {
                let x = ((s.t_s - (self.end - self.span)) / self.span * cols as f64).floor();
                if !(0.0..cols as f64).contains(&x) {
                    continue;
                }
                let v = s
                    .devices
                    .get(di)
                    .and_then(|d| d.motors.get(mi))
                    .and_then(|m| m.outstanding)
                    .map(|o| o as f64 / depth);
                if let Some(v) = v {
                    let c = &mut cells[x as usize];
                    *c = Some(c.map_or(v, |c: f64| c.min(v)));
                }
            }
            let mut spans = vec![Span::raw(format!(
                "{:<w$}",
                m.name.chars().take(12).collect::<String>(),
                w = name_w as usize
            ))];
            for c in cells {
                spans.push(match c {
                    Some(v) => Span::styled("█", Style::new().fg(ramp(v))),
                    None => Span::styled("·", Style::new().fg(Color::DarkGray)),
                });
            }
            let now = self
                .cur
                .and_then(|s| s.devices.get(di))
                .and_then(|d| d.motors.get(mi))
                .and_then(|m| m.outstanding);
            spans.push(Span::raw(format!(
                " {:>3}",
                now.map_or("-".into(), |o| o.to_string())
            )));
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn speed_chart(&self, f: &mut Frame, a: Rect) {
        let sp = self.series(|s| s.motion.speed_mm_s);
        let ahead = self.series(|s| Some(s.motion.ahead_s * 100.0));
        let ymax = sp.iter().map(|p| p.1).fold(10.0, f64::max);
        let ahead: Vec<(f64, f64)> = ahead.into_iter().map(|(x, y)| (x, y.min(ymax))).collect();
        let ds = vec![
            Dataset::default()
                .name("speed mm/s")
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(Color::Cyan))
                .data(&sp),
            Dataset::default()
                .name("ahead (s x100)")
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(Color::DarkGray))
                .data(&ahead),
        ];
        let title = self.cur.map_or(" toolhead ".into(), |s| {
            let p = s.motion.toolhead_mm;
            let c = |v: Option<f64>| v.map_or("?".into(), |v| format!("{v:.1}"));
            format!(
                " toolhead {} mm/s  X{} Y{} Z{}  ahead {:.2}s  window {} pending {} ",
                rate(s.motion.speed_mm_s),
                c(p[0]),
                c(p[1]),
                c(p[2]),
                s.motion.ahead_s,
                s.motion.window,
                s.motion.pending
            )
        });
        f.render_widget(
            Chart::new(ds)
                .block(Block::bordered().title(fit(&title, (a.width as usize).saturating_sub(2))))
                .x_axis(
                    Axis::default()
                        .bounds([-self.span, 0.0])
                        .labels(axis_labels(self.span))
                        .style(Style::new().fg(Color::DarkGray)),
                )
                .y_axis(
                    Axis::default()
                        .bounds([0.0, ymax])
                        .labels(vec![Line::from("0"), Line::from(format!("{ymax:.0}"))])
                        .style(Style::new().fg(Color::DarkGray)),
                )
                .legend_position(Some(LegendPosition::TopLeft))
                .hidden_legend_constraints((
                    Constraint::Percentage(60),
                    Constraint::Percentage(60),
                )),
            a,
        );
    }

    /// Segments/s per device against the link limit, and step rates.
    fn motion_side(&self, f: &mut Frame, a: Rect) {
        let block = Block::bordered().title(match self.cur {
            Some(s) => format!(
                " segments {}/s (1 s mean)  merged {}  moves {} ",
                rate(self.avg_rate(1.0, |x| Some(x.motion.segments))),
                s.motion
                    .merged_share
                    .map_or("-".into(), |m| format!("{:.0}%", m * 100.0)),
                s.motion.moves
            ),
            None => " segments ".into(),
        });
        let inner = block.inner(a);
        f.render_widget(block, a);
        let n = self.hello.devices.len();
        let mut cons: Vec<Constraint> = (0..n).map(|_| Constraint::Length(2)).collect();
        cons.push(Constraint::Fill(1));
        let rows = Layout::vertical(cons).split(inner);
        for (i, d) in self.hello.devices.iter().enumerate() {
            let data: Vec<u64> = self
                .win
                .iter()
                .map(|s| {
                    s.devices
                        .get(i)
                        .and_then(|x| x.segments_per_s)
                        .unwrap_or(0.0) as u64
                })
                .collect();
            let lim = d.seg_rate_link_per_s.unwrap_or(0.0);
            let now = self.avg_rate(1.0, |s| s.devices.get(i).map(|x| x.segments));
            let [l, sp] =
                Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(rows[i]);
            let pct = match (now, lim > 0.0) {
                (Some(v), true) => format!(
                    " ({:.0}% of link limit {})",
                    v / lim * 100.0,
                    rate(Some(lim))
                ),
                _ => String::new(),
            };
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(d.name.clone(), Style::new().fg(PALETTE[i % PALETTE.len()])),
                    Span::raw(format!(" {} seg/s{pct}", rate(now))),
                ])),
                l,
            );
            let take = sp.width as usize;
            let skip = data.len().saturating_sub(take);
            f.render_widget(
                Sparkline::default()
                    .data(&data[skip..])
                    .style(Style::new().fg(PALETTE[i % PALETTE.len()])),
                sp,
            );
        }
        // Step rates now, per motor.
        if let (Some(s), Some(r)) = (self.cur, rows.get(n)) {
            let mut lines = Vec::new();
            for (i, d) in self.hello.devices.iter().enumerate() {
                let mut sp = vec![Span::styled(
                    format!("{} ", d.name),
                    Style::new().fg(PALETTE[i % PALETTE.len()]),
                )];
                for (m, ms) in d
                    .motors
                    .iter()
                    .zip(s.devices.get(i).map_or(&[][..], |x| &x.motors))
                {
                    let v = ms.steps_per_s.unwrap_or(0.0);
                    let arrow = if v > 0.5 {
                        "+"
                    } else if v < -0.5 {
                        "-"
                    } else {
                        " "
                    };
                    sp.push(Span::raw(format!(
                        "{} {arrow}{} ",
                        m.name,
                        rate(Some(v.abs()))
                    )));
                }
                lines.push(Line::from(sp));
            }
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(ratatui::widgets::Wrap { trim: true })
                    .block(
                        Block::new()
                            .title(Span::styled("steps/s", Style::new().fg(Color::DarkGray))),
                    ),
                *r,
            );
        }
    }

    fn motion_compact(&self, f: &mut Frame, a: Rect) {
        let data: Vec<u64> = self
            .win
            .iter()
            .map(|s| s.motion.speed_mm_s.unwrap_or(0.0) as u64)
            .collect();
        let title = self.cur.map_or(" motion ".into(), |s| {
            format!(
                " speed {} mm/s  seg {}/s  ahead {:.2}s  merged {} ",
                rate(s.motion.speed_mm_s),
                rate(self.avg_rate(1.0, |x| Some(x.motion.segments))),
                s.motion.ahead_s,
                s.motion
                    .merged_share
                    .map_or("-".into(), |m| format!("{:.0}%", m * 100.0))
            )
        });
        let block = Block::bordered().title(fit(&title, (a.width as usize).saturating_sub(2)));
        let inner = block.inner(a);
        f.render_widget(block, a);
        let skip = data.len().saturating_sub(inner.width as usize);
        f.render_widget(
            Sparkline::default()
                .data(&data[skip..])
                .style(Style::new().fg(Color::Cyan)),
            inner,
        );
    }

    fn links(&self, f: &mut Frame, a: Rect) {
        let header = Row::new(
            [
                "device", "link", "tx B/s", "rx B/s", "msg/s", "ppm", "unc us", "rtt us", "drops",
                "relay",
            ]
            .map(|h| Cell::from(h).style(Style::new().fg(Color::DarkGray))),
        );
        let rows: Vec<Row> = self
            .hello
            .devices
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let d = self.cur.and_then(|s| s.devices.get(i));
                let l = d.map(|d| &d.link);
                let c = d.map(|d| &d.clock);
                let drops = l.map_or(0, |l| {
                    l.prio_failed + l.alive_dropped + l.stop_dropped + l.inbox_dropped
                });
                let failed = l.and_then(|l| l.failed.clone());
                Row::new(vec![
                    Cell::from(h.name.clone()).style(Style::new().fg(PALETTE[i % PALETTE.len()])),
                    Cell::from(if failed.is_some() {
                        "FAILED".to_string()
                    } else {
                        h.link.clone()
                    })
                    .style(if failed.is_some() {
                        Style::new().fg(Color::Red)
                    } else {
                        Style::new()
                    }),
                    // Rates over the last second (one 50 ms interval is
                    // mostly 0 or a burst).
                    Cell::from(rate(
                        self.avg_rate(1.0, |s| s.devices.get(i).map(|d| d.link.tx_bytes)),
                    )),
                    Cell::from(rate(
                        self.avg_rate(1.0, |s| s.devices.get(i).map(|d| d.link.rx_bytes)),
                    )),
                    Cell::from(rate(self.avg_rate(1.0, |s| {
                        s.devices.get(i).map(|d| d.link.tx_msgs + d.link.rx_msgs)
                    }))),
                    Cell::from(c.map_or("-".into(), |c| format!("{:+.1}", c.ppm))),
                    Cell::from(
                        c.and_then(|c| c.uncertainty_us)
                            .map_or("-".into(), |u| format!("{u:.0}")),
                    ),
                    Cell::from(
                        c.and_then(|c| c.rtt_us)
                            .map_or("-".into(), |r| format!("{r:.0}")),
                    ),
                    Cell::from(drops.to_string()).style(if drops > 0 {
                        Style::new().fg(Color::Yellow)
                    } else {
                        Style::new()
                    }),
                    Cell::from(if i == 0 {
                        self.cur.map_or("-".into(), |s| {
                            format!("{}/{}", s.relay.stops, s.relay.alive_forwarded)
                        })
                    } else {
                        String::new()
                    }),
                ])
            })
            .collect();
        f.render_widget(
            Table::new(
                rows,
                [
                    Constraint::Length(8),
                    Constraint::Length(6),
                    Constraint::Length(7),
                    Constraint::Length(7),
                    Constraint::Length(6),
                    Constraint::Length(7),
                    Constraint::Length(6),
                    Constraint::Length(6),
                    Constraint::Length(5),
                    Constraint::Length(6),
                ],
            )
            .header(header)
            .block(Block::bordered().title(fit(
                &format!(
                    " links, 1 s mean (relay stops/keepalives; tap lock hold {:.0} us, max {:.0}) ",
                    self.cur.map_or(0.0, |s| s.tap.hold_us),
                    self.cur.map_or(0.0, |s| s.tap.hold_max_us),
                ),
                (a.width as usize).saturating_sub(2),
            ))),
            a,
        );
    }

    fn thermal_chart(&self, f: &mut Frame, a: Rect) {
        let n = self.hello.heaters.len();
        let temps: Vec<Vec<(f64, f64)>> = (0..n)
            .map(|i| self.series(|s| s.heaters.get(i).and_then(|h| h.temp_c)))
            .collect();
        let targets: Vec<Vec<(f64, f64)>> = (0..n)
            .map(|i| self.series(|s| s.heaters.get(i).map(|h| h.target_c).filter(|t| *t > 0.0)))
            .collect();
        let ymax = temps
            .iter()
            .chain(&targets)
            .flatten()
            .map(|p| p.1)
            .fold(50.0, f64::max)
            * 1.05;
        // The target dots first, every measured line after them: where a
        // heater sits at its target, its line and its dots share cells and
        // the later dataset wins, so the measurement stays visible
        // (ratatui 0.30 puts both in the same row there).
        let mut ds = Vec::new();
        for (i, t) in targets.iter().enumerate() {
            let col = PALETTE[(i + 2) % PALETTE.len()];
            ds.push(
                Dataset::default()
                    .marker(Marker::Dot)
                    .graph_type(GraphType::Scatter)
                    .style(Style::new().fg(col).add_modifier(Modifier::DIM))
                    .data(t),
            );
        }
        for (i, t) in temps.iter().enumerate() {
            let col = PALETTE[(i + 2) % PALETTE.len()];
            ds.push(
                Dataset::default()
                    .name(self.hello.heaters[i].clone())
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Style::new().fg(col))
                    .data(t),
            );
        }
        let title = self.cur.map_or(" thermal ".into(), |s| {
            let mut t = String::from(" ");
            for (h, name) in s.heaters.iter().zip(&self.hello.heaters) {
                t += &format!(
                    "{name} {}/{:.0} {:.0}%  ",
                    h.temp_c.map_or("--".into(), |v| format!("{v:.0}")),
                    h.target_c,
                    h.duty * 100.0
                );
            }
            t
        });
        f.render_widget(
            Chart::new(ds)
                .block(Block::bordered().title(fit(&title, (a.width as usize).saturating_sub(2))))
                .x_axis(
                    Axis::default()
                        .bounds([-self.span, 0.0])
                        .style(Style::new().fg(Color::DarkGray)),
                )
                .y_axis(
                    Axis::default()
                        .bounds([0.0, ymax])
                        .labels(vec![Line::from("0"), Line::from(format!("{ymax:.0}C"))])
                        .style(Style::new().fg(Color::DarkGray)),
                )
                .hidden_legend_constraints((Constraint::Percentage(0), Constraint::Percentage(0))),
            a,
        );
    }

    fn thermal_line(&self, f: &mut Frame, a: Rect) {
        let mut spans = Vec::new();
        if let Some(s) = self.cur {
            for (i, (h, name)) in s.heaters.iter().zip(&self.hello.heaters).enumerate() {
                spans.push(Span::styled(
                    format!("{name} "),
                    Style::new().fg(PALETTE[(i + 2) % PALETTE.len()]),
                ));
                spans.push(Span::raw(format!(
                    "{}/{:.0}C {:.0}%   ",
                    h.temp_c.map_or("--".into(), |v| format!("{v:.1}")),
                    h.target_c,
                    h.duty * 100.0
                )));
            }
            for (k, (fs, name)) in s.fans.iter().zip(&self.hello.fans).enumerate() {
                // `duty` is what the fan runs at; while held on, name the
                // heater holding it.
                let held = match (fs.forced, self.hello.fan_heaters.get(k)) {
                    (true, Some(Some(h))) => format!(" ({h})"),
                    (true, _) => " (held)".to_string(),
                    _ => String::new(),
                };
                // An older stream's `duty` is the set duty (`running`).
                let duty = fs.running();
                spans.push(Span::raw(format!("{name} {:.0}%{held}  ", duty * 100.0)));
            }
        }
        f.render_widget(
            Paragraph::new(Line::from(spans)).block(Block::bordered().title(" thermal ")),
            a,
        );
    }

    fn events(&self, f: &mut Frame, a: Rect) {
        let h = a.height.saturating_sub(2) as usize;
        let ev = &self.app.hist.events;
        let lines: Vec<Line> = ev
            .iter()
            .filter(|e| e.t_s <= self.end + 1e-9)
            .rev()
            .take(h)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|e| {
                let st = match e.level.as_str() {
                    "fault" => Style::new().fg(Color::Red),
                    "warn" => Style::new().fg(Color::Yellow),
                    _ => Style::new(),
                };
                Line::from(vec![
                    Span::styled(
                        format!("{} ", fmt_s(e.t_s)),
                        Style::new().fg(Color::DarkGray),
                    ),
                    Span::styled(format!("{}: {}", e.source, e.message), st),
                ])
            })
            .collect();
        f.render_widget(
            Paragraph::new(lines).block(
                Block::bordered().title(" events  (space pause, +/- window, tab device, q quit) "),
            ),
            a,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_telemetry::JobSnap;

    #[test]
    fn waiting_is_printed_as_given() {
        let mut j = JobSnap {
            name: "a.gcode".into(),
            state: "printing".into(),
            ..Default::default()
        };
        j.waiting = Some("heating hotend".into());
        let l = job_line(&j);
        assert!(l.ends_with("(heating hotend)"), "{l}");
        assert!(!l.contains("heating heating"), "{l}");
        j.waiting = Some("waiting for sensor chamber".into());
        let l = job_line(&j);
        assert!(l.ends_with("(waiting for sensor chamber)"), "{l}");
    }
}
