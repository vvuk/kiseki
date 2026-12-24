// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where the motors were at a past time (`docs/host-architecture.md`,
//! "Motion history").
//!
//! Each motor's segments as they were sent, on its device's ticks: a queue
//! run's as they go out, a blocking or a triggered move's once it has ended
//! (a triggered one up to where it stopped). [`Inner::note_history`] looks
//! at the machine at rest and keeps up to when that is known, so a time
//! inside a move that holds the machine is pending, not "standing still". A
//! motor that is not where its segments end leaves a gap: motion that is
//! not recorded here can never show as a wrong position.
//!
//! The lock is a leaf: nothing is locked with it held.

use crate::Machine;
use crate::machine::Inner;
use crate::motor_groups::{Follow, derived};
use kiseki_config::kinematics::{Kinematics, KinematicsModel};
use kiseki_host::motion::Mirror;
use kiseki_motion_eval::{ONE, RawPosition, Segment, state_after};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How far back it goes.
const KEEP: Duration = Duration::from_secs(120);

/// Segments of all motors together (64 bytes each, 8 MB); with more it goes
/// less far back.
const MAX_PIECES: usize = 1 << 17;

/// Clocks are kept so often; between two the ticks are interpolated.
const CLOCK_EVERY: Duration = Duration::from_millis(100);

/// Times looked up under one hold of the lock.
const PER_LOCK: usize = 128;

/// Why there is no position for a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPosition {
    /// Before what is kept.
    Old,
    /// Not known yet: it is in the future, or in a move that still holds the
    /// machine, such as a homing or a probing.
    Pending,
    /// Never known: around a fault, until the machine recovered.
    Gap,
}

/// Where the machine was at a time ([`Machine::positions_at`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PastPosition {
    /// Where the motors had the toolhead: X, Y, Z, mm, machine frame, with a
    /// bed mesh's correction in it. `None`: the axis was not homed then.
    pub toolhead: [Option<f64>; 3],
    /// The motors, in config order.
    pub motors: Vec<PastMotor>,
}

/// A motor in a [`PastPosition`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PastMotor {
    /// Its commanded position, microsteps: the whole part is what
    /// [`crate::MotorPosition::usteps`] gave. As it was sent: with input
    /// shaping, pressure advance and the offset of a motion stage.
    pub usteps: f64,
    /// The epoch of its position reference then.
    pub reference_epoch: u64,
}

/// A segment as a device ran it, or a motor put down somewhere.
#[derive(Debug, Clone, Copy)]
struct Piece {
    /// Device tick of its first sample.
    start: u64,
    /// The position before that sample.
    raw: RawPosition,
    seg: Segment,
    /// Samples it ran, `seg.duration` unless a stop cut it. The motor then
    /// stands until the next piece.
    ran: u32,
}

impl Piece {
    /// The motor stands at `raw` from `start` on.
    fn stand(start: u64, raw: RawPosition) -> Self {
        let seg = Segment {
            duration: 1,
            ..Segment::default()
        };
        Self {
            start,
            raw,
            seg,
            ran: 1,
        }
    }

    /// After `n` samples.
    fn after(&self, n: u64) -> Option<RawPosition> {
        let n = n.min(u64::from(self.ran)) as u32;
        state_after(self.raw, &self.seg, n).ok().map(|s| s.position)
    }
}

struct Track {
    device: usize,
    /// Device ticks per sample.
    motion_tick: u64,
    /// By start; the first one covers `History::floor`.
    pieces: VecDeque<Piece>,
}

impl Track {
    fn at(&self, tick: f64) -> Option<RawPosition> {
        let next = self.pieces.partition_point(|p| p.start as f64 <= tick);
        let p = self.pieces.get(next.checked_sub(1)?)?;
        let n = ((tick - p.start as f64) / self.motion_tick as f64).floor() as u64 + 1;
        p.after(n)
    }

    fn end(&self) -> Option<RawPosition> {
        self.pieces.back().and_then(|p| p.after(u64::MAX))
    }

    fn put_down(&mut self, tick: f64, raw: RawPosition) {
        let last = self.pieces.back().map_or(0, |p| p.start);
        let start = (tick.max(0.0) as u64).max(last);
        self.pieces.push_back(Piece::stand(start, raw));
    }
}

