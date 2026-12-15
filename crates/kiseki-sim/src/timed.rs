// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timed step output in the simulator: the firmware's mechanism run in
//! virtual time against a simulated counter, recording a device tick per
//! step ([`crate::SimOutputs::timed_log`]): precise-interrupt
//! (`kiseki_fw_support::step_interval`: filler, per-motor queues, the
//! event handler) or precise-ring (`kiseki_fw_support::step_event_ring`:
//! the merger, the event ring, the ring player; the G0's one STEP port or
//! the H7's several, `docs/h7-precise-ring-proposal.md`). Selected by
//! [`crate::SimConfig::step_output`]; the burst recording stays the
//! default.
//!
//! The simulated handler runs at each armed instant (and at each pend, at
//! the end of the motion tick's fill), so the recorded times are the ones
//! the firmware's handler would produce with a free interrupt entry; with
//! [`SimTimedSpec::handler_late`] every entry runs that many device ticks
//! after its armed instant (an interrupt held off). It plays everything due
//! before the next motion tick: [`crate::SimOutputs::steps`] counts a step
//! when it is played, up to one motion tick before its recorded time (the
//! simulated endstops read that count).

use kiseki_fw_support::step_event_ring::{
    EventRing, MAX_STEP_PORTS, MergeStats, Merger, RING_EVENTS, RingPlayer, RingTiming, g0_ring,
    h7_ring,
};
use kiseki_fw_support::step_interval::{
    Chord, FillStats, Filler, LEAD_TICKS, MotorBits, Outcome, PlayStats, PlayTiming, Player,
    Queues, STATS_FULL, SharedPlayStats, StepIo,
};
use kiseki_proto::Tick;
use std::cell::Cell;

/// Timed output parameters of a simulated device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimTimedSpec {
    /// `None`: the handler runs at each armed instant; `Some(x)`: every
    /// entry runs `x` device ticks after it (a late interrupt).
    pub handler_late: Option<u32>,
    /// Precise-ring: the STM32H7's model (`step_event_ring::h7_ring`'s
    /// event budget, a 10 kHz motion tick), else the G0's. A simulated
    /// printer sets it for its STM32H7 devices
    /// ([`crate::firmware_step_output`]).
    pub h7: bool,
}

impl SimTimedSpec {
    /// As the G0 firmware, the handler on time.
    pub const G0: SimTimedSpec = SimTimedSpec {
        handler_late: None,
        h7: false,
    };
    /// As the H7 precise-ring firmware, the player on time.
    pub const H7: SimTimedSpec = SimTimedSpec {
        handler_late: None,
        h7: true,
    };
    /// The G0 timed firmware's motion tick on the simulator's 10 MHz
    /// clock: 5 kHz (the firmware's 1600 device ticks at 8 MHz; user
    /// decision 2026-11-30). A simulated printer with timed steps reports
    /// it unless told otherwise (`kiseki_machine::sim::SimOptions`).
    pub const G0_MOTION_TICK_TICKS: u32 = 2000;
    /// The H7 precise-ring firmware's motion tick on the simulator's
    /// 10 MHz clock: 10 kHz (`step_event_ring::H7_RING_PERIOD`, 800
    /// device ticks at 8 MHz; user decision 2026-12-14).
    pub const H7_MOTION_TICK_TICKS: u32 = 1000;

    /// The motion tick a simulated device with this spec runs unless told
    /// otherwise (10 MHz ticks).
    pub const fn motion_tick_ticks(&self) -> u32 {
        if self.h7 {
            Self::H7_MOTION_TICK_TICKS
        } else {
            Self::G0_MOTION_TICK_TICKS
        }
    }
}

/// How a simulated device emits steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SimStepOutput {
    /// Today's firmware: each sample's steps at its evaluation tick
    /// ([`crate::SimOutputs::step_log`]).
    #[default]
    Burst,
    /// Precisely timed steps (`docs/step-timing-proposal.md`).
    PreciseInterrupt(SimTimedSpec),
    /// Precisely timed steps merged into one event ring in the motion
    /// tick and played by a minimal compare interrupt
    /// (`docs/g0-precise-ring-proposal.md`, `docs/h7-precise-ring-
    /// proposal.md`). A simulated printer gives it to its STM32G0 and
    /// STM32H7 devices (the H7 ones with [`SimTimedSpec::h7`]), as the
    /// firmware builds it for those; [`SimTimedSpec::handler_late`]
    /// delays every player entry.
    PreciseRing(SimTimedSpec),
    /// Precise steps by DMA playback of per-port rings
    /// (`docs/h7-dma-step-output-proposal.md`; [`crate::precise_dma`]).
    /// A simulated printer gives it to its STM32H7 devices only, as the
    /// firmware builds it for those only.
    PreciseDma(crate::precise_dma::SimDmaSpec),
}

