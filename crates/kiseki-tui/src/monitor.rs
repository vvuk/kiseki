// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Monitor tab (docs/proposals/tui-proposal.md section 6.1): the
//! monitor feed's history drawn as six panels, Queue health, Segment
//! queues, Toolhead speed, Heaters, Links and clocks, Events, each with a
//! basic and a zoomed form. The feed comes over its own connection
//! ([`crate::feed`]); this module keeps what it gave ([`Mon`]) and draws
//! it. The tab sends nothing to the machine: every key changes only what
//! is shown.
//!
//! The display: a window of 10 s to 30 min ending at the newest snapshot,
//! or where it was paused (data keeps arriving while paused); a cursor
//! that reads every panel's values at one time of the window (moving it
//! pauses). Stale data (the feed down, or silent for
//! [`STALE_AFTER`]) is dimmed and labelled with its age. A value that is
//! not finite or out of its plausible range is invalid: counted, said,
//! never drawn, never used for a chart's scale.

use crate::feed::Link;
use crate::panel::{self, Cx, Effect, KeyHint, KeyId, Panel, PanelId, Pick, View, dur, num, show};
use crate::theme::{self, Theme, Token};
use kiseki_monitor::history::{History, Pushed};
use kiseki_telemetry::{Event, Hello, Record, Snapshot};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Chart, Dataset, GraphType, Paragraph, Widget};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The window spans `[` and `]` step through, s.
pub const SPANS: [f64; 6] = [10.0, 30.0, 60.0, 120.0, 300.0, 1800.0];

/// The span shown first (60 s).
pub const SPAN_FIRST: usize = 2;

/// No record for this long: the data shown is stale (the feed sends 20
/// snapshots a second).
pub const STALE_AFTER: Duration = Duration::from_secs(2);

/// Bytes the history's snapshots hold, lines and parsed snapshots
/// together (`kiseki_monitor::history::History::budget`): the newest at
/// full rate within half of it (300 s at most), then two a second, 30 min
/// at most.
pub const BUDGET: usize = 20 << 20;

/// Bytes of a reconnect's backlog held apart until it is known to continue
/// the history ([`Mon::push`]).
pub const RESYNC_BUDGET: usize = 6 << 20;

/// Bytes the events hold at most, in the history and in a reconnect's
/// backlog: twice [`kiseki_monitor::history::EVENTS_CAP`] events of at most
/// [`EVENT_MAX`] (the feed cuts their text, [`crate::feed::EVENT_TEXT`]),
/// 3.9 MiB, rounded up.
pub const EVENTS_BYTES: usize = 4 << 20;

/// Bytes one event holds at most, its line and parsed form.
pub const EVENT_MAX: usize = 4 << 10;

/// Bytes of the one message being read and parsed on the feed thread:
/// tungstenite's buffers, the message, and its parsed form (at most
/// [`crate::feed::MAX_CONTAINERS`] structs).
pub const IN_FLIGHT: usize = 2 << 20;

/// Bytes the `load_cell` records hold at most: the history's and a
/// reconnect's backlog's ([`kiseki_monitor::history::LOAD_CELL_BYTES`]
/// each, lines and parsed records).
pub const LOAD_CELLS_BYTES: usize = 2 * kiseki_monitor::history::LOAD_CELL_BYTES;

/// Resident memory the allocator keeps beyond the parts counted (memory
/// freed by the churn of messages and not given back). Measured: a flood
/// that fills every part grew ks-tui's resident size by 36 MB against
/// 34 MiB counted.
pub const ALLOCATOR: usize = 6 << 20;

/// Everything the Monitor tab's feed holds at most, bytes: the history,
/// a reconnect's backlog, the events, the load-cell records, the channel
/// ([`crate::feed::CHANNEL_BYTES`]), the message in flight, and the
/// allocator's share (42 MiB).
pub const FEED_BUDGET: usize = BUDGET
    + RESYNC_BUDGET
    + EVENTS_BYTES
    + LOAD_CELLS_BYTES
    + crate::feed::CHANNEL_BYTES
    + IN_FLIGHT
    + ALLOCATOR;

/// Cursor steps across a window.
pub const CURSOR_STEPS: f64 = 50.0;

/// What a Monitor key does to the display (never to the machine).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonAct {
    /// Pause or resume the display.
    Pause,
    /// A wider window.
    Wider,
    /// A narrower window.
    Narrower,
    /// The cursor back in time (pauses).
    Back,
    /// The cursor forward (past the end: no cursor).
    Forward,
}

/// The feed as the tab knows it.
#[derive(Debug, Clone)]
pub struct Mon {
    /// The feed's address as shown (never with a credential); `None`: no
    /// monitor configured.
    pub url: Option<String>,
    /// The connection's state, as the feed thread last set it.
    pub link: Link,
    /// The feed's own state line, the last received (a replay says so).
    pub status: Option<kiseki_monitor::feed::MonitorStatus>,
    /// The feed's address is not the session's daemon's (`--monitor-url`
    /// other than `--http`).
    pub other_addr: bool,
    /// What credential the feed is sent.
    pub cred: Cred,
    /// The records so far (one stream; a new hello starts it again).
    pub hist: History,
    /// When the last record that added data came, after the backlog (the
    /// TUI's clock).
    pub last_rx: Option<Instant>,
    /// Between a hello and the backlog's end.
    pub in_backlog: bool,
    /// Records the feed thread dropped (over its rate or caps).
    pub dropped: u64,
    /// Messages that were not records.
    pub garbage: u64,
    /// Paused at this stream time.
    pub paused_at: Option<f64>,
    /// Index into [`SPANS`].
    pub span: usize,
    /// The cursor's stream time (only while paused).
    pub cursor: Option<f64>,
    /// The history was cleared for a new stream: why (shown in Events
    /// until a key is pressed).
    pub reset_note: Option<String>,
    /// A reconnect with the hello of the stream held, until its backlog
    /// shows whether it continues the history.
    pub resync: Option<Resync>,
}

/// The credential the feed is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cred {
    /// None.
    #[default]
    None,
    /// The default password.
    Default,
    /// A token or password given.
    Given,
}

/// A reconnect to a feed with the same hello. The telemetry hello names no
/// instance, so a restarted daemon with the same config sends the same
/// hello: the history continues only when the new backlog holds a
/// snapshot the history holds at full rate, with the same `seq` and the
/// same line. Until then the backlog is held apart.
#[derive(Debug, Clone)]
pub struct Resync {
    /// The backlog so far, as a new stream.
    pub cand: History,
    /// The newest `seq` held when the hello came.
    pub held: u64,
    /// Proven the same stream: snapshots up to `held` are skipped until
    /// the backlog ends.
    pub same: bool,
}

impl Default for Mon {
    fn default() -> Mon {
        Mon {
            url: None,
            link: Link::Connecting,
            status: None,
            other_addr: false,
            cred: Cred::None,
            hist: history(),
            last_rx: None,
            in_backlog: false,
            dropped: 0,
            garbage: 0,
            paused_at: None,
            span: SPAN_FIRST,
            cursor: None,
            reset_note: None,
            resync: None,
        }
    }
}

/// The tab's history: bounded by [`BUDGET`] and counts.
pub fn history() -> History {
    let mut h = History::new(
        kiseki_monitor::history::RECENT_S,
        1.0,
        (SPANS[SPANS.len() - 1]) as usize,
    );
    h.budget = Some(BUDGET);
    h
}

/// The feed's state for drawing.
#[derive(Debug, Clone, PartialEq)]
pub enum FeedState {
    /// No address given.
    NotConfigured,
    /// No data yet; the last failure, if any.
    Connecting(Option<String>),
    /// Refused, no data.
    Refused(String),
    /// Connected, no snapshot yet.
    Waiting,
    /// Data arrives.
    Live,
    /// Data shown, none new for `age` (`None`: none since the backlog);
    /// why.
    Stale {
        /// Since the last record that added data.
        age: Option<Duration>,
        /// The connection's state in words.
        why: String,
    },
}

impl Mon {
    /// A record from the feed at `now`. Only a record after the backlog
    /// that adds data (a newer snapshot, a new event) makes the data live.
    pub fn push(&mut self, r: Record, line: Arc<str>, now: Instant) {
        match r {
            Record::Hello(h) => {
                self.in_backlog = true;
                let held = self.hist.latest().map(|s| s.seq);
                if self.hist.hello.as_ref() == Some(&h)
                    && let Some(held) = held
                {
                    // A reconnect, or a restarted daemon with the same
                    // config: its backlog decides.
                    let mut cand = history();
                    cand.budget = Some(RESYNC_BUDGET);
                    cand.push(Record::Hello(h), line);
                    self.resync = Some(Resync {
                        cand,
                        held,
                        same: false,
                    });
                    return;
                }
                self.resync = None;
                let had = self.hist.hello.is_some();
                if self.hist.push(Record::Hello(h), line) == Pushed::Reset && had {
                    self.new_stream(
                        "a new stream began: a different hello (another printer or config)",
                    );
                }
            }
            Record::BacklogEnd => {
                self.in_backlog = false;
                if let Some(rs) = self.resync.take()
                    && !rs.same
                {
                    let why = if rs.cand.latest().is_some() {
                        "the feed's sequence went back"
                    } else {
                        "the feed holds none of the data held"
                    };
                    self.adopt(rs.cand, why);
                }
            }
            r if self.resync.is_some() => self.resync_push(r, line, now),
            r => self.take(r, line, now),
        }
    }

