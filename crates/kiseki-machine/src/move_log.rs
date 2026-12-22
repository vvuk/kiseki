// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! When queued moves run: their print times by handle.
//!
//! The command thread opens a handle ([`Machine::moves_begin`]), queues
//! what belongs to it, and closes it ([`Machine::moves_end`]). Every piece
//! carries the handle ([`crate::lookahead::MoveSpec`]), and the motion
//! thread notes the time of each piece as it commits it, which is when its
//! speeds are final. A piece that a stop drops is never committed.
//!
//! The lock of the log is a leaf: nothing is locked with it held.

use crate::Machine;
use crate::lookahead::{MoveSpec, Trapezoid};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// Handles kept; the oldest go first.
const KEPT: usize = 4096;

/// The part of a move at constant speed.
#[derive(Debug, Clone, PartialEq)]
pub struct Cruise {
    /// Every motor runs at a constant speed from here.
    pub start: Instant,
    /// To here.
    pub end: Instant,
    /// The speed along the path, mm/s.
    pub speed: f64,
    /// Where the motors have the toolhead at `start` (X, Y, Z, E; machine
    /// frame, mm): behind the plan by the shaper's delay.
    pub pose: [f64; 4],
    /// The motors at `start`, in config order.
    pub motors: Vec<MotorCruise>,
}

/// A motor in a [`Cruise`].
#[derive(Debug, Clone, PartialEq)]
pub struct MotorCruise {
    /// Stepper name.
    pub stepper: String,
    /// Its commanded position at the start, microsteps: the whole part is
    /// what [`crate::MotorPosition::usteps`] gives there. Without the offset
    /// of a motion stage.
    pub usteps: f64,
    /// Its speed, microsteps/s, positive when they count up.
    pub speed: f64,
    /// The epoch of its position reference.
    pub reference_epoch: u64,
}

/// When a move runs.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveTimes {
    /// The motors begin; `None`: nothing of it moves.
    pub start: Option<Instant>,
    /// They are through with it, the tail of the input shaper included.
    pub end: Option<Instant>,
    /// The longest part at constant speed, if it has one.
    pub cruise: Option<Cruise>,
    /// It does not reach its target: a stop or a fault came first.
    pub cut_short: bool,
}

/// A constant part, without the span of the shaper taken off.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    /// Print time, s, and instant of its start.
    from: (f64, Instant),
    end: Instant,
    speed: f64,
    /// Pose change per mm.
    dir: [f64; 4],
    /// The pressure advance: a change shifts the extruder.
    advance: (f64, f64),
}

#[derive(Default)]
struct Entry {
    /// Moves queued and committed; dwells do not count.
    queued: u64,
    committed: u64,
    closed: bool,
    cut: bool,
    start: Option<Instant>,
    end: Option<Instant>,
    /// The constant part that the last piece ended in.
    run: Option<Run>,
    best: Option<Cruise>,
}

#[derive(Default)]
pub(crate) struct MoveLog {
    last: u64,
    entries: BTreeMap<u64, Entry>,
}

impl MoveLog {
    /// Every handle is `above` that.
    pub fn new(above: u64) -> SharedMoveLog {
        Arc::new(Mutex::new(Self {
            last: above,
            ..Self::default()
        }))
    }
}

pub(crate) type SharedMoveLog = Arc<Mutex<MoveLog>>;

fn lock(l: &SharedMoveLog) -> std::sync::MutexGuard<'_, MoveLog> {
    l.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One more move of `tag` is queued.
pub(crate) fn queued(l: &SharedMoveLog, tag: u64) {
    if tag != 0
        && let Some(e) = lock(l).entries.get_mut(&tag)
    {
        e.queued += 1;
    }
}

/// A piece of `tag` was shortened by a stop.
pub(crate) fn shortened(l: &SharedMoveLog, tag: u64) {
    if let Some(e) = lock(l).entries.get_mut(&tag) {
        e.cut = true;
    }
}

