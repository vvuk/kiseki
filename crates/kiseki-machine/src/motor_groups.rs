// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups on the host (`docs/proposals/motor-groups-proposal.md`
//! sections 4, 5 and 8; `docs/host-architecture.md` "Motor groups").
//!
//! A config group ([`kiseki_config::MotorGroupConfig`]) is **in use** when
//! its device reports a group with exactly its members
//! (`kiseki/motor-group/get` at bring-up); a device reporting none (every
//! output but precise-ring, every image without groups) runs the role's
//! motors as independent motors, and no group request is sent to it.
//!
//! While a group in use is joined, only its leader is streamed: the
//! machine's three stream paths (`Inner::prepare`, the queue's
//! `start_run`, `Inner::run_triggered_now`) leave the followers out, and
//! each follower's position is derived from the leader's exactly as the
//! device derives it ([`derived`]), so the host's positions stay bit-exact.
//! Every stream start reads the device position of every moving motor and
//! of every follower of a moving leader and compares it with the host's: a
//! derivation that disagreed with the device, or a device that lost its
//! state, faults the machine there before anything moves.
//!
//! The host's belief about the grouping (joined or split, each follower's
//! `K`) is re-read from the device, never assumed: at bring-up (split),
//! at `recover` and `enable` ([`Inner::groups_reread`], before anything is
//! streamed), and after any switch whose reply was lost (`get`). Every join
//! is followed by a check of every member's position.

use crate::machine::{Inner, Lost};
use kiseki_host::trigger::Device;
use kiseki_host::{HostError, relay::HubLink};
use kiseki_motion_eval::{FRAC_BITS, ONE, RawPosition, whole_steps};
use kiseki_proto::{
    MotorGroupError, MotorGroupGetEp, MotorGroupSet, MotorGroupSetEp, MotorGroupState,
};

/// A follower: a joined member other than its leader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Follow {
    /// The leader's machine motor index.
    pub leader: usize,
    /// The member's offset fixed at the join (section 4).
    pub k: i64,
    /// Inverted relative to the leader.
    pub inverted: bool,
}

/// A follower's position from its leader's: the device's rule
/// (`kiseki-fw-core` `motion.rs` `derived_position`), bit for bit.
pub(crate) fn derived(l: RawPosition, f: Follow) -> RawPosition {
    if f.inverted {
        i128::from(f.k.wrapping_sub(whole_steps(l))).wrapping_shl(FRAC_BITS) | i128::from(ONE / 2)
    } else {
        l.wrapping_add(i128::from(f.k).wrapping_shl(FRAC_BITS))
    }
}

/// The `K` a join fixes for a member at `m` with its leader at `l`.
pub(crate) fn k_at_join(l: RawPosition, m: RawPosition, inverted: bool) -> i64 {
    if inverted {
        whole_steps(m).wrapping_add(whole_steps(l))
    } else {
        whole_steps(m).wrapping_sub(whole_steps(l))
    }
}

/// A config group its device carries.
#[derive(Clone, Debug)]
pub(crate) struct UsedGroup {
    /// Role name, for messages (`z`).
    pub role: String,
    pub device: usize,
    /// The device's group index.
    pub wire: u8,
    /// Machine motor indices, leader first.
    pub members: Vec<usize>,
    /// The join's inversion mask (device motor bits, relative to the
    /// leader).
    pub invert: u8,
    /// Joined, as the host last confirmed it.
    pub joined: bool,
}

/// The machine's motor-group state.
#[derive(Clone, Debug, Default)]
pub(crate) struct Groups {
    pub used: Vec<UsedGroup>,
    /// Per device: the step limit of its grouping in force
    /// (`Capabilities::max_steps_per_tick` until a motor-group reply).
    pub limit: Vec<u8>,
    /// Per device: the all-joined limit (`get`), what `Ready` runs at.
    pub limit_joined: Vec<u8>,
    /// Per machine motor: `Some` while it follows a joined leader.
    pub follow: Vec<Option<Follow>>,
}