    /// A record of the stream held.
    fn take(&mut self, r: Record, line: Arc<str>, now: Instant) {
        let snap = matches!(r, Record::Snap(_));
        match self.hist.push(r, line) {
            Pushed::Added => {}
            Pushed::Reset if snap => {
                self.new_stream("a new stream began: the feed's sequence went back");
            }
            _ => return,
        }
        if !self.in_backlog {
            self.last_rx = Some(now);
        }
    }

    /// A record of a reconnect's backlog (see [`Resync`]).
    fn resync_push(&mut self, r: Record, line: Arc<str>, now: Instant) {
        let Some(rs) = &mut self.resync else { return };
        if rs.same {
            if matches!(&r, Record::Snap(s) if s.seq <= rs.held) {
                return;
            }
            return self.take(r, line, now);
        }
        let Record::Snap(s) = &r else {
            rs.cand.push(r, line);
            return;
        };
        if self.hist.recent_line(s.seq).is_some_and(|l| **l == *line) {
            // The same record: the same stream. What the backlog held
            // apart is held already, but its events may be new.
            rs.same = true;
            let evs: Vec<Event> = rs.cand.events.iter().cloned().collect();
            rs.cand = History::new(1.0, 1.0, 1);
            for e in evs {
                self.hist.push_record(Record::Event(e));
            }
            return;
        }
        let past = s.seq >= rs.held;
        rs.cand.push(r, line);
        if past {
            // Past the newest held without a record in common.
            if let Some(rs) = self.resync.take() {
                self.adopt(rs.cand, "its records do not continue those held");
            }
        }
    }

    /// A reconnect's backlog is a new stream: it replaces the history.
    fn adopt(&mut self, mut cand: History, why: &str) {
        cand.budget = Some(BUDGET);
        self.hist = cand;
        self.last_rx = None;
        self.new_stream(&format!(
            "feed reconnected: {why}, so the history held was cleared (it may have been \
             another run)"
        ));
    }

    /// The history was cleared: say why, release the pause.
    fn new_stream(&mut self, why: &str) {
        let paused = self.paused_at.is_some() || self.cursor.is_some();
        self.paused_at = None;
        self.cursor = None;
        self.reset_note = Some(if paused {
            format!("{why}; the pause was cleared")
        } else {
            why.to_string()
        });
    }

    /// Bytes the tab holds of the feed: the snapshots, events and
    /// load-cell records of the history and of a reconnect's backlog
    /// ([`FEED_BUDGET`] less the channel and the message in flight).
    pub fn held(&self) -> usize {
        let ev = |h: &History| {
            h.events
                .iter()
                .map(|e| {
                    let r = Record::Event(e.clone());
                    crate::feed::held_bytes(&r, r.to_line().len())
                })
                .sum::<usize>()
        };
        let cand = self.resync.as_ref().map_or(0, |r| {
            r.cand.bytes() + ev(&r.cand) + r.cand.load_cell_bytes()
        });
        self.hist.bytes() + ev(&self.hist) + self.hist.load_cell_bytes() + cand
    }

    /// The feed plays a recording (its state line says `replay`).
    pub fn recording(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.mode == "replay")
    }

    /// The state at `now`.
    pub fn state(&self, now: Instant) -> FeedState {
        if self.url.is_none() {
            return FeedState::NotConfigured;
        }
        let checking = self.resync.as_ref().is_some_and(|r| !r.same);
        let fresh = !checking
            && self
                .last_rx
                .is_some_and(|t| now.saturating_duration_since(t) < STALE_AFTER);
        let has = self.hist.latest().is_some();
        let why = match &self.link {
            Link::Connecting => "connecting".to_string(),
            Link::Live { .. } if checking => {
                "reconnected: checking that the feed continues the data held".to_string()
            }
            Link::Live { .. } => "connected, but nothing arrives".to_string(),
            Link::Retrying { why, next } => format!("{why}; again in {}", secs(*next, now)),
            Link::Refused { why, next } => {
                format!("refused: {why}; asked again in {}", secs(*next, now))
            }
        };
        match (&self.link, has) {
            (Link::Live { .. }, true) if fresh => FeedState::Live,
            (_, true) => FeedState::Stale {
                age: self.last_rx.map(|t| now.saturating_duration_since(t)),
                why,
            },
            (Link::Refused { .. }, false) => FeedState::Refused(why),
            (Link::Retrying { .. }, false) => FeedState::Connecting(Some(why)),
            (Link::Live { .. }, false) => FeedState::Waiting,
            _ => FeedState::Connecting(None),
        }
    }

    /// The tab strip's right side: the feed's address, and that the
    /// credential goes there in clear when the host is not this computer.
    pub fn conn_text(&self) -> Option<(String, String)> {
        let url = self.url.as_deref()?;
        let host = url
            .strip_prefix("ws://")
            .unwrap_or(url)
            .split('/')
            .next()
            .unwrap_or("");
        let note = match self.cred {
            _ if loopback(host) => None,
            Cred::None => None,
            Cred::Default => Some("default password sent in clear"),
            Cred::Given => Some("token sent in clear"),
        };
        let long = format!("feed {url}");
        Some(match note {
            Some(n) => (format!("{long} · {n} "), format!("feed {host} · {n} ")),
            None => (format!("{long} "), format!("feed {host} ")),
        })
    }

    /// The end of the window shown (stream time).
    pub fn end_t(&self) -> f64 {
        self.paused_at
            .or_else(|| self.hist.latest().map(|s| s.t_s))
            .unwrap_or(0.0)
    }

    /// The window's span, s.
    pub fn span_s(&self) -> f64 {
        SPANS[self.span.min(SPANS.len() - 1)]
    }

    /// Apply a display key.
    pub fn act(&mut self, a: MonAct) {
        self.reset_note = None;
        let latest = self.hist.latest().map(|s| s.t_s);
        let step = self.span_s() / CURSOR_STEPS;
        match a {
            MonAct::Pause => {
                if self.paused_at.is_some() {
                    self.paused_at = None;
                    self.cursor = None;
                } else {
                    self.paused_at = latest;
                }
            }
            MonAct::Wider => self.span = (self.span + 1).min(SPANS.len() - 1),
            MonAct::Narrower => self.span = self.span.saturating_sub(1),
            MonAct::Back => {
                let Some(end) = self.paused_at.or(latest) else {
                    return;
                };
                self.paused_at = Some(end);
                let c = self.cursor.unwrap_or(end) - step;
                self.cursor = Some(c.max(end - self.span_s()));
            }
            MonAct::Forward => {
                if let Some(c) = self.cursor {
                    let end = self.end_t();
                    self.cursor = (c + step < end - 1e-9).then_some(c + step);
                }
            }
        }
        // A cursor outside a narrower window comes back to its start.
        if let Some(c) = self.cursor {
            let end = self.end_t();
            self.cursor = Some(c.clamp(end - self.span_s(), end));
        }
    }

    /// The snapshots of the window, oldest first.
    pub fn window(&self) -> Vec<&Snapshot> {
        self.hist.window(self.end_t(), self.span_s())
    }

    /// The snapshot the read-outs show: at the cursor (the last at or
    /// before it), else the newest of the window.
    pub fn at_cursor<'a>(&self, win: &[&'a Snapshot]) -> Option<&'a Snapshot> {
        match self.cursor {
            Some(c) => win.iter().rev().find(|s| s.t_s <= c + 1e-9).copied(),
            None => win.last().copied(),
        }
    }

    /// The hello (an empty one before any).
    pub fn hello(&self) -> Hello {
        self.hist.hello.clone().unwrap_or_default()
    }
}

/// `HOST:PORT` names this computer.
fn loopback(host_port: &str) -> bool {
    let host = match host_port.rsplit_once(':') {
        Some((h, _)) => h,
        None => host_port,
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|a| a.is_loopback())
}

fn secs(at: Instant, now: Instant) -> String {
    format!(
        "{} s",
        at.saturating_duration_since(now).as_secs_f64().ceil() as u64
    )
}

/// A value read from a snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Val {
    /// Not in the snapshot (`null`).
    Missing,
    /// Not finite, or out of its plausible range.
    Bad,
    /// A plausible value.
    Ok(f64),
}

impl Val {
    /// `v` checked against `[lo, hi]`.
    pub fn of(v: Option<f64>, (lo, hi): (f64, f64)) -> Val {
        match v {
            None => Val::Missing,
            Some(x) if x.is_finite() && x >= lo && x <= hi => Val::Ok(x),
            Some(_) => Val::Bad,
        }
    }

    /// The value when plausible.
    pub fn ok(self) -> Option<f64> {
        match self {
            Val::Ok(x) => Some(x),
            _ => None,
        }
    }

