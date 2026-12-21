// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups in the precise-dma output
//! (`docs/proposals/step-output-consolidation-proposal.md` section 4).
//!
//! A joined group is one schedule: fw-core evaluates its stream once and
//! hands the sample to the step output under the leader's index (the
//! group's lowest motor). The board takes the sample's entry once
//! (`step_interval::Filler::entry`, the leader's) and renders it once
//! ([`crate::step_ring::Renderer::render_group`]): the slots are placed
//! once, with the group's DIR hold and setup, and the words written into
//! every member's ring (a member whose STEP pin is on the leader's port
//! rides in the same words; each other port gets its own ring writes; an
//! inverted member gets the opposite DIR word).
//!
//! The grouping is the burst output's two bytes ([`BurstGroups`]: the
//! joined-group mask and the inversion mask, the refusals and the limit
//! table) plus each joined group's ring words ([`GroupPins`], computed at
//! the join). A join or split happens only with every motor of the device
//! idle (fw-core's rule). Words already in the rings play unchanged; the
//! renderer keeps every member's track equal to its group's while joined
//! and takes the group's track from its members' at each sample, so a
//! join or split at any instant of the play-out keeps every member's
//! least period, DIR hold and setup: no further condition on the
//! playback is needed.
//!
//! The limit of every grouping is a build-time table
//! ([`dma_grouping_limits`], [`crate::step_ring::h7_dma_grouped`]: the
//! fill's model with that grouping's schedules and placements, no credit
//! for idle schedules, user decision 2026-12-20). Entry 0 (every group
//! split) is the image's `Capabilities::max_steps_per_tick`.

use crate::burst_group::BurstGroups;
use crate::motor_group::{GROUPINGS, MAX_MOTOR_GROUPS, schedule_of, schedules};
use crate::step_interval::Entry;
use crate::step_ring::{GroupPins, MotorPins, Renderer, Ring, h7_dma_grouped};
use kiseki_proto::MotorGroupError;

/// Ring of each motor's STEP pin for the limit table: `step_ring[m]`,
/// [`NO_RING`] for a motor without one.
pub const NO_RING: u8 = 0xFF;

/// The step limit of an H7 precise-dma group image with the groups of
/// `joined` joined: `driven` the driven motors (mask), `step_ring` each
/// motor's STEP ring, `groups` the image's groups, `cross_port` the
/// reversal rule's flag (any driven motor with DIR on another port than
/// STEP). Capped at the table's byte.
#[allow(clippy::indexing_slicing)]
pub const fn dma_grouping_limit(
    step_ring: &[u8; 8],
    driven: u8,
    groups: &[u8; MAX_MOTOR_GROUPS],
    joined: u8,
    cross_port: bool,
) -> u32 {
    // Per schedule (its leader's slot), the rings its members step on.
    let mut rings = [0u8; 8];
    let mut m = 0;
    while m < 8 {
        if driven & (1 << m) != 0 {
            let lead = schedule_of(m as u8, groups, joined) as usize & 7;
            let r = step_ring[m];
            if r < 8 {
                rings[lead] |= 1 << r;
            } else {
                rings[lead] |= 1;
            }
        }
        m = m.wrapping_add(1);
    }
    let mut placements = 0u32;
    let mut i = 0;
    while i < 8 {
        placements = placements.wrapping_add(rings[i].count_ones());
        i = i.wrapping_add(1);
    }
    let mut j = 0u32;
    let mut g = 0;
    while g < MAX_MOTOR_GROUPS {
        if joined & (1 << g) != 0 && groups[g] & driven != 0 {
            j = j.wrapping_add(1);
        }
        g = g.wrapping_add(1);
    }
    let l = h7_dma_grouped(schedules(driven, groups, joined), placements, j, cross_port);
    if l > u8::MAX as u32 {
        u8::MAX as u32
    } else {
        l
    }
}

/// The limit table of an H7 precise-dma group image: entry `j` the limit
/// with the groups of mask `j` joined ([`dma_grouping_limit`]).
#[allow(clippy::indexing_slicing)]
pub const fn dma_grouping_limits(
    step_ring: &[u8; 8],
    driven: u8,
    groups: &[u8; MAX_MOTOR_GROUPS],
    cross_port: bool,
) -> [u8; GROUPINGS] {
    let mut out = [0u8; GROUPINGS];
    let mut j = 0usize;
    while j < GROUPINGS {
        out[j] = dma_grouping_limit(step_ring, driven, groups, j as u8, cross_port) as u8;
        j = j.wrapping_add(1);
    }
    out
}

