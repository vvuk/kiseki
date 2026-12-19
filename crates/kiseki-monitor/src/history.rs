// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded history of one tap stream: every snapshot of the last
//! [`History::recent_s`] seconds, two per [`History::old_every_s`] beyond
//! that (up to a cap), and the recent events.
//!
//! Thinning never picks one snapshot out of many: [`thin`] turns every
//! bucket of more than two snapshots into two synthetic ones, the first
//! (at the bucket's first time) carrying every numeric field's minimum,
//! the second (at its last time) every maximum. A queue dip or a lock-hold
//! spike inside a bucket therefore survives any amount of thinning, and a
//! cumulative counter (segments, bytes, `below_guarantee_s`) keeps its
//! exact first and last value, so rates over buckets stay right. Positions
//! and text (the toolhead and extruder position, motor `usteps`, the job,
//! the state) are taken from the real first and last snapshot instead: a
//! minimum X with a minimum Y would be a point the toolhead never visited.

use kiseki_telemetry::{Event, Hello, LoadCellRec, Record, Snapshot};
use serde_json::Value;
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
/// Bytes of `load_cell` record lines kept (their parsed form too, in a
/// parsed history), outside the snapshots' budget: about 4 minutes of one
/// cell streaming at 80 readings a second.
pub const LOAD_CELL_BYTES: usize = 1 << 20;
/// Events compared when dropping a repeat (a reconnect to the same tap
/// replays its ring of recent events).
const EVENT_DUP_WINDOW: usize = 128;
/// Snapshots waiting for their thinning bucket to close, at most.
const PENDING_CAP: usize = 4096;
/// Longest line the readers accept, bytes.
pub const MAX_LINE: usize = 1 << 20;

/// Bytes counted per entry on top of its line (the entry, its `Arc`s and
/// the queue slot; measured about 100).
pub const ENTRY_OVERHEAD: usize = 100;
/// Smallest and largest byte budget the daemon accepts, bytes.
pub const BUDGET_MIN: usize = 4 << 20;
/// See [`BUDGET_MIN`].
pub const BUDGET_MAX: usize = 1024 << 20;
/// The daemon's default byte budget (32 MB).
pub const BUDGET_DEFAULT: usize = 32 << 20;

/// Bytes counted per heap allocation on top of what it holds (the
/// allocator's header and rounding).
pub const ALLOC_OVERHEAD: usize = 16;

/// Bytes a parsed `load_cell` record holds: the struct, and what its
/// vectors and strings hold (their capacity, plus [`ALLOC_OVERHEAD`]
/// each).
pub fn load_cell_rec_bytes(r: &LoadCellRec) -> usize {
    use kiseki_telemetry::LoadCellMark;
    use std::mem::size_of;
    let heap = |cap: usize, size: usize| {
        if cap > 0 {
            cap * size + ALLOC_OVERHEAD
        } else {
            0
        }
    };
    size_of::<LoadCellRec>()
        + heap(r.name.capacity(), 1)
        + heap(r.sample_t_s.capacity(), size_of::<f64>())
        + heap(r.ticks.capacity(), size_of::<u64>())
        + heap(r.counts.capacity(), size_of::<Option<i32>>())
        + heap(r.marks.capacity(), size_of::<LoadCellMark>())
        + r.marks
            .iter()
            .map(|m| heap(m.kind.capacity(), 1))
            .sum::<usize>()
}

/// Bytes a parsed snapshot holds: the struct, and what its vectors and
/// strings hold (their capacity, plus [`ALLOC_OVERHEAD`] each).
pub fn snapshot_bytes(s: &Snapshot) -> usize {
    use kiseki_telemetry::{DeviceSnap, FanSnap, HeaterSnap, MotorSnap};
    use std::mem::size_of;
    let st = |x: &String| {
        if x.capacity() > 0 {
            x.capacity() + ALLOC_OVERHEAD
        } else {
            0
        }
    };
    let ost = |x: &Option<String>| x.as_ref().map_or(0, st);
    let vec = |cap: usize, size: usize| {
        if cap > 0 {
            cap * size + ALLOC_OVERHEAD
        } else {
            0
        }
    };
    let mut n = size_of::<Snapshot>() + st(&s.state) + ost(&s.motion.last_fault);
    if let Some(j) = &s.job {
        n += st(&j.name) + st(&j.state) + ost(&j.waiting);
    }
    n += vec(s.devices.capacity(), size_of::<DeviceSnap>());
    for d in &s.devices {
        n += vec(d.motors.capacity(), size_of::<MotorSnap>()) + ost(&d.link.failed);
    }
    n + vec(s.heaters.capacity(), size_of::<HeaterSnap>())
        + vec(s.fans.capacity(), size_of::<FanSnap>())
}