    /// For a cell: the number with `d` decimals, `—`, or `invalid`.
    pub fn text(self, d: usize) -> String {
        match self {
            Val::Missing => "—".into(),
            Val::Bad => "invalid".into(),
            Val::Ok(x) => num(Some(x), d),
        }
    }
}

/// Plausible ranges.
pub mod range {
    /// Temperatures and targets, °C.
    pub const TEMP: (f64, f64) = (-100.0, 2000.0);
    /// Duties and shares, 0..1.
    pub const SHARE: (f64, f64) = (0.0, 1.0);
    /// Queued time, s.
    pub const QUEUED: (f64, f64) = (0.0, 3600.0);
    /// Toolhead speed, mm/s.
    pub const SPEED: (f64, f64) = (0.0, 100_000.0);
    /// Positions, mm.
    pub const POS: (f64, f64) = (-100_000.0, 100_000.0);
    /// Times in µs (round trips, passes, sends).
    pub const MICROS: (f64, f64) = (0.0, 1e9);
    /// Rates per second (bytes, messages, segments, steps).
    pub const RATE: (f64, f64) = (-1e10, 1e10);
    /// Clock drift, ppm.
    pub const PPM: (f64, f64) = (-1e6, 1e6);
    /// Planned ahead, s.
    pub const AHEAD: (f64, f64) = (0.0, 3600.0);
}

/// One line of a chart.
pub struct Trace {
    /// Its colour.
    pub tok: Token,
    /// (s before the window's end, value).
    pub pts: Vec<(f64, f64)>,
    /// Dots (a target, a limit), drawn under the lines.
    pub dotted: bool,
}

/// A series over the window: plausible points, and how many were not.
pub fn series(
    win: &[&Snapshot],
    end: f64,
    r: (f64, f64),
    f: impl Fn(&Snapshot) -> Option<f64>,
) -> (Vec<(f64, f64)>, usize) {
    let mut pts = Vec::with_capacity(win.len());
    let mut bad = 0;
    for s in win {
        match Val::of(f(s), r) {
            Val::Ok(v) => pts.push((s.t_s - end, v)),
            Val::Bad => bad += 1,
            Val::Missing => {}
        }
    }
    (pts, bad)
}

/// A round top for a chart whose largest value is `max` (at least
/// `floor`).
pub fn top(max: f64, floor: f64) -> f64 {
    let m = (max * 1.1).max(floor);
    let mag = 10f64.powf(m.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|k| k * mag)
        .find(|s| *s >= m)
        .unwrap_or(m);
    if step.is_finite() { step } else { floor }
}

/// Draw a braille chart of `traces` over a window of `span` s in `area`:
/// x from `-span` to the end, y from 0 to `hi`; the cursor (s before the
/// end) as a vertical line.
#[allow(clippy::too_many_arguments)]
pub fn chart(
    buf: &mut Buffer,
    area: Rect,
    th: &Theme,
    traces: &[Trace],
    span: f64,
    end_label: &str,
    hi: f64,
    unit: &str,
    cursor: Option<f64>,
) {
    if area.height < 3 || area.width < 12 {
        return;
    }
    let cur: Vec<(f64, f64)> = cursor
        .map(|c| (0..=8).map(|i| (c, hi * f64::from(i) / 8.0)).collect())
        .unwrap_or_default();
    let mut sets = Vec::new();
    // Dots first: where a line sits on its target the later dataset wins
    // the cell, so the measurement stays visible.
    for t in traces.iter().filter(|t| t.dotted) {
        sets.push(
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Scatter)
                .style(th.fg(t.tok).add_modifier(ratatui::style::Modifier::DIM))
                .data(&t.pts),
        );
    }
    let lines: Vec<&Trace> = traces.iter().filter(|t| !t.dotted).collect();
    let marks = th.line_markers(&lines.iter().map(|t| t.tok).collect::<Vec<_>>());
    for (t, m) in lines.into_iter().zip(marks) {
        sets.push(
            Dataset::default()
                .marker(m)
                .graph_type(GraphType::Line)
                .style(th.fg(t.tok))
                .data(&t.pts),
        );
    }
    if !cur.is_empty() {
        sets.push(
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(th.fg(theme::ACCENT))
                .data(&cur),
        );
    }
    let xl = vec![
        Span::styled(span_label(span), th.dim()),
        Span::styled(end_label.to_string(), th.dim()),
    ];
    let yl = vec![
        Span::styled("0", th.dim()),
        Span::styled(format!("{}{unit}", short(hi)), th.dim()),
    ];
    Chart::new(sets)
        .style(th.on(theme::TEXT, theme::SURFACE))
        .x_axis(
            Axis::default()
                .bounds([-span, 0.0])
                .labels(xl)
                .style(th.fg(theme::BORDER)),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, hi])
                .labels(yl)
                .style(th.fg(theme::BORDER)),
        )
        .render(area, buf);
}

fn span_label(span: f64) -> String {
    if span >= 60.0 {
        format!("-{:.0}m", span / 60.0)
    } else {
        format!("-{span:.0}s")
    }
}

