// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups in the burst output
//! (`docs/proposals/step-output-consolidation-proposal.md` section 4).
//!
//! A joined group is one schedule: fw-core evaluates its stream once and
//! hands the sample to the step output under the leader's index (the
//! group's lowest motor); the members get nothing of their own. The burst
//! output buffers the leader's count as for any motor
//! ([`crate::step::StepBuffer`]) and, when a burst is taken for
//! [`crate::step::emit`], [`BurstGroups::fan_out`] copies the leader's
//! count into every member's slot, negated for a member inverted relative
//! to the leader. `emit` and the slot loop are unchanged: the members
//! share the leader's count, so they add no run of slots and their STEP
//! bits ride in the same port words; each member's DIR follows from its
//! own count's sign and its own DIR state (written first, one setup wait
//! after the last DIR store, the low time after the last pulse as the
//! hold before a later change), exactly as for an ungrouped motor.
//!
//! The grouping is two bytes: the joined-group mask and the inversion
//! mask of the joins ([`BurstGroups::switch`]); the group masks are the
//! image's, fixed at build time. A join or split happens only with every
//! motor of the device idle (fw-core's rule) and nothing buffered; the
//! burst output emits within the motion tick, so nothing of a sample is
//! in flight between ticks.
//!
//! The limit of every grouping is a build-time table
//! ([`burst_grouping_limits`]): [`crate::step::BurstCost::grouped_advertised`]
//! with the schedules of that grouping and every driven motor (no credit
//! for idle schedules: every schedule is assumed to move at the limit,
//! user decision 2026-12-20), or the slot-cost limit for the chips whose
//! burst model counts STEP ports only (STM32H7, STM32F4), which no
//! grouping changes. Entry 0 (every group split) is the image's
//! `Capabilities::max_steps_per_tick`.

use crate::motor_group::{GROUPINGS, MAX_MOTOR_GROUPS, schedules};
use crate::step::BurstCost;
use kiseki_proto::MotorGroupError;

/// The cost model a burst image's limit comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurstModel {
    /// The whole-tick model (STM32G0, STM32F103), at the image's STEP
    /// ports ([`BurstCost::at_ports`]): the limit depends on the
    /// schedules and the driven motors.
    Cost(BurstCost),
    /// A limit from the slot loop alone (STM32H7 `H7_SLOT_COST`, STM32F4
    /// `F4_SLOT_COST`): the same for every grouping.
    Slot(u32),
}

/// The step limit of a burst image with the groups of `joined` joined:
/// `driven` the driven motors 0..8 (mask), `groups` the image's motor
/// groups. Capped at the table's byte.
pub const fn burst_grouping_limit(
    model: BurstModel,
    driven: u8,
    groups: &[u8; MAX_MOTOR_GROUPS],
    joined: u8,
) -> u32 {
    let l = match model {
        BurstModel::Cost(c) => {
            c.grouped_advertised(schedules(driven, groups, joined), driven.count_ones())
        }
        BurstModel::Slot(l) => l,
    };
    if l > u8::MAX as u32 {
        u8::MAX as u32
    } else {
        l
    }
}

/// The limit table of a burst motor group image: entry `j` the step
/// limit with the groups of mask `j` joined ([`burst_grouping_limit`]); a
/// mask naming an empty group gives the same as without it. Entry 0 is
/// the boot grouping (every group split).
#[allow(clippy::indexing_slicing)]
pub const fn burst_grouping_limits(
    model: BurstModel,
    driven: u8,
    groups: &[u8; MAX_MOTOR_GROUPS],
) -> [u8; GROUPINGS] {
    let mut out = [0u8; GROUPINGS];
    let mut j = 0;
    while j < GROUPINGS {
        out[j] = burst_grouping_limit(model, driven, groups, j as u8) as u8;
        j = j.wrapping_add(1);
    }
    out
}

/// The burst output's grouping: the image's groups, which are joined, the
/// inversion mask of the joins and the limit table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstGroups {
    groups: [u8; MAX_MOTOR_GROUPS],
    joined: u8,
    invert: u8,
    limits: [u8; GROUPINGS],
}