/// What gives counts a meaning; it changes only at rest.
#[derive(Debug, Clone, PartialEq)]
struct Frame {
    homed: [bool; 3],
    motors: Vec<FrameMotor>,
}

#[derive(Debug, Clone, PartialEq)]
struct FrameMotor {
    offset_mm: f64,
    epoch: u64,
    follow: Option<Follow>,
}

/// The machine at one moment, for [`History::note`].
struct Look {
    now: Instant,
    /// Per device, its tick at `now`.
    ticks: Vec<f64>,
    frame: Frame,
    raws: Vec<RawPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Rest,
    /// The motion queue streams, since then.
    Run(Instant),
    /// A move holds the machine.
    Move,
}

pub(crate) struct History {
    kin: Kinematics,
    /// Per motor: mm per microstep, negative when inverted.
    scale: Vec<f64>,
    tracks: Vec<Track>,
    clocks: VecDeque<(Instant, Vec<f64>)>,
    /// By when they began.
    frames: VecDeque<(Instant, Frame)>,
    gaps: VecDeque<(Instant, Instant)>,
    /// From here to the recover nothing is known.
    faulted: Option<Instant>,
    /// Known from here.
    floor: Instant,
    /// To here.
    known: Instant,
    phase: Phase,
}

pub(crate) type SharedHistory = Arc<Mutex<History>>;

fn lock(h: &SharedHistory) -> MutexGuard<'_, History> {
    h.lock().unwrap_or_else(PoisonError::into_inner)
}

impl History {
    fn new(
        kin: Kinematics,
        scale: Vec<f64>,
        // Per motor: its device and that device's motion tick.
        motors: impl Iterator<Item = (usize, u64)>,
        look: Look,
    ) -> Self {
        let tracks = motors.map(|(device, motion_tick)| Track {
            device,
            motion_tick: motion_tick.max(1),
            pieces: VecDeque::new(),
        });
        let mut h = Self {
            kin,
            scale,
            tracks: tracks.collect(),
            clocks: VecDeque::new(),
            frames: VecDeque::new(),
            gaps: VecDeque::new(),
            faulted: None,
            floor: look.now,
            known: look.now,
            phase: Phase::Rest,
        };
        h.restart(look);
        h
    }

    /// Everything is known from this moment, at rest, and nothing before it.
    fn restart(&mut self, l: Look) {
        if let Some(from) = self.faulted.take() {
            self.gaps.push_back((from, l.now));
        }
        for (t, raw) in self.tracks.iter_mut().zip(&l.raws) {
            t.pieces.clear();
            t.put_down(l.ticks[t.device], *raw);
        }
        self.clocks = [(l.now, l.ticks)].into();
        self.frames = [(l.now, l.frame)].into();
        (self.floor, self.known, self.phase) = (l.now, l.now, Phase::Rest);
    }

    /// The ticks of every device at `t`.
    fn ticks(&self, t: Instant) -> Option<Vec<f64>> {
        let i = self.clocks.partition_point(|c| c.0 <= t).checked_sub(1)?;
        let (t0, a) = &self.clocks[i];
        let Some((t1, b)) = self.clocks.get(i + 1) else {
            return (*t0 == t).then(|| a.clone());
        };
        let f = (t - *t0).as_secs_f64() / (*t1 - *t0).as_secs_f64();
        Some(a.iter().zip(b).map(|(a, b)| a + (b - a) * f).collect())
    }

    /// The machine as it is, at rest or in a queue run.
    fn note(&mut self, l: Look) {
        // `now` can be `known`: what changed since is still to be kept.
        if self.faulted.is_some() || self.phase == Phase::Move || l.now < self.known {
            return;
        }
        if self.phase == Phase::Rest {
            self.note_rest(l.now, l.frame, &l.raws);
        }
        self.advance(l.now, l.ticks);
    }

    /// Everything up to `now` is known.
    fn advance(&mut self, now: Instant, ticks: Vec<f64>) {
        if now <= self.known {
            return;
        }
        // The last clock is always the one at `known`.
        let n = self.clocks.len();
        if n >= 2 && now.saturating_duration_since(self.clocks[n - 2].0) < CLOCK_EVERY {
            self.clocks.pop_back();
        }
        self.clocks.push_back((now, ticks));
        self.known = now;
        self.trim();
    }