/// A number short: `1.2k`, `35M`, `0.25`.
pub fn short(v: f64) -> String {
    let a = v.abs();
    if !v.is_finite() {
        "—".into()
    } else if a >= 1e6 {
        format!("{:.1}M", v / 1e6)
    } else if a >= 1e4 {
        format!("{:.0}k", v / 1e3)
    } else if a >= 1e3 {
        format!("{:.1}k", v / 1e3)
    } else if a >= 10.0 || a == 0.0 {
        format!("{v:.0}")
    } else if a >= 1.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// The tap's time as `h:mm:ss`.
pub fn clock_s(s: f64) -> String {
    if !s.is_finite() {
        return "—".into();
    }
    let s = s.max(0.0) as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The mean of the plausible values of `f` over the last second of the
/// window (one 50 ms interval is mostly 0 or a burst).
fn mean_1s(win: &[&Snapshot], r: (f64, f64), f: impl Fn(&Snapshot) -> Option<f64>) -> Val {
    let Some(last) = win.last() else {
        return Val::Missing;
    };
    let mut n = 0.0;
    let mut sum = 0.0;
    let mut bad = false;
    for s in win.iter().rev().take_while(|s| s.t_s >= last.t_s - 1.0) {
        match Val::of(f(s), r) {
            Val::Ok(v) => {
                n += 1.0;
                sum += v;
            }
            Val::Bad => bad = true,
            Val::Missing => {}
        }
    }
    if n > 0.0 {
        Val::Ok(sum / n)
    } else if bad {
        Val::Bad
    } else {
        Val::Missing
    }
}

// ---------------------------------------------------------------------
// What every Monitor panel shares: keys, the state line, the empty view.

/// The display keys every Monitor panel lists.
fn common_keys(m: &Mon) -> Vec<KeyHint> {
    let none = m.hist.latest().is_none().then(|| "no data yet".to_string());
    let paused = m.paused_at.is_some();
    vec![
        KeyHint::many(
            &[KeyId::Char(' ')],
            "Space",
            if paused { "resume" } else { "pause" },
            none.clone(),
        ),
        KeyHint::many(
            &[KeyId::Char('['), KeyId::Char(']')],
            "[ ]",
            format!("window {}", span_label(m.span_s()).trim_start_matches('-')),
            None,
        ),
        KeyHint::many(&[KeyId::Left, KeyId::Right], "←→", "cursor", none),
    ]
}

/// What a display key does (`None`: not one).
fn common_act(k: KeyId) -> Option<Effect> {
    Some(Effect::Monitor(match k {
        KeyId::Char(' ') => MonAct::Pause,
        KeyId::Char(']') => MonAct::Wider,
        KeyId::Char('[') => MonAct::Narrower,
        KeyId::Left => MonAct::Back,
        KeyId::Right => MonAct::Forward,
        _ => return None,
    }))
}

/// The title's note: the window and whether it is live, paused or stale.
fn common_note(cx: &Cx) -> Option<String> {
    let m = &cx.extra.mon;
    let span = span_label(m.span_s());
    let span = span.trim_start_matches('-');
    Some(match m.state(cx.now) {
        FeedState::NotConfigured => "no monitor".into(),
        FeedState::Connecting(_) => "connecting".into(),
        FeedState::Refused(_) => "refused".into(),
        FeedState::Waiting => "connected".into(),
        FeedState::Live if m.paused_at.is_some() => format!("{span} · paused"),
        FeedState::Live if m.recording() => format!("{span} · recording"),
        FeedState::Live => format!("{span} · live"),
        FeedState::Stale { age: Some(age), .. } => {
            format!("{span} · stale {}", dur(Some(age.as_secs_f64())))
        }
        FeedState::Stale { age: None, .. } => format!("{span} · stale"),
    })
}

/// The row that says the feed is not the session's printer, or is a
/// recording: the stop acts on the printer in the top bar, not on what
/// the tab shows (`None`: nothing to say).
pub fn feed_row(cx: &Cx) -> Option<String> {
    let m = &cx.extra.mon;
    let url = m.url.as_deref()?;
    let session = cx.log.printer.as_str();
    let stop_on = if session.is_empty() {
        "the session's daemon"
    } else {
        session
    };
    if m.recording() {
        return Some(format!(
            "feed: {url}: a recording, not live; the stop acts on {stop_on}"
        ));
    }
    let printer = m.hist.hello.as_ref().map(|h| h.printer.as_str());
    let other = m.other_addr
        || printer.is_some_and(|p| !p.is_empty() && !session.is_empty() && p != session);
    other
        .then(|| format!("feed: {url}: not the printer in the top bar; the stop acts on {stop_on}"))
}

/// The first row when the data shown is not live, or the whole content
/// when there is none; the rest of `area` and whether it is stale.
fn lead(buf: &mut Buffer, area: Rect, cx: &Cx) -> Option<(Rect, bool)> {
    let m = &cx.extra.mon;
    let th = cx.th;
    let w = area.width as usize;
    let url = m.url.as_deref().unwrap_or("");
    let area = match feed_row(cx) {
        Some(t) if area.height > 0 => {
            // Whole (wrapped, three rows at most): it says what the stop
            // acts on.
            let rows: Vec<Line> = panel::wrap_words(&t, w.max(1))
                .into_iter()
                .take(3)
                .map(|l| Line::styled(l, th.bold(th.fg(theme::WARN))))
                .collect();
            let n = (rows.len() as u16).min(area.height);
            Paragraph::new(rows).render(Rect::new(area.x, area.y, area.width, n), buf);
            Rect::new(
                area.x,
                area.y + n,
                area.width,
                area.height.saturating_sub(n),
            )
        }
        _ => area,
    };
    let msg: Vec<Line> = match m.state(cx.now) {
        FeedState::NotConfigured => vec![
            Line::styled("No monitor configured.", panel::strong(th)),
            Line::styled(
                "Start ks-tui with --monitor-url HOST:PORT (default: the --http address), and \
                 --token-file FILE when the daemon's TCP port wants a token.",
                th.fg(theme::TEXT_2),
            ),
        ],
        FeedState::Connecting(why) => {
            let mut v = vec![Line::styled(
                show(&format!("Connecting to {url} …"), w),
                panel::strong(th),
            )];
            if let Some(why) = why {
                v.push(Line::styled(show(&why, 4 * w), th.fg(theme::WARN)));
                v.push(Line::styled(
                    "The feed is on the daemon's TCP port (none with --no-listen or \
                     --no-telemetry); --monitor-url HOST:PORT points elsewhere.",
                    th.fg(theme::TEXT_2),
                ));
            }
            v
        }
        FeedState::Refused(why) => vec![
            Line::styled(
                show(&format!("{url} refused the feed."), w),
                th.fg(theme::FAULT),
            ),
            Line::styled(show(&why, 4 * w), th.fg(theme::TEXT_2)),
        ],
        FeedState::Waiting => vec![Line::styled(
            show(&format!("Connected to {url}: no snapshot yet."), w),
            panel::strong(th),
        )],
        FeedState::Live => {
            return Some((area, false));
        }
        FeedState::Stale { age, why } => {
            let t = match age {
                Some(age) => format!(
                    "STALE: no data for {} ({}) · shown as it was",
                    dur(Some(age.as_secs_f64())),
                    why
                ),
                None => format!("STALE: no live data yet ({why}) · shown as it was"),
            };
            let r = Rect::new(area.x, area.y, area.width, 1);
            Paragraph::new(Line::styled(show(&t, w), th.bold(th.fg(theme::WARN)))).render(r, buf);
            let rest = Rect::new(
                area.x,
                area.y + 1,
                area.width,
                area.height.saturating_sub(1),
            );
            return Some((rest, true));
        }
    };
    Paragraph::new(msg)
        .wrap(ratatui::widgets::Wrap { trim: true })
        .render(area, buf);
    None
}

/// The cursor's read-out row (when a cursor is set).
fn cursor_line(
    m: &Mon,
    th: &Theme,
    s: Option<&Snapshot>,
    parts: Vec<Span<'static>>,
) -> Line<'static> {
    let at = m.cursor.unwrap_or(0.0) - m.end_t();
    let mut v = vec![Span::styled(
        format!(
            "at {:+.1} s ({}): ",
            at,
            s.map_or("—".into(), |s| clock_s(s.t_s))
        ),
        th.bold(th.fg(theme::ACCENT_TEXT)),
    )];
    if s.is_none() {
        v.push(Span::styled("no snapshot", th.dim()));
    } else {
        v.extend(parts);
    }
    Line::from(v)
}

/// The window's right-hand label.
fn end_label(m: &Mon, now: Instant) -> String {
    match m.state(now) {
        FeedState::Live if m.paused_at.is_none() => "now".into(),
        _ => format!("t {}", clock_s(m.end_t())),
    }
}

fn split(area: Rect, top: u16) -> (Rect, Rect) {
    let top = top.min(area.height);
    (
        Rect::new(area.x, area.y, area.width, top),
        Rect::new(area.x, area.y + top, area.width, area.height - top),
    )
}

fn sq(th: &Theme, tok: Token) -> Span<'static> {
    Span::styled("■ ", th.fg(tok))
}

fn bad_note(n: usize) -> Option<Span<'static>> {
    (n > 0).then(|| Span::raw(format!(" {n} invalid not drawn")))
}

fn device_names(h: &Hello) -> Vec<String> {
    h.devices.iter().map(|d| d.name.clone()).collect()
}

// ---------------------------------------------------------------------
// Queue health.

/// Queued motion per device against the guarantee.
#[derive(Default)]
pub struct QueuePanel;

fn queued(s: &Snapshot, i: usize) -> Option<f64> {
    s.devices
        .get(i)
        .and_then(|d| d.queued_min_interval_s.or(d.queued_s))
}

impl Panel for QueuePanel {
    fn id(&self) -> PanelId {
        PanelId::MonQueue
    }
    fn title(&self) -> &'static str {
        "Queue health"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _v: View) -> Option<String> {
        common_note(cx)
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        10
    }
    fn keys(&self, cx: &Cx, _v: View) -> Vec<KeyHint> {
        common_keys(&cx.extra.mon)
    }
    fn act(&mut self, k: KeyId, _cx: &Cx, _v: View) -> Effect {
        common_act(k).unwrap_or(Effect::None)
    }
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let Some((area, stale)) = lead(buf, area, cx) else {
            return;
        };
        let m = &cx.extra.mon;
        let th = cx.th;
        let h = m.hello();
        let win = m.window();
        let end = m.end_t();
        let span = m.span_s();
        let g = Val::of(Some(h.min_queue_time_s), range::QUEUED).ok();
        let mut traces = Vec::new();
        let mut bad = 0;
        let mut max: f64 = 0.0;
        for i in 0..h.devices.len() {
            let (pts, b) = series(&win, end, range::QUEUED, |s| queued(s, i));
            bad += b;
            max = pts.iter().map(|p| p.1).fold(max, f64::max);
            traces.push(Trace {
                tok: theme::series(i),
                pts,
                dotted: false,
            });
        }
        if let Some(g) = g {
            max = max.max(g * 2.0);
            traces.push(Trace {
                tok: theme::WARN,
                pts: (0..=40)
                    .map(|k| (-span + span * f64::from(k) / 40.0, g))
                    .collect(),
                dotted: true,
            });
        }
        let at = m.at_cursor(&win);
        let mut legend: Vec<Vec<Span<'static>>> = Vec::new();
        for (i, d) in h.devices.iter().enumerate() {
            let v = at.map_or(Val::Missing, |s| Val::of(queued(s, i), range::QUEUED));
            legend.push(vec![
                sq(th, theme::series(i)),
                Span::styled(
                    format!("{} {} s  ", show(&d.name, 16), v.text(2)),
                    th.fg(theme::TEXT_2),
                ),
            ]);
        }
        if let Some(g) = g {
            legend.push(vec![
                sq(th, theme::WARN),
                Span::styled(format!("guarantee {g:.2} s  "), th.fg(theme::TEXT_2)),
            ]);
        }
        let least = at
            .map(|s| {
                s.devices
                    .iter()
                    .filter_map(|d| Val::of(d.min_queued_s, range::QUEUED).ok())
                    .fold(f64::INFINITY, f64::min)
            })
            .filter(|v| v.is_finite());
        legend.push(vec![Span::styled(
            format!("least ever {}", num(least, 2) + " s"),
            th.dim(),
        )]);
        if let Some(b) = bad_note(bad) {
            legend.push(vec![b.style(th.fg(theme::FAULT))]);
        }
        let w = area.width as usize;
        let mut low = panel::pack(legend, w);
        if m.cursor.is_some() {
            low.insert(0, cursor_line(m, th, at, Vec::new()));
        }
        let table = view == View::Zoomed;
        let trows = if table { h.devices.len() as u16 + 1 } else { 0 };
        let chart_h = area.height.saturating_sub(low.len() as u16 + trows);
        let (c, rest) = split(area, chart_h);
        chart(
            buf,
            c,
            th,
            &traces,
            span,
            &end_label(m, cx.now),
            top(max, 0.05),
            " s",
            m.cursor.map(|t| t - end),
        );
        let (l, t) = split(rest, low.len() as u16);
        Paragraph::new(low).render(l, buf);
        if table {
            let mut rows = vec![Line::styled(
                format!(
                    "{:<12}{:>9}{:>11}{:>11}{:>12}{:>10}",
                    "device", "now s", "least win", "least ever", "below gtee", "in flight"
                ),
                th.fg(theme::TEXT_3),
            )];
            for (i, d) in h.devices.iter().enumerate() {
                let ds = at.and_then(|s| s.devices.get(i));
                let least_win = win
                    .iter()
                    .filter_map(|s| Val::of(queued(s, i), range::QUEUED).ok())
                    .fold(f64::INFINITY, f64::min);
                rows.push(Line::raw(format!(
                    "{:<12}{:>9}{:>11}{:>11}{:>12}{:>10}",
                    show(&d.name, 11),
                    at.map_or(Val::Missing, |s| Val::of(queued(s, i), range::QUEUED))
                        .text(3),
                    num(least_win.is_finite().then_some(least_win), 3),
                    ds.map_or(Val::Missing, |d| Val::of(d.min_queued_s, range::QUEUED))
                        .text(3),
                    ds.map_or(Val::Missing, |d| Val::of(
                        Some(d.below_guarantee_s),
                        range::QUEUED
                    ))
                    .text(1),
                    ds.and_then(|d| d.inflight_max_interval.or(d.inflight))
                        .map_or("—".into(), |n| n.to_string()),
                )));
            }
            Paragraph::new(rows).render(t, buf);
        }
        if stale {
            buf.set_style(area, th.dim());
        }
    }
}

