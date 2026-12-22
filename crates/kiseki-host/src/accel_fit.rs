// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! When a chip took its samples, from the device's reads of its FIFO.
//!
//! A poll reads the FIFO's count, then that many entries one after the
//! other. A batch says at which tick the read of its last sample began and
//! how many entries were left, so it says two things about the instant of
//! the count: the sample `last + left` was there, and the one after it was
//! not. With the entries read before (`m`, each taking `d` ticks) the count
//! was at `tick - m d`, and for the chip's line `t(k)`:
//!
//! ```text
//! t(last + left) <= tick - m d < t(last + left + 1) + (one entry's time)
//! ```
//!
//! Every read narrows the lines that are possible. The one given is in the
//! middle of them over the samples asked for, and [`AccelFit::error`] is how
//! far the possible ones go from it. A chip off its nominal rate is met at
//! every phase of its period, so the middle is good to a few hundredths of a
//! period; one exactly at its nominal rate is always met at the same phase,
//! which nothing tells: half a period is all that can be known then.

use crate::accel::{AccelFit, FitRead};

/// The chip's nominal rate in the device's ticks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nominal {
    /// Ticks per sample.
    pub period: f64,
    /// Ticks per microsecond.
    pub us: f64,
}

impl Nominal {
    /// `rate_hz` samples a second on a device of `tick_rate_hz`.
    pub fn new(tick_rate_hz: f64, rate_hz: f64) -> Self {
        Self {
            period: tick_rate_hz / rate_hz,
            us: tick_rate_hz * 1e-6,
        }
    }
}

/// The chip's real period is within this part of the nominal one, or it is
/// not the chip that was configured.
const PERIOD_RANGE: f64 = 0.12;
/// What reading one FIFO entry may take, µs: seven bytes at 4 MHz are 14,
/// the rest is the firmware's work and the chip's pause between two reads.
const READ_US: [f64; 11] = [
    10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0, 55.0, 60.0,
];
/// How far a read may miss its bounds without a meaning, µs: one entry does
/// not take exactly as long as another, nor does the count come at a fixed
/// time before the first.
const LOOSE_US: f64 = 25.0;
/// Nominal samples between two polls.
const POLL_SAMPLES: f64 = 8.0;
/// Most entries that one poll finds (the ADXL345's 32 and the one in its
/// output registers).
pub(crate) const MOST: u64 = 33;
/// Reads that may be left out as late.
const LATE_PART: usize = 20;
/// Times that the latest reads are left out and the rest is tried again.
const LATE_TRIES: usize = 8;

/// One batch's read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Read {
    /// Index of the batch's last sample.
    pub last: u64,
    /// FIFO entries left after it.
    pub left: u8,
    /// Tick at which its read began.
    pub tick: u64,
    /// The first entry of its poll is not before, and not after these.
    pub poll: (u64, u64),
}

impl Read {
    /// The newest sample in the FIFO when the poll counted.
    pub fn newest(&self) -> u64 {
        self.last + u64::from(self.left)
    }
}

/// A read as two bounds of the line: `x` samples and `y` ticks from the
/// first read.
#[derive(Clone, Copy)]
struct Obs {
    x: f64,
    y: f64,
    /// Entries read before it in its poll: at least, at most.
    m: (usize, usize),
    late: bool,
}

/// The hulls of the bounds, by the entries read before (whose time is not
/// known): the points that a line can touch.
struct Hulls {
    above: Vec<Vec<(f64, f64)>>,
    below: Vec<Vec<(f64, f64)>>,
}

/// Add `p`, right of all others, to a hull that is seen from below
/// (`side` 1) or above (-1).
fn push(h: &mut Vec<(f64, f64)>, p: (f64, f64), side: f64) {
    if let Some(l) = h.last()
        && l.0 >= p.0
    {
        if side * (l.1 - p.1) <= 0.0 {
            return;
        }
        h.pop();
    }
    while let [.., a, b] = h.as_slice() {
        if side * ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)) > 0.0 {
            break;
        }
        h.pop();
    }
    h.push(p);
}

impl Hulls {
    fn new(obs: &[Obs]) -> Self {
        let n = obs.iter().map(|o| o.m.1 + 1).max().unwrap_or(0);
        let mut h = Self {
            above: vec![Vec::new(); n],
            below: vec![Vec::new(); n],
        };
        for o in obs {
            push(&mut h.above[o.m.0], (o.x, o.y), 1.0);
            if !o.late {
                push(&mut h.below[o.m.1], (o.x + 1.0, o.y), -1.0);
            }
        }
        h
    }

