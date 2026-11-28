// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded history of one tap stream: every snapshot of the last
//! [`History::recent_s`] seconds, one per [`History::old_every_s`] beyond
//! that (up to a cap), and the recent events.

use kiseki_telemetry::{Event, Hello, Record, Snapshot};
use std::collections::VecDeque;
use std::sync::Arc;

/// Default full-rate span, s (5 minutes at 20 Hz: 6000 snapshots).
pub const RECENT_S: f64 = 300.0;
/// Default spacing of the decimated history, s.
pub const OLD_EVERY_S: f64 = 1.0;
/// Default decimated snapshots kept (2 hours at 1 s).
pub const OLD_CAP: usize = 7200;
/// Events kept.
pub const EVENTS_CAP: usize = 500;
/// Events compared when dropping a repeat (a reconnect to the same tap
/// replays its ring of recent events).
const EVENT_DUP_WINDOW: usize = 128;
/// Longest line the readers accept, bytes.
pub const MAX_LINE: usize = 1 << 20;

/// A snapshot with the line it arrived as. Both are shared (`Arc`): the
/// terminal UI and the web clients hold pointers, never copies, and the
/// history lock is held only to copy those pointers.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The parsed snapshot.
    pub snap: Arc<Snapshot>,
    /// The line as received (no newline).
    pub line: Arc<str>,
}

/// What [`History::push`] did, for the web feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushed {
    /// Added: forward the line.
    Added,
    /// A repeat (an event the monitor already had, a hello identical to
    /// the current one): the history was kept; do not forward.
    Repeat,
    /// The history was cleared (a different hello, or `seq` or time went
    /// backwards): forward the hello first (see [`History::hello_line`])
    /// when this was not itself the hello.
    Reset,
}

/// A bounded selection for a new web client: pointers only.
#[derive(Debug, Clone, Default)]
pub struct Backlog {
    /// The hello line.
    pub hello: Option<Arc<str>>,
    /// Snapshot lines, oldest first.
    pub snaps: Vec<Arc<str>>,
    /// Event lines in the range, oldest first.
    pub events: Vec<Arc<str>>,
}

/// History of one stream.
#[derive(Debug, Clone)]
pub struct History {
    /// The stream's hello (`None` before one arrived).
    pub hello: Option<Hello>,
    hello_line: Option<Arc<str>>,
    recent: VecDeque<Entry>,
    old: VecDeque<Entry>,
    /// Recent events, oldest first.
    pub events: VecDeque<Event>,
    event_lines: VecDeque<Arc<str>>,
    /// Full-rate span, s.
    pub recent_s: f64,
    /// Decimated spacing, s.
    pub old_every_s: f64,
    /// Decimated cap.
    pub old_cap: usize,
    /// Snapshots the tap dropped (gaps in `seq`, a reconnect included).
    pub dropped: u64,
    /// Records received.
    pub received: u64,
    /// Times the same tap was reconnected with the history kept.
    pub reconnects: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new(RECENT_S, OLD_EVERY_S, OLD_CAP)
    }
}

impl History {
    /// Empty history with the given bounds.
    pub fn new(recent_s: f64, old_every_s: f64, old_cap: usize) -> Self {
        Self {
            hello: None,
            hello_line: None,
            recent: VecDeque::new(),
            old: VecDeque::new(),
            events: VecDeque::new(),
            event_lines: VecDeque::new(),
            recent_s,
            old_every_s,
            old_cap,
            dropped: 0,
            received: 0,
            reconnects: 0,
        }
    }

    /// Full-rate entries kept at most: twice what the span holds at the
    /// stream's interval (a stream whose time stops advancing cannot grow
    /// the history without bound).
    fn recent_cap(&self) -> usize {
        let dt = self
            .hello
            .as_ref()
            .map_or(0.05, |h| h.interval_s)
            .clamp(0.001, 10.0);
        ((self.recent_s / dt) as usize * 2).max(16)
    }

    fn clear_stream(&mut self) {
        let received = self.received;
        *self = Self::new(self.recent_s, self.old_every_s, self.old_cap);
        self.received = received;
    }

    /// Add a record that arrived as `line`. A hello identical to the
    /// current one (the same tap, reconnected) keeps the history; any
    /// other hello starts a new stream. A snapshot whose `seq` or time
    /// went backwards is a new tap without a hello seen: also a new
    /// stream.
    pub fn push(&mut self, r: Record, line: Arc<str>) -> Pushed {
        if !matches!(r, Record::Snap(_)) {
            self.received += 1;
        }
        match r {
            Record::Hello(h) => {
                if self.hello.as_ref() == Some(&h) {
                    self.reconnects += 1;
                    return Pushed::Repeat;
                }
                self.clear_stream();
                self.hello = Some(h);
                self.hello_line = Some(line);
                Pushed::Reset
            }
            Record::Event(e) => {
                let dup = self
                    .events
                    .iter()
                    .rev()
                    .take(EVENT_DUP_WINDOW)
                    .any(|x| x.t_s == e.t_s && x.message == e.message && x.source == e.source);
                if dup {
                    return Pushed::Repeat;
                }
                self.events.push_back(e);
                self.event_lines.push_back(line);
                if self.events.len() > EVENTS_CAP {
                    self.events.pop_front();
                    self.event_lines.pop_front();
                }
                Pushed::Added
            }
            Record::Snap(s) => self.push_snap(Arc::new(s), line),
            // Written by the monitor's own web feed, never by a tap.
            Record::BacklogEnd => Pushed::Repeat,
        }
    }