// ---------------------------------------------------------------------
// Segment queues.

/// Each motor's segment queue on the picked device.
#[derive(Default)]
pub struct SegPanel {
    dev: Pick,
}

fn bar(th: &Theme, w: usize, frac: f64, tok: Token) -> Vec<Span<'static>> {
    let frac = frac.clamp(0.0, 1.0);
    let n = (frac * w as f64).round() as usize;
    vec![
        Span::styled("█".repeat(n), th.fg(tok)),
        Span::styled("░".repeat(w.saturating_sub(n)), th.fg(theme::BORDER)),
    ]
}

impl Panel for SegPanel {
    fn id(&self) -> PanelId {
        PanelId::MonSegments
    }
    fn title(&self) -> &'static str {
        "Segment queues"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _v: View) -> Option<String> {
        common_note(cx)
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        8
    }
    fn sync(&mut self, cx: &Cx, _v: View) {
        self.dev.pin(&device_names(&cx.extra.mon.hello()));
    }
    fn keys(&self, cx: &Cx, _v: View) -> Vec<KeyHint> {
        let mut v = common_keys(&cx.extra.mon);
        let n = cx.extra.mon.hello().devices.len();
        v.push(KeyHint::many(
            &[KeyId::Up, KeyId::Down],
            "↑↓",
            "device",
            (n < 2).then(|| "one device".to_string()),
        ));
        v
    }
    fn act(&mut self, k: KeyId, cx: &Cx, _v: View) -> Effect {
        let names = device_names(&cx.extra.mon.hello());
        match k {
            KeyId::Up => self.dev.step(&names, -1),
            KeyId::Down => self.dev.step(&names, 1),
            k => return common_act(k).unwrap_or(Effect::None),
        }
        Effect::None
    }
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let Some((area, stale)) = lead(buf, area, cx) else {
            return;
        };
        let m = &cx.extra.mon;
        let th = cx.th;
        let h = m.hello();
        let names = device_names(&h);
        let w = area.width as usize;
        let mut rows: Vec<Line> = Vec::new();
        let Some(di) = self.dev.idx(&names) else {
            let t = if self.dev.gone(&names) {
                format!(
                    "{} is no longer in the stream: ↑↓ picks another",
                    self.dev.name().unwrap_or("")
                )
            } else {
                "no devices in the stream".into()
            };
            Paragraph::new(Line::styled(show(&t, w), th.fg(theme::WARN))).render(area, buf);
            return;
        };
        let d = &h.devices[di];
        let win = m.window();
        let at = m.at_cursor(&win);
        let ds = at.and_then(|s| s.devices.get(di));
        let depth = f64::from(d.queue_depth.max(1));
        rows.push(Line::from(vec![
            Span::styled(show(&d.name, 20), panel::strong(th)),
            Span::styled(
                format!(
                    "  {} · depth {} · {} motors",
                    show(&d.link, 8),
                    d.queue_depth,
                    d.motors.len()
                ),
                th.fg(theme::TEXT_3),
            ),
        ]));
        if m.cursor.is_some() {
            rows.push(cursor_line(m, th, at, Vec::new()));
        }
        let nw = d
            .motors
            .iter()
            .map(|x| panel::width(&x.name))
            .max()
            .unwrap_or(1)
            .min(12);
        let bw = w.saturating_sub(nw + 18).max(4);
        let mut bad = 0;
        for (mi, mo) in d.motors.iter().enumerate() {
            let ms = ds.and_then(|x| x.motors.get(mi));
            let out = ms.and_then(|x| x.outstanding);
            let mut sp = vec![Span::styled(
                panel::pad(&panel::clean(&mo.name), nw + 1),
                th.fg(theme::TEXT_2),
            )];
            match out {
                Some(o) if (o as f64) <= depth * 4.0 => {
                    let f = o as f64 / depth;
                    let tok = if f < 0.25 { theme::WARN } else { theme::OK };
                    sp.extend(bar(th, bw, f, tok));
                    sp.push(Span::raw(format!(" {o:>3}/{}", d.queue_depth)));
                }
                Some(_) => {
                    bad += 1;
                    sp.push(Span::styled("invalid", th.fg(theme::FAULT)));
                }
                None => sp.push(Span::styled("— (no run streams)", th.dim())),
            }
            if let Some(wt) = ms.and_then(|x| x.waiting).filter(|w| *w > 0) {
                sp.push(Span::styled(format!(" +{wt} waiting"), th.dim()));
            }
            rows.push(Line::from(sp));
        }
        let segs = mean_1s(&win, range::RATE, |s| {
            s.devices.get(di).and_then(|x| x.segments_per_s)
        });
        let lim = d.seg_rate_link_per_s.filter(|l| l.is_finite() && *l > 0.0);
        let pct = match (segs.ok(), lim) {
            (Some(v), Some(l)) => format!(" ({:.0}% of the link's {}/s)", v / l * 100.0, short(l)),
            _ => String::new(),
        };
        rows.push(Line::styled(
            format!(
                "segments {}/s{pct}",
                match segs {
                    Val::Ok(v) => short(v),
                    x => x.text(0),
                }
            ),
            th.fg(theme::TEXT_2),
        ));
        if view == View::Zoomed {
            rows.push(Line::raw(""));
            rows.push(Line::styled(
                "queue fill over the window (least per column; green full, red empty)",
                th.fg(theme::TEXT_3),
            ));
            let end = m.end_t();
            let span = m.span_s();
            let cols = w.saturating_sub(nw + 1);
            for (mi, mo) in d.motors.iter().enumerate() {
                let mut cells: Vec<Option<f64>> = vec![None; cols];
                for s in &win {
                    let x = ((s.t_s - (end - span)) / span * cols as f64).floor();
                    if !(0.0..cols as f64).contains(&x) {
                        continue;
                    }
                    let v = s
                        .devices
                        .get(di)
                        .and_then(|d| d.motors.get(mi))
                        .and_then(|m| m.outstanding)
                        .map(|o| o as f64 / depth)
                        .filter(|f| *f <= 4.0);
                    if let Some(v) = v {
                        let c = &mut cells[x as usize];
                        *c = Some(c.map_or(v, |c: f64| c.min(v)));
                    }
                }
                let mut sp = vec![Span::styled(
                    panel::pad(&panel::clean(&mo.name), nw + 1),
                    th.fg(theme::TEXT_2),
                )];
                for c in cells {
                    sp.push(match c {
                        Some(v) => {
                            Span::styled(if th.colour { "█" } else { shade(v) }, th.fg(fill_tok(v)))
                        }
                        None => Span::styled("·", th.fg(theme::BORDER)),
                    });
                }
                rows.push(Line::from(sp));
            }
            rows.push(Line::raw(""));
            let mut sp = vec![Span::styled("steps/s now  ", th.fg(theme::TEXT_3))];
            for (mi, mo) in d.motors.iter().enumerate() {
                let v = ds
                    .and_then(|x| x.motors.get(mi))
                    .map_or(Val::Missing, |x| Val::of(x.steps_per_s, range::RATE));
                sp.push(Span::raw(format!(
                    "{} {}  ",
                    panel::clean(&mo.name),
                    match v {
                        Val::Ok(x) => short(x),
                        x => x.text(0),
                    }
                )));
            }
            rows.extend(
                panel::wrap_words(&Line::from(sp).to_string(), w)
                    .into_iter()
                    .map(Line::raw),
            );
        }
        if bad > 0 {
            rows.push(Line::styled(
                format!("{bad} invalid not drawn"),
                th.fg(theme::FAULT),
            ));
        }
        Paragraph::new(rows).render(area, buf);
        if stale {
            buf.set_style(area, th.dim());
        }
    }
}

