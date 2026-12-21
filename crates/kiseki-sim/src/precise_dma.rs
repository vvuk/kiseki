// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Precise step output by DMA playback in the simulator
//! (`step-output "precise-dma"`):
//! the firmware's renderer (`kiseki_fw_support::step_ring`) fed by the same
//! hand-over as the interval mechanism (`step_interval::Filler::entry` per
//! sample, two motion ticks ahead), and a simulated pacer that plays one
//! ring word per 1 us slot in virtual time: every STEP edge to active is a
//! step on the pins ([`crate::SimOutputs::timed_log`], at its slot's
//! device tick) and counts in [`crate::SimOutputs::steps`] when played.
//!
//! The fill takes time, as on the hardware: the tick's checks and
//! clearing ([`SimDmaSpec::start_cost`]), then per sample its evaluation
//! and entry ([`SimDmaSpec::sample_cost`]) before its steps are stored and
//! the steps' stores ([`SimDmaSpec::step_cost`]) after. The pacer plays on
//! meanwhile (it is played to each store's instant before the store), and
//! the renderer takes its earliest slot from that instant.
//!
//! The dead-man gate: the last thing in every motion tick (at the end of
//! its modelled fill) retriggers it; when no tick did for
//! [`step_ring::GATE_TICKS`] motion ticks the pacer stops at the slot the
//! gate closed. The next tick that runs finds it closed: with motion
//! in flight (steps placed and not played, or a stream running in fw-core)
//! it stops playback, drops and counts the unplayed steps exactly and the
//! board latches the lock-out [`kiseki_proto::FaultCode::StepGateClosed`];
//! idle, it re-arms silently (user decision 2, 2026-12-11). A stream
//! stopped ([`DmaSwitches::stop_stream`], any ring) is found by the
//! position check of every ring in use at the start of each tick (a ring
//! more than [`step_ring::AHEAD`] slots behind the DMA's slot): playback
//! stops, the unplayed steps are dropped and counted
//! ([`kiseki_proto::FaultCode::StepStreamStopped`], with the stream's
//! port). Until then the other rings
//! play on: a motor whose DIR ring stopped steps with a stale DIR level
//! (bounded by one tick plus the check's tolerance; the count reported is
//! of the commanded steps not played, not the position error).
//!
//! Order in each motion tick, as the firmware's tick will run it: the pacer
//! plays to the tick's instant; the gate and stream checks; the renderer
//! moves to the DMA's slot and clears the played words; fw-core evaluates
//! and the board renders each sample; last, the gate is retriggered.
//!
//! After a lock-out (fw-core's latch) playback stays stopped until reset:
//! no tick arms it (user decision 2026-12-11); after a `Shutdown` fault
//! that is not a lock-out the next tick re-arms.
//!
//! The pins at a stop, as the firmware leaves them: the playback stops
//! where it is (a stop between a step's set word and its reset word leaves
//! STEP active), then the board writes every STEP pin inactive
//! (`step_ring::step_off_words`) after each stop and before each arm, and
//! nowhere else. The decoder's slot line runs on across re-arms, so its
//! rules (least period, hold, setup) span them.

use kiseki_fw_support::step_interval::{Chord, Filler};
use kiseki_fw_support::step_ring::{
    self, Decoder, EMPTY_RING, MAX_RINGS, MotorPins, Renderer, Ring, RingStats,
};
use kiseki_proto::Tick;
use std::sync::atomic::{AtomicU32, Ordering};

/// Motors the simulated renderer serves (inert pins for the absent ones).
const M: usize = step_ring::MAX_MOTORS;
const P: usize = MAX_RINGS;

/// DMA playback parameters of a simulated device (device ticks are the
/// simulator's 10 MHz ticks).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SimDmaSpec {
    /// Every motion tick enters this many device ticks late (the DMA has
    /// played further when it fills): 0 on time.
    pub tick_late: u32,
    /// Device ticks from the tick's entry to its first sample (the gate
    /// and position checks, the clearing).
    pub start_cost: u32,
    /// Device ticks per motor sample with steps before its stores (its
    /// evaluation and entry).
    pub sample_cost: u32,
    /// Device ticks per step stored.
    pub step_cost: u32,
}

impl SimDmaSpec {
    /// As the H7 firmware, every tick on time, the fill costing what
    /// `step_ring::H7_DMA_COST` gives at 400 MHz (40 cycles per 10 MHz
    /// tick; measured by hardware test 380 after K-660 and K-665): 1 us
    /// before the first sample (the tick's gate and position checks and
    /// clearing: part of the model's rest of the tick, `other` 1000
    /// cycles, which also covers what runs after the samples), 2 us per
    /// sample (evaluation 300 + entry and setup 500 cycles), 0.2 us per
    /// step (45 cycles, rounded up).
    pub const H7: SimDmaSpec = SimDmaSpec {
        tick_late: 0,
        start_cost: 10,
        sample_cost: 20,
        step_cost: 2,
    };
    /// One slot (1 us) in the simulator's 10 MHz device ticks.
    pub const SLOT_TICKS: u32 = 10;
}

/// Run-time switches of a device's DMA playback ([`crate::SimHandle::dma`]).
#[derive(Debug, Default)]
pub struct DmaSwitches {
    skip: AtomicU32,
    late: AtomicU32,
    /// Rings to stop (bit per ring).
    stop: AtomicU32,
}

impl DmaSwitches {
    /// The next `ticks` motion ticks do not run (a hung motion interrupt:
    /// no evaluation, no fill, no retrigger); the pacer plays on until the
    /// gate closes.
    pub fn skip_ticks(&self, ticks: u32) {
        self.skip.store(ticks, Ordering::Relaxed);
    }