    /// See [`Inner::history_moved`].
    fn moved(&mut self, now: Instant, ticks: Vec<f64>, sound: bool) {
        self.phase = Phase::Rest;
        if self.faulted.is_some() {
            return;
        }
        if !sound {
            self.gaps.push_back((self.known, now));
        }
        self.advance(now, ticks);
    }

    /// What is not as it was has changed since `known`, standing still.
    fn note_rest(&mut self, now: Instant, frame: Frame, raws: &[RawPosition]) {
        let since = self.known;
        let ticks = self.ticks(since);
        let was = self.frames.back().map(|f| &f.1);
        let mut gap = false;
        for (i, t) in self.tracks.iter_mut().enumerate() {
            // A follower goes as its leader.
            if frame.motors[i].follow.is_some() || t.end() == Some(raws[i]) {
                continue;
            }
            gap |= was.is_none_or(|f| f.motors[i].follow.is_none());
            if let Some(ticks) = &ticks {
                t.put_down(ticks[t.device], raws[i]);
            }
        }
        if gap {
            self.gaps.push_back((since, now));
        }
        if was != Some(&frame) {
            self.frames.push_back((since, frame));
        }
    }

    /// The segments of `m`, whose first sample was at `start`, up to sample
    /// `ran`.
    fn stream(&mut self, motor: usize, m: &Mirror, start: u64, ran: u64) {
        let t = &mut self.tracks[motor];
        for (at, raw, seg) in m.segments().take_while(|s| s.0 < ran) {
            t.pieces.push_back(Piece {
                start: start + at * t.motion_tick,
                raw,
                seg: *seg,
                ran: (ran - at).min(u64::from(seg.duration)) as u32,
            });
        }
    }

    /// The devices stopped, where is not known. `ran`: in a queue run, per
    /// device the tick up to which it has reported segments as completed.
    /// Motion after that may not have happened.
    fn fault(&mut self, ran: &[u64]) {
        if self.faulted.is_none() {
            let doubt = self.tracks.iter().filter_map(|t| {
                let ran = *ran.get(t.device)?;
                let p = t.pieces.iter().find(|p| {
                    p.seg.order() > 0 && p.start + u64::from(p.ran) * t.motion_tick > ran
                })?;
                self.when(t.device, p.start.max(ran) as f64)
            });
            self.faulted = Some(match (self.phase, doubt.min()) {
                (Phase::Run(from), Some(t)) => t.max(from).min(self.known),
                _ => self.known,
            });
        }
        self.phase = Phase::Rest;
    }

    /// When a device was at `tick`; `None`: after `known`.
    fn when(&self, device: usize, tick: f64) -> Option<Instant> {
        let i = self.clocks.partition_point(|c| c.1[device] <= tick);
        let (t1, b) = self.clocks.get(i)?;
        let Some((t0, a)) = i.checked_sub(1).and_then(|i| self.clocks.get(i)) else {
            return Some(*t1);
        };
        let f = (tick - a[device]) / (b[device] - a[device]);
        Some(*t0 + (*t1 - *t0).mul_f64(f.clamp(0.0, 1.0)))
    }

    fn trim(&mut self) {
        if let Some(t) = self.known.checked_sub(KEEP) {
            self.floor = self.floor.max(t);
        }
        self.drop_old();
        while self.tracks.iter().map(|t| t.pieces.len()).sum::<usize>() > MAX_PIECES
            && self.floor < self.known
        {
            self.floor = (self.floor + Duration::from_secs(1)).min(self.known);
            self.drop_old();
        }
    }

    fn drop_old(&mut self) {
        let floor = self.floor;
        if let Some(ticks) = self.ticks(floor) {
            for t in &mut self.tracks {
                let tick = ticks[t.device];
                while t.pieces.get(1).is_some_and(|p| p.start as f64 <= tick) {
                    t.pieces.pop_front();
                }
            }
        }
        while self.clocks.get(1).is_some_and(|c| c.0 <= floor) {
            self.clocks.pop_front();
        }
        while self.frames.get(1).is_some_and(|f| f.0 <= floor) {
            self.frames.pop_front();
        }
        let long_past = |t: Instant| self.known.saturating_duration_since(t) > KEEP;
        while self.gaps.front().is_some_and(|g| long_past(g.1)) {
            self.gaps.pop_front();
        }
    }