fn fill_tok(v: f64) -> Token {
    match v {
        v if v < 0.2 => theme::RAMP_4,
        v if v < 0.4 => theme::RAMP_3,
        v if v < 0.6 => theme::RAMP_2,
        v if v < 0.8 => theme::RAMP_1,
        _ => theme::OK,
    }
}

fn shade(v: f64) -> &'static str {
    match v {
        v if v < 0.25 => "░",
        v if v < 0.5 => "▒",
        v if v < 0.75 => "▓",
        _ => "█",
    }
}

// ---------------------------------------------------------------------
// Toolhead speed.

/// Toolhead speed, position and planning.
#[derive(Default)]
pub struct MotionPanel;

impl Panel for MotionPanel {
    fn id(&self) -> PanelId {
        PanelId::MonMotion
    }
    fn title(&self) -> &'static str {
        "Toolhead speed"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _v: View) -> Option<String> {
        common_note(cx)
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        10
    }
    fn keys(&self, cx: &Cx, _v: View) -> Vec<KeyHint> {
        common_keys(&cx.extra.mon)
    }
    fn act(&mut self, k: KeyId, _cx: &Cx, _v: View) -> Effect {
        common_act(k).unwrap_or(Effect::None)
    }
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let Some((area, stale)) = lead(buf, area, cx) else {
            return;
        };
        let m = &cx.extra.mon;
        let th = cx.th;
        let win = m.window();
        let end = m.end_t();
        let span = m.span_s();
        let at = m.at_cursor(&win);
        let (sp, bad) = series(&win, end, range::SPEED, |s| s.motion.speed_mm_s);
        let max = sp.iter().map(|p| p.1).fold(0.0, f64::max);
        let w = area.width as usize;
        let mut low: Vec<Line> = Vec::new();
        if m.cursor.is_some() {
            low.push(cursor_line(m, th, at, Vec::new()));
        }
        if let Some(s) = at {
            let mo = &s.motion;
            let p = |v: Option<f64>| Val::of(v, range::POS).text(2);
            let mut g: Vec<Vec<Span<'static>>> = vec![
                vec![Span::styled(
                    format!("{} mm/s  ", Val::of(mo.speed_mm_s, range::SPEED).text(0)),
                    panel::strong(th),
                )],
                vec![Span::raw(format!(
                    "X {}  Y {}  Z {}  E {}  ",
                    p(mo.toolhead_mm[0]),
                    p(mo.toolhead_mm[1]),
                    p(mo.toolhead_mm[2]),
                    p(mo.extruder_mm)
                ))],
                vec![Span::styled(
                    format!(
                        "ahead {} s · window {} · pending {}",
                        Val::of(Some(mo.ahead_s), range::AHEAD).text(2),
                        mo.window,
                        mo.pending
                    ),
                    th.fg(theme::TEXT_2),
                )],
            ];
            if let Some(b) = bad_note(bad) {
                g.push(vec![b.style(th.fg(theme::FAULT))]);
            }
            low.extend(panel::pack(g, w));
        }
        let zoomed = view == View::Zoomed;
        let extra: Vec<Line> = if zoomed {
            at.map(|s| {
                let mo = &s.motion;
                let mut v = vec![Line::styled(
                    format!(
                        "segments {}/s · merged {} · moves {} · runs {} · planned {}",
                        match mean_1s(&win, range::RATE, |x| x.motion.segments_per_s) {
                            Val::Ok(x) => short(x),
                            x => x.text(0),
                        },
                        Val::of(mo.merged_share, range::SHARE)
                            .ok()
                            .map_or("—".into(), |x| format!("{:.0}%", x * 100.0)),
                        mo.moves,
                        mo.runs,
                        dur(Some(mo.planned_s)),
                    ),
                    th.fg(theme::TEXT_2),
                )];
                if let Some(f) = &mo.last_fault {
                    v.push(Line::styled(
                        show(&format!("last fault: {f}"), w),
                        th.fg(theme::FAULT),
                    ));
                }
                v
            })
            .unwrap_or_default()
        } else {
            Vec::new()
        };
        let avail = area.height.saturating_sub((low.len() + extra.len()) as u16);
        let (c1, c2) = if zoomed {
            let h1 = avail * 3 / 5;
            (h1, avail - h1)
        } else {
            (avail, 0)
        };
        let (a1, rest) = split(area, c1);
        chart(
            buf,
            a1,
            th,
            &[Trace {
                tok: theme::ACCENT,
                pts: sp,
                dotted: false,
            }],
            span,
            &end_label(m, cx.now),
            top(max, 10.0),
            "",
            m.cursor.map(|t| t - end),
        );
        let (a2, rest) = split(rest, c2);
        if zoomed {
            let (ah, b2) = series(&win, end, range::AHEAD, |s| Some(s.motion.ahead_s));
            let mx = ah.iter().map(|p| p.1).fold(0.0, f64::max);
            let (t, r) = split(a2, 1);
            Paragraph::new(Line::styled(
                format!(
                    "motion planned ahead, s{}",
                    if b2 > 0 {
                        format!(" ({b2} invalid not drawn)")
                    } else {
                        String::new()
                    }
                ),
                th.fg(theme::TEXT_3),
            ))
            .render(t, buf);
            chart(
                buf,
                r,
                th,
                &[Trace {
                    tok: theme::series(2),
                    pts: ah,
                    dotted: false,
                }],
                span,
                &end_label(m, cx.now),
                top(mx, 0.5),
                " s",
                m.cursor.map(|t| t - end),
            );
        }
        low.extend(extra);
        Paragraph::new(low).render(rest, buf);
        if stale {
            buf.set_style(area, th.dim());
        }
    }
}

// ---------------------------------------------------------------------
// Heaters.

/// Heater traces with their targets and power.
#[derive(Default)]
pub struct HeatPanel;