/// Join requests sent at most while the device answers `Busy`
/// ([`Inner::rejoin`]).
pub const JOIN_BUSY_TRIES: usize = 4;
/// The wait between two of them: three waits span 15 ms, several motion
/// ticks of every image.
pub const JOIN_BUSY_WAIT: std::time::Duration = std::time::Duration::from_millis(5);

/// Why a switch did not happen.
#[derive(Debug)]
pub(crate) enum SwitchFail {
    /// The device answered with a refusal (nothing changed).
    Refused(MotorGroupError),
    /// No answer (the request may or may not have been applied).
    NoReply(HostError),
}

impl std::fmt::Display for SwitchFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SwitchFail::Refused(e) => write!(f, "refused {e:?}"),
            SwitchFail::NoReply(e) => write!(f, "no reply ({e})"),
        }
    }
}

/// `kiseki/motor-group/get` of one device.
pub(crate) fn get(dev: &mut Device<HubLink>) -> Result<MotorGroupState, HostError> {
    dev.client.request::<MotorGroupGetEp>(&())
}

/// Bring-up: split every group the device reports (idempotent), after
/// its latched fault was cleared and before positions are read; returns
/// the device's state afterwards. A refusal fails bring-up (a device still
/// stopping after a host loss answers `Busy`).
pub(crate) fn split_all(dev: &mut Device<HubLink>) -> Result<MotorGroupState, String> {
    let mut st = get(dev).map_err(|e| format!("motor groups: {e}"))?;
    let groups = st.groups;
    for (g, &mask) in groups.iter().enumerate() {
        if mask == 0 || st.joined & (1 << g) == 0 {
            continue;
        }
        let r = dev
            .client
            .request::<MotorGroupSetEp>(&MotorGroupSet {
                group: g as u8,
                joined: false,
                invert: 0,
            })
            .map_err(|e| format!("motor group {g}: split: {e}"))?;
        st = r.map_err(|e| match e {
            MotorGroupError::Busy => format!(
                "motor group {g}: split refused Busy: a motor still moving (a device still stopping after a host loss): try again"
            ),
            MotorGroupError::Faulted => format!(
                "motor group {g}: split refused Faulted: the device holds a fault it did not clear: reset it"
            ),
            e => format!("motor group {g}: split refused {e:?}"),
        })?;
    }
    Ok(st)
}

/// The groups in use: each config group whose device reports a group with
/// exactly its members. `states[d]`: device `d`'s state after
/// [`split_all`]. Notes for a device that reports groups the config does
/// not match (an image built for another config): its motors run as
/// independent motors.
pub(crate) fn resolve(
    cfg: &kiseki_config::PrinterConfig,
    states: &[MotorGroupState],
    notes: &mut Vec<String>,
) -> Vec<UsedGroup> {
    let mut used = Vec::new();
    for g in &cfg.motor_groups {
        let st = &states[g.device];
        let mask = g.mask(&cfg.steppers);
        let role = cfg.steppers[g.leader()].drives.name().to_string();
        match st.groups.iter().position(|&m| m == mask) {
            Some(w) => used.push(UsedGroup {
                role,
                device: g.device,
                wire: w as u8,
                members: g.members().to_vec(),
                invert: g.invert_mask(&cfg.steppers),
                joined: false,
            }),
            None if st.groups.iter().any(|&m| m != 0) => notes.push(format!(
                "motor group `{role}` (motors {mask:#010b}) of device `{}` is not among the groups its image carries ({:?}): its motors run as independent motors (an image built for another config? rebuild it)",
                cfg.devices[g.device].name, st.groups
            )),
            None => {}
        }
    }
    used
}