/// The timed output's statistics (filler and handler).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimedStats {
    /// The motion tick's side (precise-interrupt).
    pub fill: FillStats,
    /// The event handler's side (either output).
    pub play: PlayStats,
    /// The merger's side (precise-ring only).
    pub ring: Option<MergeStats>,
}

const MOTORS: usize = 8;

fn bits(m: usize) -> MotorBits {
    MotorBits {
        step: 1 << m,
        dir_port: 0,
        dir_fwd: 1 << (8 + m),
        dir_rev: 1 << (24 + m),
    }
}

/// STEP ports of the simulated ring: every port an image may have (a
/// G0's one port is port 0, the other words stay 0).
const PORTS: usize = MAX_STEP_PORTS;

/// The simulated counter and pins.
struct SimIo {
    t: Cell<u32>,
    armed: Option<u32>,
    pended: bool,
    dir: [i8; MOTORS],
    /// Per motor its STEP port index (the ring's port words; 0 for the
    /// interval output).
    port: [usize; MOTORS],
    out: Vec<(Tick, u8, i8)>,
}

impl StepIo for SimIo {
    const STEP_PORTS: usize = MAX_STEP_PORTS;
    fn now(&self) -> u32 {
        self.t.get()
    }
    fn wait_until(&mut self, at: u32) {
        if (at.wrapping_sub(self.t.get()) as i32) > 0 {
            self.t.set(at);
        }
    }
    fn arm(&mut self, at: u32) {
        self.armed = Some(at);
    }
    fn disarm(&mut self) {
        self.armed = None;
    }
    fn pend(&mut self) {
        self.pended = true;
    }
    fn step_word(&mut self, w: u32) {
        self.step_port_word(0, w);
    }
    fn step_port_word(&mut self, port: usize, w: u32) {
        if w & 0xFFFF == 0 {
            return;
        }
        let t = self.t.get();
        for m in 0..MOTORS {
            if self.port[m] == port && w & bits(m).step != 0 {
                self.out.push((t, m as u8, self.dir[m]));
            }
        }
    }
    /// The simulated pins change at the write.
    fn settle(&mut self) {}
    fn dir_word(&mut self, _port: usize, w: u32) {
        for (m, d) in self.dir.iter_mut().enumerate() {
            if w & bits(m).dir_fwd != 0 {
                *d = 1;
            }
            if w & bits(m).dir_rev != 0 {
                *d = -1;
            }
        }
    }
}

/// The mechanism behind a [`TimedSim`] (one per simulated device, which
/// holds it boxed: the variants' sizes do not matter).
#[allow(clippy::large_enum_variant)]
enum Backend {
    Interval {
        filler: Filler<MOTORS>,
        q: Box<Queues<MOTORS>>,
        player: Player<MOTORS>,
    },
    Ring {
        merger: Merger<MOTORS, PORTS>,
        ring: Box<EventRing<RING_EVENTS, PORTS>>,
        player: RingPlayer<PORTS>,
    },
}

pub(crate) struct TimedSim {
    backend: Backend,
    shared: SharedPlayStats,
    io: SimIo,
    pub(crate) lead: u32,
    motion_ticks: u32,
    late: u32,
    ring_lead: u32,
}

impl TimedSim {
    /// Precise-interrupt; `None` when the motion tick does not fit the
    /// filler.
    pub(crate) fn new(spec: SimTimedSpec, motion_tick_ticks: u32, now: Tick) -> Option<Self> {
        let b: [MotorBits; MOTORS] = core::array::from_fn(bits);
        let timing = PlayTiming::for_tick(8_000_000);
        Some(Self::with(
            Backend::Interval {
                filler: Filler::new(motion_tick_ticks, timing)?,
                q: Box::default(),
                player: Player::new(b, timing),
            },
            spec,
            motion_tick_ticks,
            now,
        ))
    }