    fn at(&self, t: Instant) -> Result<PastPosition, NoPosition> {
        if self.faulted.is_some_and(|f| t > f) || self.gaps.iter().any(|g| t > g.0 && t < g.1) {
            return Err(NoPosition::Gap);
        }
        if t < self.floor {
            return Err(NoPosition::Old);
        }
        if t > self.known {
            return Err(NoPosition::Pending);
        }
        let i = self.frames.partition_point(|f| f.0 <= t).checked_sub(1);
        let frame = &i.and_then(|i| self.frames.get(i)).ok_or(NoPosition::Old)?.1;
        let ticks = self.ticks(t).ok_or(NoPosition::Old)?;
        let own = |i: usize| {
            let t = &self.tracks[i];
            t.at(ticks[t.device])
        };
        let mut motors = Vec::with_capacity(self.tracks.len());
        let mut mm = Vec::with_capacity(self.tracks.len());
        for (i, m) in frame.motors.iter().enumerate() {
            let raw = match m.follow {
                Some(f) => own(f.leader).map(|l| derived(l, f)),
                None => own(i),
            };
            let usteps = raw.ok_or(NoPosition::Gap)? as f64 / ONE as f64;
            // The host's position is the middle of a microstep
            // (`Motor::mm_at`).
            mm.push((usteps - 0.5) * self.scale[i] + m.offset_mm);
            motors.push(PastMotor {
                usteps,
                reference_epoch: m.epoch,
            });
        }
        let p = self.kin.toolhead_from_motors(&mm);
        Ok(PastPosition {
            toolhead: [0, 1, 2].map(|a| p.filter(|_| frame.homed[a]).map(|p| p[a])),
            motors,
        })
    }
}

/// A segment that a queue run has sent: the first at tick `start` of its
/// device begins `at` samples in, at `raw`.
pub(crate) fn sent(
    h: &SharedHistory,
    motor: usize,
    (start, at): (u64, u64),
    raw: RawPosition,
    seg: Segment,
) {
    let t = &mut lock(h).tracks[motor];
    t.pieces.push_back(Piece {
        start: start + at * t.motion_tick,
        raw,
        seg,
        ran: seg.duration,
    });
}

impl Inner {
    fn look(&self) -> Look {
        let now = self.clock().now();
        let motors = self.motors.iter().enumerate().map(|(i, m)| FrameMotor {
            offset_mm: m.offset_mm,
            epoch: self.refs.epoch(i),
            follow: self.groups.follow.get(i).copied().flatten(),
        });
        Look {
            now,
            ticks: self.devs.iter().map(|d| d.clock.tick_at_f64(now)).collect(),
            frame: Frame {
                homed: self.homed,
                motors: motors.collect(),
            },
            raws: self.motors.iter().map(|m| m.raw).collect(),
        }
    }

    pub(crate) fn new_history(&self) -> SharedHistory {
        let motors = self.motors.iter().map(|m| {
            let caps = &self.devs[m.device].info.caps;
            (m.device, u64::from(caps.motion_tick_ticks))
        });
        Arc::new(Mutex::new(History::new(
            self.kin.clone(),
            self.motors.iter().map(|m| m.sign / m.spm).collect(),
            motors,
            self.look(),
        )))
    }

    /// The history goes to now. Every look from outside, the ends of a
    /// blocking and of a triggered move, and every pass of a queue run.
    pub(crate) fn note_history(&self) {
        if let Some(h) = &self.history {
            lock(h).note(self.look());
        }
    }

    /// The queue's run starts; its segments come with [`sent`].
    pub(crate) fn history_run(&self) {
        self.note_history();
        if let Some(h) = &self.history {
            let mut h = lock(h);
            h.phase = Phase::Run(h.known);
        }
    }

    /// A move that holds the machine starts: until [`Inner::history_rest`]
    /// or a fault, nothing is known past this moment.
    pub(crate) fn history_move(&self) {
        self.note_history();
        if let Some(h) = &self.history {
            lock(h).phase = Phase::Move;
        }
    }