impl Inner {
    /// The step limit in force on device `d` (every reader of the step
    /// limit goes through this).
    pub(crate) fn step_limit(&self, d: usize) -> u8 {
        self.groups
            .limit
            .get(d)
            .copied()
            .unwrap_or(self.devs[d].info.caps.max_steps_per_tick)
    }

    /// Motor `i` follows a joined leader (no stream of its own).
    pub(crate) fn is_follower(&self, i: usize) -> bool {
        self.groups.follow.get(i).is_some_and(Option::is_some)
    }

    /// Every follower's position from its leader's (after the leader's
    /// position changed).
    pub(crate) fn sync_followers(&mut self) {
        for i in 0..self.motors.len() {
            if let Some(f) = self.groups.follow.get(i).copied().flatten() {
                self.motors[i].raw = derived(self.motors[f.leader].raw, f);
            }
        }
    }

    /// The followers of the leaders among `motors` (not in `motors`).
    pub(crate) fn followers_of(&self, motors: &[usize]) -> Vec<usize> {
        (0..self.motors.len())
            .filter(|i| !motors.contains(i))
            .filter(|&i| {
                self.groups
                    .follow
                    .get(i)
                    .copied()
                    .flatten()
                    .is_some_and(|f| motors.contains(&f.leader))
            })
            .collect()
    }

    /// Every motor of `motors` and every follower of a leader among them
    /// stands where the host thinks (read from the device, at rest), before
    /// a triggered move: its report gives the leaders' positions, the
    /// followers' are derived.
    pub(crate) fn check_followers_at_rest(&mut self, motors: &[usize]) -> Result<(), Lost> {
        let mut check = motors.to_vec();
        check.extend(self.followers_of(motors));
        for i in check {
            if !self.is_follower(i) {
                continue;
            }
            let p = self.read_position(i)?;
            if p.moving || p.position != self.motors[i].raw {
                return Err(Lost {
                    device: Some(self.motors[i].device),
                    reason: format!(
                        "stepper `{}` (a motor group follower): device position {} (moving {}) differs from the host's {}",
                        self.motors[i].stepper, p.position, p.moving, self.motors[i].raw
                    ),
                });
            }
        }
        Ok(())
    }

    /// The groups in use with a member among `motors`.
    pub(crate) fn groups_of(&self, motors: &[usize]) -> Vec<usize> {
        (0..self.groups.used.len())
            .filter(|&g| {
                self.groups.used[g]
                    .members
                    .iter()
                    .any(|i| motors.contains(i))
            })
            .collect()
    }

    fn group_name(&self, g: usize) -> String {
        let u = &self.groups.used[g];
        format!(
            "motor group `{}` on device `{}`",
            u.role,
            self.dname(u.device)
        )
    }

    /// Send one switch of group `g`; on a confirmed reply the host's state
    /// follows (limit, followers).
    pub(crate) fn group_switch(&mut self, g: usize, join: bool) -> Result<(), SwitchFail> {
        let u = self.groups.used[g].clone();
        let r = self.devs[u.device]
            .client
            .request::<MotorGroupSetEp>(&MotorGroupSet {
                group: u.wire,
                joined: join,
                invert: if join { u.invert } else { 0 },
            })
            .map_err(SwitchFail::NoReply)?
            .map_err(SwitchFail::Refused)?;
        self.group_confirmed(g, join, &r);
        Ok(())
    }

    /// The device confirmed group `g` `join`ed (or split) with state `st`.
    fn group_confirmed(&mut self, g: usize, join: bool, st: &MotorGroupState) {
        let u = self.groups.used[g].clone();
        self.groups.limit[u.device] = st.limit;
        self.groups.limit_joined[u.device] = st.limit_joined;
        let lead = u.members[0];
        for &i in &u.members[1..] {
            if join {
                if self.groups.follow[i].is_none() {
                    let inverted = u.invert & (1 << self.motors[i].index) != 0;
                    let k = k_at_join(self.motors[lead].raw, self.motors[i].raw, inverted);
                    self.groups.follow[i] = Some(Follow {
                        leader: lead,
                        k,
                        inverted,
                    });
                }
            } else {
                // Split: each member keeps its derived position.
                self.groups.follow[i] = None;
            }
        }
        self.groups.used[g].joined = join;
        self.sync_followers();
    }