    /// Precise-ring with the firmware's rules (8 MHz widths, as the
    /// interrupt output's simulation) and the event budget of `g0_ring`,
    /// or with [`SimTimedSpec::h7`] `h7_ring`, for the device's `motors`
    /// (the driven ones). `step_port`: per motor its STEP port index
    /// (`tables::step_ports` order; missing motors: 0), each motor's
    /// STEP bit in that port's word of the event. `None` when the motion
    /// tick does not fit or a port index is out of range.
    pub(crate) fn new_ring(
        spec: SimTimedSpec,
        motion_tick_ticks: u32,
        motors: u32,
        step_port: &[usize],
        now: Tick,
    ) -> Option<Self> {
        let b: [MotorBits; MOTORS] = core::array::from_fn(bits);
        let port: [usize; MOTORS] =
            core::array::from_fn(|m| step_port.get(m).copied().unwrap_or(0));
        if port.iter().any(|p| *p >= PORTS) {
            return None;
        }
        let words: [[u32; PORTS]; MOTORS] = core::array::from_fn(|m| {
            let mut w = [0u32; PORTS];
            w[port[m]] = b[m].step;
            w
        });
        // The H7's run cap and entry overhead (`RingTiming::for_h7`), the
        // rules the same.
        let timing = if spec.h7 {
            RingTiming::for_h7(8_000_000)
        } else {
            RingTiming::for_tick(8_000_000)
        };
        // The event budget depends on the player's cost only (not on the
        // track count); the H7's on the STEP ports too.
        let ports = step_port.iter().max().map_or(1, |p| *p as u32 + 1);
        let budget = if spec.h7 {
            h7_ring(motors.max(1), MOTORS as u32, ports).event_budget
        } else {
            g0_ring(motors.max(1), MOTORS as u32).event_budget
        };
        let mut t = Self::with(
            Backend::Ring {
                merger: Merger::with_ports(b, words, motion_tick_ticks, timing, budget)?,
                ring: Box::default(),
                player: RingPlayer::new(timing),
            },
            spec,
            motion_tick_ticks,
            now,
        );
        t.io.port = port;
        t.ring_lead = timing.lead;
        Some(t)
    }

    fn with(backend: Backend, spec: SimTimedSpec, motion_tick_ticks: u32, now: Tick) -> Self {
        Self {
            backend,
            shared: SharedPlayStats::new(),
            io: SimIo {
                t: Cell::new(now),
                armed: None,
                pended: false,
                dir: [0; MOTORS],
                port: [0; MOTORS],
                out: Vec::new(),
            },
            lead: LEAD_TICKS.saturating_mul(motion_tick_ticks),
            motion_ticks: motion_tick_ticks,
            late: spec.handler_late.unwrap_or(0),
            ring_lead: 0,
        }
    }

    pub(crate) fn push(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        let (f, d) = eval.chord_before_last();
        let chord = Chord::from_q55(f, d);
        match &mut self.backend {
            Backend::Interval { filler, q, .. } => {
                let _ = filler.push(&**q, usize::from(motor), steps, chord, at);
            }
            Backend::Ring { merger, .. } => merger.stage(usize::from(motor), steps, chord, at),
        }
    }

    /// The motion tick's end (fw-core's flush and the board's tick hook):
    /// precise-interrupt: held entries out, the compare owed for motors
    /// queued while idle; precise-ring: the staged entries merged into the
    /// ring, the compare armed when the player is idle (the handler does
    /// not run inside, as with PRIMASK on the device).
    pub(crate) fn fill(&mut self, now: Tick) {
        let io = &mut self.io;
        match &mut self.backend {
            Backend::Interval { filler, q, .. } => {
                if let Some(a) = filler.tick_end(&**q, now) {
                    q.arm_idle(io, a);
                }
            }
            Backend::Ring { merger, ring, .. } => {
                if merger.tick_end(&**ring, now) {
                    ring.arm_idle(io, self.ring_lead);
                }
            }
        }
    }