    /// With `p` ticks per sample and `d` per read: a line may begin at most
    /// at the first, at least at the second.
    fn start(&self, p: f64, d: f64) -> (f64, f64) {
        let mut hi = f64::INFINITY;
        for (m, h) in self.above.iter().enumerate() {
            for (x, y) in h {
                hi = hi.min(y - p * x - m as f64 * d);
            }
        }
        let mut lo = f64::NEG_INFINITY;
        for (m, h) in self.below.iter().enumerate() {
            for (x, y) in h {
                lo = lo.max(y - p * x - (m + 1) as f64 * d);
            }
        }
        (hi, lo)
    }

    /// Half the room between the bounds.
    fn room(&self, p: f64, d: f64) -> f64 {
        let (hi, lo) = self.start(p, d);
        (hi - lo) / 2.0
    }
}

/// Where the concave `f` is largest in `a..b`.
fn top(mut a: f64, mut b: f64, f: impl Fn(f64) -> f64) -> f64 {
    for _ in 0..60 {
        let (l, r) = (a + (b - a) / 3.0, b - (b - a) / 3.0);
        if f(l) < f(r) {
            a = l;
        } else {
            b = r;
        }
    }
    (a + b) / 2.0
}

/// The end of the stretch from `inside` towards `out` in which `ok`.
fn edge(mut inside: f64, mut out: f64, ok: impl Fn(f64) -> bool) -> f64 {
    if ok(out) {
        return out;
    }
    for _ in 0..50 {
        let m = (inside + out) / 2.0;
        if ok(m) {
            inside = m;
        } else {
            out = m;
        }
    }
    inside
}

/// The line of most room: its period and its read time.
struct Best {
    p: f64,
    d: f64,
    room: f64,
    /// Every read time, with its best period and room.
    all: [(f64, f64, f64); READ_US.len()],
}

fn best(h: &Hulls, n: &Nominal) -> Best {
    let (a, b) = (
        n.period * (1.0 - PERIOD_RANGE),
        n.period * (1.0 + PERIOD_RANGE),
    );
    let all = READ_US.map(|us| {
        let d = us * n.us;
        let p = top(a, b, |p| h.room(p, d));
        (d, p, h.room(p, d))
    });
    // The lower bound leaves room for one entry's time.
    let fair = |x: &(f64, f64, f64)| x.2 - x.0 / 2.0;
    let most = all.iter().map(fair).fold(f64::NEG_INFINITY, f64::max);
    // Every read behind as many others: the reads do not tell how long one
    // takes, and the middle of what is possible is the best guess.
    let flat: Vec<_> = all
        .iter()
        .filter(|x| fair(x) >= most - LOOSE_US * n.us)
        .collect();
    let mid = flat[flat.len() / 2];
    Best {
        p: mid.1,
        d: mid.0,
        room: mid.2,
        all,
    }
}

/// The line through the middle of all that are possible at `x0` and at `x1`,
/// and how far they go from it there. `slack`: how far they may break a
/// bound.
fn middle(h: &Hulls, n: &Nominal, b: &Best, slack: f64, x0: f64, x1: f64) -> (f64, f64, f64) {
    let ends = (
        n.period * (1.0 - PERIOD_RANGE),
        n.period * (1.0 + PERIOD_RANGE),
    );
    let mut range = [(f64::INFINITY, f64::NEG_INFINITY); 2];
    for (d, p, _) in b.all.into_iter().filter(|x| x.2 >= -slack) {
        let ok = |p: f64| h.room(p, d) >= -slack;
        let (pa, pb) = (edge(p, ends.0, ok), edge(p, ends.1, ok));
        for (r, x) in range.iter_mut().zip([x0, x1]) {
            let up = |p: f64| h.start(p, d).0 + slack + p * x;
            let down = |p: f64| -(h.start(p, d).1 - slack + p * x);
            r.1 = r.1.max(up(top(pa, pb, up)));
            r.0 = r.0.min(-down(top(pa, pb, down)));
        }
    }
    let [m0, m1] = range.map(|(lo, hi)| (lo + hi) / 2.0);
    let err = range
        .iter()
        .map(|(lo, hi)| (hi - lo) / 2.0)
        .fold(0.0, f64::max);
    let p = (m1 - m0) / (x1 - x0);
    (m0 - p * x0, p, err)
}

/// How many of `n` reads may be late.
fn most_late(n: usize) -> usize {
    n / LATE_PART + 1
}