    /// After a join: every member's device position must be the host's
    /// (the derivation checked against the device).
    fn check_members(&mut self, g: usize) -> Result<(), Lost> {
        let members = self.groups.used[g].members.clone();
        for i in members {
            let p = self.read_position(i)?;
            if p.position != self.motors[i].raw {
                return Err(Lost {
                    device: Some(self.motors[i].device),
                    reason: format!(
                        "{}: stepper `{}` stands at {} after the join, the host derived {}",
                        self.group_name(g),
                        self.motors[i].stepper,
                        p.position,
                        self.motors[i].raw
                    ),
                });
            }
        }
        Ok(())
    }

    /// Re-read every group in use from its device (`get`) and adopt it,
    /// whatever the host believed (`enable`, `recover`): a joined group
    /// gets its followers' `K` afresh from the positions the host holds
    /// (never an older `K`); a split one has no followers. `Err`: a `get`
    /// failed (nothing adopted for that device).
    ///
    /// The `K` is the device's exactly when the host's positions are the
    /// device's (the device's follower position is derived from its `K`,
    /// and [`k_at_join`] inverts [`derived`]); [`Inner::join_all`] checks
    /// that afterwards.
    pub(crate) fn groups_reread(&mut self) -> Result<(), String> {
        let mut devs: Vec<usize> = self.groups.used.iter().map(|u| u.device).collect();
        devs.sort_unstable();
        devs.dedup();
        for d in devs {
            let st = get(&mut self.devs[d])
                .map_err(|e| format!("device `{}`: motor groups: `get`: {e}", self.dname(d)))?;
            for g in 0..self.groups.used.len() {
                let u = &self.groups.used[g];
                if u.device != d {
                    continue;
                }
                let joined = st.joined & (1 << u.wire) != 0;
                // Drop the followers first, so a joined group's `K` is
                // computed now.
                self.group_confirmed(g, false, &st);
                if joined {
                    self.group_confirmed(g, true, &st);
                }
            }
        }
        Ok(())
    }

    /// Join every group in use (`enable`, `recover`), with the config's
    /// inversion mask; idempotent on the device. `Err`: the reason (the
    /// caller decides the state). See [`Inner::rejoin`].
    pub(crate) fn join_all(&mut self) -> Result<(), String> {
        let all: Vec<usize> = (0..self.groups.used.len()).collect();
        self.rejoin(&all)
    }

    /// The device's grouping of group `g` read back (a switch whose reply
    /// was lost): `Some(joined)`, or `None` when `get` fails too.
    fn group_read(&mut self, g: usize) -> Option<bool> {
        let u = self.groups.used[g].clone();
        let st = get(&mut self.devs[u.device]).ok()?;
        Some(st.joined & (1 << u.wire) != 0).inspect(|&j| {
            if j == u.joined {
                return;
            }
            self.group_confirmed(g, j, &st);
        })
    }