    /// Add a snapshot already behind an `Arc` (so two histories can share
    /// it). Counted as received.
    pub fn push_snap(&mut self, s: Arc<Snapshot>, line: Arc<str>) -> Pushed {
        self.received += 1;
        let mut out = Pushed::Added;
        if let Some(l) = self.recent.back().map(|e| &e.snap) {
            if s.seq <= l.seq || s.t_s < l.t_s {
                // A new tap, no hello seen: a new stream (keep the
                // hello: the web clients are sent it again).
                let (h, hl) = (self.hello.take(), self.hello_line.take());
                self.clear_stream();
                self.hello = h;
                self.hello_line = hl;
                out = Pushed::Reset;
            } else if s.seq > l.seq + 1 {
                self.dropped += s.seq - l.seq - 1;
            }
        }
        let t = s.t_s;
        self.recent.push_back(Entry { snap: s, line });
        let cap = self.recent_cap();
        while self
            .recent
            .front()
            .is_some_and(|f| f.snap.t_s < t - self.recent_s)
            || self.recent.len() > cap
        {
            let Some(f) = self.recent.pop_front() else {
                break;
            };
            if self
                .old
                .back()
                .is_none_or(|o| f.snap.t_s >= o.snap.t_s + self.old_every_s)
            {
                self.old.push_back(f);
                if self.old.len() > self.old_cap {
                    self.old.pop_front();
                }
            }
        }
        out
    }

    /// [`History::push`] of a record without a received line (tests,
    /// tools): the line is the record serialised.
    pub fn push_record(&mut self, r: Record) -> Pushed {
        let l: Arc<str> = r.to_line().into();
        self.push(r, l)
    }

    /// The hello line (what a web client starts with).
    pub fn hello_line(&self) -> Option<&Arc<str>> {
        self.hello_line.as_ref()
    }

    /// The newest snapshot.
    pub fn latest(&self) -> Option<&Snapshot> {
        self.recent.back().map(|e| &*e.snap)
    }

    /// Snapshots kept (both tiers).
    pub fn len(&self) -> usize {
        self.recent.len() + self.old.len()
    }

    /// No snapshot yet.
    pub fn is_empty(&self) -> bool {
        self.recent.is_empty()
    }

    fn all(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.old.iter().chain(self.recent.iter())
    }

    /// Snapshots with `end - span <= t_s <= end`, oldest first.
    pub fn window(&self, end: f64, span: f64) -> Vec<&Snapshot> {
        let from = end - span;
        self.all()
            .map(|e| &*e.snap)
            .filter(|s| s.t_s >= from && s.t_s <= end)
            .collect()
    }

    /// What a new web client starts with: the last `full_s` seconds at
    /// full rate, one snapshot per `every_s` before that, at most `cap`
    /// snapshots (the oldest are dropped first), and every event kept.
    /// Copies pointers only.
    pub fn backlog(&self, full_s: f64, every_s: f64, cap: usize) -> Backlog {
        let mut b = Backlog {
            hello: self.hello_line.clone(),
            ..Backlog::default()
        };
        let Some(newest) = self.recent.back().map(|e| e.snap.t_s) else {
            b.events = self.event_lines.iter().cloned().collect();
            return b;
        };
        let split = newest - full_s;
        // Newest first, so the cap keeps the newest.
        let mut last_old: Option<f64> = None;
        let mut picked: Vec<&Entry> = Vec::new();
        for e in self.all().rev() {
            if picked.len() >= cap {
                break;
            }
            let t = e.snap.t_s;
            if t >= split {
                picked.push(e);
            } else if last_old.is_none_or(|l| l - t >= every_s) {
                last_old = Some(t);
                picked.push(e);
            }
        }
        b.snaps = picked.into_iter().rev().map(|e| e.line.clone()).collect();
        // Every event kept (at most 500): they explain the state, however
        // far back the snapshots go.
        b.events = self.event_lines.iter().cloned().collect();
        b
    }