/// Mark the reads that came far too late for the others, and count them.
/// A late one only seems to have waited: the line that lies as high as it
/// can under every read does not feel it.
fn mark_late(obs: &mut [Obs], n: &Nominal) -> usize {
    let d = READ_US[READ_US.len() / 2] * n.us;
    let low = |o: &Obs| o.y - o.m.0 as f64 * d;
    let mut h = Vec::new();
    for o in obs.iter() {
        push(&mut h, (o.x, low(o)), 1.0);
    }
    let mean = obs.iter().map(|o| o.x).sum::<f64>() / obs.len().max(1) as f64;
    let i = h.partition_point(|q| q.0 < mean).max(1);
    let (Some(a), Some(b)) = (h.get(i - 1), h.get(i)) else {
        return 0;
    };
    let p = (b.1 - a.1) / (b.0 - a.0);
    let waited = |o: &Obs| o.y - o.m.1 as f64 * d - a.1 - p * (o.x - a.0);
    let most = 1.1 * n.period + 7.0 * d;
    let late = obs.iter().filter(|o| waited(o) > most).count();
    if late > most_late(obs.len()) {
        return 0;
    }
    for o in obs.iter_mut() {
        o.late = waited(o) > most;
    }
    late
}

/// The line through `reads` (in order), for the samples `from..=to`, and
/// each read against it. The chip's own samples may be up to `bend` ticks
/// from a line. `None`: no line of the nominal rate goes through
/// them.
pub(crate) fn fit(
    reads: &[Read],
    n: &Nominal,
    from: u64,
    to: u64,
    bend: f64,
) -> Option<(AccelFit, Vec<FitRead>)> {
    let first = reads.first()?;
    let (k0, y0) = (first.newest(), first.tick);
    let mut obs = Vec::with_capacity(reads.len());
    // After a poll that was late or found no whole batch it is not sure
    // where the next one began.
    let mut steady = 0;
    let mut before: Option<&Read> = None;
    for r in reads {
        if before.is_none_or(|b| b.newest() != r.newest()) {
            let step = before.map(|b| r.tick.saturating_sub(b.tick) as f64);
            let regular = step.is_some_and(|s| s < 1.2 * POLL_SAMPLES * n.period);
            steady = if regular { steady + 1 } else { 0 };
        }
        before = Some(r);
        let m = |start: u64| {
            (r.last + 1)
                .saturating_sub(start)
                .saturating_sub(1)
                .min(MOST) as usize
        };
        let most = m(r.poll.0);
        obs.push(Obs {
            x: r.newest() as f64 - k0 as f64,
            y: r.tick as f64 - y0 as f64,
            m: (if steady >= 2 { m(r.poll.1) } else { 0 }, most),
            late: false,
        });
    }
    // The device did something else between the count and the read: such a
    // read says nothing of what was not there yet. A rate that drifts breaks
    // the bounds of many reads, and then all of them count.
    let mut late = mark_late(&mut obs, n);
    let mut h = Hulls::new(&obs);
    let mut b = best(&h, n);
    for _ in 0..LATE_TRIES {
        if late == 0 || b.room > -LOOSE_US * n.us {
            break;
        }
        let (hi, lo) = h.start(b.p, b.d);
        let a = (hi + lo) / 2.0;
        let over = |o: &Obs| o.y - (o.m.1 + 1) as f64 * b.d - (a + b.p * (o.x + 1.0));
        let kept = obs.iter().filter(|o| !o.late);
        let most = kept.map(over).fold(0.0, f64::max);
        for o in &mut obs {
            if !o.late && over(o) > 0.9 * most {
                o.late = true;
                late += 1;
            }
        }
        if late > most_late(obs.len()) {
            break;
        }
        h = Hulls::new(&obs);
        b = best(&h, n);
    }
    let edge = PERIOD_RANGE * n.period - (b.p - n.period).abs() < 1e-3 * n.period;
    if !b.room.is_finite() || (edge && b.room < 0.0) {
        return None;
    }
    let slack = (bend + LOOSE_US * n.us).max(-2.0 * b.room);
    let x = |k: u64| k as f64 - k0 as f64;
    let (x0, x1) = (x(from), x(to).max(x(from) + POLL_SAMPLES));
    let (a, p, error) = middle(&h, n, &b, slack, x0, x1);
    if !(error.is_finite() && p > 0.0) {
        return None;
    }
    let out: Vec<FitRead> = reads
        .iter()
        .zip(&obs)
        .map(|(r, o)| {
            let after = |m: usize| o.y - m as f64 * b.d - (a + p * o.x);
            FitRead {
                index: r.newest(),
                tick: r.tick,
                // As near to a poll just after the sample as it can be.
                residual: 0.0f64.clamp(after(o.m.1), after(o.m.0)),
                late: o.late,
            }
        })
        .collect();
    let used = out.iter().filter(|r| !r.late);
    Some((
        AccelFit {
            t0: y0 as f64 + a - p * k0 as f64,
            period: p,
            reads: used.clone().count(),
            // Bounds that no line meets: the chip's samples are not on one.
            error: error + bend + (-b.room).max(0.0),
            spread: used.map(|r| r.residual).fold(0.0, f64::max),
            late: out.iter().filter(|r| r.late).count(),
            read: b.d,
        },
        out,
    ))
}