impl Panel for HeatPanel {
    fn id(&self) -> PanelId {
        PanelId::MonHeaters
    }
    fn title(&self) -> &'static str {
        "Heaters"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _v: View) -> Option<String> {
        common_note(cx)
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        10
    }
    fn keys(&self, cx: &Cx, _v: View) -> Vec<KeyHint> {
        common_keys(&cx.extra.mon)
    }
    fn act(&mut self, k: KeyId, _cx: &Cx, _v: View) -> Effect {
        common_act(k).unwrap_or(Effect::None)
    }
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let Some((area, stale)) = lead(buf, area, cx) else {
            return;
        };
        let m = &cx.extra.mon;
        let th = cx.th;
        // The live model's toolheads (none in a replay: series colours).
        let hot = cx.tool_heaters();
        let h = m.hello();
        let win = m.window();
        let end = m.end_t();
        let span = m.span_s();
        let at = m.at_cursor(&win);
        let mut traces = Vec::new();
        let mut power = Vec::new();
        let mut bad = 0;
        let mut max: f64 = 50.0;
        for (i, name) in h.heaters.iter().enumerate() {
            let tok = theme::heater_token(name, i, &hot);
            let (t, b1) = series(&win, end, range::TEMP, |s| {
                s.heaters.get(i).and_then(|x| x.temp_c)
            });
            let (g, b2) = series(&win, end, range::TEMP, |s| {
                s.heaters.get(i).map(|x| x.target_c).filter(|t| *t != 0.0)
            });
            let (p, b3) = series(&win, end, range::SHARE, |s| {
                s.heaters.get(i).map(|x| x.duty)
            });
            bad += b1 + b2 + b3;
            max = t.iter().chain(&g).map(|p| p.1).fold(max, f64::max);
            traces.push(Trace {
                tok,
                pts: g,
                dotted: true,
            });
            traces.push(Trace {
                tok,
                pts: t,
                dotted: false,
            });
            power.push(Trace {
                tok,
                pts: p.into_iter().map(|(x, y)| (x, y * 100.0)).collect(),
                dotted: false,
            });
        }
        let w = area.width as usize;
        let mut low: Vec<Line> = Vec::new();
        if m.cursor.is_some() {
            low.push(cursor_line(m, th, at, Vec::new()));
        }
        let nw = h
            .heaters
            .iter()
            .map(|n| panel::width(n))
            .max()
            .unwrap_or(4)
            .min(14);
        for (i, name) in h.heaters.iter().enumerate() {
            let hs = at.and_then(|s| s.heaters.get(i));
            let t = hs.map_or(Val::Missing, |x| Val::of(x.temp_c, range::TEMP));
            let g = hs.map_or(Val::Missing, |x| Val::of(Some(x.target_c), range::TEMP));
            let d = hs.map_or(Val::Missing, |x| Val::of(Some(x.duty), range::SHARE));
            let mut sp = vec![
                sq(th, theme::heater_token(name, i, &hot)),
                Span::styled(panel::pad(&panel::clean(name), nw + 1), th.fg(theme::TEXT)),
                Span::styled(
                    format!("{:>7}", t.text(1)),
                    th.bold(th.fg(theme::heater_token(name, i, &hot))),
                ),
                Span::styled(
                    format!(
                        " / {:<6}°C ",
                        match g {
                            Val::Ok(0.0) => "off".into(),
                            g => g.text(0),
                        }
                    ),
                    th.fg(theme::TEXT_2),
                ),
            ];
            match d {
                Val::Ok(x) => {
                    let bw = w.saturating_sub(nw + 30).clamp(0, 20);
                    if bw >= 4 {
                        sp.extend(bar(th, bw, x, theme::heater_token(name, i, &hot)));
                    }
                    sp.push(Span::raw(format!(" {:>3.0}%", x * 100.0)));
                }
                v => sp.push(Span::styled(
                    format!("power {}", v.text(0)),
                    th.fg(theme::FAULT),
                )),
            }
            low.push(Line::from(sp));
        }
        if bad > 0 {
            low.push(Line::styled(
                format!("{bad} invalid not drawn"),
                th.fg(theme::FAULT),
            ));
        }
        for c in &h.load_cells {
            low.push(Line::styled(
                load_cell_text(m, &c.name, m.cursor.unwrap_or(end), span),
                th.fg(theme::TEXT_2),
            ));
        }
        let zoomed = view == View::Zoomed;
        let fans: Vec<Line> = if zoomed {
            at.map(|s| {
                let g: Vec<Vec<Span<'static>>> = s
                    .fans
                    .iter()
                    .zip(&h.fans)
                    .enumerate()
                    .map(|(k, (f, name))| {
                        let held = match (f.forced, h.fan_heaters.get(k)) {
                            (true, Some(Some(hn))) => format!(" (held on by {})", panel::clean(hn)),
                            (true, _) => " (held on)".into(),
                            _ => String::new(),
                        };
                        vec![Span::raw(format!(
                            "fan {} {}{held}   ",
                            panel::clean(name),
                            Val::of(Some(f.running()), range::SHARE)
                                .ok()
                                .map_or("invalid".into(), |x| format!("{:.0}%", x * 100.0))
                        ))]
                    })
                    .collect();
                panel::pack(g, w)
            })
            .unwrap_or_default()
        } else {
            Vec::new()
        };
        let avail = area.height.saturating_sub((low.len() + fans.len()) as u16);
        let (c1, c2) = if zoomed {
            let a = avail * 3 / 5;
            (a, avail - a)
        } else {
            (avail, 0)
        };
        let (a1, rest) = split(area, c1);
        chart(
            buf,
            a1,
            th,
            &traces,
            span,
            &end_label(m, cx.now),
            top(max, 50.0),
            "°C",
            m.cursor.map(|t| t - end),
        );
        let (a2, rest) = split(rest, c2);
        if zoomed {
            let (t, r) = split(a2, 1);
            Paragraph::new(Line::styled("power, %", th.fg(theme::TEXT_3))).render(t, buf);
            chart(
                buf,
                r,
                th,
                &power,
                span,
                &end_label(m, cx.now),
                100.0,
                "%",
                m.cursor.map(|t| t - end),
            );
        }
        low.extend(fans);
        Paragraph::new(low).render(rest, buf);
        if stale {
            buf.set_style(area, th.dim());
        }
    }
}

/// One line on load cell `name` at stream time `at`: its newest reading
/// at or before then (raw, and the tare of its approach and the force
/// from it while the approach ran: a tare applies until the approach's
/// `end`), the readings in the `span` s before, and those lost.
pub fn load_cell_text(m: &Mon, name: &str, at: f64, span: f64) -> String {
    let shown = panel::clean(name);
    let (mut last, mut n, mut lost, mut marks_lost) = (None, 0usize, 0u64, 0u64);
    for r in m.hist.load_cells.iter().filter(|r| r.name == name) {
        for (t, c) in r.sample_t_s.iter().zip(&r.counts) {
            if *t <= at {
                if *t >= at - span {
                    n += 1;
                }
                if let Some(c) = c {
                    last = Some((*t, *c));
                }
            }
        }
        if r.t_s <= at && r.t_s >= at - span {
            lost += r.dropped;
            marks_lost += r.marks_dropped;
        }
    }
    let Some((t, raw)) = last else {
        return format!(
            "load cell {shown}: no readings (it streams during LOAD_CELL_READ, homing and probing)"
        );
    };
    // The newest tare or end at or before the reading (marks are oldest
    // first in each record, records oldest first).
    let mut tare = None;
    for k in m
        .hist
        .load_cells
        .iter()
        .filter(|r| r.name == name)
        .flat_map(|r| &r.marks)
    {
        match k.kind.as_str() {
            "tare" if k.t_s <= t => tare = k.counts,
            "end" if k.t_s <= t => tare = None,
            _ => {}
        }
    }
    let mut out = format!("load cell {shown} {raw} counts");
    if let Some(tare) = tare {
        out += &format!(", tare {tare}, {:+}", i64::from(raw) - i64::from(tare));
    }
    out += &format!(", {} ago; {n} in the window", short_age(at - t));
    if lost > 0 {
        out += &format!(", {lost} lost");
    }
    if marks_lost > 0 {
        out += &format!(", {marks_lost} marks lost");
    }
    out
}

fn short_age(s: f64) -> String {
    if s < 60.0 {
        format!("{s:.1} s")
    } else {
        format!("{:.0} min", s / 60.0)
    }
}

// ---------------------------------------------------------------------
// Links and clocks.

/// Each device's link and clock model, and the host's timing.
#[derive(Default)]
pub struct LinkPanel {
    dev: Pick,
}