impl BurstGroups {
    /// Every group split (the boot grouping). `groups`: member masks of
    /// motors 0..8, the leader the lowest bit, no motor in two, every
    /// member driven (`motor_group::groups_valid`; the build checks it);
    /// `limits`: [`burst_grouping_limits`].
    pub const fn new(groups: [u8; MAX_MOTOR_GROUPS], limits: [u8; GROUPINGS]) -> Self {
        Self {
            groups,
            joined: 0,
            invert: 0,
            limits,
        }
    }

    /// The image's groups.
    pub const fn groups(&self) -> [u8; MAX_MOTOR_GROUPS] {
        self.groups
    }

    /// The joined groups (bit `g`: group `g`).
    pub const fn joined(&self) -> u8 {
        self.joined
    }

    /// Members inverted relative to their leader, of the joined groups.
    pub const fn invert(&self) -> u8 {
        self.invert
    }

    /// The limit with the groups of `joined` joined (bits past the
    /// table: ignored).
    pub fn grouping_limit(&self, joined: u8) -> u8 {
        self.limits
            .get(usize::from(joined) & (GROUPINGS - 1))
            .copied()
            .unwrap_or(0)
    }

    /// The limit of the grouping in force: the board's per-sample check.
    pub fn limit(&self) -> u8 {
        self.grouping_limit(self.joined)
    }

    /// Join (`Some(invert)`: the members inverted relative to the leader)
    /// or split (`None`) group `group`; `idle`: nothing buffered for a
    /// burst. Refusals change nothing: `NoSuchGroup` (no such group),
    /// `BadInvert` (the leader's bit or a motor outside the group), then a
    /// repeat is answered as it stands (a join with the same mask, a split
    /// of a split group: `Ok`; a join with another mask: `Mismatch`), then
    /// `Busy` when not `idle`. `Ok`: the limit of the new grouping.
    pub fn switch(
        &mut self,
        group: u8,
        join: Option<u8>,
        idle: bool,
    ) -> Result<u8, MotorGroupError> {
        let mask = match self.groups.get(usize::from(group)) {
            Some(&m) if m != 0 => m,
            _ => return Err(MotorGroupError::NoSuchGroup),
        };
        let bit = 1u8 << (group & 3);
        let is_joined = self.joined & bit != 0;
        match join {
            Some(inv) => {
                // The members other than the leader (the lowest bit).
                let followers = mask & mask.wrapping_sub(1);
                if inv & !followers != 0 {
                    return Err(MotorGroupError::BadInvert);
                }
                if is_joined {
                    return if self.invert & mask == inv {
                        Ok(self.limit())
                    } else {
                        Err(MotorGroupError::Mismatch)
                    };
                }
                if !idle {
                    return Err(MotorGroupError::Busy);
                }
                self.invert = (self.invert & !mask) | inv;
                self.joined |= bit;
            }
            None => {
                if !is_joined {
                    return Ok(self.limit());
                }
                if !idle {
                    return Err(MotorGroupError::Busy);
                }
                self.invert &= !mask;
                self.joined &= !bit;
            }
        }
        Ok(self.limit())
    }

    /// One burst's counts (`pending`, sign = direction, index = motor):
    /// every joined group's members get the leader's count, negated for
    /// a member inverted relative to the leader, whatever they held (a
    /// joined member is never handed a sample of its own). Split groups
    /// and other motors are untouched.
    #[inline(always)]
    pub fn fan_out<const N: usize>(&self, pending: &mut [i32; N]) {
        for (g, &mask) in self.groups.iter().enumerate() {
            if self.joined & (1u8 << (g & 3)) == 0 || mask == 0 {
                continue;
            }
            let lead = mask.trailing_zeros() as usize;
            let c = pending.get(lead).copied().unwrap_or(0);
            let neg = c.saturating_neg();
            let followers = mask & mask.wrapping_sub(1);
            for (i, p) in pending.iter_mut().enumerate().take(8) {
                let b = 1u8 << (i & 7);
                if followers & b != 0 {
                    *p = if self.invert & b != 0 { neg } else { c };
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "burst_group_tests.rs"]
mod tests;