/// Each motor's STEP ring from a pin map, for [`dma_grouping_limits`].
#[allow(clippy::indexing_slicing)]
pub const fn step_rings<const M: usize>(pins: &[MotorPins; M]) -> [u8; 8] {
    let mut out = [NO_RING; 8];
    let mut m = 0;
    while m < M && m < 8 {
        out[m] = pins[m].step_ring;
        m = m.wrapping_add(1);
    }
    out
}

/// The precise-dma output's grouping: the masks and limits
/// ([`BurstGroups`]), the pin map and each joined group's words.
#[derive(Clone, Copy, Debug)]
pub struct DmaGroups<const M: usize, const P: usize> {
    masks: BurstGroups,
    pins: [MotorPins; M],
    words: [GroupPins<P>; MAX_MOTOR_GROUPS],
}

impl<const M: usize, const P: usize> DmaGroups<M, P> {
    /// Every group split (the boot grouping). `groups`: member masks, the
    /// leader the lowest bit, disjoint, every member driven (the build
    /// checks it); `limits`: [`dma_grouping_limits`].
    pub const fn new(
        pins: [MotorPins; M],
        groups: [u8; MAX_MOTOR_GROUPS],
        limits: [u8; GROUPINGS],
    ) -> Self {
        Self {
            masks: BurstGroups::new(groups, limits),
            pins,
            words: [GroupPins {
                members: 0,
                invert: 0,
                step_on: [0; P],
                step_off: [0; P],
                dir_fwd: [0; P],
                dir_rev: [0; P],
                skew: 0,
            }; MAX_MOTOR_GROUPS],
        }
    }

    /// The image's groups.
    pub const fn groups(&self) -> [u8; MAX_MOTOR_GROUPS] {
        self.masks.groups()
    }

    /// The joined groups (bit per group).
    pub const fn joined(&self) -> u8 {
        self.masks.joined()
    }

    /// The limit with the groups of `joined` joined.
    pub fn grouping_limit(&self, joined: u8) -> u8 {
        self.masks.grouping_limit(joined)
    }

    /// The limit of the grouping in force (the board's per-sample check).
    pub fn limit(&self) -> u8 {
        self.masks.limit()
    }

    /// Join (`Some(invert)`, relative to the leader) or split (`None`)
    /// group `group`; fw-core calls it with every motor idle. The
    /// refusals of [`BurstGroups::switch`], and `BadInvert` for a join
    /// whose words would set and reset one DIR pin (two members sharing a
    /// DIR pin, one inverted). A refusal changes nothing. `Ok`: the limit
    /// of the new grouping.
    pub fn switch(&mut self, group: u8, join: Option<u8>) -> Result<u8, MotorGroupError> {
        let words = match (join, self.masks.groups().get(usize::from(group))) {
            (Some(inv), Some(&mask)) if mask != 0 => {
                let followers = mask & mask.wrapping_sub(1);
                if inv & !followers != 0 {
                    return Err(MotorGroupError::BadInvert);
                }
                Some(GroupPins::new(&self.pins, mask, inv).ok_or(MotorGroupError::BadInvert)?)
            }
            _ => None,
        };
        let l = self.masks.switch(group, join, true)?;
        if let (Some(w), Some(slot)) = (words, self.words.get_mut(usize::from(group))) {
            // A repeat with the same mask writes the same words.
            *slot = w;
        }
        Ok(l)
    }

    /// The joined group motor `m` is in: `Some((leader, words))`.
    #[inline(always)]
    fn joined_of(&self, m: usize) -> Option<(usize, &GroupPins<P>)> {
        let bit = 1u8.checked_shl(m as u32).unwrap_or(0);
        let joined = self.masks.joined();
        for (g, w) in self.words.iter().enumerate() {
            if joined & (1u8 << (g & 7)) != 0 && w.members & bit != 0 {
                return Some((w.members.trailing_zeros() as usize, w));
            }
        }
        None
    }

    /// One sample's entry `e` for motor `m` into the rings: the leader of
    /// a joined group renders for every member
    /// ([`Renderer::render_group`]); any other motor as without groups.
    /// A sample for a joined member other than the leader (fw-core never
    /// hands one over) cannot reach the pins: its steps count as lost
    /// (the board latches `StepRingOverflow`). Returns the steps placed.
    #[inline(always)]
    pub fn render<const ST: u32>(
        &self,
        r: &mut Renderer<M, P, ST>,
        rings: &[Ring; P],
        m: usize,
        e: &Entry,
        now: u32,
    ) -> u32 {
        match self.joined_of(m) {
            None => r.render(rings, m, e, now),
            Some((lead, w)) if lead == m => r.render_group(rings, w, e, now),
            Some(_) => {
                r.stats.lost = r.stats.lost.wrapping_add(u32::from(e.steps.unsigned_abs()));
                0
            }
        }
    }
}

#[cfg(test)]
#[path = "dma_group_tests.rs"]
mod tests;