    /// Run the handler for everything due before the next motion tick:
    /// `(tick, motor, direction)` per step, in emission order.
    pub(crate) fn seal_and_play(&mut self, now: Tick, out: &mut Vec<(Tick, u8, i8)>) {
        self.fill(now);
        // The simulated counter follows the device clock (its start can be
        // anywhere: resynchronised when it is far from it).
        let t = self.io.t.get();
        if (now.wrapping_sub(t) as i32) > 0 || t.wrapping_sub(now) > 1 << 24 {
            self.io.t.set(now);
        }
        let horizon = now.wrapping_add(self.motion_ticks);
        loop {
            let at = if self.io.pended {
                self.io.pended = false;
                later(self.io.t.get(), now)
            } else if let Some(a) = self.io.armed {
                let a = a.wrapping_add(self.late);
                if (a.wrapping_sub(horizon) as i32) >= 0 {
                    break;
                }
                a
            } else {
                break;
            };
            if (at.wrapping_sub(self.io.t.get()) as i32) > 0 {
                self.io.t.set(at);
            }
            self.io.armed = None;
            let out = match &mut self.backend {
                Backend::Interval { q, player, .. } => {
                    player.service::<STATS_FULL, MOTORS, SimIo>(q, &mut self.io, &self.shared)
                }
                Backend::Ring { ring, player, .. } => player
                    .service::<STATS_FULL, RING_EVENTS, SimIo>(&**ring, &mut self.io, &self.shared),
            };
            if out == Outcome::Idle {
                self.io.armed = None;
            }
        }
        out.append(&mut self.io.out);
    }

    /// Lock-out or `Shutdown` fault: drop what is pending (the played
    /// steps are trimmed by the caller from the log). Returns the steps
    /// dropped.
    pub(crate) fn clear(&mut self) -> u32 {
        self.io.armed = None;
        match &mut self.backend {
            Backend::Interval { filler, q, player } => player.drop_all(&**q) + filler.clear(),
            Backend::Ring {
                merger,
                ring,
                player,
            } => {
                // As the board: the O(1) drop, then the count.
                let d = player.drop_all(&**ring);
                ring.steps_in(d) + merger.clear()
            }
        }
    }

    /// Steps the filler or merger could not place: the firmware latches
    /// `InternalError`.
    pub(crate) fn lost(&self) -> u32 {
        match &self.backend {
            Backend::Interval { filler, .. } => filler.stats.lost,
            Backend::Ring { merger, .. } => merger.stats.lost,
        }
    }

    pub(crate) fn stats(&self) -> TimedStats {
        match &self.backend {
            Backend::Interval { filler, player, .. } => TimedStats {
                fill: filler.stats,
                play: player.stats,
                ring: None,
            },
            Backend::Ring { merger, player, .. } => TimedStats {
                fill: FillStats::default(),
                play: player.stats,
                ring: Some(merger.stats),
            },
        }
    }
}

fn later(a: u32, b: u32) -> u32 {
    if (b.wrapping_sub(a) as i32) > 0 { b } else { a }
}

impl std::fmt::Debug for TimedSim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimedSim")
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

    /// One motor at 2.5 steps per tick: every step played once, forward,
    /// by either output.
    #[test]
    fn plays_every_step_in_order() {
        plays_in_order(TimedSim::new(SimTimedSpec::G0, 1000, 3).unwrap());
        plays_in_order(TimedSim::new_ring(SimTimedSpec::G0, 1000, 4, &[], 3).unwrap());
        // The H7 model, the motor on the third of three STEP ports.
        plays_in_order(TimedSim::new_ring(SimTimedSpec::H7, 1000, 3, &[2, 1, 0], 3).unwrap());
        assert!(TimedSim::new_ring(SimTimedSpec::H7, 1000, 3, &[5], 3).is_none());
    }

    fn plays_in_order(mut t: TimedSim) {
        let mt = 1000;
        let base = 3_225_000_000u32;
        let mut e = Evaluator::new(0);
        e.load_prepared(&Prepared {
            d1: ONE * 5 / 2,
            d2: 0,
            d3: 0,
            duration: 100,
        })
        .unwrap();
        let mut out = Vec::new();
        let mut n = 0;
        for k in 0..110u32 {
            let now = base + k * mt;
            if k < 100 {
                let s = e.advance();
                n += s;
                t.push(0, s, now + 2 * mt, &e);
            }
            t.seal_and_play(now, &mut out);
        }
        assert_eq!(out.len() as i32, n);
        assert!(out.iter().all(|x| x.2 == 1), "{:?}", &out[..4]);
        assert!(out.windows(2).all(|w| w[1].0 > w[0].0));
    }
}