    /// The move or the run is over, and the motors' positions are set.
    pub(crate) fn history_rest(&self) {
        if let Some(h) = &self.history {
            lock(h).phase = Phase::Rest;
        }
        self.note_history();
    }

    /// A triggered move has ended, and its caller has yet to set the
    /// motors' positions and what it found: nothing else has changed.
    /// Without `sound`, where it went is not known.
    pub(crate) fn history_moved(&self, sound: bool) {
        if let Some(h) = &self.history {
            let look = self.look();
            lock(h).moved(look.now, look.ticks, sound);
        }
    }

    /// The stream of a move that has ended: its first sample at `start`, up
    /// to sample `ran`.
    pub(crate) fn history_stream(&self, motor: usize, m: &Mirror, start: u64, ran: u64) {
        if let Some(h) = &self.history {
            lock(h).stream(motor, m, start, ran);
        }
    }

    /// Every device is halted, or lost.
    pub(crate) fn history_fault(&self) {
        if let Some(h) = &self.history {
            let ran = self.engine.completed_ticks(self.devs.len());
            lock(h).fault(&ran);
        }
    }

    /// The machine recovered; the positions were read again.
    pub(crate) fn history_restart(&self) {
        if let Some(h) = &self.history {
            lock(h).restart(self.look());
        }
    }
}

impl Machine {
    /// Where the motors, and by them the toolhead, were at each of `times`,
    /// for the last two minutes. The queued motion shows as it runs; a move
    /// that holds the machine (homing, probing, [`Machine::move_to`]) once
    /// it has ended. What a device stopped by itself can show as run for as
    /// long as the host has not heard of it; from the fault on it is a
    /// [`NoPosition::Gap`].
    ///
    /// It is where a motor was due by its device's clock. A device whose
    /// steps ran late reports that for a triggered move only, which is then a
    /// gap; in any other move nothing tells.
    ///
    /// A time from a device's tick comes from the clock model of that device
    /// (`ClockModel::instant_at`). It never waits for the machine.
    pub fn positions_at(&self, times: &[Instant]) -> Vec<Result<PastPosition, NoPosition>> {
        let known = lock(&self.history).known;
        if times.iter().any(|t| *t > known)
            && let Some(mut g) = self.inner.try_lock()
        {
            g.note_unhomed();
        }
        let mut out = Vec::with_capacity(times.len());
        for part in times.chunks(PER_LOCK) {
            let h = lock(&self.history);
            out.extend(part.iter().map(|t| h.at(*t)));
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::disallowed_methods)]
mod tests {
    use super::*;
    use kiseki_config::{Drives, KinematicsKind, Role};

    const HZ: f64 = 1e6;

    /// Three motors, 100 microsteps per mm, a sample every 100 ticks of 1 us.
    struct Rig {
        h: History,
        t0: Instant,
        raws: Vec<RawPosition>,
        epoch: u64,
    }

    fn at(n: i64) -> RawPosition {
        i128::from(n) * i128::from(ONE) + i128::from(ONE / 2)
    }

    impl Rig {
        fn look(t0: Instant, s: f64, raws: &[RawPosition], epoch: u64) -> Look {
            let m = FrameMotor {
                offset_mm: 0.0,
                epoch,
                follow: None,
            };
            Look {
                now: t0 + Duration::from_secs_f64(s),
                ticks: vec![s * HZ],
                frame: Frame {
                    homed: [true; 3],
                    motors: vec![m; 3],
                },
                raws: raws.to_vec(),
            }
        }

        fn new() -> Self {
            let roles = [Role::X, Role::Y, Role::Z].map(Drives::Axis);
            let kin = Kinematics::from_roles(KinematicsKind::Cartesian, roles).unwrap();
            let (t0, raws) = (Instant::now(), vec![at(0); 3]);
            let look = Self::look(t0, 0.0, &raws, 1);
            let h = History::new(kin, vec![0.01; 3], [(0, 100); 3].into_iter(), look);
            Self {
                h,
                t0,
                raws,
                epoch: 1,
            }
        }

        fn note(&mut self, s: f64) {
            self.h.note(Self::look(self.t0, s, &self.raws, self.epoch));
        }