    /// Z tilt: split the groups of `motors` before a correction move.
    /// `Ok(split)`: the groups split here (to join after). A refusal, or a
    /// lost reply after which the device reads joined, is `Err(Ok(msg))`:
    /// nothing moved, nothing changed; no answer at all (nor to `get`), or
    /// a `Faulted` refusal, is `Err(Err(lost))`: the fault path.
    pub(crate) fn split_for(
        &mut self,
        motors: &[usize],
    ) -> Result<Vec<usize>, Result<String, Lost>> {
        let mut done = Vec::new();
        for g in self.groups_of(motors) {
            if !self.groups.used[g].joined {
                continue;
            }
            let name = self.group_name(g);
            let dev = self.groups.used[g].device;
            match self.group_switch(g, false) {
                Ok(()) => {}
                Err(SwitchFail::Refused(MotorGroupError::Faulted)) => {
                    return Err(Err(Lost {
                        device: Some(dev),
                        reason: format!("{name}: split refused: the device is faulted"),
                    }));
                }
                Err(SwitchFail::Refused(e)) => {
                    return Err(Ok(format!("{name}: split refused {e:?}; nothing moved")));
                }
                Err(SwitchFail::NoReply(e)) => match self.group_read(g) {
                    Some(false) => {}
                    Some(true) => {
                        return Err(Ok(format!(
                            "{name}: split unanswered ({e}) and the device reads joined; nothing moved"
                        )));
                    }
                    None => {
                        return Err(Err(Lost {
                            device: Some(dev),
                            reason: format!("{name}: split unanswered ({e}), and so is `get`"),
                        }));
                    }
                },
            }
            done.push(g);
        }
        Ok(done)
    }

    /// Join group `g`, asked again while the device answers `Busy`: at
    /// most [`JOIN_BUSY_TRIES`] requests, [`JOIN_BUSY_WAIT`] apart. A
    /// device refuses a join `Busy` while a member's last steps are still
    /// leaving its step output (precise-pio: a sample in a member's encoder
    /// queue, or no FIFO room for the join's pad), which outlives the
    /// motion core's idle by up to a motion tick. Nothing changes on a
    /// refusal, so asking again is safe; after the last refusal the join
    /// fails as any refusal does.
    fn join_retrying_busy(&mut self, g: usize) -> Result<(), SwitchFail> {
        let mut r = self.group_switch(g, true);
        for _ in 1..JOIN_BUSY_TRIES {
            if !matches!(r, Err(SwitchFail::Refused(MotorGroupError::Busy))) {
                break;
            }
            self.clock().sleep(JOIN_BUSY_WAIT);
            r = self.group_switch(g, true);
        }
        r
    }

    /// Join `groups` (Z tilt after a correction, [`Inner::join_all`]). A
    /// `Busy` refusal is asked again a few times ([`Inner::join_retrying_busy`]);
    /// a lost reply is followed by `get` and the device's answer adopted.
    /// After every join, also one the host believed already in force,
    /// every member's device position is checked against the host's.
    /// `Err(msg)`: the join was refused, its reply was lost and the device
    /// reads split or does not answer, or a member stands elsewhere.
    pub(crate) fn rejoin(&mut self, groups: &[usize]) -> Result<(), String> {
        for &g in groups {
            let name = self.group_name(g);
            match self.join_retrying_busy(g) {
                Ok(()) => {}
                Err(SwitchFail::NoReply(e)) => match self.group_read(g) {
                    Some(true) => {}
                    Some(false) => {
                        return Err(format!(
                            "{name}: join unanswered ({e}) and the device reads split"
                        ));
                    }
                    None => return Err(format!("{name}: join unanswered ({e}), and so is `get`")),
                },
                Err(e) => return Err(format!("{name}: join {e}")),
            }
            self.check_members(g).map_err(|l| l.reason)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derivation_matches_the_join_rule() {
        let half = i128::from(ONE / 2);
        for (l, m) in [
            (5 * ONE as i128 + 3, 9 * ONE as i128 + half),
            (-3 * ONE as i128, 7 * ONE as i128),
        ] {
            for inv in [false, true] {
                let f = Follow {
                    leader: 0,
                    k: k_at_join(l, m, inv),
                    inverted: inv,
                };
                // At the join the member stands where it stood.
                assert_eq!(whole_steps(derived(l, f)), whole_steps(m), "{l} {m} {inv}");
                // The leader one microstep on: plain +1, inverted -1.
                let l2 = l + i128::from(ONE);
                let d = whole_steps(derived(l2, f)) - whole_steps(m);
                assert_eq!(d, if inv { -1 } else { 1 });
            }
        }
    }
}