    /// The next motion tick enters `ticks` device ticks late.
    pub fn late_tick(&self, ticks: u32) {
        self.late.store(ticks, Ordering::Relaxed);
    }

    /// Ring `ring`'s stream stops (a transfer error) where it is at the
    /// start of the next motion tick: the other rings play on until a
    /// tick's position check finds it behind. Rings are numbered in the
    /// order of first use of their port by the motors' STEP and DIR pins
    /// (the Sovol Zero: 0 = E (X STEP), 1 = D (X DIR, Y), 2 = A (Z)).
    pub fn stop_stream(&self, ring: usize) {
        if ring < MAX_RINGS {
            self.stop.fetch_or(1 << ring, Ordering::Relaxed);
        }
    }

    pub(crate) fn take_skip(&self) -> bool {
        // One reader (the device thread); a test's store in between is
        // taken at the next tick.
        let n = self.skip.load(Ordering::Relaxed);
        if n == 0 {
            return false;
        }
        self.skip.store(n - 1, Ordering::Relaxed);
        true
    }
}

/// The DMA playback's statistics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DmaStats {
    /// The renderer's (clamps, late, lost, dropped, high-water).
    pub ring: RingStats,
    /// Steps the pacer played.
    pub played: u64,
    /// Slot-rule violations seen on the simulated pins (must stay 0).
    pub violations: u32,
    /// Gate trips with steps pending (lock-out).
    pub gate_trips: u32,
    /// Idle gate trips, re-armed silently.
    pub rearms: u32,
    /// Streams found stopped (lock-out).
    pub stream_stops: u32,
    /// Motion ticks skipped by [`DmaSwitches::skip_ticks`].
    pub skipped_ticks: u32,
    /// Slot of the last word played before playback stopped (the gate or
    /// a stream), as a device tick: the latest instant a word can have
    /// reached the pins.
    pub stopped_at: Option<Tick>,
    /// Arms (the first at spawn, then each re-arm).
    pub arms: u32,
}

/// What [`DmaSim::begin`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Begin {
    /// Playing.
    Running,
    /// Stopped after a lock-out, until reset: no playback, nothing armed
    /// (user decision 2026-12-11).
    Stopped,
    /// The gate tripped or a stream stopped with motion in flight:
    /// playback stopped and `dropped` steps were dropped; latch the
    /// lock-out `code` with `detail` (`StepGateClosed`: the count;
    /// `StepStreamStopped`: the stream's port and the count).
    LockOut {
        code: kiseki_proto::FaultCode,
        detail: u32,
        dropped: u32,
    },
}

/// One motor's pins as the simulator places them on its ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimMotorPins {
    /// STEP: port letter, pin, active low.
    pub step: (char, u8, bool),
    /// DIR: port letter, pin.
    pub dir: (char, u8),
}

pub(crate) struct DmaSim {
    r: Renderer<M, P, { SimDmaSpec::SLOT_TICKS }>,
    rings: Box<[Ring; P]>,
    dec: Decoder<M, P>,
    filler: Filler<M>,
    spec: SimDmaSpec,
    pub(crate) lead: u32,
    /// Device tick of slot 0 (the arm instant).
    t_s: Tick,
    /// The decoder's slot for this arm's slot 0: the decoder's slot line
    /// runs on across re-arms (its rules span them: the pins do).
    dec_base: u32,
    /// Per ring: every slot before this one has played.
    played: [u32; P],
    /// Per ring: its stream stopped (until a check finds it).
    stopped: [bool; P],
    /// The device tick the fill has reached in this motion tick (its
    /// modelled cost so far).
    fill_t: Tick,
    /// The pacer stopped (gate closed or a stream check failed) until the
    /// next arm.
    halted: bool,
    /// First slot the gate does not let play.
    gate_end: u32,
    /// Rings in use (the others stay zero).
    used: usize,
    /// Each ring's GPIO port letter.
    ports: Vec<char>,
    /// Per ring, the word that drives its STEP pins inactive
    /// (`step_ring::step_off_words`): what the firmware writes to each
    /// port after every stop and before every arm, nothing more.
    step_off: [u32; P],
    stats: DmaStats,
    /// A motor group image's grouping ([`DmaSim::set_groups`]): the
    /// firmware's `dma_group`, one render per joined group.
    groups: Option<kiseki_fw_support::dma_group::DmaGroups<M, P>>,
}

impl DmaSim {
    /// `None` when the motion tick does not fit the ring or the pins need
    /// more than [`MAX_RINGS`] ports.
    pub(crate) fn new(
        spec: SimDmaSpec,
        pins: &[SimMotorPins],
        motors: usize,
        motion_tick_ticks: u32,
        now: Tick,
    ) -> Option<Self> {
        let (map, ports) = pin_map(pins, motors)?;
        let used = ports.len();
        let tick_slots = motion_tick_ticks / SimDmaSpec::SLOT_TICKS;
        let r = Renderer::new(map, tick_slots)?;
        let mut s = Self {
            r,
            rings: Box::new([const { EMPTY_RING }; P]),
            dec: Decoder::new(map),
            filler: Filler::new(motion_tick_ticks)?,
            spec,
            lead: kiseki_fw_support::step_interval::LEAD_TICKS.saturating_mul(motion_tick_ticks),
            t_s: now,
            dec_base: 0,
            played: [0; P],
            stopped: [false; P],
            fill_t: now,
            halted: false,
            gate_end: 0,
            used,
            ports,
            step_off: step_ring::step_off_words(&map),
            stats: DmaStats::default(),
            groups: None,
        };
        s.arm(now);
        Some(s)
    }