/// The motion stopped dead at `now`.
pub(crate) fn halted(l: &SharedMoveLog, now: Instant) {
    for e in lock(l).entries.values_mut() {
        if e.committed == e.queued && e.end.is_none_or(|t| t <= now) {
            continue;
        }
        e.cut = true;
        e.closed = true;
        e.committed = e.queued;
        if e.start.is_some_and(|t| t >= now) {
            (e.start, e.end, e.best) = (None, None, None);
        }
        e.end = e.end.map(|t| t.min(now));
        e.best = e.best.take().filter(|c| c.start < now);
        if let Some(c) = &mut e.best {
            c.end = c.end.min(now);
        }
    }
}

/// The move `m` is committed: it starts at `t0` s of the run, `at` gives the
/// instant of a print time, and the motors follow the plan spread over `span`
/// s (the shaper's longest delay, 0 without one). `there` gives the pose and
/// the motors at the first of two print times, by what they are at the
/// second, on the same constant part.
pub(crate) fn committed(
    l: &SharedMoveLog,
    m: &MoveSpec,
    at: impl Fn(f64) -> Instant,
    t0: f64,
    tr: &Trapezoid,
    span: f64,
    there: impl FnOnce(f64, f64) -> ([f64; 4], Vec<MotorCruise>),
) {
    if m.tag == 0 {
        return;
    }
    let mut g = lock(l);
    let Some(e) = g.entries.get_mut(&m.tag) else {
        return;
    };
    e.committed += 1;
    e.start.get_or_insert_with(|| at(t0));
    e.end = Some(at(t0 + tr.duration() + span));
    if tr.tc <= 0.0 {
        e.run = None;
        return;
    }
    let (from, to) = (t0 + tr.t1, t0 + tr.t1 + tr.tc);
    let mut run = Run {
        from: (from, at(from)),
        end: at(to),
        speed: tr.vp,
        dir: m.dir,
        advance: m.advance,
    };
    // Pieces of one line join at full speed. Round a corner or along an arc
    // the motors change theirs.
    if let Some(r) = e.run
        && run.from.1.saturating_duration_since(r.end).as_nanos() < 1000
        && (r.speed - run.speed).abs() <= 1e-6 * r.speed
        && r.dir.iter().zip(run.dir).all(|(a, b)| (a - b).abs() < 1e-6)
        && r.advance == run.advance
    {
        run = Run { end: run.end, ..r };
    }
    e.run = (tr.t3 <= 0.0).then_some(run);
    let span = span.max(0.0);
    let start = run.from.1 + std::time::Duration::from_secs_f64(span);
    if start >= run.end {
        return;
    }
    match &mut e.best {
        Some(b) if b.start == start => b.end = run.end,
        b => {
            let longest = b.as_ref().map(|b| b.end.saturating_duration_since(b.start));
            if longest.is_none_or(|l| run.end - start > l) {
                let start_s = run.from.0 + span;
                let (pose, motors) = there(start_s, (start_s.max(t0 + tr.t1) + to) / 2.0);
                *b = Some(Cruise {
                    start,
                    end: run.end,
                    speed: run.speed,
                    pose,
                    motors,
                });
            }
        }
    }
}

impl Machine {
    /// Give the moves queued from now on, by the one command thread, a new
    /// handle, until [`Machine::moves_end`].
    pub fn moves_begin(&self) -> u64 {
        let id = {
            let mut g = lock(&self.moves);
            g.last += 1;
            let id = g.last;
            g.entries.insert(id, Entry::default());
            while g.entries.len() > KEPT {
                g.entries.pop_first();
            }
            id
        };
        self.queue.lock().tag = id;
        id
    }

    /// Everything of the handle `id` is queued; `keep`: it stays known, if
    /// a move belongs to it. Whether it is.
    pub fn moves_end(&self, id: u64, keep: bool) -> bool {
        self.queue.lock().tag = 0;
        let mut g = lock(&self.moves);
        match g.entries.get_mut(&id) {
            Some(e) if keep && e.queued > 0 => {
                e.closed = true;
                true
            }
            _ => {
                g.entries.remove(&id);
                false
            }
        }
    }