impl Panel for LinkPanel {
    fn id(&self) -> PanelId {
        PanelId::MonLinks
    }
    fn title(&self) -> &'static str {
        "Links and clocks"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _v: View) -> Option<String> {
        common_note(cx)
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        8
    }
    fn sync(&mut self, cx: &Cx, _v: View) {
        self.dev.pin(&device_names(&cx.extra.mon.hello()));
    }
    fn keys(&self, cx: &Cx, view: View) -> Vec<KeyHint> {
        let mut v = common_keys(&cx.extra.mon);
        if view == View::Zoomed {
            let n = cx.extra.mon.hello().devices.len();
            v.push(KeyHint::many(
                &[KeyId::Up, KeyId::Down],
                "↑↓",
                "device",
                (n < 2).then(|| "one device".to_string()),
            ));
        }
        v
    }
    fn act(&mut self, k: KeyId, cx: &Cx, _v: View) -> Effect {
        let names = device_names(&cx.extra.mon.hello());
        match k {
            KeyId::Up => self.dev.step(&names, -1),
            KeyId::Down => self.dev.step(&names, 1),
            k => return common_act(k).unwrap_or(Effect::None),
        }
        Effect::None
    }
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, view: View) {
        let Some((area, stale)) = lead(buf, area, cx) else {
            return;
        };
        let m = &cx.extra.mon;
        let th = cx.th;
        let h = m.hello();
        let win = m.window();
        let at = m.at_cursor(&win);
        let zoomed = view == View::Zoomed;
        let mut rows: Vec<Line> = Vec::new();
        if m.cursor.is_some() {
            rows.push(cursor_line(m, th, at, Vec::new()));
        }
        rows.push(Line::styled(
            format!(
                "{:<11}{:<6}{:>9}{:>8}{:>9}{:>8}{:>8}{:>6}{:>6}",
                "device", "link", "rtt µs", "± µs", "ppm", "tx B/s", "rx B/s", "drop", "fly"
            ),
            th.fg(theme::TEXT_3),
        ));
        let names = device_names(&h);
        let picked = self.dev.idx(&names);
        for (i, d) in h.devices.iter().enumerate() {
            let ds = at.and_then(|s| s.devices.get(i));
            let l = ds.map(|d| &d.link);
            let c = ds.map(|d| &d.clock);
            let failed = l.and_then(|l| l.failed.as_deref());
            let drops = l.map(|l| {
                l.prio_failed
                    .saturating_add(l.alive_dropped)
                    .saturating_add(l.stop_dropped)
                    .saturating_add(l.inbox_dropped)
            });
            let mark = if zoomed && picked == Some(i) {
                "▸"
            } else {
                " "
            };
            let mut sp = vec![
                Span::styled(mark, th.fg(theme::ACCENT)),
                Span::styled(
                    panel::pad(&panel::clean(&d.name), 10),
                    th.fg(theme::series(i)),
                ),
                if failed.is_some() {
                    Span::styled(panel::pad("FAILED", 6), th.bold(th.fg(theme::FAULT)))
                } else {
                    Span::raw(panel::pad(&panel::clean(&d.link), 6))
                },
            ];
            let rtt = c.map_or(Val::Missing, |c| Val::of(c.rtt_us, range::MICROS));
            let unc = c.map_or(Val::Missing, |c| Val::of(c.uncertainty_us, range::MICROS));
            let ppm = c.map_or(Val::Missing, |c| Val::of(Some(c.ppm), range::PPM));
            let tx = mean_1s(&win, range::RATE, |s| {
                s.devices.get(i).and_then(|d| d.link.tx_bytes_per_s)
            });
            let rx = mean_1s(&win, range::RATE, |s| {
                s.devices.get(i).and_then(|d| d.link.rx_bytes_per_s)
            });
            let cell = |v: Val, d: usize| match v {
                Val::Ok(x) if d == 9 => short(x),
                v => v.text(d),
            };
            sp.push(Span::raw(format!(
                "{:>9}{:>8}{:>9}{:>8}{:>8}",
                cell(rtt, 0),
                cell(unc, 0),
                match ppm {
                    Val::Ok(x) => format!("{x:+.1}"),
                    v => v.text(1),
                },
                cell(tx, 9),
                cell(rx, 9),
            )));
            let dn = drops.unwrap_or(0);
            sp.push(Span::styled(
                format!("{:>6}", drops.map_or("—".into(), |n| short(n as f64))),
                if dn > 0 {
                    th.fg(theme::WARN)
                } else {
                    th.fg(theme::TEXT)
                },
            ));
            sp.push(Span::raw(format!(
                "{:>6}",
                ds.and_then(|d| d.inflight)
                    .map_or("—".into(), |n| n.to_string())
            )));
            rows.push(Line::from(sp));
            if let Some(f) = failed {
                rows.push(Line::styled(
                    show(&format!("  {}: {f}", d.name), area.width as usize),
                    th.fg(theme::FAULT),
                ));
            }
        }
        let host = at.map(|s| {
            format!(
                "host: motion pass max {} µs · wake late max {} µs · tap hold {} µs",
                Val::of(s.motion.pass_max_us, range::MICROS).text(0),
                Val::of(s.motion.wake_late_max_us, range::MICROS).text(0),
                Val::of(Some(s.tap.hold_us), range::MICROS).text(0),
            )
        });
        if let Some(t) = host {
            rows.push(Line::styled(
                show(&t, area.width as usize),
                th.fg(theme::TEXT_2),
            ));
        }
        rows.push(Line::styled("device load: not in the stream yet", th.dim()));
        let (top_a, rest) = split(area, rows.len() as u16);
        Paragraph::new(rows).render(top_a, buf);
        if zoomed && let Some(di) = picked {
            let end = m.end_t();
            let span = m.span_s();
            let (rtt, b1) = series(&win, end, range::MICROS, |s| {
                s.devices.get(di).and_then(|d| d.clock.rtt_us)
            });
            let (snd, b2) = series(&win, end, range::MICROS, |s| {
                s.devices.get(di).and_then(|d| d.link.send_max_us)
            });
            let (pass, b3) = series(&win, end, range::MICROS, |s| s.motion.pass_max_us);
            let (late, b4) = series(&win, end, range::MICROS, |s| s.motion.wake_late_max_us);
            let half = rest.height / 2;
            let (r1, r2) = split(rest, half);
            let label = |a: Rect, t: String| {
                let (l, c) = split(a, 1);
                (l, c, t)
            };
            let (l1, c1, t1) = label(
                r1,
                format!(
                    "{}: ■ round trip  ■ longest send, µs{}",
                    panel::clean(&names[di]),
                    if b1 + b2 > 0 {
                        format!(" ({} invalid not drawn)", b1 + b2)
                    } else {
                        String::new()
                    }
                ),
            );
            Paragraph::new(Line::styled(
                show(&t1, area.width as usize),
                th.fg(theme::TEXT_3),
            ))
            .render(l1, buf);
            let mx = rtt.iter().chain(&snd).map(|p| p.1).fold(0.0, f64::max);
            chart(
                buf,
                c1,
                th,
                &[
                    Trace {
                        tok: theme::series(0),
                        pts: rtt,
                        dotted: false,
                    },
                    Trace {
                        tok: theme::series(1),
                        pts: snd,
                        dotted: false,
                    },
                ],
                span,
                &end_label(m, cx.now),
                top(mx, 100.0),
                "",
                m.cursor.map(|t| t - end),
            );
            let (l2, c2, t2) = label(
                r2,
                format!(
                    "host: ■ longest motion pass  ■ latest wake, µs{}",
                    if b3 + b4 > 0 {
                        format!(" ({} invalid not drawn)", b3 + b4)
                    } else {
                        String::new()
                    }
                ),
            );
            Paragraph::new(Line::styled(
                show(&t2, area.width as usize),
                th.fg(theme::TEXT_3),
            ))
            .render(l2, buf);
            let mx = pass.iter().chain(&late).map(|p| p.1).fold(0.0, f64::max);
            chart(
                buf,
                c2,
                th,
                &[
                    Trace {
                        tok: theme::series(2),
                        pts: pass,
                        dotted: false,
                    },
                    Trace {
                        tok: theme::series(3),
                        pts: late,
                        dotted: false,
                    },
                ],
                span,
                &end_label(m, cx.now),
                top(mx, 100.0),
                "",
                m.cursor.map(|t| t - end),
            );
        }
        if stale {
            buf.set_style(area, th.dim());
        }
    }
}

// ---------------------------------------------------------------------
// Events.

/// The stream's events (state changes, faults, warnings), newest last.
#[derive(Default)]
pub struct EventsPanel {
    /// Rows scrolled back from the newest.
    scroll: usize,
}

impl EventsPanel {
    fn shown(m: &Mon) -> Vec<&Event> {
        let end = m.end_t();
        let paused = m.paused_at.is_some();
        m.hist
            .events
            .iter()
            .filter(|e| !paused || e.t_s <= end + 1e-9)
            .collect()
    }
}

impl Panel for EventsPanel {
    fn id(&self) -> PanelId {
        PanelId::MonEvents
    }
    fn title(&self) -> &'static str {
        "Events"
    }
    fn reads(&self) -> &'static [&'static str] {
        &[]
    }
    fn note(&self, cx: &Cx, _v: View) -> Option<String> {
        let m = &cx.extra.mon;
        let mut n = common_note(cx).unwrap_or_default();
        if m.dropped > 0 || m.garbage > 0 {
            n += &format!(" · {} dropped, {} not records", m.dropped, m.garbage);
        }
        Some(n)
    }
    fn rows(&self, _cx: &Cx) -> u16 {
        6
    }
    fn keys(&self, cx: &Cx, _v: View) -> Vec<KeyHint> {
        let mut v = common_keys(&cx.extra.mon);
        v.push(KeyHint::many(
            &[KeyId::PageUp, KeyId::PageDown],
            "PgUp PgDn",
            "scroll",
            None,
        ));
        v
    }
    fn act(&mut self, k: KeyId, cx: &Cx, _v: View) -> Effect {
        let n = Self::shown(&cx.extra.mon).len();
        match k {
            KeyId::PageUp => self.scroll = (self.scroll + 5).min(n.saturating_sub(1)),
            KeyId::PageDown => self.scroll = self.scroll.saturating_sub(5),
            k => return common_act(k).unwrap_or(Effect::None),
        }
        Effect::None
    }
    fn draw(&self, buf: &mut Buffer, area: Rect, cx: &Cx, _view: View) {
        let Some((area, stale)) = lead(buf, area, cx) else {
            return;
        };
        let m = &cx.extra.mon;
        let th = cx.th;
        let w = area.width as usize;
        let ev = Self::shown(m);
        let mut rows: Vec<Line> = Vec::new();
        if let Some(n) = &m.reset_note {
            for l in panel::wrap_words(n, w.max(1)).into_iter().take(3) {
                rows.push(Line::styled(l, th.fg(theme::WARN)));
            }
        }
        if ev.is_empty() {
            rows.push(Line::styled("no events in the stream yet", th.dim()));
        }
        let h = (area.height as usize).saturating_sub(rows.len());
        let scroll = self.scroll.min(ev.len().saturating_sub(1));
        let stop = ev.len().saturating_sub(scroll);
        let start = stop.saturating_sub(h);
        for e in &ev[start..stop] {
            let st = match e.level.as_str() {
                "fault" => th.fg(theme::FAULT),
                "warn" => th.fg(theme::WARN),
                _ => th.fg(theme::TEXT_2),
            };
            let text = format!(
                "{} {:<5} {}: {}",
                clock_s(e.t_s),
                e.level,
                e.source,
                e.message
            );
            rows.push(Line::styled(show(&text, w), st));
        }
        if scroll > 0 {
            rows.push(Line::styled(format!("… {scroll} newer (PgDn)"), th.dim()));
        }
        Paragraph::new(rows).render(area, buf);
        if stale {
            buf.set_style(area, th.dim());
        }
    }
}

/// The Monitor tab's panels, in focus order.
pub fn monitor_tab() -> Vec<Box<dyn Panel>> {
    vec![
        Box::new(QueuePanel),
        Box::new(MotionPanel),
        Box::new(SegPanel::default()),
        Box::new(HeatPanel),
        Box::new(LinkPanel::default()),
        Box::new(EventsPanel::default()),
    ]
}
