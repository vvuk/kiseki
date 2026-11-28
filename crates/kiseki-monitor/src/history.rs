// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded history of one tap stream: every snapshot of the last
//! [`History::recent_s`] seconds, one per [`History::old_every_s`] beyond
//! that (up to a cap), and the recent events.

use kiseki_telemetry::{Event, Hello, Record, Snapshot};
use std::collections::VecDeque;

/// Default full-rate span, s (5 minutes at 20 Hz: 6000 snapshots).
pub const RECENT_S: f64 = 300.0;
/// Default spacing of the decimated history, s.
pub const OLD_EVERY_S: f64 = 1.0;
/// Default decimated snapshots kept (2 hours at 1 s).
pub const OLD_CAP: usize = 7200;
/// Events kept.
pub const EVENTS_CAP: usize = 500;

/// History of one stream.
#[derive(Debug, Clone)]
pub struct History {
    /// The stream's hello (`None` before one arrived).
    pub hello: Option<Hello>,
    recent: VecDeque<Snapshot>,
    old: VecDeque<Snapshot>,
    /// Recent events, oldest first.
    pub events: VecDeque<Event>,
    /// Full-rate span, s.
    pub recent_s: f64,
    /// Decimated spacing, s.
    pub old_every_s: f64,
    /// Decimated cap.
    pub old_cap: usize,
    /// Snapshots the tap dropped (gaps in `seq`).
    pub dropped: u64,
    /// Records received.
    pub received: u64,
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
            recent: VecDeque::new(),
            old: VecDeque::new(),
            events: VecDeque::new(),
            recent_s,
            old_every_s,
            old_cap,
            dropped: 0,
            received: 0,
        }
    }

    /// Add a record. A hello starts a new stream (the host restarted or
    /// the monitor reconnected): the history is cleared.
    pub fn push(&mut self, r: Record) {
        self.received += 1;
        match r {
            Record::Hello(h) => {
                let keep = (self.recent_s, self.old_every_s, self.old_cap);
                *self = Self::new(keep.0, keep.1, keep.2);
                self.received = 1;
                self.hello = Some(h);
            }
            Record::Event(e) => {
                self.events.push_back(e);
                if self.events.len() > EVENTS_CAP {
                    self.events.pop_front();
                }
            }
            Record::Snap(s) => {
                if let Some(l) = self.recent.back() {
                    if s.seq > l.seq + 1 {
                        self.dropped += s.seq - l.seq - 1;
                    }
                    if s.t_s < l.t_s {
                        // Time went backwards: a new tap without a hello.
                        self.recent.clear();
                        self.old.clear();
                    }
                }
                let t = s.t_s;
                self.recent.push_back(s);
                while self
                    .recent
                    .front()
                    .is_some_and(|f| f.t_s < t - self.recent_s)
                {
                    let Some(f) = self.recent.pop_front() else {
                        break;
                    };
                    if self
                        .old
                        .back()
                        .is_none_or(|o| f.t_s >= o.t_s + self.old_every_s)
                    {
                        self.old.push_back(f);
                        if self.old.len() > self.old_cap {
                            self.old.pop_front();
                        }
                    }
                }
            }
        }
    }

    /// The newest snapshot.
    pub fn latest(&self) -> Option<&Snapshot> {
        self.recent.back()
    }

    /// Snapshots kept (both tiers).
    pub fn len(&self) -> usize {
        self.recent.len() + self.old.len()
    }

    /// No snapshot yet.
    pub fn is_empty(&self) -> bool {
        self.recent.is_empty()
    }

    /// Snapshots with `end - span <= t_s <= end`, oldest first.
    pub fn window(&self, end: f64, span: f64) -> Vec<&Snapshot> {
        let from = end - span;
        self.old
            .iter()
            .chain(self.recent.iter())
            .filter(|s| s.t_s >= from && s.t_s <= end)
            .collect()
    }

    /// Everything as records (hello, snapshots oldest first, events): what
    /// a new web client gets.
    pub fn records(&self) -> Vec<Record> {
        let mut v = Vec::with_capacity(self.len() + self.events.len() + 1);
        if let Some(h) = &self.hello {
            v.push(Record::Hello(h.clone()));
        }
        v.extend(
            self.old
                .iter()
                .chain(self.recent.iter())
                .map(|s| Record::Snap(s.clone())),
        );
        v.extend(self.events.iter().map(|e| Record::Event(e.clone())));
        v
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

    #[test]
    fn decimates_and_counts_gaps() {
        let mut h = History::new(10.0, 1.0, 5);
        h.push(Record::Hello(Hello::default()));
        for i in 0..400u64 {
            if i == 7 {
                continue;
            }
            h.push(snap(i + 1, i as f64 * 0.05));
        }
        assert_eq!(h.dropped, 1);
        let w = h.window(100.0, 100.0);
        // 10 s full rate (201 snapshots) plus at most 5 decimated.
        assert!(w.len() <= 206 && w.len() > 200, "{}", w.len());
        assert!(w.windows(2).all(|p| p[1].t_s > p[0].t_s));
        h.push(Record::Hello(Hello::default()));
        assert!(h.is_empty());
    }
}