    /// When the moves of handle `id` run. `None`: no such handle, or one
    /// long past. `Some(None)`: not known yet, because the queue may still
    /// change its speeds.
    pub fn moves_times(&self, id: u64) -> Option<Option<MoveTimes>> {
        // Before the log: what is not committed when nothing is left in the
        // queue was dropped by a stop.
        let idle = self.queue.lock().idle;
        let mut g = lock(&self.moves);
        let e = g.entries.get_mut(&id)?;
        if e.closed && e.committed < e.queued && idle {
            e.committed = e.queued;
            e.cut = true;
        }
        Some((e.closed && e.committed == e.queued).then_some(MoveTimes {
            start: e.start,
            end: e.end,
            cruise: e.best.clone(),
            cut_short: e.cut,
        }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::disallowed_methods)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tr(t1: f64, tc: f64, t3: f64, vp: f64) -> Trapezoid {
        Trapezoid {
            v0: 0.0,
            vp,
            v1: 0.0,
            accel: 100.0,
            t1,
            tc,
            t3,
            length: 1.0,
        }
    }

    /// Pieces that end at X and Y `to`, one after the other.
    fn log(pieces: &[(f64, Trapezoid, [f64; 2])], span: f64) -> (Instant, Entry) {
        let l = SharedMoveLog::default();
        lock(&l).entries.insert(1, Entry::default());
        let t = Instant::now();
        let mut pose = [0.0; 4];
        for (t0, tr, to) in pieces {
            let to = [to[0], to[1], 0.0, 0.0];
            let mut m = MoveSpec::line(pose, to, 100.0, 1000.0).unwrap();
            m.tag = 1;
            pose = to;
            queued(&l, 1);
            let there = |at: f64, by: f64| {
                assert!(at <= by && by < t0 + tr.duration());
                ([at; 4], Vec::new())
            };
            committed(
                &l,
                &m,
                |s| t + Duration::from_secs_f64(s),
                *t0,
                tr,
                span,
                there,
            );
        }
        let e = lock(&l).entries.remove(&1).unwrap();
        (t, e)
    }

    /// Pieces that join at full speed have one constant part; a slower one
    /// has its own, and the longest counts.
    #[test]
    fn the_constant_part_goes_over_pieces() {
        let (t, e) = log(
            &[
                (0.0, tr(0.5, 1.0, 0.0, 50.0), [60.0, 0.0]),
                (1.5, tr(0.0, 1.0, 0.25, 50.0), [120.0, 0.0]),
                (2.75, tr(0.25, 1.5, 0.5, 30.0), [170.0, 0.0]),
            ],
            0.02,
        );
        let c = e.best.unwrap();
        let s = |i: Instant| (i - t).as_secs_f64();
        assert!((s(c.start) - 0.52).abs() < 1e-6 && (s(c.end) - 2.5).abs() < 1e-6);
        assert_eq!((c.speed, e.committed), (50.0, 3));
        assert!((c.pose[0] - 0.52).abs() < 1e-9);
        assert!((s(e.end.unwrap()) - 5.02).abs() < 1e-6);
    }

    /// Round a corner at full speed the motors change theirs.
    #[test]
    fn the_constant_part_ends_at_a_corner() {
        let (t, e) = log(
            &[
                (0.0, tr(0.5, 1.0, 0.0, 50.0), [60.0, 0.0]),
                (1.5, tr(0.0, 2.0, 0.0, 50.0), [60.0, 60.0]),
                (3.5, tr(0.0, 1.5, 0.5, 50.0), [0.0, 60.0]),
            ],
            0.02,
        );
        let c = e.best.unwrap();
        let s = |i: Instant| (i - t).as_secs_f64();
        assert!((s(c.start) - 1.52).abs() < 1e-6 && (s(c.end) - 3.5).abs() < 1e-6);
    }

    #[test]
    fn a_constant_part_shorter_than_the_shaper_is_none() {
        let (_, e) = log(&[(0.0, tr(0.5, 0.01, 0.5, 50.0), [9.0, 0.0])], 0.02);
        assert_eq!(e.best, None);
        let (_, e) = log(&[(0.0, tr(0.5, 0.0, 0.5, 50.0), [9.0, 0.0])], 0.0);
        assert_eq!(e.best, None);
    }
}