    /// A motor group image: `groups` (member masks, the leader the lowest
    /// bit) of the motors of `driven`, every group split; their limit
    /// table as the firmware computes it (`dma_group::dma_grouping_limits`
    /// with the reversal rule's flag from the pins of the driven motors).
    /// Returns the boot grouping's limit; `None` (nothing set) for groups
    /// the firmware's build refuses.
    pub(crate) fn set_groups(
        &mut self,
        groups: [u8; kiseki_proto::MAX_MOTOR_GROUPS],
        driven: u8,
    ) -> Option<u8> {
        use kiseki_fw_support::dma_group::{DmaGroups, dma_grouping_limits, step_rings};
        if !kiseki_fw_support::motor_group::groups_valid(M, driven, &groups) {
            return None;
        }
        let map = *self.r.pins();
        let cross = map
            .iter()
            .enumerate()
            .any(|(m, p)| driven & (1 << m) != 0 && p.step_ring != p.dir_ring);
        let limits = dma_grouping_limits(&step_rings(&map), driven, &groups, cross);
        let g = DmaGroups::new(map, groups, limits);
        let l = g.limit();
        self.groups = Some(g);
        Some(l)
    }

    /// The image's groups (none without [`DmaSim::set_groups`]).
    pub(crate) fn motor_groups(&self) -> Option<[u8; kiseki_proto::MAX_MOTOR_GROUPS]> {
        self.groups.as_ref().map(|g| g.groups())
    }

    /// Join or split (fw-core's rewrite, every motor idle): the limit of
    /// the new grouping.
    pub(crate) fn motor_group_switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<u8, kiseki_proto::MotorGroupError> {
        self.groups
            .as_mut()
            .ok_or(kiseki_proto::MotorGroupError::NoSuchGroup)?
            .switch(group, join)
    }

    /// The limit with the groups of `joined` joined.
    pub(crate) fn grouping_limit(&self, joined: u8) -> Option<u8> {
        self.groups.as_ref().map(|g| g.grouping_limit(joined))
    }

    fn arm(&mut self, now: Tick) {
        self.stats.arms += 1;
        // The new slot 0 on the decoder's line: after the old line's slot
        // holding `now` (never before a slot already played).
        let old = (now.wrapping_sub(self.t_s) as i32).div_euclid(SimDmaSpec::SLOT_TICKS as i32);
        self.dec_base = self.dec_base.wrapping_add(old as u32).wrapping_add(1);
        self.r.arm(&self.rings, now);
        self.t_s = now;
        self.played = [0; P];
        self.stopped = [false; P];
        self.halted = false;
        self.gate_end = self.r.gate_slots();
        // The firmware's arm: STEP inactive by a CPU write before the
        // streams start (the idle re-arm after a stop between a set word
        // and its reset word included).
        self.dec.write(&self.step_off);
    }

    fn slot_tick(&self, s: u32) -> Tick {
        self.t_s
            .wrapping_add(s.wrapping_mul(SimDmaSpec::SLOT_TICKS))
    }

    /// The DMA plays every slot that has begun by device tick `t` (and,
    /// with the gate closed or a stream stopped, no further). Steps go to
    /// `out` as (device tick, motor, direction).
    pub(crate) fn play_to(&mut self, t: Tick, out: &mut Vec<(Tick, u8, i8)>) {
        if self.halted {
            return;
        }
        let d = t.wrapping_sub(self.t_s) as i32;
        if d < 0 {
            return;
        }
        let mut end = (d as u32) / SimDmaSpec::SLOT_TICKS + 1;
        if after(end, self.gate_end) {
            end = self.gate_end;
        }
        let mut s = self.played.iter().copied().min().unwrap_or(0);
        while after(end, s) {
            let words: [Option<u32>; P] = std::array::from_fn(|k| {
                let live = k < self.used && !self.stopped[k] && !after(self.played[k], s);
                live.then(|| self.rings[k][(s as usize) % step_ring::RING].load(Ordering::Relaxed))
            });
            let tick = self.slot_tick(s);
            let mut n = 0u64;
            self.dec
                .play(self.dec_base.wrapping_add(s), &words, |m, dir| {
                    out.push((tick, m as u8, dir));
                    n += 1;
                });
            self.stats.played += n;
            for (k, p) in self.played.iter_mut().enumerate() {
                if !self.stopped[k] && !after(*p, s) {
                    *p = s.wrapping_add(1);
                }
            }
            s = s.wrapping_add(1);
        }
        self.stats.violations = self.dec.violations;
    }

