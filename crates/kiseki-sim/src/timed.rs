// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timed step output in the simulator: the firmware's placement
//! (`kiseki_fw_support::step_time`: filler, event frames, player) run in
//! virtual time, recording a device tick per step
//! ([`crate::SimOutputs::timed_log`]). Selected by
//! [`crate::SimConfig::step_output`]; the burst recording stays the
//! default.
//!
//! The simulated player ([`SimTimedSpec::player_lag`]): by default it
//! plays a frame as soon as it is sealed, with each step at its frame
//! start plus slot times slot length (a frame's burst tail, the over-limit
//! case, one slot after its last event per round);
//! [`crate::SimOutputs::steps`] counts a step when its frame is played, up
//! to the evaluation lead (two motion ticks) before its recorded time; the
//! simulated endstops read that count. With a lag of `l` frames it plays
//! as a real event interrupt that runs `l` frames late: frame `k` is
//! finished (and its ring slot freed) only once `now >= start_k + (l + 1)
//! T`, so the ring holds the frames a real player still owns.

use kiseki_fw_support::step_time::{
    Chord, Filler, Grid, Job, LEAD_TICKS, MotorBits, Player, Table,
};
use kiseki_proto::Tick;

/// Timed output parameters of a simulated device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimTimedSpec {
    /// Slots per motion tick (must divide the motion tick's device ticks).
    pub slots: u16,
    /// Event budget per frame (`u16::MAX`: none).
    pub budget: u16,
    /// Least slots between two steps of one motor.
    pub gap: u16,
    /// The simulated player: `None` plays each frame when it is sealed;
    /// `Some(l)` plays like an event interrupt `l` frames late (0: on
    /// time).
    pub player_lag: Option<u8>,
}

impl SimTimedSpec {
    /// As the G0 firmware at 10 kHz: 100 slots, about 30 events, two-slot
    /// spacing.
    pub const G0: SimTimedSpec = SimTimedSpec {
        slots: Grid::G0_10KHZ.slots,
        budget: Grid::G0_10KHZ.budget,
        gap: Grid::G0_10KHZ.gap,
        player_lag: None,
    };
}

/// How a simulated device emits steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SimStepOutput {
    /// Today's firmware: each sample's steps at its evaluation tick
    /// ([`crate::SimOutputs::step_log`]).
    #[default]
    Burst,
    /// Precisely timed steps (`docs/step-timing-proposal.md`).
    Timed(SimTimedSpec),
}

const R: usize = 8;
const S: usize = kiseki_fw_support::step_time::MAX_SLOTS;
const TAIL: usize = 128;
const MOTORS: usize = 8;

pub(crate) struct TimedSim {
    filler: Filler<MOTORS>,
    table: Box<Table<R, S, TAIL, 1>>,
    player: Player,
    jobs: Vec<Job>,
    pub(crate) lead: u32,
    slot_ticks: u32,
    motion_ticks: u32,
    lag: Option<u8>,
    dir: [i8; MOTORS],
}

fn bits(m: usize) -> MotorBits {
    MotorBits {
        step: 1 << m,
        dir_port: 0,
        dir_fwd: 1 << (24 + m),
        dir_rev: 1 << (8 + m),
    }
}

impl TimedSim {
    /// `None` when the spec does not fit the motion tick.
    pub(crate) fn new(spec: SimTimedSpec, motion_tick_ticks: u32, now: Tick) -> Option<Self> {
        let slots = u32::from(spec.slots.max(1));
        if !motion_tick_ticks.is_multiple_of(slots) {
            return None;
        }
        let grid = Grid {
            slots: spec.slots,
            slot_ticks: motion_tick_ticks / slots,
            budget: spec.budget,
            gap: spec.gap,
        };
        let mut b = [MotorBits::default(); MOTORS];
        for (i, x) in b.iter_mut().enumerate() {
            *x = bits(i);
        }
        Some(Self {
            filler: Filler::new(grid, b, now)?,
            table: Box::default(),
            player: Player::new(0, grid.slot_ticks),
            jobs: Vec::new(),
            lead: LEAD_TICKS.saturating_mul(motion_tick_ticks),
            slot_ticks: grid.slot_ticks,
            motion_ticks: motion_tick_ticks,
            lag: spec.player_lag,
            dir: [0; MOTORS],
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
        self.jobs.push(Job {
            motor,
            steps,
            chord: Chord::from_q55(f, d),
            at,
        });
    }

    /// Place the pending samples (fw-core's flush).
    pub(crate) fn fill(&mut self, now: Tick) {
        if !self.jobs.is_empty() {
            self.filler.fill(&self.table, &self.jobs, now);
            self.jobs.clear();
        }
    }

    /// Seal what no sample can reach any more and play it: `(tick, motor,
    /// direction)` per step, in play order.
    pub(crate) fn seal_and_play(&mut self, now: Tick, out: &mut Vec<(Tick, u8, i8)>) {
        self.filler
            .seal(&self.table, now.wrapping_add(self.lead), now);
        loop {
            let begun = match self.lag {
                None => now,
                Some(l) => {
                    let Some(start) = self.table.sealed_start(self.player.frame()) else {
                        break;
                    };
                    let l = u32::from(l);
                    let done = start.wrapping_add((l + 1) * self.motion_ticks);
                    if (now.wrapping_sub(done) as i32) < 0 {
                        break;
                    }
                    start.wrapping_add(l * self.motion_ticks)
                }
            };
            let Some(fs) = self.player.begin(&self.table, begun) else {
                break;
            };
            for (m, d) in self.dir.iter_mut().enumerate() {
                let b = bits(m);
                if fs.dir[0] & b.dir_fwd != 0 {
                    *d = 1;
                }
                if fs.dir[0] & b.dir_rev != 0 {
                    *d = -1;
                }
            }
            let mut last = 0u32;
            while let Some(ev) = self.player.next(&self.table) {
                last = u32::from(ev.slot);
                // The scheduled time (the window and error checks use it);
                // a late player's pins are later by its lag.
                let t = fs.start.wrapping_add(last.wrapping_mul(self.slot_ticks));
                self.emit(ev.set, t, out);
            }
            while let Some(w) = self.player.tail(&self.table) {
                last = last.wrapping_add(1);
                let t = fs.start.wrapping_add(last.wrapping_mul(self.slot_ticks));
                self.emit(w, t, out);
            }
            self.player.end(&self.table);
        }
    }

    fn emit(&self, word: u32, t: Tick, out: &mut Vec<(Tick, u8, i8)>) {
        for (m, d) in self.dir.iter().enumerate() {
            if word & bits(m).step != 0 {
                out.push((t, m as u8, *d));
            }
        }
    }

    /// Lock-out or `Shutdown` fault: drop the pending frames (the played ones are
    /// trimmed by the caller from the log). Returns the steps dropped.
    pub(crate) fn clear(&mut self) -> u32 {
        self.jobs.clear();
        self.filler.clear(&self.table)
    }

    /// Steps the filler could not place (a full ring or tail): the
    /// firmware latches `InternalError`.
    pub(crate) fn lost(&self) -> u32 {
        self.filler.stats.lost
    }

    pub(crate) fn stats(&self) -> kiseki_fw_support::step_time::Stats {
        self.filler.stats
    }
}

impl std::fmt::Debug for TimedSim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TimedSim")
            .field("lead", &self.lead)
            .field("stats", &self.filler.stats)
            .finish_non_exhaustive()
    }
}