        fn x(&self, s: f64) -> Result<f64, NoPosition> {
            let p = self.h.at(self.t0 + Duration::from_secs_f64(s))?;
            Ok(p.toolhead[0].unwrap())
        }

        /// X runs by `n` segments of a microstep, 1 ms apart, from `s`.
        fn run(&mut self, s: f64, n: u64) {
            let seg = Segment {
                duration: 8,
                d1: (1i64 << kiseki_motion_eval::d1_frac_bits(8)) / 8,
                ..Segment::default()
            };
            for k in 0..n {
                let t = &mut self.h.tracks[0];
                t.pieces.push_back(Piece {
                    start: (s * HZ) as u64 + k * 1000,
                    raw: self.raws[0],
                    seg,
                    ran: 8,
                });
                self.raws[0] = t.end().unwrap();
            }
        }
    }

    #[test]
    fn a_run_shows_and_ends() {
        let mut r = Rig::new();
        r.note(1.0);
        r.h.phase = Phase::Run(r.h.known);
        r.run(1.5, 1000);
        r.note(2.0);
        assert_eq!(r.x(1.4), Ok(0.0));
        assert!((r.x(2.0).unwrap() - 5.0).abs() < 0.01);
        assert_eq!(r.x(2.1), Err(NoPosition::Pending));
        r.note(3.0);
        r.h.phase = Phase::Rest;
        r.note(3.1);
        assert!((r.x(2.0).unwrap() - 5.0).abs() < 0.01);
        assert!((r.x(3.05).unwrap() - 10.0).abs() < 1e-4);
        assert!(r.h.gaps.is_empty());
    }

    /// A motor that is not where its segments left it was moved by something
    /// that is not recorded.
    #[test]
    fn unrecorded_motion_is_a_gap() {
        let mut r = Rig::new();
        r.note(1.0);
        r.raws[1] = at(500);
        r.note(2.0);
        r.note(3.0);
        assert_eq!(r.x(1.0), Ok(0.0));
        assert_eq!(r.x(1.5), Err(NoPosition::Gap));
        assert_eq!(r.x(2.5), Ok(0.0));
        let p = r.h.at(r.t0 + Duration::from_millis(2500)).unwrap();
        assert_eq!(p.toolhead[1], Some(5.0));
    }

    /// Known up to the end of what the device had completed, or on to the
    /// next segment that moves.
    #[test]
    fn a_fault_doubts_what_was_not_completed() {
        for (ran, sure) in [(0.0, 2.0), (2.5, 2.5), (3.5, 4.0)] {
            let mut r = Rig::new();
            r.note(1.0);
            r.h.phase = Phase::Run(r.h.known);
            r.run(2.0, 1000);
            r.note(3.9);
            r.note(4.0);
            r.h.fault(&[(ran * HZ) as u64]);
            assert_eq!(r.x(sure + 0.001), Err(NoPosition::Gap), "{ran}");
            assert!(r.x(sure - 0.001).is_ok(), "{ran}");
            r.note(5.0);
            r.h.restart(Rig::look(r.t0, 6.0, &r.raws, 2));
            assert_eq!(r.x(5.0), Err(NoPosition::Gap));
            assert_eq!(r.x(1.0), Err(NoPosition::Old));
            assert!(r.x(6.0).is_ok());
        }
    }

    /// Two minutes, and less with too many segments: what is left is right.
    #[test]
    fn it_is_bounded() {
        let mut r = Rig::new();
        r.h.phase = Phase::Run(r.h.known);
        for s in 0..400 {
            r.run(f64::from(s), 1000);
            r.note(f64::from(s) + 1.0);
            let n = r.h.tracks[0].pieces.len();
            assert!(n <= 121_100, "{n}");
        }
        assert!(r.h.clocks.len() <= 1210);
        assert_eq!(r.x(279.0), Err(NoPosition::Old));
        assert!((r.x(280.5).unwrap() - 2805.0).abs() < 0.02);
        r.run(400.0, MAX_PIECES as u64);
        r.note(400.0 + MAX_PIECES as f64 / 1000.0);
        let n: usize = r.h.tracks.iter().map(|t| t.pieces.len()).sum();
        assert!(n <= MAX_PIECES, "{n}");
        assert!((r.x(500.0).unwrap() - 5000.0).abs() < 0.02);
    }
}