    /// The motion tick begins at `now` (plus the spec's and a switched
    /// lateness): play to it, then the gate and stream checks, then the
    /// renderer moves to the DMA's slot and clears. `streaming`: fw-core
    /// has a motor streaming (its motion hint): a gate trip then finds
    /// motion in flight even when every placed step has played. `locked`:
    /// fw-core's lock-out is latched; a stopped playback is not re-armed.
    pub(crate) fn begin(
        &mut self,
        now: Tick,
        streaming: bool,
        locked: bool,
        sw: &DmaSwitches,
        out: &mut Vec<(Tick, u8, i8)>,
    ) -> Begin {
        let late = self
            .spec
            .tick_late
            .saturating_add(sw.late.swap(0, Ordering::Relaxed));
        let t = now.wrapping_add(late);
        self.fill_t = t;
        if locked && !self.halted {
            // Locked out before this tick (a lock-out before the first
            // tick included): the firmware never arms, so nothing plays.
            let pos = self.played;
            self.stop(&pos);
            return Begin::Stopped;
        }
        if self.halted {
            // Stopped by a dropping stop. After a lock-out (fw-core's
            // latch, `locked`) playback stays stopped until reset (user
            // decision 2026-12-11); after a `Shutdown` fault that is not a
            // lock-out the next tick re-arms.
            if locked {
                return Begin::Stopped;
            }
            self.arm(t);
            self.r.advance(t);
            self.fill_t = t.wrapping_add(self.spec.start_cost);
            return Begin::Running;
        }
        let stops = sw.stop.swap(0, Ordering::Relaxed);
        if !self.halted {
            // Stopped since the last tick: those rings halt where they
            // are, the others play on to this tick.
            for (k, st) in self.stopped.iter_mut().enumerate() {
                *st |= stops & (1 << k) != 0;
            }
        }
        self.play_to(t, out);
        let slot = self.r.slot_of(t);
        let gate_closed = !after(self.gate_end, slot);
        // The position check, every ring in use: one more than AHEAD
        // slots behind the DMA's slot has stopped. (A ring within AHEAD is
        // found at the next tick; this tick clears nothing it has not
        // played.)
        let behind = slot.wrapping_sub(step_ring::AHEAD);
        let stopped_ring = if gate_closed {
            None
        } else {
            self.played
                .iter()
                .take(self.used)
                .position(|p| after(behind, *p))
        };
        let stream = stopped_ring.is_some();
        if stream || gate_closed {
            // Every ring at its own position; the gate also stops the
            // pacer for good until the re-arm.
            let pos: [u32; P] = self.played;
            if gate_closed {
                self.stats.stopped_at = Some(self.slot_tick(self.gate_end.wrapping_sub(1)));
            }
            // In flight: steps placed and not played, or a stream running
            // (with the gate at 4 ticks and the placing lead at 2, the
            // placed steps have usually all played when the gate closes;
            // the samples after them were never evaluated).
            let pending = streaming || !self.r.idle_at(&self.rings, &pos);
            if !stream && !pending {
                // An idle trip: re-arm silently.
                self.stats.rearms += 1;
                self.arm(t);
                self.r.advance(t);
                self.fill_t = t.wrapping_add(self.spec.start_cost);
                return Begin::Running;
            }
            // Stopped: the lock-out this asks for keeps it so.
            let dropped = self.stop(&pos);
            let (code, detail) = if let Some(k) = stopped_ring {
                self.stats.stream_stops += 1;
                let port = self
                    .ports
                    .get(k)
                    .map_or(0, |c| (*c as u8).wrapping_sub(b'A'));
                (
                    kiseki_proto::FaultCode::StepStreamStopped,
                    kiseki_proto::step_stream_detail(port, dropped),
                )
            } else {
                self.stats.gate_trips += 1;
                (kiseki_proto::FaultCode::StepGateClosed, dropped)
            };
            return Begin::LockOut {
                code,
                detail,
                dropped,
            };
        }
        self.r.advance(t);
        self.r.clear(&self.rings);
        self.fill_t = t.wrapping_add(self.spec.start_cost);
        Begin::Running
    }

    /// A motion tick the switches skipped.
    pub(crate) fn count_skip(&mut self) {
        self.stats.skipped_ticks += 1;
    }

    /// The motion tick ends: the gate's retrigger, at the end of the
    /// modelled fill (the hardware's TIM8 CNT = 0 is the tick's last
    /// store, so the gate runs from there).
    pub(crate) fn end(&mut self) {
        self.gate_end = self
            .r
            .slot_of(self.fill_t)
            .wrapping_add(self.r.gate_slots());
    }

    /// Stop playback at `pos`, drop and count what did not play.
    fn stop(&mut self, pos: &[u32; P]) -> u32 {
        let n = self.r.drop_all(&self.rings, pos);
        // The firmware's stop paths: the streams stopped, then STEP
        // inactive by a CPU write.
        self.dec.write(&self.step_off);
        self.halted = true;
        if self.stats.stopped_at.is_none() {
            let p = pos.iter().copied().max().unwrap_or(0);
            self.stats.stopped_at = Some(self.slot_tick(p.wrapping_sub(1)));
        }
        n
    }

    /// One sample's steps (fw-core's `step_timed`): the fill's clock
    /// moves on by the sample's cost, the pacer plays to it (steps to
    /// `out`), then the steps are stored, each costing its time.
    pub(crate) fn push(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
        out: &mut Vec<(Tick, u8, i8)>,
    ) {
        if steps == 0 {
            return;
        }
        if self.halted {
            // Not armed: the firmware counts them not placed.
            self.r.stats.lost = self.r.stats.lost.wrapping_add(steps.unsigned_abs());
            return;
        }
        self.fill_t = self.fill_t.wrapping_add(self.spec.sample_cost);
        self.play_to(self.fill_t, out);
        let (f, d) = eval.chord_before_last();
        let m = usize::from(motor);
        match self.filler.entry(m, steps, Chord::from_q55(f, d), at) {
            Some(e) => {
                // The entry holds at most 0x7FFF steps: the rest can never
                // reach the pins (unreachable under the advertised limit).
                let cut = steps
                    .unsigned_abs()
                    .saturating_sub(u32::from(e.steps.unsigned_abs()));
                self.r.stats.lost = self.r.stats.lost.wrapping_add(cut);
                let n = match &self.groups {
                    Some(g) => g.render(&mut self.r, &self.rings, m, &e, self.fill_t),
                    None => self.r.render(&self.rings, m, &e, self.fill_t),
                };
                self.fill_t = self
                    .fill_t
                    .wrapping_add(n.saturating_mul(self.spec.step_cost));
            }
            None => self.r.stats.lost = self.r.stats.lost.wrapping_add(steps.unsigned_abs()),
        }
    }