    /// Snapshot and event lines with `from <= t_s <= to`, merged by time,
    /// snapshots decimated to one per `step` seconds (`step <= 0`: choose
    /// the step so that at most `max_snaps` snapshots result).
    /// Pointers only.
    pub fn range(&self, from: f64, to: f64, step: f64, max_snaps: usize) -> Vec<Arc<str>> {
        let step = if step > 0.0 {
            step
        } else {
            ((to - from) / max_snaps.max(1) as f64).max(0.0)
        };
        let mut out: Vec<(f64, Arc<str>)> = Vec::new();
        let mut last: Option<f64> = None;
        for e in self.all() {
            let t = e.snap.t_s;
            if t < from || t > to {
                continue;
            }
            if last.is_none_or(|l| t - l >= step) {
                last = Some(t);
                out.push((t, e.line.clone()));
            }
        }
        out.truncate(max_snaps.max(1));
        for (e, l) in self.events.iter().zip(&self.event_lines) {
            if e.t_s >= from && e.t_s <= to {
                out.push((e.t_s, l.clone()));
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|(_, l)| l).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(seq: u64, t: f64) -> Record {
        Record::Snap(Snapshot {
            seq,
            t_s: t,
            ..Snapshot::default()
        })
    }

    fn ev(t: f64, m: &str) -> Record {
        Record::Event(Event {
            t_s: t,
            level: "info".into(),
            source: "machine".into(),
            message: m.into(),
        })
    }

    #[test]
    fn decimates_and_counts_gaps() {
        let mut h = History::new(10.0, 1.0, 5);
        h.push_record(Record::Hello(Hello::default()));
        for i in 0..400u64 {
            if i == 7 {
                continue;
            }
            h.push_record(snap(i + 1, i as f64 * 0.05));
        }
        assert_eq!(h.dropped, 1);
        let w = h.window(100.0, 100.0);
        // 10 s full rate (201 snapshots) plus at most 5 decimated.
        assert!(w.len() <= 206 && w.len() > 200, "{}", w.len());
        assert!(w.windows(2).all(|p| p[1].t_s > p[0].t_s));
        let other = Hello {
            printer: "other".into(),
            ..Hello::default()
        };
        assert_eq!(h.push_record(Record::Hello(other)), Pushed::Reset);
        assert!(h.is_empty());
    }

    #[test]
    fn the_same_hello_keeps_the_history_and_counts_the_gap() {
        let mut h = History::new(10.0, 1.0, 50);
        let hello = Hello {
            printer: "p".into(),
            interval_s: 0.05,
            ..Hello::default()
        };
        h.push_record(Record::Hello(hello.clone()));
        for i in 0..100u64 {
            h.push_record(snap(i + 1, i as f64 * 0.05));
        }
        h.push_record(ev(1.0, "state ready"));
        let n = h.len();
        // A reconnect: the same hello, the event ring again, then the tap's
        // snapshots a few intervals later.
        assert_eq!(h.push_record(Record::Hello(hello)), Pushed::Repeat);
        assert_eq!(h.push_record(ev(1.0, "state ready")), Pushed::Repeat);
        assert_eq!(h.push_record(snap(110, 5.45)), Pushed::Added);
        assert_eq!(h.len(), n + 1, "history kept");
        assert_eq!(h.events.len(), 1, "event not duplicated");
        assert_eq!(h.reconnects, 1);
        assert_eq!(h.dropped, 9, "the gap is counted");
        // The tap restarted without a hello seen: seq goes backwards.
        assert_eq!(h.push_record(snap(1, 0.0)), Pushed::Reset);
        assert_eq!(h.len(), 1);
        assert!(h.hello_line().is_some());
    }

    #[test]
    fn a_stalled_clock_cannot_grow_the_history() {
        let mut h = History::new(10.0, 1.0, 5);
        for i in 0..100_000u64 {
            h.push_record(snap(i + 1, 5.0));
        }
        assert!(h.len() < 1000, "{}", h.len());
    }

    #[test]
    fn the_backlog_is_bounded_and_decimated() {
        let mut h = History::new(300.0, 1.0, 7200);
        h.push_record(Record::Hello(Hello::default()));
        for i in 0..4000u64 {
            h.push_record(snap(i + 1, i as f64 * 0.05));
        }
        h.push_record(ev(150.0, "old"));
        h.push_record(ev(199.0, "new"));
        // 200 s of data. Last 60 s at 20 Hz (1200), the 140 s before at 1 Hz.
        let b = h.backlog(60.0, 1.0, 3600);
        assert!(b.hello.is_some());
        assert!(
            (1200..1200 + 145).contains(&b.snaps.len()),
            "{}",
            b.snaps.len()
        );
        assert_eq!(b.events.len(), 2);
        // The cap keeps the newest.
        let c = h.backlog(60.0, 1.0, 100);
        assert_eq!(c.snaps.len(), 100);
        let newest = Record::from_line(c.snaps.last().unwrap()).unwrap();
        assert!(matches!(newest, Record::Snap(s) if s.seq == 4000));
        // A range with a step.
        let r = h.range(10.0, 20.0, 1.0, 3600);
        assert!((10..=12).contains(&r.len()), "{}", r.len());
        let auto = h.range(0.0, 200.0, 0.0, 100);
        assert!(auto.len() <= 102, "{}", auto.len());
    }
}
