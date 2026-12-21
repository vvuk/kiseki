// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups in the precise-pio output
//! (`docs/proposals/step-output-consolidation-proposal.md` section 4).
//!
//! A joined group is one schedule: fw-core evaluates its stream once and
//! hands the sample to the output under the leader's index. The board
//! takes its entry and encodes it once, on the leader's encoder track
//! ([`crate::pio_run::Encoder`]); [`FanOut`] writes every word into the
//! leader's TX FIFO and into each member's (one PIO0 state machine per
//! motor stays: a machine drives one STEP and one DIR pin), the DIR bit of
//! an R word flipped for a member whose DIR level is the opposite of the
//! leader's for the same direction (inverted relative to the leader, or
//! its DIR pin's polarity the other way). The member's track is then the
//! leader's ([`Encoder::mirror`]): the same cursor, holds, room and words'
//! tags, so the exact halt counts each member's machine from its own
//! record and the FIFO-drain dead-man holds for each machine as for the
//! leader. The grouping's bytes and refusals are the burst output's
//! ([`BurstGroups`]).
//!
//! **Join.** The machines run on one cycle count from the arm, but each
//! has its own cursor (the idle fill tops each up to its own horizon, a
//! stall re-anchors one). Before the first group word, [`PioGroups::switch`]
//! brings every member onto one cursor with runs without steps
//! ([`Encoder::align`]: the last of them at the member's DIR level for the
//! group's words, with the DIR hold and setup kept), so from then the
//! machines take the same words at the same cycles. Refused `Busy` (nothing
//! written, the grouping unchanged; a stalled member may have been
//! re-anchored, as its next write would do anyway) when a member has
//! samples waiting for FIFO room or its FIFO lacks room for its pad. Not armed (before the first arm, after a halt),
//! nothing is written: the arm aligns every joined group
//! ([`PioGroups::after_arm`]) before its first fill.
//!
//! **Split.** Nothing to write: each member's track is already its
//! machine's.
//!
//! Every call runs in the motion tick's context on core 1 (fw-core's
//! intake for a join or split, the tick's samples and fills), the only
//! context that writes PIO0's FIFOs: no lock.

use crate::burst_group::BurstGroups;
use crate::motor_group::{GROUPINGS, MAX_MOTOR_GROUPS, schedules};
use crate::pio_run::{Encoder, MAX_MOTORS, TxFifo};
use crate::step::RP2040_PIO_COST;
use kiseki_proto::MotorGroupError;

/// The DIR level bit of an R word (`pio_run`'s word format).
const R_LEVEL: u32 = 1 << 15;
/// The step count of an R word.
const R_STEPS: u32 = 0x1F << 16;

/// The limit table of a precise-pio group image: entry `j` with the
/// groups of mask `j` joined ([`crate::step::PioCost::grouped_advertised`]
/// with that grouping's schedules and every driven motor).
#[allow(clippy::indexing_slicing)]
pub const fn pio_grouping_limits(driven: u8, groups: &[u8; MAX_MOTOR_GROUPS]) -> [u8; GROUPINGS] {
    let mut out = [0u8; GROUPINGS];
    let d = driven.count_ones();
    let mut j = 0;
    while j < GROUPINGS {
        let s = schedules(driven, groups, j as u8);
        out[j] = RP2040_PIO_COST.grouped_advertised(s, d) as u8;
        j = j.wrapping_add(1);
    }
    out
}

/// The TX FIFOs as a joined group's words reach them: each word written
/// to a leader also goes to its members' FIFOs, an R word's DIR level
/// flipped for the members of `flip`. R and P words are told apart by
/// order (the encoder writes a run's P right after its R).
pub struct FanOut<'a, F: TxFifo> {
    io: &'a mut F,
    followers: [u8; MAX_MOTORS],
    flip: u8,
    /// Per motor: the next word is a P word.
    p_next: u8,
}

impl<F: TxFifo> TxFifo for FanOut<'_, F> {
    #[inline(always)]
    fn push(&mut self, m: usize, word: u32) {
        let bit = 1u8.checked_shl(m as u32).unwrap_or(0);
        let is_r = self.p_next & bit == 0;
        if is_r && word & R_STEPS != 0 {
            self.p_next |= bit;
        } else {
            self.p_next &= !bit;
        }
        self.io.push(m, word);
        let f = self.followers.get(m).copied().unwrap_or(0);
        if f == 0 {
            return;
        }
        for k in 0..MAX_MOTORS {
            if f & (1u8 << k) != 0 {
                let w = if is_r && self.flip & (1u8 << k) != 0 {
                    word ^ R_LEVEL
                } else {
                    word
                };
                self.io.push(k, w);
            }
        }
    }
}

/// The precise-pio output's grouping.
#[derive(Clone, Copy, Debug)]
pub struct PioGroups {
    masks: BurstGroups,
    /// Per motor, its DIR pin is active low (`board::MOTORS[m].dir_low`):
    /// the same direction is the other level.
    dir_low: u8,
    /// Per leader of a joined group, its other members.
    followers: [u8; MAX_MOTORS],
    /// Members whose DIR level is the leader's flipped.
    flip: u8,
}

impl PioGroups {
    /// Every group split. `groups`: member masks (leader the lowest bit,
    /// disjoint, every member driven; the build checks it); `limits`:
    /// [`pio_grouping_limits`]; `dir_low`: bit per motor with an
    /// active-low DIR.
    pub const fn new(groups: [u8; MAX_MOTOR_GROUPS], limits: [u8; GROUPINGS], dir_low: u8) -> Self {
        Self {
            masks: BurstGroups::new(groups, limits),
            dir_low,
            followers: [0; MAX_MOTORS],
            flip: 0,
        }
    }

