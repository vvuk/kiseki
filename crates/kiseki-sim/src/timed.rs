// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timed step output in the simulator: the firmware's mechanism
//! (`kiseki_fw_support::step_interval`: filler, per-motor queues, the
//! event handler) run in virtual time against a simulated counter,
//! recording a device tick per step ([`crate::SimOutputs::timed_log`]).
//! Selected by [`crate::SimConfig::step_output`]; the burst recording stays
//! the default.
//!
//! The simulated handler runs at each armed instant (and at each pend, at
//! the end of the motion tick's fill), so the recorded times are the ones
//! the firmware's handler would produce with a free interrupt entry; with
//! [`SimTimedSpec::handler_late`] every entry runs that many device ticks
//! after its armed instant (an interrupt held off). It plays everything due
//! before the next motion tick: [`crate::SimOutputs::steps`] counts a step
//! when it is played, up to one motion tick before its recorded time (the
//! simulated endstops read that count).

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
}

impl SimTimedSpec {
    /// As the G0 firmware, the handler on time.
    pub const G0: SimTimedSpec = SimTimedSpec { handler_late: None };
    /// The G0 timed firmware's motion tick on the simulator's 10 MHz
    /// clock: 5 kHz (the firmware's 1600 device ticks at 8 MHz; user
    /// decision 2026-11-30). A simulated printer with timed steps reports
    /// it unless told otherwise (`kiseki_machine::sim::SimOptions`).
    pub const G0_MOTION_TICK_TICKS: u32 = 2000;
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
    /// Precise steps by DMA playback of per-port rings
    /// (`docs/h7-dma-step-output-proposal.md`; [`crate::precise_dma`]).
    /// A simulated printer gives it to its STM32H7 devices only, as the
    /// firmware builds it for those only.
    PreciseDma(crate::precise_dma::SimDmaSpec),
}

/// The timed output's statistics (filler and handler).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimedStats {
    /// The motion tick's side.
    pub fill: FillStats,
    /// The event handler's side.
    pub play: PlayStats,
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

/// The simulated counter and pins.
struct SimIo {
    t: Cell<u32>,
    armed: Option<u32>,
    pended: bool,
    dir: [i8; MOTORS],
    out: Vec<(Tick, u8, i8)>,
}

impl StepIo for SimIo {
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
        if w & 0xFFFF == 0 {
            return;
        }
        let t = self.t.get();
        for m in 0..MOTORS {
            if w & bits(m).step != 0 {
                self.out.push((t, m as u8, self.dir[m]));
            }
        }
    }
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

pub(crate) struct TimedSim {
    filler: Filler<MOTORS>,
    q: Box<Queues<MOTORS>>,
    player: Player<MOTORS>,
    shared: SharedPlayStats,
    io: SimIo,
    pub(crate) lead: u32,
    motion_ticks: u32,
    late: u32,
}

impl TimedSim {
    /// `None` when the motion tick does not fit the filler.
    pub(crate) fn new(spec: SimTimedSpec, motion_tick_ticks: u32, now: Tick) -> Option<Self> {
        let b: [MotorBits; MOTORS] = core::array::from_fn(bits);
        let timing = PlayTiming::for_tick(8_000_000);
        Some(Self {
            filler: Filler::new(motion_tick_ticks, timing)?,
            q: Box::default(),
            player: Player::new(b, timing),
            shared: SharedPlayStats::new(),
            io: SimIo {
                t: Cell::new(now),
                armed: None,
                pended: false,
                dir: [0; MOTORS],
                out: Vec::new(),
            },
            lead: LEAD_TICKS.saturating_mul(motion_tick_ticks),
            motion_ticks: motion_tick_ticks,
            late: spec.handler_late.unwrap_or(0),
        })
    }

    pub(crate) fn push(
        &mut self,
        motor: u8,
        steps: i32,
        at: Tick,
        eval: &kiseki_motion_eval::Evaluator,
    ) {
        let (f, d) = eval.chord_before_last();
        let _ = self.filler.push(
            &*self.q,
            usize::from(motor),
            steps,
            Chord::from_q55(f, d),
            at,
        );
    }

    /// The motion tick's end (fw-core's flush and the board's tick hook):
    /// held entries out, the compare owed for motors queued while idle
    /// (the handler does not run inside, as with PRIMASK on the device).
    pub(crate) fn fill(&mut self, _now: Tick) {
        if let Some(a) = self.filler.tick_end(&*self.q) {
            self.q.arm_idle(&mut self.io, a);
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
            if self
                .player
                .service::<STATS_FULL, MOTORS, SimIo>(&self.q, &mut self.io, &self.shared)
                == Outcome::Idle
            {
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
        self.player.drop_all(&*self.q) + self.filler.clear()
    }

    /// Steps the filler could not queue: the firmware latches
    /// `InternalError`.
    pub(crate) fn lost(&self) -> u32 {
        self.filler.stats.lost
    }

    pub(crate) fn stats(&self) -> TimedStats {
        TimedStats {
            fill: self.filler.stats,
            play: self.player.stats,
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

    /// One motor at 2.5 steps per tick: every step played once, forward.
    #[test]
    fn plays_every_step_in_order() {
        let mt = 1000;
        let mut t = TimedSim::new(SimTimedSpec::G0, mt, 3).unwrap();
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