    /// Lock-out or `Shutdown` fault (fw-core's `discard_steps`, at device
    /// tick `now`): playback stops where the pacer is, the unplayed steps
    /// are dropped (returned). It stays stopped after a lock-out; after a
    /// `Shutdown` fault that is not one the next tick re-arms
    /// ([`DmaSim::begin`]).
    pub(crate) fn discard(&mut self, now: Tick, out: &mut Vec<(Tick, u8, i8)>) -> u32 {
        if self.halted {
            return 0;
        }
        self.play_to(now, out);
        let pos = self.played;
        self.stop(&pos)
    }

    /// Steps the renderer could not place (horizon): the firmware latches
    /// `StepRingOverflow`.
    pub(crate) fn lost(&self) -> u32 {
        self.r.stats.lost
    }

    pub(crate) fn stats(&self) -> DmaStats {
        DmaStats {
            ring: self.r.stats,
            ..self.stats
        }
    }
}

fn after(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

/// Whether a device with these pins, motors and motion tick can have DMA
/// playback (the firmware refuses the build otherwise): at most
/// [`MAX_RINGS`] ports and a motion tick that fits the ring.
pub(crate) fn fits(pins: &[SimMotorPins], motors: usize, motion_tick_ticks: u32) -> bool {
    pin_map(pins, motors).is_some_and(|(map, _)| {
        Renderer::<M, P, { SimDmaSpec::SLOT_TICKS }>::new(
            map,
            motion_tick_ticks / SimDmaSpec::SLOT_TICKS,
        )
        .is_some()
    })
}

/// The renderer's pin map: one ring per port carrying a STEP or DIR pin
/// of the first `motors` motors, in order of first use; absent motors
/// inert. Without `pins` (a simulated board that names none): motor `i`
/// STEP on port A pin `i`, DIR on port B pin `i`.
fn pin_map(pins: &[SimMotorPins], motors: usize) -> Option<([MotorPins; M], Vec<char>)> {
    let fallback: Vec<SimMotorPins> = (0..motors.min(M))
        .map(|i| SimMotorPins {
            step: ('A', i as u8, false),
            dir: ('B', i as u8),
        })
        .collect();
    let pins = if pins.is_empty() { &fallback[..] } else { pins };
    let mut ports: Vec<char> = Vec::new();
    let mut ring = |c: char| -> Option<u8> {
        let i = match ports.iter().position(|p| *p == c) {
            Some(i) => i,
            None => {
                ports.push(c);
                ports.len() - 1
            }
        };
        (i < P).then_some(i as u8)
    };
    let mut map = [MotorPins::default(); M];
    for (m, p) in pins.iter().take(motors.min(M)).enumerate() {
        let sr = ring(p.step.0)?;
        let dr = ring(p.dir.0)?;
        map[m] = MotorPins::new(sr, p.step.1, p.step.2, dr, p.dir.1, false);
    }
    Some((map, ports))
}

impl std::fmt::Debug for DmaSim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DmaSim")
            .field("lead", &self.lead)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use kiseki_motion_eval::{Evaluator, ONE, Prepared};

    fn zero() -> Vec<SimMotorPins> {
        vec![
            SimMotorPins {
                step: ('E', 1, false),
                dir: ('D', 7),
            },
            SimMotorPins {
                step: ('D', 3, false),
                dir: ('D', 2),
            },
            SimMotorPins {
                step: ('A', 5, false),
                dir: ('A', 4),
            },
        ]
    }

    fn eval(d1: i64) -> Evaluator {
        let mut e = Evaluator::new(0);
        e.load_prepared(&Prepared {
            d1,
            d2: 0,
            d3: 0,
            duration: 100,
        })
        .unwrap();
        e
    }

    /// X at 6.5 steps per tick: every step played once, after the gate
    /// and stream checks, none late, slots one time line across E and D.
    #[test]
    fn plays_every_step_in_order() {
        let mt = 500;
        let base = 4_000_000_000u32;
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, base).unwrap();
        assert_eq!(d.used, 3);
        let mut e = eval(ONE * 13 / 2);
        let sw = DmaSwitches::default();
        let mut out = Vec::new();
        let mut n = 0;
        for k in 0..110u32 {
            let now = base.wrapping_add(k * mt);
            assert_eq!(d.begin(now, true, false, &sw, &mut out), Begin::Running);
            if k < 100 {
                let s = e.advance();
                n += s;
                d.push(0, s, now.wrapping_add(2 * mt), &e, &mut out);
            }
            d.end();
        }
        assert_eq!(out.len() as i32, n);
        assert!(out.iter().all(|x| x.1 == 0 && x.2 == 1));
        let st = d.stats();
        assert_eq!((st.violations, st.ring.lost, st.ring.late), (0, 0, 0));
    }

    /// A hung motion tick with steps in flight: the gate closes 4 ticks
    /// after the last retrigger (the end of that tick's fill), nothing
    /// plays after it, the next tick drops the rest (count exact) and asks
    /// for the lock-out. Idle: a silent re-arm.
    #[test]
    fn gate_trip_pending_and_idle() {
        let mt = 500;
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
        let sw = DmaSwitches::default();
        let mut out = Vec::new();
        let mut e = eval(ONE * 10);
        let mut n = 0;
        let mut k = 0u32;
        while k < 20 {
            d.begin(k * mt, true, false, &sw, &mut out);
            let s = e.advance();
            n += s;
            d.push(2, s, (k + 2) * mt, &e, &mut out);
            d.end();
            k += 1;
        }
        let fill_end = d.fill_t;
        // Six ticks do not run.
        let mut gone = Vec::new();
        d.play_to((k + 5) * mt, &mut gone);
        out.extend(gone);
        let r = d.begin((k + 6) * mt, true, false, &sw, &mut out);
        let Begin::LockOut {
            code,
            detail,
            dropped,
        } = r
        else {
            panic!("{r:?}")
        };
        assert_eq!(code, kiseki_proto::FaultCode::StepGateClosed);
        assert_eq!(detail, dropped);
        assert_eq!(out.len() as i32 + dropped as i32, n);
        // The gate runs from the last retrigger, the end of the last fill.
        let close = (fill_end / SimDmaSpec::SLOT_TICKS + 4 * mt / SimDmaSpec::SLOT_TICKS)
            * SimDmaSpec::SLOT_TICKS;
        assert!(
            out.iter().all(|x| x.0 < close),
            "a step after the gate closed"
        );
        assert_eq!(
            d.stats().stopped_at.unwrap(),
            close - SimDmaSpec::SLOT_TICKS
        );
        // Stopped: not re-armed while the lock-out holds.
        assert_eq!(
            d.begin((k + 7) * mt, false, true, &sw, &mut out),
            Begin::Stopped
        );
        // Without a lock-out (a test of the idle path alone): the next
        // tick re-arms, and an idle stall then re-arms silently.
        let arms = d.stats().arms;
        assert_eq!(
            d.begin((k + 8) * mt, false, false, &sw, &mut out),
            Begin::Running
        );
        assert_eq!(d.stats().arms, arms + 1);
        d.end();
        let r = d.begin((k + 20) * mt, false, false, &sw, &mut out);
        assert_eq!(r, Begin::Running);
        assert_eq!(d.stats().rearms, 1);
        assert_eq!(d.stats().gate_trips, 1);
    }

    /// A device locked out before its first tick never plays: the
    /// firmware does not arm, so the simulator's creation-time arm is
    /// stopped by the first tick.
    #[test]
    fn locked_out_before_the_first_tick_never_plays() {
        let mt = 500;
        let sw = DmaSwitches::default();
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
        let mut out = Vec::new();
        let mut e = eval(ONE * 7);
        for k in 0..20u32 {
            assert_eq!(d.begin(k * mt, true, true, &sw, &mut out), Begin::Stopped);
            let s = e.advance();
            d.push(0, s, (k + 2) * mt, &e, &mut out);
            d.end();
        }
        d.play_to(40 * mt, &mut out);
        assert!(out.is_empty());
        assert!(!d.dec.step_active(0));
    }

    /// After a lock-out playback stays stopped until reset (user decision
    /// 2026-12-11): the stop drops what is unplayed, and with fw-core's
    /// lock-out latched no later tick arms, nothing plays and the rings
    /// stay zero, whatever is handed over.
    #[test]
    fn no_rearm_after_a_lock_out() {
        let mt = 500;
        let sw = DmaSwitches::default();
        // Each way a lock-out stops playback: fw-core's (discard), a gate
        // trip with motion in flight, a stopped stream.
        for how in 0..3 {
            let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
            let mut out = Vec::new();
            let mut e = eval(ONE * 7);
            let mut k = 0u32;
            for _ in 0..10 {
                d.begin(k * mt, true, false, &sw, &mut out);
                let s = e.advance();
                d.push(0, s, (k + 2) * mt, &e, &mut out);
                d.end();
                k += 1;
            }
            match how {
                0 => {
                    d.discard(k * mt, &mut out);
                }
                1 => {
                    k += 6;
                    assert!(matches!(
                        d.begin(k * mt, true, false, &sw, &mut out),
                        Begin::LockOut { .. }
                    ));
                }
                _ => {
                    // Halted where it is at this tick, found by its
                    // check one tick later (a tick's play-to first).
                    sw.stop_stream(0);
                    k += 1;
                    assert!(matches!(
                        d.begin(k * mt, true, false, &sw, &mut out),
                        Begin::LockOut { .. }
                    ));
                }
            }
            assert!(!d.dec.step_active(0), "how {how}");
            let (arms, played) = (d.stats().arms, out.len());
            for j in 1..40 {
                let r = d.begin((k + j) * mt, true, true, &sw, &mut out);
                assert_eq!(r, Begin::Stopped, "how {how}");
                // Handed over anyway: not placed, never on the pins.
                let s = e.advance();
                d.push(0, s, (k + j + 2) * mt, &e, &mut out);
                d.end();
            }
            d.play_to((k + 60) * mt, &mut out);
            assert_eq!(d.stats().arms, arms, "how {how}: re-armed");
            assert_eq!(out.len(), played, "how {how}: played after the lock-out");
            assert!(
                d.rings
                    .iter()
                    .flatten()
                    .all(|w| w.load(Ordering::Relaxed) == 0),
                "how {how}: a ring word written after the lock-out"
            );
        }
    }

    /// The gate counts from the end of the last tick's fill, as the
    /// hardware's retrigger (review finding 4): exactly four motion ticks
    /// between two tick starts (three lost) does not trip it, five do.
    #[test]
    fn gate_runs_from_the_end_of_the_fill() {
        let mt = 500;
        let sw = DmaSwitches::default();
        for (skipped, trips) in [(2u32, false), (3, false), (4, true)] {
            let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
            let mut out = Vec::new();
            let mut e = eval(ONE * 3);
            for k in 0..10u32 {
                d.begin(k * mt, true, false, &sw, &mut out);
                let s = e.advance();
                d.push(0, s, (k + 2) * mt, &e, &mut out);
                d.end();
            }
            let r = d.begin((10 + skipped) * mt, true, false, &sw, &mut out);
            assert_eq!(
                matches!(r, Begin::LockOut { .. }),
                trips,
                "{skipped} skipped: {r:?}"
            );
        }
    }

    /// A gate trip that drops steps (review finding 3): a backlog of
    /// clamped steps reaches past the gate's close. The steps after it are
    /// dropped, counted exactly (the STEP set words from the close on),
    /// and pins + dropped = every step pushed.
    #[test]
    fn gate_trip_drops_a_backlog_exactly() {
        let mt = 500;
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
        let sw = DmaSwitches::default();
        let mut out = Vec::new();
        let mut e = eval(ONE * 25);
        let mut n = 0;
        let k = 10u32;
        for j in 0..k {
            d.begin(j * mt, true, false, &sw, &mut out);
            d.end();
        }
        // One tick stores four samples' worth of Z steps for one window
        // (a catch-up): 100 steps at the least period, 200 slots from the
        // window's start.
        d.begin(k * mt, true, false, &sw, &mut out);
        for _ in 0..4 {
            let s = e.advance();
            n += s;
            d.push(2, s, (k + 2) * mt, &e, &mut out);
        }
        d.end();
        assert_eq!(d.stats().ring.lost, 0);
        let close = d.gate_end;
        // Independent count: Z's STEP set words at or after the close.
        let step_on = d.r.pins()[2].step_on;
        let ring = usize::from(d.r.pins()[2].step_ring);
        let beyond = (0..step_ring::RING as u32)
            .map(|x| close.wrapping_add(x))
            .take_while(|s| after(d.r.frontier(), *s))
            .filter(|s| {
                d.rings[ring][(*s as usize) % step_ring::RING].load(Ordering::Relaxed) & step_on
                    != 0
            })
            .count() as u32;
        assert!(beyond > 0);
        // The motion tick hangs for six ticks.
        let r = d.begin((k + 7) * mt, true, false, &sw, &mut out);
        let Begin::LockOut {
            code,
            detail,
            dropped,
        } = r
        else {
            panic!("{r:?}")
        };
        assert_eq!(code, kiseki_proto::FaultCode::StepGateClosed);
        assert_eq!(detail, dropped);
        assert_eq!(dropped, beyond);
        assert_eq!(out.len() as i32 + dropped as i32, n);
        assert_eq!(d.stats().ring.dropped, dropped);
        assert_eq!(d.stats().violations, 0);
    }

    /// A stream stops: found at the next tick, the unplayed steps of
    /// every ring counted exactly.
    #[test]
    fn stopped_stream_locks_out_with_exact_count() {
        for ring in 0..3 {
            let mt = 500;
            let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
            let sw = DmaSwitches::default();
            let mut out = Vec::new();
            let mut ev: Vec<Evaluator> = (0..3).map(|_| eval(ONE * 7)).collect();
            let mut n = 0;
            let mut found = false;
            for k in 0..30u32 {
                if k == 20 {
                    sw.stop_stream(ring);
                }
                let r = d.begin(k * mt, true, false, &sw, &mut out);
                if let Begin::LockOut {
                    code,
                    detail,
                    dropped,
                } = r
                {
                    assert_eq!(code, kiseki_proto::FaultCode::StepStreamStopped);
                    // The Zero map's rings: E, D, A.
                    let port = [4u32, 3, 0][ring];
                    assert_eq!(detail, port << 24 | dropped, "ring {ring}");
                    // Halted where the pacer was at the end of tick 19,
                    // found by tick 20's check.
                    assert_eq!(k, 20, "ring {ring}");
                    assert_eq!(out.len() as i32 + dropped as i32, n, "ring {ring}");
                    assert!(dropped > 0);
                    found = true;
                    break;
                }
                for (m, e) in ev.iter_mut().enumerate() {
                    let s = e.advance();
                    n += s;
                    d.push(m as u8, s, (k + 2) * mt, e, &mut out);
                }
                d.end();
            }
            assert!(found, "ring {ring}: no lock-out");
        }
    }

    /// The first slot from the present whose ring word drives motor `m`'s
    /// STEP active.
    fn first_set(d: &DmaSim, m: usize) -> u32 {
        let p = d.r.pins()[m];
        let now = d.r.now_slot();
        (0..step_ring::RING as u32)
            .map(|x| now.wrapping_add(x))
            .find(|s| {
                d.rings[usize::from(p.step_ring)][(*s as usize) % step_ring::RING]
                    .load(Ordering::Relaxed)
                    & p.step_on
                    != 0
            })
            .unwrap()
    }

    /// Steps after a stop resume with every step on the pins (slice 2
    /// review finding 1): a lock-out (`discard`) between a step's set word
    /// and its reset word. The firmware writes STEP inactive after the
    /// stop; without that write STEP stays active through the re-arm and
    /// the first step after it makes no rising edge.
    #[test]
    fn stop_between_set_and_reset_word_loses_no_later_step() {
        let mt = 500;
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
        let sw = DmaSwitches::default();
        let mut out = Vec::new();
        let mut e = eval(ONE * 3);
        d.begin(0, true, false, &sw, &mut out);
        let s = e.advance();
        d.push(0, s, 2 * mt, &e, &mut out);
        d.end();
        let set = first_set(&d, 0);
        // The lock-out lands inside the set word's slot: that step plays,
        // its reset word does not.
        let at = d.slot_tick(set);
        let dropped = d.discard(at, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(dropped as i32, s - 1);
        assert!(!d.dec.step_active(0), "STEP left active by the stop");
        let before = out.len();
        let mut pushed = 0;
        let k0 = at / mt + 1;
        for k in k0..k0 + 20 {
            d.begin(k * mt, true, false, &sw, &mut out);
            if k < k0 + 10 {
                let s = e.advance();
                pushed += s;
                d.push(0, s, (k + 2) * mt, &e, &mut out);
            }
            d.end();
        }
        assert_eq!(out.len() - before, pushed as usize);
        assert_eq!(d.stats().violations, 0);
    }

    /// The idle re-arm (slice 2 review finding 1): the gate closes after a
    /// step's set word and before its reset word, nothing else is placed:
    /// idle, the board re-arms silently, STEP is driven inactive and the
    /// next step has its edge.
    #[test]
    fn idle_rearm_between_set_and_reset_word_loses_no_later_step() {
        let mt = 500;
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
        let sw = DmaSwitches::default();
        let mut out = Vec::new();
        let mut e = eval(ONE);
        d.begin(0, true, false, &sw, &mut out);
        let s = e.advance();
        assert_eq!(s, 1);
        d.push(0, s, 2 * mt, &e, &mut out);
        d.end();
        let set = first_set(&d, 0);
        // The gate closes right after the set word's slot.
        d.gate_end = set.wrapping_add(1);
        let k0 = d.slot_tick(set) / mt + 2;
        assert_eq!(
            d.begin(k0 * mt, false, false, &sw, &mut out),
            Begin::Running
        );
        assert_eq!(d.stats().rearms, 1);
        assert_eq!(out.len(), 1);
        assert!(!d.dec.step_active(0), "STEP left active by the re-arm");
        let mut pushed = 0;
        for k in k0..k0 + 20 {
            if k > k0 {
                d.begin(k * mt, true, false, &sw, &mut out);
            }
            if k < k0 + 10 {
                let s = e.advance();
                pushed += s;
                d.push(0, s, (k + 2) * mt, &e, &mut out);
            }
            d.end();
        }
        assert_eq!(out.len() - 1, pushed as usize);
        assert_eq!(d.stats().violations, 0);
    }

    /// The Sovol Zero's X: DIR on ring D, STEP on ring E (review finding
    /// 2). Ring D stops just before X's reverse DIR word while E plays on:
    /// the X steps E plays until the check go the wrong way (bounded: the
    /// check is the next tick's), the check of every ring finds D behind
    /// and locks out, and the count is of the commanded steps not played.
    #[test]
    fn dir_ring_stopped_mid_reversal() {
        let mt = 500;
        let st = SimDmaSpec::SLOT_TICKS;
        let mut d = DmaSim::new(SimDmaSpec::H7, &zero(), 3, mt, 0).unwrap();
        let sw = DmaSwitches::default();
        let mut out = Vec::new();
        let mut fwd = eval(ONE * 4);
        let mut back = eval(-ONE * 4);
        let mut net = 0i32;
        let dir_rev = d.r.pins()[0].dir_rev;
        let dring = usize::from(d.r.pins()[0].dir_ring);
        assert_eq!(dring, 1);
        let mut d_slot = None;
        let mut stop_tick = None;
        let mut k = 0u32;
        let lock = loop {
            assert!(k < 20, "no lock-out");
            let r = d.begin(k * mt, true, false, &sw, &mut out);
            if let Begin::LockOut {
                code,
                detail,
                dropped,
            } = r
            {
                break (k, (code, detail), dropped);
            }
            let (e, steps) = if k < 6 {
                let s = fwd.advance();
                (&fwd, s)
            } else {
                let s = back.advance();
                (&back, s)
            };
            net += steps;
            d.push(0, steps, (k + 2) * mt, e, &mut out);
            d.end();
            if d_slot.is_none() && k >= 6 {
                // The reverse DIR word, placed by this tick.
                let now = d.r.now_slot();
                d_slot = (0..step_ring::RING as u32)
                    .map(|x| now.wrapping_add(x))
                    .find(|s| {
                        d.rings[dring][(*s as usize) % step_ring::RING].load(Ordering::Relaxed)
                            & dir_rev
                            != 0
                    });
            }
            if let Some(ds) = d_slot
                && stop_tick.is_none()
            {
                // Ring D stops before the DIR word, and the next tick is
                // late enough (within the gate) that E plays 30 slots past
                // the DIR slot first.
                assert!(d.played[dring] <= ds);
                let late = (ds + 30) * st - (k + 1) * mt;
                assert!(late > 0 && late < 3 * mt, "{late}");
                sw.stop_stream(1);
                sw.late_tick(late);
                stop_tick = Some((k, late));
            }
            k += 1;
        };
        let ds = d_slot.unwrap();
        let (lk, (code, detail), dropped) = lock;
        assert_eq!(code, kiseki_proto::FaultCode::StepStreamStopped);
        // Ring D (port 3) is the one found.
        assert_eq!(detail, 3 << 24 | dropped);
        // Found by the first tick after the stop.
        let (sk, late) = stop_tick.unwrap();
        assert_eq!(lk, sk + 1);
        // Every X step played after the DIR slot was commanded in
        // reverse, but the pins still show forward.
        let after_dir: Vec<_> = out.iter().filter(|x| x.0 >= ds * st).collect();
        let wrong = after_dir.len() as i32;
        assert!(wrong > 0, "E played on with the stale DIR");
        assert!(after_dir.iter().all(|x| x.1 == 0 && x.2 == 1));
        // Bounded: nothing after the check.
        let check = lk * mt + late;
        assert!(out.iter().all(|x| x.0 <= check));
        let pins: i32 = out.iter().map(|x| i32::from(x.2)).sum();
        let commanded_played = pins - 2 * wrong;
        // The count: the commanded steps not played.
        assert_eq!(dropped as i32, (net - commanded_played).abs());
        assert_eq!(pins - commanded_played, 2 * wrong);
        assert_eq!(d.stats().stream_stops, 1);
    }
}