    /// The image's groups.
    pub const fn groups(&self) -> [u8; MAX_MOTOR_GROUPS] {
        self.masks.groups()
    }

    /// The joined groups.
    pub const fn joined(&self) -> u8 {
        self.masks.joined()
    }

    /// The limit with the groups of `joined` joined.
    pub fn grouping_limit(&self, joined: u8) -> u8 {
        self.masks.grouping_limit(joined)
    }

    /// The limit of the grouping in force.
    pub fn limit(&self) -> u8 {
        self.masks.limit()
    }

    /// Motor `m` is a joined member other than its group's leader (it
    /// never gets a sample of its own while joined).
    #[inline(always)]
    pub fn is_follower(&self, m: usize) -> bool {
        let bit = 1u8.checked_shl(m as u32).unwrap_or(0);
        self.followers.iter().any(|f| f & bit != 0)
    }

    /// The followers of every joined leader (bit per motor).
    #[inline(always)]
    pub fn all_followers(&self) -> u8 {
        self.followers.iter().fold(0, |a, f| a | f)
    }

    /// `io` as the joined groups' words reach it.
    #[inline(always)]
    pub fn fan_out<'a, F: TxFifo>(&self, io: &'a mut F) -> FanOut<'a, F> {
        FanOut {
            io,
            followers: self.followers,
            flip: self.flip,
            p_next: 0,
        }
    }

    /// The flip mask of group `mask` joined with `invert`: a member whose
    /// DIR level for the leader's direction is the leader's flipped.
    fn flip_of(&self, mask: u8, invert: u8) -> u8 {
        let lead = mask & mask.wrapping_neg();
        let lead_low = self.dir_low & lead != 0;
        let mut f = 0u8;
        for k in 0..8 {
            let b = 1u8 << k;
            if mask & b == 0 || b == lead {
                continue;
            }
            if (invert & b != 0) != ((self.dir_low & b != 0) != lead_low) {
                f |= b;
            }
        }
        f
    }

    /// Join (`Some(invert)`) or split (`None`) group `group` (fw-core's
    /// intake, core 1, every motor idle); `armed`: the machines run, so
    /// a join first aligns the members ([`Encoder::align`]; `now` the
    /// present cycle). The refusals of [`BurstGroups::switch`] first,
    /// then `Busy` when the alignment cannot be written. `Ok`: the limit
    /// of the new grouping.
    pub fn switch<F: TxFifo, const M: usize, const CPT: u32>(
        &mut self,
        enc: &mut Encoder<M, CPT>,
        io: &mut F,
        armed: bool,
        group: u8,
        join: Option<u8>,
        now: u32,
    ) -> Result<u8, MotorGroupError> {
        let mask = match self.masks.groups().get(usize::from(group)) {
            Some(&m) if m != 0 => m,
            _ => return Err(MotorGroupError::NoSuchGroup),
        };
        let bit = 1u8 << (group & 3);
        let followers = mask & mask.wrapping_sub(1);
        if let Some(inv) = join {
            if inv & !followers != 0 {
                return Err(MotorGroupError::BadInvert);
            }
            // A change: align before the bytes change (a repeat or a
            // mismatch is answered by the switch below, nothing written).
            if self.masks.joined() & bit == 0
                && armed
                && !enc.align(io, mask, self.flip_of(mask, inv), now)
            {
                return Err(MotorGroupError::Busy);
            }
        }
        let l = self.masks.switch(group, join, true)?;
        self.rebuild();
        Ok(l)
    }

    /// The followers and flips of the grouping in force.
    fn rebuild(&mut self) {
        let joined = self.masks.joined();
        let invert = self.masks.invert();
        self.followers = [0; MAX_MOTORS];
        self.flip = 0;
        for (g, &mask) in self.masks.groups().iter().enumerate() {
            if joined & (1u8 << g) == 0 || mask == 0 {
                continue;
            }
            let lead = mask.trailing_zeros() as usize;
            if let Some(f) = self.followers.get_mut(lead) {
                *f = mask & mask.wrapping_sub(1);
            }
            self.flip |= self.flip_of(mask, invert & mask);
        }
    }

    /// After [`Encoder::begin`]: each joined leader's room the least of
    /// its group's.
    pub fn after_begin<const M: usize, const CPT: u32>(&self, enc: &mut Encoder<M, CPT>) {
        for (lead, &f) in self.followers.iter().enumerate() {
            if f != 0 {
                enc.group_room(lead, f | (1u8 << lead));
            }
        }
    }

    /// After [`Encoder::arm`], before the arm's fill: every joined group
    /// aligned (the machines at cycle 0 with empty FIFOs: the pads always
    /// fit).
    pub fn after_arm<F: TxFifo, const M: usize, const CPT: u32>(
        &self,
        enc: &mut Encoder<M, CPT>,
        io: &mut F,
        now: u32,
    ) {
        for (lead, &f) in self.followers.iter().enumerate() {
            if f != 0 {
                let _ = enc.align(io, f | (1u8 << lead), self.flip, now);
            }
        }
    }

    /// After words were written to `lead` through [`PioGroups::fan_out`]
    /// (its word count was `since`): its members' tracks mirror it.
    #[inline(always)]
    pub fn sync<const M: usize, const CPT: u32>(
        &self,
        enc: &mut Encoder<M, CPT>,
        lead: usize,
        since: u8,
    ) {
        let f = self.followers.get(lead).copied().unwrap_or(0);
        if f == 0 {
            return;
        }
        for k in 0..MAX_MOTORS {
            if f & (1u8 << k) != 0 {
                enc.mirror(lead, k, self.flip & (1u8 << k) != 0, since);
            }
        }
    }
}