/// A snapshot as the line it arrived as. The line is shared (`Arc`): the
/// web clients hold pointers, never copies, and the history lock is held
/// only to copy those pointers. The parsed snapshot is optional: the
/// terminal UI wants it, the daemon's feed keeps lines only and parses a
/// line again when thinning folds it.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The snapshot's `t_s`.
    pub t_s: f64,
    /// The snapshot's `seq`.
    pub seq: u64,
    /// The line as received (no newline).
    pub line: Arc<str>,
    /// The parsed snapshot, when the history keeps them.
    pub snap: Option<Arc<Snapshot>>,
}

impl Entry {
    /// An entry from a snapshot and its line.
    pub fn from_snap(s: Arc<Snapshot>, line: Arc<str>) -> Self {
        Self {
            t_s: s.t_s,
            seq: s.seq,
            line,
            snap: Some(s),
        }
    }

    /// What the history counts against its byte budget: the line, the
    /// entry, and the parsed snapshot when it holds one.
    fn cost(&self) -> usize {
        self.line.len()
            + ENTRY_OVERHEAD
            + self
                .snap
                .as_deref()
                .map_or(0, |s| snapshot_bytes(s) + 2 * ALLOC_OVERHEAD)
    }

    /// The snapshot as a JSON value (parsed from the line when the entry
    /// holds no parsed snapshot).
    fn value(&self) -> Option<Value> {
        match &self.snap {
            Some(s) => serde_json::to_value(&**s).ok(),
            // As a value, not a `Snapshot`: a non-finite plain `f64` is
            // `null` in the line (as `to_value` of the struct gives), and
            // a snapshot would refuse it.
            None => {
                let Value::Object(mut o) = serde_json::from_str::<Value>(&self.line).ok()? else {
                    return None;
                };
                (o.remove("type")?.as_str() == Some("snap")).then_some(Value::Object(o))
            }
        }
    }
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

/// A bounded selection for a new web client: pointers only (copied under
/// the history lock; [`Backlog::snaps`] thins outside it).
#[derive(Debug, Clone, Default)]
pub struct Backlog {
    /// The hello line.
    pub hello: Option<Arc<str>>,
    /// Snapshots older than the full-rate part, oldest first (unthinned).
    pub older: Vec<Entry>,
    /// The full-rate part, oldest first.
    pub recent: Vec<Entry>,
    /// Event lines, oldest first.
    pub events: Vec<Arc<str>>,
    /// `load_cell` record lines, oldest first.
    pub load_cells: Vec<Arc<str>>,
}

impl Backlog {
    /// Snapshot lines, oldest first: the older part thinned to two per
    /// `every_s` (min and max, see [`thin`]), then the full-rate part, at
    /// most `cap` (the newest kept).
    pub fn snaps(&self, every_s: f64, cap: usize) -> Vec<Arc<str>> {
        let mut v: Vec<Arc<str>> = thin(&self.older, every_s)
            .into_iter()
            .map(|e| e.line)
            .chain(self.recent.iter().map(|e| e.line.clone()))
            .collect();
        if v.len() > cap {
            v.drain(..v.len() - cap);
        }
        v
    }
}

/// Keys whose values are taken from a real snapshot when thinning, never
/// folded into a minimum or maximum (positions and text).
const PICKED: &[&str] = &[
    "toolhead_mm",
    "extruder_mm",
    "usteps",
    "job",
    "state",
    "idle",
    "last_fault",
];

fn fold(acc: &mut Value, v: &Value, lo: bool) {
    match (acc, v) {
        (Value::Number(a), Value::Number(b)) => {
            if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64())
                && ((lo && y < x) || (!lo && y > x))
            {
                *a = b.clone();
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for (x, y) in a.iter_mut().zip(b) {
                fold(x, y, lo);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            for (k, y) in b {
                if PICKED.contains(&k.as_str()) {
                    continue;
                }
                if let Some(x) = a.get_mut(k) {
                    fold(x, y, lo);
                }
            }
        }
        // A value where the accumulator has none (an idle queue's `null`).
        (a @ Value::Null, b) if !b.is_null() => *a = b.clone(),
        _ => {}
    }
}

/// One bucket as at most two entries (see the module comment).
fn squash(b: &[Entry]) -> Vec<Entry> {
    if b.len() <= 2 {
        return b.to_vec();
    }
    // The first and last entries that give a value carry the bucket's
    // minima and maxima (one that does not parse is skipped, not fatal).
    let first = b.iter().find_map(|e| e.value().map(|v| (v, e)));
    let last = b.iter().rev().find_map(|e| e.value().map(|v| (v, e)));
    let (Some((mut lo, _)), Some((mut hi, _))) = (first, last) else {
        return vec![b[0].clone(), b[b.len() - 1].clone()];
    };
    for e in b {
        if let Some(v) = e.value() {
            fold(&mut lo, &v, true);
            fold(&mut hi, &v, false);
        }
    }
    // The times and positions are the bucket's real first and last.
    [(lo, &b[0]), (hi, &b[b.len() - 1])]
        .into_iter()
        .map(|(v, real)| match serde_json::from_value::<Snapshot>(v) {
            Ok(s) => {
                let line: Arc<str> = Record::Snap(s.clone()).to_line().into();
                let (t_s, seq) = (s.t_s, s.seq);
                Entry {
                    t_s,
                    seq,
                    line,
                    snap: real.snap.is_some().then(|| Arc::new(s)),
                }
            }
            Err(_) => real.clone(),
        })
        .collect()
}

/// Thin snapshots (oldest first) to at most two per `step` seconds,
/// preserving every field's minimum and maximum per bucket (see the module
/// comment). `step <= 0` keeps everything.
pub fn thin(entries: &[Entry], step: f64) -> Vec<Entry> {
    if step <= 0.0 {
        return entries.to_vec();
    }
    let mut out = Vec::new();
    let mut start = 0;
    for i in 1..=entries.len() {
        let key = |j: usize| (entries[j].t_s / step).floor();
        if i == entries.len() || key(i) != key(start) {
            out.extend(squash(&entries[start..i]));
            start = i;
        }
    }
    out
}

/// History of one stream.
#[derive(Debug, Clone)]
pub struct History {
    /// The stream's hello (`None` before one arrived).
    pub hello: Option<Hello>,
    hello_line: Option<Arc<str>>,
    recent: VecDeque<Entry>,
    /// Snapshots out of the full-rate span waiting for their bucket to
    /// close.
    pending: Vec<Entry>,
    old: VecDeque<Entry>,
    /// Recent events, oldest first.
    pub events: VecDeque<Event>,
    event_lines: VecDeque<Arc<str>>,
    /// Recent `load_cell` records, oldest first (parsed history only).
    pub load_cells: VecDeque<LoadCellRec>,
    /// Their lines with their `t_s` and what each counts (the line, the
    /// entry, the parsed record), oldest first, at most
    /// [`LOAD_CELL_BYTES`] together.
    lc_lines: VecDeque<(f64, Arc<str>, usize)>,
    lc_bytes: usize,
    /// The newest `t_s` held per cell (repeats), 64 cells at most.
    lc_newest: std::collections::HashMap<String, (f64, u64)>,
    /// Keep the parsed snapshot in each entry (the terminal UI draws from
    /// them); `false`: lines only.
    pub parsed: bool,
    /// Byte budget of the snapshots (lines plus [`ENTRY_OVERHEAD`] each,
    /// and [`snapshot_bytes`] of each parsed snapshot kept), both tiers
    /// together; events are not in it; `None`: bounded by counts only. The full-rate
    /// tier keeps at most half of it.
    pub budget: Option<usize>,
    recent_bytes: usize,
    pending_bytes: usize,
    old_bytes: usize,
    /// Full-rate span, s.
    pub recent_s: f64,
    /// Decimated spacing, s.
    pub old_every_s: f64,
    /// Decimated cap, buckets (two entries each).
    pub old_cap: usize,
    /// Streams seen: bumped whenever the history is cleared for a new
    /// stream (a different hello, or `seq` or time going backwards). The
    /// web feed sends it in its `monitor` record so a page resets.
    pub session: u64,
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
            pending: Vec::new(),
            old: VecDeque::new(),
            events: VecDeque::new(),
            event_lines: VecDeque::new(),
            load_cells: VecDeque::new(),
            lc_lines: VecDeque::new(),
            lc_bytes: 0,
            lc_newest: std::collections::HashMap::new(),
            parsed: true,
            budget: None,
            recent_bytes: 0,
            pending_bytes: 0,
            old_bytes: 0,
            recent_s,
            old_every_s,
            old_cap,
            session: 0,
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

    /// The daemon's history: lines only, bounded by `bytes` (see
    /// [`History::budget`]; clamped to [`BUDGET_MIN`]..[`BUDGET_MAX`])
    /// instead of counts, the full-rate span at its default.
    pub fn with_budget(bytes: usize) -> Self {
        let mut h = Self::new(RECENT_S, OLD_EVERY_S, usize::MAX / 4);
        h.parsed = false;
        h.budget = Some(bytes.clamp(BUDGET_MIN, BUDGET_MAX));
        h
    }

    /// Bytes the snapshots count against the budget now.
    pub fn bytes(&self) -> usize {
        self.recent_bytes + self.pending_bytes + self.old_bytes
    }

    /// Bytes the `load_cell` records count now (lines and parsed records,
    /// at most [`LOAD_CELL_BYTES`]).
    pub fn load_cell_bytes(&self) -> usize {
        self.lc_bytes
    }

    /// Bytes of the full-rate tier.
    pub fn recent_bytes(&self) -> usize {
        self.recent_bytes
    }

    fn clear_stream(&mut self) {
        let (received, session) = (self.received, self.session);
        let (parsed, budget) = (self.parsed, self.budget);
        *self = Self::new(self.recent_s, self.old_every_s, self.old_cap);
        self.parsed = parsed;
        self.budget = budget;
        self.received = received;
        self.session = session + 1;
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
            Record::Snap(s) if self.parsed => self.push_snap(Arc::new(s), line),
            Record::Snap(s) => self.push_entry(Entry {
                t_s: s.t_s,
                seq: s.seq,
                line,
                snap: None,
            }),
            Record::LoadCell(r) => self.push_load_cell(r, line),
            // Written by the monitor's own web feed, never by a tap.
            Record::BacklogEnd => Pushed::Repeat,
        }
    }

    /// Keep a `load_cell` record, the oldest dropped past
    /// [`LOAD_CELL_BYTES`]. One no newer than the newest held of its cell
    /// (by `t_s`, then its first tick: a long take is split into records
    /// with one `t_s`) is a repeat (a reconnect's backlog sends them
    /// again).
    fn push_load_cell(&mut self, r: LoadCellRec, line: Arc<str>) -> Pushed {
        let key = (r.t_s, r.ticks.first().copied().unwrap_or(0));
        let older = |k: &(f64, u64)| key.0 < k.0 || (key.0 == k.0 && key.1 <= k.1);
        if self.lc_newest.get(&r.name).is_some_and(older) {
            return Pushed::Repeat;
        }
        if self.lc_newest.len() < 64 || self.lc_newest.contains_key(&r.name) {
            self.lc_newest.insert(r.name.clone(), key);
        }
        let cost = line.len()
            + ENTRY_OVERHEAD
            + if self.parsed {
                load_cell_rec_bytes(&r)
            } else {
                0
            };
        self.lc_bytes += cost;
        self.lc_lines.push_back((r.t_s, line, cost));
        if self.parsed {
            self.load_cells.push_back(r);
        }
        while self.lc_bytes > LOAD_CELL_BYTES && self.lc_lines.len() > 1 {
            let Some((_, _, c)) = self.lc_lines.pop_front() else {
                break;
            };
            if self.parsed {
                self.load_cells.pop_front();
            }
            self.lc_bytes -= c;
        }
        Pushed::Added
    }

    /// Add a snapshot already behind an `Arc` (so two histories can share
    /// it). Counted as received.
    pub fn push_snap(&mut self, s: Arc<Snapshot>, line: Arc<str>) -> Pushed {
        self.push_entry(Entry::from_snap(s, line))
    }

    fn push_entry(&mut self, e: Entry) -> Pushed {
        self.received += 1;
        let mut out = Pushed::Added;
        if let Some(l) = self.recent.back() {
            if e.seq <= l.seq || e.t_s < l.t_s {
                // A new tap, no hello seen: a new stream (keep the
                // hello: the web clients are sent it again).
                let (h, hl) = (self.hello.take(), self.hello_line.take());
                self.clear_stream();
                self.hello = h;
                self.hello_line = hl;
                out = Pushed::Reset;
            } else if e.seq > l.seq + 1 {
                self.dropped += e.seq - l.seq - 1;
            }
        }
        let t = e.t_s;
        self.recent_bytes += e.cost();
        self.recent.push_back(e);
        let cap = self.recent_cap();
        let half = self.budget.map(|b| b / 2);
        while self
            .recent
            .front()
            .is_some_and(|f| f.t_s < t - self.recent_s)
            || self.recent.len() > cap
            || (half.is_some_and(|h| self.recent_bytes > h) && self.recent.len() > 1)
        {
            let Some(f) = self.recent.pop_front() else {
                break;
            };
            self.recent_bytes -= f.cost();
            self.pending_bytes += f.cost();
            let key = |t: f64| (t / self.old_every_s.max(1e-3)).floor();
            // A stalled clock never closes a bucket: bounded anyway.
            if self.pending.len() >= cap.min(PENDING_CAP)
                || self
                    .pending
                    .first()
                    .is_some_and(|p| key(p.t_s) != key(f.t_s))
            {
                let b = std::mem::take(&mut self.pending);
                // `f` is already counted as pending: take it out for now.
                self.pending_bytes = f.cost();
                for e in squash(&b) {
                    self.old_bytes += e.cost();
                    self.old.push_back(e);
                }
                while self.old.len() > 2 * self.old_cap {
                    if let Some(o) = self.old.pop_front() {
                        self.old_bytes -= o.cost();
                    }
                }
            }
            self.pending.push(f);
        }
        self.enforce_budget();
        out
    }

    /// Drop the oldest snapshots until the budget holds: the decimated
    /// tier first, then (a stalled clock that never closes a bucket) the
    /// waiting ones.
    fn enforce_budget(&mut self) {
        let Some(budget) = self.budget else { return };
        while self.bytes() > budget {
            if let Some(o) = self.old.pop_front() {
                self.old_bytes -= o.cost();
            } else if !self.pending.is_empty() {
                let p = self.pending.remove(0);
                self.pending_bytes -= p.cost();
            } else if let Some(r) = self.recent.pop_front() {
                self.recent_bytes -= r.cost();
            } else {
                break;
            }
        }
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

    /// The line of the full-rate snapshot numbered `seq`, as it was
    /// received (`None`: not held at full rate; a thinned one is not the
    /// line received).
    pub fn recent_line(&self, seq: u64) -> Option<&Arc<str>> {
        let i = self.recent.partition_point(|e| e.seq < seq);
        self.recent.get(i).filter(|e| e.seq == seq).map(|e| &e.line)
    }

    /// The newest snapshot.
    pub fn latest(&self) -> Option<&Snapshot> {
        self.recent.back().and_then(|e| e.snap.as_deref())
    }

    /// Snapshots kept (both tiers).
    pub fn len(&self) -> usize {
        self.recent.len() + self.pending.len() + self.old.len()
    }

    /// No snapshot yet.
    pub fn is_empty(&self) -> bool {
        self.recent.is_empty()
    }

    fn all(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.old
            .iter()
            .chain(self.pending.iter())
            .chain(self.recent.iter())
    }

    /// Snapshots with `end - span <= t_s <= end`, oldest first.
    pub fn window(&self, end: f64, span: f64) -> Vec<&Snapshot> {
        let from = end - span;
        self.all()
            .filter_map(|e| e.snap.as_deref())
            .filter(|s| s.t_s >= from && s.t_s <= end)
            .collect()
    }

    /// What a new web client starts with: every snapshot kept, split at
    /// `full_s` seconds before the newest (the older part is thinned by
    /// [`Backlog::snaps`], outside the lock), and every event kept.
    /// Copies pointers only.
    pub fn backlog(&self, full_s: f64) -> Backlog {
        let mut b = Backlog {
            hello: self.hello_line.clone(),
            // Every event kept (at most 500): they explain the state,
            // however far back the snapshots go.
            events: self.event_lines.iter().cloned().collect(),
            ..Backlog::default()
        };
        let Some(newest) = self.recent.back().map(|e| e.t_s) else {
            return b;
        };
        let split = newest - full_s;
        // The load-cell records of the full-rate part (raw readings are
        // not thinned).
        b.load_cells = self
            .lc_lines
            .iter()
            .filter(|(t, _, _)| *t >= split)
            .map(|(_, l, _)| l.clone())
            .collect();
        for e in self.all() {
            if e.t_s >= split {
                b.recent.push(e.clone());
            } else {
                b.older.push(e.clone());
            }
        }
        b
    }

    /// Snapshots and event lines with `from <= t_s <= to` (pointers;
    /// [`range_lines`] thins and merges them outside the lock). No
    /// `load_cell` lines: the web page's scroll-back draws snapshots and
    /// events only, and a record's `t_s` is not its readings' time.
    pub fn range(&self, from: f64, to: f64) -> (Vec<Entry>, Vec<(f64, Arc<str>)>) {
        let snaps = self
            .all()
            .filter(|e| e.t_s >= from && e.t_s <= to)
            .cloned()
            .collect();
        let events = self
            .events
            .iter()
            .zip(&self.event_lines)
            .filter(|(e, _)| e.t_s >= from && e.t_s <= to)
            .map(|(e, l)| (e.t_s, l.clone()))
            .collect();
        (snaps, events)
    }
}

/// A [`History::range`] as lines merged by time, snapshots thinned to two
/// per `step` seconds with every minimum and maximum kept (`step <= 0`:
/// the step is chosen so that at most `max_snaps` result).
pub fn range_lines(
    snaps: &[Entry],
    events: Vec<(f64, Arc<str>)>,
    step: f64,
    max_snaps: usize,
) -> Vec<Arc<str>> {
    let max = max_snaps.max(2);
    let step = if step > 0.0 {
        step
    } else if snaps.len() > max {
        let span = snaps[snaps.len() - 1].t_s - snaps[0].t_s;
        span / (max / 2) as f64
    } else {
        0.0
    };
    let mut out: Vec<(f64, Arc<str>)> = thin(snaps, step)
        .into_iter()
        .map(|e| (e.t_s, e.line))
        .collect();
    // The newest kept.
    if out.len() > max {
        out.drain(..out.len() - max);
    }
    out.extend(events);
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|(_, l)| l).collect()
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
        // 10 s full rate (201 snapshots), a pending bucket (at most 20)
        // and at most 5 thinned buckets of two.
        assert!(w.len() <= 232 && w.len() > 200, "{}", w.len());
        assert!(w.windows(2).all(|p| p[1].t_s > p[0].t_s));
        let other = Hello {
            printer: "other".into(),
            ..Hello::default()
        };
        let session = h.session;
        assert_eq!(h.push_record(Record::Hello(other)), Pushed::Reset);
        assert!(h.is_empty());
        assert_eq!(h.session, session + 1, "a new stream is a new session");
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
        let session = h.session;
        assert_eq!(h.dropped, 9, "the gap is counted");
        // The tap restarted without a hello seen: seq goes backwards.
        assert_eq!(h.push_record(snap(1, 0.0)), Pushed::Reset);
        assert_eq!(h.len(), 1);
        assert_eq!(h.session, session + 1, "same hello, seq restarted");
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

    fn lc(t: f64, n: usize) -> Record {
        Record::LoadCell(LoadCellRec {
            t_s: t,
            name: "cell".into(),
            sample_t_s: vec![t; n],
            ticks: vec![7; n],
            counts: vec![Some(-123_456); n],
            ..LoadCellRec::default()
        })
    }

    #[test]
    fn load_cell_records_are_kept_bounded_without_repeats_and_served() {
        let mut h = History::default();
        h.push_record(Record::Hello(Hello::default()));
        h.push_record(snap(1, 0.0));
        assert_eq!(h.push_record(lc(1.0, 4)), Pushed::Added);
        assert_eq!(h.push_record(lc(2.0, 4)), Pushed::Added);
        // A reconnect's backlog repeats what is held.
        assert_eq!(h.push_record(lc(1.0, 4)), Pushed::Repeat);
        assert_eq!(h.push_record(lc(2.0, 4)), Pushed::Repeat);
        assert_eq!(h.load_cells.len(), 2);
        assert_eq!(h.backlog(60.0).load_cells.len(), 2);
        // Not in a range: the page's scroll-back does not use them.
        let (_, ev) = h.range(0.0, 3.0);
        assert!(ev.is_empty());
        // What a parsed record holds is counted, not only its line.
        let Record::LoadCell(r) = lc(1.0, 4) else {
            unreachable!()
        };
        assert!(load_cell_rec_bytes(&r) > std::mem::size_of::<LoadCellRec>() + 4 * 24);
        // Bounded by bytes: 4 readings are about 100 bytes of line.
        for i in 0..20_000 {
            h.push_record(lc(3.0 + f64::from(i) * 0.05, 4));
        }
        assert!(h.lc_bytes <= LOAD_CELL_BYTES, "{}", h.lc_bytes);
        assert_eq!(h.load_cells.len(), h.lc_lines.len());
        assert!(h.load_cells.len() > 1000);
        let newest = h.load_cells.back().unwrap().t_s;
        assert!((newest - (3.0 + 19_999.0 * 0.05)).abs() < 1e-9);
        // A new stream clears them.
        h.push_record(Record::Hello(Hello {
            printer: "other".into(),
            ..Hello::default()
        }));
        assert!(h.load_cells.is_empty());
        assert_eq!(h.push_record(lc(1.0, 1)), Pushed::Added);
    }

    #[test]
    fn the_backlog_is_bounded_and_thinned() {
        let mut h = History::new(300.0, 1.0, 7200);
        h.push_record(Record::Hello(Hello::default()));
        for i in 0..4000u64 {
            h.push_record(snap(i + 1, i as f64 * 0.05));
        }
        h.push_record(ev(150.0, "old"));
        h.push_record(ev(199.0, "new"));
        // 200 s of data. Last 60 s at 20 Hz (1200), the 140 s before at
        // two per second.
        let b = h.backlog(60.0);
        assert!(b.hello.is_some());
        let n = b.snaps(1.0, 20_000).len();
        assert!((1200 + 270..1200 + 290).contains(&n), "{n}");
        assert_eq!(b.events.len(), 2);
        // The cap keeps the newest.
        let c = b.snaps(1.0, 100);
        assert_eq!(c.len(), 100);
        let newest = Record::from_line(c.last().unwrap()).unwrap();
        assert!(matches!(newest, Record::Snap(s) if s.seq == 4000));
        // A range with a step: two per second.
        let (s, e) = h.range(10.0, 20.0);
        let r = range_lines(&s, e, 1.0, 3600);
        assert!((20..=24).contains(&r.len()), "{}", r.len());
        let (s, e) = h.range(0.0, 200.0);
        let auto = range_lines(&s, e, 0.0, 100);
        assert!(auto.len() <= 102, "{}", auto.len());
    }

    fn qsnap(seq: u64, t: f64, q: f64, hold: f64, segs: u64, x: f64) -> Record {
        let mut s = Snapshot {
            seq,
            t_s: t,
            ..Snapshot::default()
        };
        s.devices.push(kiseki_telemetry::DeviceSnap {
            queued_s: Some(q),
            queued_min_interval_s: Some(q),
            segments: segs,
            ..Default::default()
        });
        s.tap.hold_us = hold;
        s.motion.toolhead_mm = [Some(x), Some(x), None];
        Record::Snap(s)
    }

    #[test]
    fn thinning_keeps_every_minimum_and_maximum() {
        // A 10 s full-rate span: everything older lands in 1 s buckets.
        let mut h = History::new(10.0, 1.0, 1000);
        h.push_record(Record::Hello(Hello::default()));
        for i in 0..1000u64 {
            let t = i as f64 * 0.05;
            // One dip (1 ms queued) and one spike (900 us hold) in second 7.
            let q = if i == 143 { 0.001 } else { 0.3 };
            let hold = if i == 147 { 900.0 } else { 5.0 };
            h.push_record(qsnap(i + 1, t, q, hold, i * 10, t));
        }
        let old: Vec<&Snapshot> = h.window(7.999, 1.0);
        assert_eq!(old.len(), 2, "one bucket, two records");
        let (lo, hi) = (old[0], old[1]);
        assert_eq!(lo.devices[0].queued_min_interval_s, Some(0.001), "dip kept");
        assert_eq!(hi.tap.hold_us, 900.0, "spike kept");
        // Counters exact at the bucket's ends; positions real.
        assert_eq!((lo.seq, hi.seq), (141, 160));
        assert_eq!(
            (lo.devices[0].segments, hi.devices[0].segments),
            (1400, 1590)
        );
        assert_eq!(lo.motion.toolhead_mm[0], Some(lo.t_s));
        assert_eq!(hi.motion.toolhead_mm[0], Some(hi.t_s));
        // /history with a coarse step keeps the dip too.
        let (s, e) = h.range(0.0, 50.0);
        let lines = range_lines(&s, e, 5.0, 1000);
        let min = lines
            .iter()
            .filter_map(|l| match Record::from_line(l) {
                Ok(Record::Snap(s)) => s.devices[0].queued_min_interval_s,
                _ => None,
            })
            .fold(f64::MAX, f64::min);
        assert_eq!(min, 0.001);
    }

    /// A snapshot with a few devices, so its line is a realistic size.
    fn fat(seq: u64, t: f64) -> Record {
        let mut s = Snapshot {
            seq,
            t_s: t,
            ..Snapshot::default()
        };
        for i in 0..6 {
            s.devices.push(kiseki_telemetry::DeviceSnap {
                queued_s: Some(0.3 + (seq % 7) as f64 * 1e-3),
                segments: seq * 10 + i,
                ..Default::default()
            });
        }
        Record::Snap(s)
    }

    fn lines(h: &History) -> usize {
        h.len()
    }

    #[test]
    fn the_byte_budget_is_never_exceeded() {
        let budget = 600_000;
        let mut h = History::with_budget(BUDGET_MIN);
        // Below the daemon's minimum: set directly, to see the budget bite.
        h.budget = Some(budget);
        h.push_record(Record::Hello(Hello::default()));
        let one = Entry::from_snap(Arc::new(Snapshot::default()), fat(1, 0.0).to_line().into());
        let per = one.cost();
        let mut max_total = 0;
        // 7.5 minutes at 20 Hz.
        for i in 0..9_000u64 {
            h.push_record(fat(i + 1, i as f64 * 0.05));
            max_total = max_total.max(h.bytes());
            assert!(h.bytes() <= budget, "seq {i}: {} > {budget}", h.bytes());
            assert!(
                h.recent_bytes() <= budget / 2 + per,
                "full-rate tier within its half"
            );
        }
        assert!(
            max_total > budget - 4 * per,
            "the budget is used: {max_total}"
        );
        // Lines only: no parsed snapshots.
        assert!(h.latest().is_none());
        // The full-rate tier holds its half (less than the 5 minutes the
        // span would allow), the rest is decimated and reaches back
        // further than the full-rate tier.
        let b = h.backlog(60.0);
        let newest = h.range(0.0, f64::MAX).0.last().unwrap().t_s;
        assert!(newest > 449.0);
        let oldest = b.older.first().or(b.recent.first()).unwrap().t_s;
        let full_oldest = h.recent.front().unwrap().t_s;
        assert!(oldest < full_oldest, "decimated tier older than full rate");
        // Events are outside the budget.
        for i in 0..600 {
            h.push_record(ev(i as f64, "e"));
        }
        assert_eq!(h.events.len(), EVENTS_CAP);
        assert!(h.bytes() <= budget);
        assert!(lines(&h) > 100, "{}", lines(&h));
    }

    #[test]
    fn the_decimated_tier_keeps_every_minimum_and_maximum_under_a_budget() {
        let mut h = History::with_budget(BUDGET_MIN);
        h.push_record(Record::Hello(Hello::default()));
        for i in 0..8000u64 {
            let t = i as f64 * 0.05;
            let q = if i == 1043 { 0.001 } else { 0.3 };
            h.push_record(qsnap(i + 1, t, q, 5.0, i, t));
        }
        // 400 s: the first 100 s are decimated (the full-rate tier is 300 s).
        let (s, e) = h.range(0.0, 400.0);
        let r = range_lines(&s, e, 100.0, 20_000);
        let min = r
            .iter()
            .filter_map(|l| match Record::from_line(l) {
                Ok(Record::Snap(s)) => s.devices[0].queued_min_interval_s,
                _ => None,
            })
            .fold(f64::MAX, f64::min);
        assert_eq!(min, 0.001, "the dip at t = 52 s survived");
    }

    /// Entries without a parsed snapshot thin to the same lines as parsed
    /// ones, and the budgeted history to the same as an unbudgeted one.
    #[test]
    fn line_only_entries_thin_like_parsed_ones() {
        let mut parsed = History::new(10.0, 1.0, 1000);
        let mut plain = History::new(10.0, 1.0, 1000);
        plain.parsed = false;
        for h in [&mut parsed, &mut plain] {
            h.push_record(Record::Hello(Hello::default()));
            for i in 0..1000u64 {
                // Binary fractions: a parsed line gives back the same f64 (serde_json
                // without `float_roundtrip` may be an ulp off on long decimals).
                let t = i as f64 * 0.0625;
                let q = if i == 143 { 0.001 } else { 0.3 };
                let hold = if i == 147 { 900.0 } else { 5.0 };
                h.push_record(qsnap(i + 1, t, q, hold, i * 10, t));
            }
        }
        assert!(parsed.latest().is_some() && plain.latest().is_none());
        let get = |h: &History, step| {
            let (s, e) = h.range(0.0, 80.0);
            range_lines(&s, e, step, 10_000)
        };
        for step in [0.0, 1.0, 5.0] {
            let (a, b) = (get(&parsed, step), get(&plain, step));
            assert_eq!(a.len(), b.len(), "step {step}: count");
            if let Some(i) = (0..a.len()).find(|&i| a[i] != b[i]) {
                panic!("step {step}: line {i} differs");
            }
        }
        let b = |h: &History| h.backlog(5.0).snaps(2.0, 10_000);
        assert_eq!(b(&parsed), b(&plain));
    }

    #[test]
    fn with_budget_is_clamped_to_the_daemons_bounds() {
        assert_eq!(History::with_budget(0).budget, Some(BUDGET_MIN));
        assert_eq!(History::with_budget(usize::MAX).budget, Some(BUDGET_MAX));
        assert_eq!(History::with_budget(8 << 20).budget, Some(8 << 20));
    }

    /// A non-finite plain field is `null` in the line: the entry still
    /// folds, at a bucket edge as anywhere, in line-only and parsed mode.
    #[test]
    fn a_null_field_at_a_bucket_edge_keeps_the_buckets_extremes() {
        let mut parsed = History::new(10.0, 1.0, 1000);
        let mut plain = History::new(10.0, 1.0, 1000);
        plain.parsed = false;
        for h in [&mut parsed, &mut plain] {
            h.push_record(Record::Hello(Hello::default()));
            for i in 0..400u64 {
                let t = i as f64 * 0.0625;
                // The first entry of the bucket [1, 2) and the last one of
                // [2, 3) carry a NaN; the dip is inside [1, 2).
                let hold = if i == 16 || i == 47 { f64::NAN } else { 5.0 };
                let q = if i == 21 { 0.001 } else { 0.3 };
                h.push_record(qsnap(i + 1, t, q, hold, i * 10, t));
            }
        }
        let get = |h: &History| {
            let (s, e) = h.range(0.0, 20.0);
            range_lines(&s, e, 1.0, 10_000)
        };
        let min = |h: &History| {
            get(h)
                .iter()
                .filter_map(|l| {
                    let v: Value = serde_json::from_str(l).ok()?;
                    v["devices"][0]["queued_min_interval_s"].as_f64()
                })
                .fold(f64::MAX, f64::min)
        };
        assert_eq!(min(&parsed), 0.001, "parsed");
        assert_eq!(min(&plain), 0.001, "line only");
    }
}
