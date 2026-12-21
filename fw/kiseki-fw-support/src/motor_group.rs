// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups on the precise-ring output (`docs/proposals/motor-groups-proposal.md`
//! section 7, K-810): motors that get identical steps share one step
//! schedule, one merger track, one bit in each STEP event per member.
//!
//! [`GroupMerger`] stands beside [`crate::step_event_ring::Merger`], which
//! is not changed (user decision 2026-12-14: images without a motor group
//! keep today's merger and limits byte for byte). It reuses the shared
//! [`Filler`], [`Entry`], [`EventRing`], [`RingTiming`] and the player; its
//! merge loop is a copy of `Merger`'s, adapted to schedules:
//!
//! * **Schedule table** ([`ScheduleTable`]): per motor slot, the STEP set
//!   word of each STEP port and a DIR list, one [`DirItem`] per DIR port
//!   its motors use. Split, every motor's entry holds its own bits (the
//!   values `Merger` is built with). Joined, the group's **leader** (its
//!   lowest motor) holds every member's STEP bits (OR per port) and DIR
//!   items, a member inverted relative to the leader with its forward and
//!   backward words swapped; the other members' entries are empty.
//! * **Live tracks**: one track per schedule (leaders of joined groups,
//!   every other driven motor), in slot order. A STEP event carries every
//!   member's bits; a direction change pushes one DIR event per DIR item,
//!   all due `dir_setup` before the step and after `high + dir_hold` past
//!   the schedule's last step, so every member keeps its setup and hold on
//!   the pins (the player writes the step no earlier than the last DIR
//!   write plus the planned gap). A STEP event's `steps` counts schedules,
//!   not motors: a lock-out's dropped count applies to every member of a
//!   joined group. A ring that fills part-way through a DIR list leaves
//!   the schedule's DIR unknown (the pushed items play; the next entry
//!   writes every item first) and takes the lost path, as a full ring
//!   does in `Merger` (the board latches InternalError).
//! * **Join and split** ([`GroupMerger::join`], [`GroupMerger::split`]):
//!   pure rewrites of the table and the live tracks with the track
//!   handover of the proposal (review finding 1): a join gives the
//!   leader's track DIR unknown (`pin = 0`, so the group's first entry
//!   writes every DIR port of its list) and the latest last step and
//!   earliest next step of the members; a split gives every member DIR
//!   unknown and the group track's last step and earliest next step, so a
//!   member's first reversal waits `high + dir_hold` after the group's
//!   last step. Both require every affected track idle (nothing staged,
//!   nothing loaded), else [`RewriteError::Busy`] and nothing changes.
//!   The inversion mask is relative to the leader: a mask naming the
//!   leader or a motor outside the group, or one that would set and reset
//!   one DIR pin (members sharing a DIR pin, one inverted), is refused
//!   ([`RewriteError::BadInvert`]).
//!   Events already in the ring carry ready-made port words and play
//!   unchanged across a rewrite.
//! * **Limits per grouping** ([`grouping_limits`]): the limit for every
//!   joined-group mask, the family's limit
//!   (`step_event_ring::RingFamily::limits`) with `s` the schedules of
//!   that grouping, plus the group merger's own costs ([`group_extra`],
//!   ESTIMATES: a joined group's extra DIR events, the G0's reset of
//!   every track). The merger holds the table; the limit in
//!   force is its entry of the joined mask ([`GroupMerger::limit`]).
//!
//! The firmware's precise-ring output instantiates it in an image built
//! with `motor-groups` (`fw/kiseki-fw-stm32/src/precise_ring.rs`, slice
//! 4); the simulator's group ring (`kiseki-sim`) likewise.

use crate::step_event_ring::{
    EventRing, MAX_STEP_PORTS, MergeStats, RingEvent, RingExtra, RingFamily, RingLimits,
    RingTiming, STAGE, STEP_EVENT,
};
#[cfg(doc)]
use crate::step_event_ring::{F4_RING, G0_RING, H7_RING};
use crate::step_interval::{Chord, Entry, Filler, MAX_MOTORS, MotorBits, later};

/// Most motor groups of one device: the joined-group mask is 4 bits and
/// the limit table ([`grouping_limits`]) at most 16 entries.
pub const MAX_MOTOR_GROUPS: usize = 4;
/// Entries of the limit table: one per joined-group mask.
pub const GROUPINGS: usize = 1 << MAX_MOTOR_GROUPS;
/// [`GroupMerger`]'s slot-to-track map for a slot with no live track.
const NO_TRACK: u8 = 0xFF;

/// One DIR port's words for a schedule: the BSRR word written for forward
/// and for backward steps (the OR of every member on that port, an
/// inverted member's two words swapped).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirItem {
    /// DIR port index (the board's DIR port table).
    pub port: u8,
    /// Word for forward steps of the schedule.
    pub fwd: u32,
    /// Word for backward steps of the schedule.
    pub rev: u32,
}

/// One schedule's pin words: the STEP set word of each of the `W` STEP
/// ports and its DIR list (at most `M` items: one per DIR port its
/// motors use). Empty (no STEP bit, no DIR item) for a slot that is no
/// schedule: a joined member other than the leader, a motor not driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule<const M: usize, const W: usize> {
    /// STEP set word per STEP port.
    pub step: [u32; W],
    /// DIR items, the first `n_dirs` valid, in order of first use by slot.
    pub dirs: [DirItem; M],
    /// Valid DIR items.
    pub n_dirs: u8,
}

impl<const M: usize, const W: usize> Schedule<M, W> {
    const EMPTY: Self = Self {
        step: [0; W],
        dirs: [DirItem {
            port: 0,
            fwd: 0,
            rev: 0,
        }; M],
        n_dirs: 0,
    };

    /// The valid DIR items.
    pub fn dir_items(&self) -> &[DirItem] {
        self.dirs.get(..usize::from(self.n_dirs)).unwrap_or(&[])
    }

    /// Add one motor's DIR words (swapped when `inverted`): OR'd into the
    /// item of its port, else a new item.
    #[allow(clippy::indexing_slicing)]
    const fn add_dir(&mut self, b: MotorBits, inverted: bool) {
        let (fwd, rev) = if inverted {
            (b.dir_rev, b.dir_fwd)
        } else {
            (b.dir_fwd, b.dir_rev)
        };
        let n = self.n_dirs as usize;
        let mut k = 0;
        while k < n && k < M {
            if self.dirs[k].port == b.dir_port {
                self.dirs[k].fwd |= fwd;
                self.dirs[k].rev |= rev;
                return;
            }
            k = k.wrapping_add(1);
        }
        // At most one item per motor of the schedule, so `n < M`.
        if n < M {
            self.dirs[n] = DirItem {
                port: b.dir_port,
                fwd,
                rev,
            };
            self.n_dirs = self.n_dirs.wrapping_add(1);
        }
    }
}

/// The schedule table: one [`Schedule`] per motor slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScheduleTable<const M: usize, const W: usize> {
    /// Per motor slot.
    pub slots: [Schedule<M, W>; M],
}

impl<const M: usize, const W: usize> ScheduleTable<M, W> {
    /// Every motor of `driven` its own schedule with its own bits (`bits`'
    /// DIR words, `step_words`' STEP words): the values `Merger` is built
    /// with. Slots outside `driven` are empty.
    pub const fn split(bits: &[MotorBits; M], step_words: &[[u32; W]; M], driven: u8) -> Self {
        Self::grouped(bits, step_words, driven, &[0; MAX_MOTOR_GROUPS], 0, 0)
    }

    /// The table with the groups of `joined` (bit `g`: `groups[g]`, a
    /// motor mask) joined: the leader's slot (the group's lowest motor)
    /// holds every member's STEP words (OR per port) and DIR items, the
    /// members of `invert` (relative to the leader; the leader's bit and
    /// bits outside a joined group are not read here;
    /// [`GroupMerger::join`] refuses them) with their words
    /// swapped; the other members' slots are empty. Every other motor of
    /// `driven` as in [`ScheduleTable::split`]. Pure; `groups` is assumed
    /// valid ([`groups_valid`]).
    #[allow(clippy::indexing_slicing)]
    pub const fn grouped(
        bits: &[MotorBits; M],
        step_words: &[[u32; W]; M],
        driven: u8,
        groups: &[u8; MAX_MOTOR_GROUPS],
        joined: u8,
        invert: u8,
    ) -> Self {
        let mut slots = [Schedule::<M, W>::EMPTY; M];
        let mut m = 0;
        while m < M && m < 8 {
            if driven & (1 << m) != 0 {
                let leader = schedule_of(m as u8, groups, joined) as usize;
                let inverted = leader != m && invert & (1 << m) != 0;
                if leader < M {
                    let mut p = 0;
                    while p < W {
                        slots[leader].step[p] |= step_words[m][p];
                        p = p.wrapping_add(1);
                    }
                    slots[leader].add_dir(bits[m], inverted);
                }
            }
            m = m.wrapping_add(1);
        }
        Self { slots }
    }
}

/// The slot whose schedule motor `m` steps with: the leader of its group
/// when that group is joined, else `m` itself.
#[allow(clippy::indexing_slicing)]
pub(crate) const fn schedule_of(m: u8, groups: &[u8; MAX_MOTOR_GROUPS], joined: u8) -> u8 {
    let mut g = 0;
    while g < MAX_MOTOR_GROUPS {
        let mask = groups[g];
        if joined & (1 << g) != 0 && m < 8 && mask & (1 << m) != 0 {
            return mask.trailing_zeros() as u8;
        }
        g = g.wrapping_add(1);
    }
    m
}

/// The slots with a schedule: the motors of `driven` less every joined
/// group's members other than its leader.
#[allow(clippy::indexing_slicing)]
pub const fn live_slots(driven: u8, groups: &[u8; MAX_MOTOR_GROUPS], joined: u8) -> u8 {
    let mut live = driven;
    let mut g = 0;
    while g < MAX_MOTOR_GROUPS {
        let mask = groups[g];
        if joined & (1 << g) != 0 && mask != 0 {
            // Clear the members, keep the lowest (the leader).
            live &= !(mask & mask.wrapping_sub(1));
        }
        g = g.wrapping_add(1);
    }
    live
}

/// The schedules of a grouping: [`live_slots`]' count.
pub const fn schedules(driven: u8, groups: &[u8; MAX_MOTOR_GROUPS], joined: u8) -> u32 {
    live_slots(driven, groups, joined).count_ones()
}

/// `groups` fit `M` motors driven by `driven`: every group a subset of
/// `driven` (no motor beyond `M`), no motor in two groups. An empty group
/// (0) is unused; a group of one motor is allowed (joining it changes
/// nothing).
#[allow(clippy::indexing_slicing)]
pub const fn groups_valid(m: usize, driven: u8, groups: &[u8; MAX_MOTOR_GROUPS]) -> bool {
    if m > MAX_MOTORS || m > 8 {
        return false;
    }
    let all: u8 = if m >= 8 {
        0xFF
    } else {
        (1u8 << m).wrapping_sub(1)
    };
    if driven & !all != 0 {
        return false;
    }
    let mut seen = 0u8;
    let mut g = 0;
    while g < MAX_MOTOR_GROUPS {
        let mask = groups[g];
        if mask & !driven != 0 || mask & seen != 0 {
            return false;
        }
        seen |= mask;
        g = g.wrapping_add(1);
    }
    true
}

// ------------------------------------------------------------ limits

/// The precise-ring image a limit table is for: its family (the cost
/// terms and constants, `step_event_ring::RingFamily`), the merger's
/// track array (`M`, the board's motor count) and its STEP ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingChip {
    /// The chip family's model ([`G0_RING`], [`H7_RING`], [`F4_RING`]).
    pub family: RingFamily,
    /// The merger's track array: a family whose group merger resets
    /// every track each tick ([`RingFamily::resets_every_track`], the
    /// G0) pays for the idle ones ([`group_extra`]).
    pub tracks: u32,
    /// STEP ports of the image.
    pub step_ports: u32,
}

impl RingChip {
    /// The image of `family` with `tracks` merger tracks on `step_ports`
    /// STEP ports.
    pub const fn new(family: RingFamily, tracks: u32, step_ports: u32) -> Self {
        Self {
            family,
            tracks,
            step_ports,
        }
    }
}

/// Per group, the DIR ports its members' DIR pins are on (distinct
/// values of `dir_port` among the members; `dir_port` per motor 0..8,
/// any port numbering): the DIR events a joined group's reversal
/// pushes (one per port, [`DirItem`]). 0 for an empty group.
#[allow(clippy::indexing_slicing)]
pub const fn group_dir_ports(dir_port: &[u8; 8], groups: &[u8; MAX_MOTOR_GROUPS]) -> [u8; 4] {
    let mut out = [0u8; MAX_MOTOR_GROUPS];
    let mut g = 0;
    while g < MAX_MOTOR_GROUPS {
        let mut m = 0;
        while m < 8 {
            if groups[g] & (1 << m) != 0 {
                // Counted at its first member on that port.
                let mut seen = false;
                let mut k = 0;
                while k < m {
                    if groups[g] & (1 << k) != 0 && dir_port[k] == dir_port[m] {
                        seen = true;
                    }
                    k = k.wrapping_add(1);
                }
                if !seen {
                    out[g] = out[g].wrapping_add(1);
                }
            }
            m = m.wrapping_add(1);
        }
        g = g.wrapping_add(1);
    }
    out
}

/// The DIR port of each of the first eight motors of `bits` (0 past
/// `M`): [`group_dir_ports`]' input from the merger's own words.
#[allow(clippy::indexing_slicing)]
pub const fn motor_dir_ports<const M: usize>(bits: &[MotorBits; M]) -> [u8; 8] {
    let mut out = [0u8; 8];
    let mut m = 0;
    while m < M && m < 8 {
        out[m] = bits[m].dir_port;
        m = m.wrapping_add(1);
    }
    out
}

/// DIR events per window beyond one per schedule, in the worst case of
/// grouping `joined`: every joined group reverses (or writes its DIR
/// list after the join) once per window, each schedule's direction
/// being fixed within one staged entry and a tick staging one entry
/// per schedule (two in a catch-up tick, [`RingExtra`]'s `merge`
/// counts both windows), and pushes one DIR event per DIR port of the
/// group where a plain schedule pushes one.
#[allow(clippy::indexing_slicing)]
pub const fn extra_dir_events(
    groups: &[u8; MAX_MOTOR_GROUPS],
    dir_ports: &[u8; MAX_MOTOR_GROUPS],
    joined: u8,
) -> u32 {
    let mut n = 0u32;
    let mut g = 0;
    while g < MAX_MOTOR_GROUPS {
        if joined & (1 << g) != 0 && groups[g] != 0 {
            n = n.saturating_add(dir_ports[g].saturating_sub(1) as u32);
        }
        g = g.wrapping_add(1);
    }
    n
}

/// What the group merger costs beyond the plain merger's model at `s`
/// schedules with `extra_dirs` extra DIR events per window
/// ([`extra_dir_events`]). **ESTIMATES** from the fitted constants, to be
/// refitted with the H723 tick measurement at the joined shape with
/// group reversals (`docs/proposals/motor-groups-proposal.md` slice 5):
///
/// * **Extra DIR events.** A plain schedule's reversal (one DIR event,
///   with its hold and setup waits) is inside the fitted constants, as
///   it is for every plain image. A joined group's reversal pushes one
///   DIR event per DIR port of the group, all at one due (the hold and
///   setup waits are the first one's, unchanged), so each extra one is
///   a ring entry the player pops and writes in the same run, with no
///   entry and no wait of its own. The player: on the H7 the cost of a
///   port in an event (`event_per_port`, 2, an event's set and reset
///   writes of one port), not `H7_RING_DIR_WRITE` (6, the capped-run
///   bound's estimate of a DIR write in a run): the extra events share
///   the first one's due time and its pass of the player, so no counter
///   wait or entry falls on them (user decision 2026-12-15: 2 until the
///   H723 measurement; above 4 device ticks the Trident shape's joined
///   limit falls from 13 to 5, slice 5 hwtest item 2). On the G0, with no
///   per-port term in its model, a whole event (`event`, conservative).
///   The merger: one push each (`push`).
/// * **The G0's reset loop.** The G0's `tick_end` resets every one of the
///   merger's `tracks` (a loop of fixed trip count: the live slice's
///   needed a division, `__aeabi_uidiv` on the M0+), not only the `s`
///   live ones: `tracks - s` passes over a track more per tick, each
///   costed as a track pass of a merged step (`step_track`). The H7 resets
///   the live tracks only (hardware divide), as the model counts.
pub const fn group_extra(chip: RingChip, s: u32, extra_dirs: u32) -> RingExtra {
    let f = chip.family;
    RingExtra {
        player: extra_dirs.saturating_mul(f.group_dir),
        merge: extra_dirs.saturating_mul(f.cost.push),
        tick: if f.resets_every_track {
            chip.tracks
                .saturating_sub(s)
                .saturating_mul(f.cost.step_track)
        } else {
            0
        },
    }
}

/// The limit of one grouping: the family's limit
/// ([`RingFamily::limits_with`]) with every schedule a moving motor and
/// a live track (`s`, `s`; the family's floor of tracks stays), plus
/// [`group_extra`] for the group merger's own costs. `dir_ports` per
/// group: [`group_dir_ports`].
pub const fn grouping_limit(
    chip: RingChip,
    driven: u8,
    groups: &[u8; MAX_MOTOR_GROUPS],
    dir_ports: &[u8; MAX_MOTOR_GROUPS],
    joined: u8,
) -> RingLimits {
    let s = schedules(driven, groups, joined);
    let extra = group_extra(chip, s, extra_dir_events(groups, dir_ports, joined));
    chip.family.limits_with(s, s, chip.step_ports, extra)
}

/// The limit table of a group image: entry `j` the steps per tick with
/// the groups of mask `j` joined ([`grouping_limit`]). A mask naming an
/// empty group gives the same as without it. Entry 0 is the boot
/// grouping (every group split).
#[allow(clippy::indexing_slicing)]
pub const fn grouping_limits(
    chip: RingChip,
    driven: u8,
    groups: &[u8; MAX_MOTOR_GROUPS],
    dir_ports: &[u8; MAX_MOTOR_GROUPS],
) -> [u8; GROUPINGS] {
    let mut out = [0u8; GROUPINGS];
    let mut j = 0;
    while j < GROUPINGS {
        // `derive` caps the limit at 127.
        out[j] = grouping_limit(chip, driven, groups, dir_ports, j as u8).steps_per_tick as u8;
        j = j.wrapping_add(1);
    }
    out
}

/// A group image's step output switching: join (`Some(invert)`) or split
/// group `group` in `merger` (fw-core's `StepOutput::motor_group_switch`,
/// called by the motion core with every motor idle), the merger's
/// refusal as the wire's error (nothing changed); `Ok` with the limit of
/// the new grouping ([`GroupMerger::limit`]), the one its `Late` check
/// then applies. The firmware's precise-ring output and the simulator's
/// group ring both switch through this.
pub fn switch_grouping<const M: usize, const W: usize>(
    merger: &mut GroupMerger<M, W>,
    group: u8,
    join: Option<u8>,
) -> Result<u8, kiseki_proto::MotorGroupError> {
    use kiseki_proto::MotorGroupError as E;
    let g = usize::from(group);
    match join {
        Some(invert) => merger.join(g, invert),
        None => merger.split(g),
    }
    .map_err(|e| match e {
        RewriteError::NoSuchGroup => E::NoSuchGroup,
        RewriteError::Busy => E::Busy,
        RewriteError::Mismatch => E::Mismatch,
        RewriteError::BadInvert => E::BadInvert,
    })?;
    Ok(merger.limit())
}

// For every schedule count a precise-ring board can have (1 to 8, the
// grouping's limit counts schedules only): a limit of at least 1 that fits
// the table's byte, within the event budget and the tick, catch-up and
// player budgets (the same rules the plain image's limits are asserted
// against in `step_event_ring`), and never lower with fewer schedules (a
// join never lowers the limit).
const _: () = {
    assert!(family_groups_valid(crate::step_event_ring::G0_RING));
    assert!(family_groups_valid(crate::step_event_ring::H7_RING));
    assert!(family_groups_valid(crate::step_event_ring::F4_RING));
    assert!(GROUPINGS <= 16 && MAX_MOTOR_GROUPS <= 4);
};

/// The rules above for family `f` at every schedule and STEP port count.
/// Run in const evaluation only, where an overflow is a compile error.
#[allow(clippy::arithmetic_side_effects)]
const fn family_groups_valid(f: RingFamily) -> bool {
    let mut s = 1;
    while s <= MAX_MOTORS as u32 {
        let mut p = 1;
        while p <= MAX_STEP_PORTS as u32 {
            let l = f.limits(s, s, p);
            if !(l.steps_per_tick >= 1
                && l.steps_per_tick <= 127
                && l.steps_per_tick <= l.event_budget
                && l.tick_cost <= l.budget
                && l.catch_up_cost <= l.catch_up_budget
                && l.handler <= l.share)
            {
                return false;
            }
            if s > 1 && f.limits(s - 1, s - 1, p).steps_per_tick < l.steps_per_tick {
                return false;
            }
            p += 1;
        }
        s += 1;
    }
    true
}

// The handover's instants and the shipped timings (K-810 review 6): a
// rewrite leaves the changed tracks DIR unknown, so their next step is
// at least `high + dir_hold + dir_setup` after the last step of any
// member (DIR waits the hold, the step the setup). With the shipped
// timings that alone keeps the least period, and the copied `allowed` is
// the backstop for a timing where it does not
// (`group_handover_keeps_the_least_period_with_short_dir_times`). Pinned
// so a timing change that makes the copy binding is noticed.
const _: () = {
    let mut hz = 1_000_000u32;
    while hz <= 64_000_000 {
        let t = RingTiming::for_tick(hz);
        assert!(t.high + t.dir_hold + t.dir_setup >= t.min_period);
        let t = RingTiming::for_h7(hz);
        assert!(t.high + t.dir_hold + t.dir_setup >= t.min_period);
        hz += 1_000_000;
    }
};

// ------------------------------------------------------------ merger

/// A schedule's entry being merged (as `Merger`'s).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Cursor {
    at: u32,
    frac: u32,
    interval: u32,
    left: u32,
    end: u32,
    dir: i8,
}

/// One live track: a schedule's staged entries and its pin state (as
/// `Merger`'s track, the DIR words in the [`ScheduleTable`] by `slot`).
#[derive(Clone, Copy, Debug)]
struct Track {
    staged: [Entry; STAGE],
    n: u8,
    next: u8,
    cur: Cursor,
    /// DIR level of every DIR item as planned: 0 unknown (the next entry
    /// writes every item first), 1 forward, -1 backward.
    pin: i8,
    /// The schedule's last step and earliest next step (valid with the
    /// flags).
    last: u32,
    has_last: bool,
    allowed: u32,
    has_allowed: bool,
    /// The schedule's motor slot.
    slot: u8,
}

impl Track {
    const IDLE: Self = Self {
        staged: [Entry {
            first: 0,
            interval: 0,
            end: 0,
            steps: 0,
            frac: 0,
        }; STAGE],
        n: 0,
        next: 0,
        cur: Cursor {
            at: 0,
            frac: 0,
            interval: 0,
            left: 0,
            end: 0,
            dir: 0,
        },
        pin: 0,
        last: 0,
        has_last: false,
        allowed: 0,
        has_allowed: false,
        slot: 0,
    };

    #[inline(always)]
    fn load_next(&mut self) {
        while self.cur.left == 0 && self.next < self.n {
            let Some(e) = self.staged.get(usize::from(self.next)).copied() else {
                return;
            };
            self.next = self.next.wrapping_add(1);
            self.cur = Cursor {
                at: e.first,
                frac: u32::from(e.frac),
                interval: e.interval,
                left: u32::from(e.steps.unsigned_abs()),
                end: e.end,
                dir: if e.steps > 0 { 1 } else { -1 },
            };
        }
    }

    #[inline(always)]
    fn advance(&mut self) {
        let c = &mut self.cur;
        c.left = c.left.wrapping_sub(1);
        if c.left != 0 {
            let f = c.frac.wrapping_add(c.interval & 0xFFFF);
            c.at = c.at.wrapping_add(c.interval >> 16).wrapping_add(f >> 16);
            c.frac = f & 0xFFFF;
        } else {
            self.load_next();
        }
    }

    /// Steps staged or loaded and not yet pushed.
    fn pending(&self) -> u32 {
        let mut n = self.cur.left;
        let mut i = self.next;
        while i < self.n {
            if let Some(e) = self.staged.get(usize::from(i)) {
                n = n.wrapping_add(u32::from(e.steps.unsigned_abs()));
            }
            i = i.wrapping_add(1);
        }
        n
    }

    /// Nothing staged, nothing loaded: a rewrite may hand it over.
    fn idle(&self) -> bool {
        self.n == 0 && self.cur.left == 0
    }
}

/// Why a join or split was refused (nothing changed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewriteError {
    /// No such group, or the group is empty.
    NoSuchGroup,
    /// A track of the group has steps staged or loaded.
    Busy,
    /// A join of a joined group with another inversion mask.
    Mismatch,
    /// A join whose inversion mask names the leader or a motor outside
    /// the group (the mask is relative to the leader), or inverts a
    /// member relative to another member on the same DIR pin (one word
    /// would set and reset that pin).
    BadInvert,
}

/// Device ticks within which a remembered instant still counts (as
/// `Merger`'s: 2^30, 134 s at 8 MHz; forgotten at every motion tick).
const FRESH: u32 = 1 << 30;

#[inline(always)]
const fn fresh(x: u32, now: u32) -> bool {
    (x.wrapping_sub(now) as i32).unsigned_abs() < FRESH
}

/// The motion tick's side of a group image's precise-ring output: stages
/// one [`Entry`] per schedule sample and, at the tick's end, merges the
/// live tracks into the [`EventRing`] of the same `W` STEP ports.
/// `Merger`'s behaviour with every group split, for any input on the
/// driven slots (pinned by a differential test); a sample on a slot
/// outside `driven` is counted lost here, where `Merger` would stage it.
#[derive(Clone, Copy, Debug)]
pub struct GroupMerger<const M: usize, const W: usize = 1> {
    filler: Filler<M>,
    /// Per motor, its own DIR words and STEP words (the split values).
    bits: [MotorBits; M],
    motor_step: [[u32; W]; M],
    driven: u8,
    groups: [u8; MAX_MOTOR_GROUPS],
    /// Joined groups (bit per group) and the inversion mask in force
    /// (motors, relative to their leader; only joined groups' bits).
    joined: u8,
    invert: u8,
    table: ScheduleTable<M, W>,
    /// Per slot its live track's index, [`NO_TRACK`] for none.
    track_of: [u8; M],
    /// Live tracks: the first `live` of `tracks` and `step_words` (the
    /// track's schedule's STEP words), in slot order.
    live: u8,
    step_words: [[u32; W]; M],
    tracks: [Track; M],
    t: RingTiming,
    period: u32,
    budget: u32,
    coarse_group: u32,
    staged: u32,
    last_due: u32,
    has_due: bool,
    last_step: u32,
    has_step: bool,
    /// The step limit of every grouping ([`grouping_limits`], set by
    /// [`GroupMerger::with_limits`]; all 0 until then): the limit in
    /// force is the entry of `joined` ([`GroupMerger::limit`]), so it
    /// follows every join and split with no copy to keep in step.
    limits: [u8; GROUPINGS],
    /// Statistics (`steps` counts schedule steps: one per joined group).
    pub stats: MergeStats,
}

impl<const M: usize> GroupMerger<M, 1> {
    /// One STEP port (the G0): [`GroupMerger::with_ports`] with each
    /// motor's [`MotorBits::step`] as its word of that port.
    pub const fn new(
        bits: [MotorBits; M],
        driven: u8,
        groups: [u8; MAX_MOTOR_GROUPS],
        period: u32,
        t: RingTiming,
        budget: u32,
    ) -> Option<Self> {
        let mut words = [[0u32; 1]; M];
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < M {
            words[i][0] = bits[i].step;
            i = i.wrapping_add(1);
        }
        Self::with_ports(bits, words, driven, groups, period, t, budget)
    }
}

impl<const M: usize, const W: usize> GroupMerger<M, W> {
    /// As `Merger::with_ports` (`period`, `t`, `budget` the same rules),
    /// with the driven motors (`driven`, a mask of the `M` slots: the live
    /// tracks of the split grouping) and the motor groups (`groups`, motor
    /// masks, [`groups_valid`]); every group split (the boot grouping).
    /// `None` outside the rules.
    pub const fn with_ports(
        bits: [MotorBits; M],
        step_words: [[u32; W]; M],
        driven: u8,
        groups: [u8; MAX_MOTOR_GROUPS],
        period: u32,
        t: RingTiming,
        budget: u32,
    ) -> Option<Self> {
        if M > MAX_MOTORS
            || W == 0
            || W > MAX_STEP_PORTS
            || budget == 0
            || budget > period
            || !groups_valid(M, driven, &groups)
        {
            return None;
        }
        let Some(filler) = Filler::new(period) else {
            return None;
        };
        let wide = match period.checked_div(budget) {
            Some(w) => w,
            None => 0,
        };
        let table = ScheduleTable::split(&bits, &step_words, driven);
        let mut s = Self {
            filler,
            bits,
            motor_step: step_words,
            driven,
            groups,
            joined: 0,
            invert: 0,
            table,
            track_of: [NO_TRACK; M],
            live: 0,
            step_words: [[0; W]; M],
            tracks: [Track::IDLE; M],
            t,
            period,
            budget,
            coarse_group: if wide > t.group { wide } else { t.group },
            staged: 0,
            last_due: 0,
            has_due: false,
            last_step: 0,
            has_step: false,
            limits: [0; GROUPINGS],
            stats: MergeStats {
                entries: 0,
                steps: 0,
                events: 0,
                dirs: 0,
                clamped: 0,
                coarse: 0,
                late_steps: 0,
                late_events: 0,
                lost: 0,
                events_max: 0,
                ring_max: 0,
            },
        };
        // Every driven slot a live track of its own, in slot order.
        let mut i = 0;
        #[allow(clippy::indexing_slicing)]
        while i < M {
            if driven & (1 << i) != 0 {
                let k = s.live as usize;
                s.track_of[i] = s.live;
                s.tracks[k].slot = i as u8;
                s.step_words[k] = s.table.slots[i].step;
                s.live = s.live.wrapping_add(1);
            }
            i = i.wrapping_add(1);
        }
        Some(s)
    }

    /// Device ticks per motion tick.
    pub const fn period(&self) -> u32 {
        self.period
    }

    /// With the step limit of every grouping (the image's
    /// [`grouping_limits`]). Without it every limit is 0: a `Late` check
    /// against [`GroupMerger::limit`] then refuses every sample (the safe
    /// direction).
    #[must_use]
    pub const fn with_limits(mut self, limits: [u8; GROUPINGS]) -> Self {
        self.limits = limits;
        self
    }

    /// The step limit of the grouping in force (entry `joined` of the
    /// table): the device's `Late` check.
    #[inline(always)]
    pub fn limit(&self) -> u8 {
        self.grouping_limit(self.joined)
    }

    /// The step limit with the groups of `joined` joined (the `get`
    /// reply's `limit` and `limit_joined`).
    pub fn grouping_limit(&self, joined: u8) -> u8 {
        self.limits
            .get(usize::from(joined) % GROUPINGS)
            .copied()
            .unwrap_or(0)
    }

    /// The limit table ([`GroupMerger::with_limits`]).
    pub const fn limits(&self) -> &[u8; GROUPINGS] {
        &self.limits
    }

    /// The joined groups (bit per group).
    pub const fn joined(&self) -> u8 {
        self.joined
    }

    /// The inversion mask in force (motors relative to their leader, of
    /// joined groups only).
    pub const fn invert(&self) -> u8 {
        self.invert
    }

    /// The live tracks: the schedules of the current grouping.
    pub const fn schedules(&self) -> u32 {
        self.live as u32
    }

    /// The schedule table of the current grouping.
    pub const fn table(&self) -> &ScheduleTable<M, W> {
        &self.table
    }

    /// The motor groups (motor masks).
    pub const fn groups(&self) -> &[u8; MAX_MOTOR_GROUPS] {
        &self.groups
    }

    /// The live tracks (the first `live`).
    fn live_tracks(&self) -> &[Track] {
        self.tracks.get(..usize::from(self.live)).unwrap_or(&[])
    }

    fn live_tracks_mut(&mut self) -> &mut [Track] {
        self.tracks
            .get_mut(..usize::from(self.live))
            .unwrap_or(&mut [])
    }

    /// Stage one sample's steps (`steps` non-zero) of the schedule whose
    /// slot is `motor` (a joined group's leader, or an ungrouped driven
    /// motor), as `Merger::stage`. A sample for a slot without a live
    /// track (a joined member other than its leader, a motor not driven)
    /// is lost ([`MergeStats::lost`]; the device refuses such a stream
    /// before it gets here).
    #[inline(always)]
    pub fn stage(&mut self, motor: usize, steps: i32, chord: Chord, at: u32) {
        if steps == 0 {
            return;
        }
        let n = steps.unsigned_abs();
        let k = match self.track_of.get(motor) {
            Some(&k) if k != NO_TRACK => usize::from(k),
            _ => {
                self.stats.lost = self.stats.lost.wrapping_add(n);
                return;
            }
        };
        let Some(e) = self.filler.entry(motor, steps, chord, at) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return;
        };
        let Some(tr) = self.tracks.get_mut(k) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return;
        };
        let Some(slot) = tr.staged.get_mut(usize::from(tr.n)) else {
            self.stats.lost = self.stats.lost.wrapping_add(n);
            return;
        };
        *slot = e;
        tr.n = tr.n.wrapping_add(1);
        let kept = u32::from(e.steps.unsigned_abs());
        self.stats.lost = self.stats.lost.wrapping_add(n.wrapping_sub(kept));
        self.staged = self.staged.wrapping_add(kept);
        self.stats.entries = self.stats.entries.wrapping_add(1);
    }

    /// End of the motion tick at device tick `now`, as `Merger::tick_end`
    /// over the live tracks: merge every staged entry into `ring`; `true`
    /// when it pushed an event. Called on every motion tick, idle ones too
    /// (its expiry ages the remembered instants, K-802).
    #[inline(never)]
    pub fn tick_end<const N: usize>(&mut self, ring: &EventRing<N, W>, now: u32) -> bool {
        self.expire(now);
        if self.staged == 0 {
            return false;
        }
        let windows = self
            .live_tracks()
            .iter()
            .fold(1u32, |a, tr| a.max(u32::from(tr.n)));
        let group = if self.staged > self.budget.wrapping_mul(windows) {
            self.stats.coarse = self.stats.coarse.wrapping_add(1);
            self.coarse_group
        } else {
            self.t.group
        };
        for tr in self.live_tracks_mut() {
            tr.load_next();
        }
        let mut pushed = 0u32;
        while let Some((i, key)) = self.earliest(now) {
            let done = match self.live_tracks().get(i) {
                Some(tr) if tr.cur.dir != tr.pin => self.push_dir(ring, i, key, now),
                Some(_) => self.push_step(ring, key, group, now).then_some(1),
                None => None,
            };
            let Some(n) = done else {
                // Ring full: every step not placed is lost (the board
                // latches InternalError).
                let mut n = 0u32;
                for tr in self.live_tracks_mut() {
                    n = n.wrapping_add(tr.pending());
                    tr.cur.left = 0;
                    tr.next = tr.n;
                }
                self.stats.lost = self.stats.lost.wrapping_add(n);
                break;
            };
            pushed = pushed.wrapping_add(n);
        }
        // ARMv6-M (the G0's Cortex-M0+, no divide instruction): every
        // track, not only the live ones: the tracks past `live` are idle
        // (`rebuild` leaves them so and `stage` never reaches them), and a
        // loop of the array's fixed length needs no division for its trip
        // count (the live slice's did, `__aeabi_uidiv`,
        // `fw/check-tick-code.sh`); the limits count it
        // ([`group_extra`]). Elsewhere (the H7, the host) the live tracks
        // only, as the cost model counts. `target_has_atomic = "32"` is
        // the stable cfg that tells ARMv6-M from ARMv7-M.
        if cfg!(all(target_arch = "arm", not(target_has_atomic = "32"))) {
            for tr in &mut self.tracks {
                tr.n = 0;
                tr.next = 0;
            }
        } else {
            for tr in self.live_tracks_mut() {
                tr.n = 0;
                tr.next = 0;
            }
        }
        self.staged = 0;
        self.stats.events_max = self.stats.events_max.max(pushed);
        self.stats.ring_max = self.stats.ring_max.max(ring.len());
        pushed != 0
    }

    /// Forget remembered instants too old to compare (a long idle).
    fn expire(&mut self, now: u32) {
        for tr in self.live_tracks_mut() {
            tr.has_last &= fresh(tr.last, now);
            tr.has_allowed &= fresh(tr.allowed, now);
        }
        self.has_due &= fresh(self.last_due, now);
        self.has_step &= fresh(self.last_step, now);
    }

    /// The live track whose next action comes first, and its earliest
    /// time (as `Merger::earliest`).
    #[inline(always)]
    fn earliest(&self, now: u32) -> Option<(usize, u32)> {
        let mut best: Option<(usize, u32)> = None;
        let mut best_d = i32::MAX;
        for (i, tr) in self.live_tracks().iter().enumerate() {
            if tr.cur.left == 0 {
                continue;
            }
            let key = if tr.cur.dir != tr.pin {
                let k = tr.cur.at.wrapping_sub(self.t.dir_setup);
                if tr.has_last {
                    later(
                        k,
                        tr.last
                            .wrapping_add(self.t.high)
                            .wrapping_add(self.t.dir_hold),
                    )
                } else {
                    k
                }
            } else if tr.has_allowed {
                later(tr.cur.at, tr.allowed)
            } else {
                tr.cur.at
            };
            let d = key.wrapping_sub(now) as i32;
            if d < best_d {
                best_d = d;
                best = Some((i, key));
            }
        }
        best
    }

    /// The order clamp: not before the last pushed event (counted).
    #[inline(always)]
    fn ordered(&mut self, t: u32) -> u32 {
        if self.has_due && (self.last_due.wrapping_sub(t) as i32) > 0 {
            self.stats.clamped = self.stats.clamped.wrapping_add(1);
            return self.last_due;
        }
        t
    }

    fn note_pushed(&mut self, due: u32, now: u32) {
        self.last_due = due;
        self.has_due = true;
        if (due.wrapping_sub(now) as i32) < 0 {
            self.stats.late_events = self.stats.late_events.wrapping_add(1);
        }
    }

    /// The direction change of live track `i`: one DIR event per item of
    /// its schedule's DIR list, all at the same due. The events pushed, or
    /// `None` when the ring filled (the board latches InternalError).
    fn push_dir<const N: usize>(
        &mut self,
        ring: &EventRing<N, W>,
        i: usize,
        key: u32,
        now: u32,
    ) -> Option<u32> {
        let due = self.ordered(key);
        let setup = self.t.dir_setup;
        let tr = self.tracks.get(i)?;
        let (slot, dir) = (usize::from(tr.slot), tr.cur.dir);
        let sch = self.table.slots.get(slot)?;
        let mut n = 0u32;
        for d in sch.dir_items() {
            let mut words = [0u32; W];
            if let Some(w) = words.first_mut() {
                *w = if dir > 0 { d.fwd } else { d.rev };
            }
            if !ring.push(&RingEvent {
                due,
                words,
                port: d.port,
                steps: 0,
            }) {
                if n != 0 {
                    // Part of the list is in the ring and will play: the
                    // ports no longer agree on one level, so DIR is
                    // unknown (the next entry writes every item first),
                    // and the pushed events count (K-810 review 1).
                    if let Some(tr) = self.tracks.get_mut(i) {
                        tr.pin = 0;
                    }
                    self.stats.dirs = self.stats.dirs.wrapping_add(n);
                    self.note_pushed(due, now);
                }
                return None;
            }
            n = n.wrapping_add(1);
        }
        let tr = self.tracks.get_mut(i)?;
        tr.pin = dir;
        let a = due.wrapping_add(setup);
        tr.allowed = if tr.has_allowed {
            later(tr.allowed, a)
        } else {
            a
        };
        tr.has_allowed = true;
        self.stats.dirs = self.stats.dirs.wrapping_add(n);
        self.note_pushed(due, now);
        Some(n)
    }

    /// One STEP event (as `Merger::push_step`): every live track due
    /// within the group window whose own earliest time has come, each
    /// with its schedule's STEP words (every member's bits).
    fn push_step<const N: usize>(
        &mut self,
        ring: &EventRing<N, W>,
        key: u32,
        group: u32,
        now: u32,
    ) -> bool {
        let mut due = self.ordered(key);
        if self.has_step {
            due = later(
                due,
                self.last_step
                    .wrapping_add(self.t.high)
                    .wrapping_add(self.t.low),
            );
        }
        let (mut words, mut n, mut mask) = ([0u32; W], 0u8, 0u32);
        let live = usize::from(self.live);
        let tracks = self.tracks.get(..live).unwrap_or(&[]);
        for (j, (tr, sw)) in tracks.iter().zip(&self.step_words).enumerate() {
            if tr.cur.left == 0 || tr.cur.dir != tr.pin {
                continue;
            }
            if tr.has_allowed && (tr.allowed.wrapping_sub(due) as i32) > 0 {
                continue;
            }
            if (tr.cur.at.wrapping_sub(due) as i32) > group as i32 {
                continue;
            }
            for (w, s) in words.iter_mut().zip(sw) {
                *w |= *s;
            }
            n = n.wrapping_add(1);
            mask |= 1 << j;
        }
        if n == 0 {
            return false;
        }
        if !ring.push(&RingEvent {
            due,
            words,
            port: STEP_EVENT,
            steps: n,
        }) {
            return false;
        }
        let mp = self.t.min_period;
        let tracks = self.tracks.get_mut(..live).unwrap_or(&mut []);
        for (j, tr) in tracks.iter_mut().enumerate() {
            if mask & (1 << j) == 0 {
                continue;
            }
            tr.last = due;
            tr.has_last = true;
            tr.allowed = due.wrapping_add(mp);
            tr.has_allowed = true;
            if (due.wrapping_sub(tr.cur.end) as i32) > 0 {
                self.stats.late_steps = self.stats.late_steps.wrapping_add(1);
            }
            tr.advance();
        }
        self.last_step = due;
        self.has_step = true;
        self.stats.events = self.stats.events.wrapping_add(1);
        self.stats.steps = self.stats.steps.wrapping_add(u32::from(n));
        self.note_pushed(due, now);
        true
    }

    /// Lock-out, as `Merger::clear`: forget the staged entries; returns
    /// the schedule steps forgotten (each applies to every member of a
    /// joined group). DIR unknown afterwards on every live track.
    pub fn clear(&mut self) -> u32 {
        let mut n = 0u32;
        for tr in self.live_tracks_mut() {
            n = n.wrapping_add(tr.pending());
            tr.cur.left = 0;
            tr.n = 0;
            tr.next = 0;
            tr.pin = 0;
        }
        self.staged = 0;
        n
    }

    // -------------------------------------------------------- rewrites

    /// The live track of slot `m`, if any.
    fn track_at(&self, m: usize) -> Option<&Track> {
        match self.track_of.get(m) {
            Some(&k) if k != NO_TRACK => self.tracks.get(usize::from(k)),
            _ => None,
        }
    }

    /// Every live track of the motors of `mask` is idle.
    fn idle(&self, mask: u8) -> bool {
        (0..M).all(|m| mask & (1 << m) == 0 || self.track_at(m).is_none_or(Track::idle))
    }

    /// The DIR list group `g` would have joined with `invert`: no word
    /// sets and resets one pin (on STM32 BSRR the set wins, so a member
    /// sharing a DIR pin with an inverted one would turn the wrong way).
    fn dirs_sound(&self, g: u8, invert: u8) -> bool {
        let mut s = Schedule::<M, W>::EMPTY;
        for (m, b) in self.bits.iter().enumerate() {
            if g & (1 << m) != 0 {
                s.add_dir(*b, invert & (1 << m) != 0);
            }
        }
        s.dir_items()
            .iter()
            .all(|d| d.fwd & (d.fwd >> 16) == 0 && d.rev & (d.rev >> 16) == 0)
    }

    /// Join group `group` with the members of `invert` inverted relative
    /// to the leader. The leader's track: DIR unknown (the group's first
    /// entry writes every DIR item), last step and earliest next step the
    /// latest of the members' (valid if any member's is). Joining a joined
    /// group with the same mask changes nothing; with another mask
    /// [`RewriteError::Mismatch`]. [`RewriteError::BadInvert`] for a mask
    /// with the leader's bit or a bit outside the group (a host sending
    /// absolute `invert-direction` bits instead of bits relative to the
    /// leader), or one that would set and reset one DIR pin (two members
    /// on one DIR pin, one inverted relative to the other). Every member's
    /// track must be idle ([`RewriteError::Busy`]). A refusal changes
    /// nothing.
    pub fn join(&mut self, group: usize, invert: u8) -> Result<(), RewriteError> {
        let g = match self.groups.get(group) {
            Some(&g) if g != 0 && group < MAX_MOTOR_GROUPS => g,
            _ => return Err(RewriteError::NoSuchGroup),
        };
        let bit = 1u8 << group;
        if invert & !(g & g.wrapping_sub(1)) != 0 || !self.dirs_sound(g, invert) {
            return Err(RewriteError::BadInvert);
        }
        if self.joined & bit != 0 {
            return if self.invert & g == invert {
                Ok(())
            } else {
                Err(RewriteError::Mismatch)
            };
        }
        if !self.idle(g) {
            return Err(RewriteError::Busy);
        }
        // The latest of the members' instants (the group is split: each
        // member has its own track).
        let mut h = Track::IDLE;
        for m in 0..M {
            if g & (1 << m) == 0 {
                continue;
            }
            let Some(tr) = self.track_at(m) else { continue };
            if tr.has_last {
                h.last = if h.has_last {
                    later(h.last, tr.last)
                } else {
                    tr.last
                };
                h.has_last = true;
            }
            if tr.has_allowed {
                h.allowed = if h.has_allowed {
                    later(h.allowed, tr.allowed)
                } else {
                    tr.allowed
                };
                h.has_allowed = true;
            }
        }
        self.rebuild(self.joined | bit, (self.invert & !g) | invert, g, h);
        Ok(())
    }

    /// Split group `group`: every member's track DIR unknown, its last
    /// step and earliest next step copied from the group's track (a
    /// member's first reversal waits `high + dir_hold` after the group's
    /// last step). Splitting a split group changes nothing. The group's
    /// track must be idle ([`RewriteError::Busy`]). A refusal changes
    /// nothing.
    pub fn split(&mut self, group: usize) -> Result<(), RewriteError> {
        let g = match self.groups.get(group) {
            Some(&g) if g != 0 && group < MAX_MOTOR_GROUPS => g,
            _ => return Err(RewriteError::NoSuchGroup),
        };
        let bit = 1u8 << group;
        if self.joined & bit == 0 {
            return Ok(());
        }
        if !self.idle(g) {
            return Err(RewriteError::Busy);
        }
        let mut h = Track::IDLE;
        if let Some(tr) = self.track_at(g.trailing_zeros() as usize) {
            h.last = tr.last;
            h.has_last = tr.has_last;
            h.allowed = tr.allowed;
            h.has_allowed = tr.has_allowed;
        }
        self.rebuild(self.joined & !bit, self.invert & !g, g, h);
        Ok(())
    }

    /// Install the grouping `joined` / `invert`: the table, and the live
    /// tracks in slot order, every slot of `changed` (the group switched)
    /// with `handover`'s instants and DIR unknown, every other live track
    /// carried over unchanged (it was live before).
    fn rebuild(&mut self, joined: u8, invert: u8, changed: u8, handover: Track) {
        let table = ScheduleTable::grouped(
            &self.bits,
            &self.motor_step,
            self.driven,
            &self.groups,
            joined,
            invert,
        );
        let live = live_slots(self.driven, &self.groups, joined);
        let mut tracks = [Track::IDLE; M];
        let mut track_of = [NO_TRACK; M];
        let mut step_words = [[0u32; W]; M];
        let mut k = 0usize;
        for m in 0..M {
            if live & (1 << m) == 0 {
                continue;
            }
            let tr = if changed & (1 << m) != 0 {
                handover
            } else {
                self.track_at(m).copied().unwrap_or(Track::IDLE)
            };
            let (Some(t), Some(o), Some(w), Some(s)) = (
                tracks.get_mut(k),
                track_of.get_mut(m),
                step_words.get_mut(k),
                table.slots.get(m),
            ) else {
                continue;
            };
            *t = Track {
                slot: m as u8,
                pin: if changed & (1 << m) != 0 { 0 } else { tr.pin },
                ..tr
            };
            *o = k as u8;
            *w = s.step;
            k = k.wrapping_add(1);
        }
        self.table = table;
        self.tracks = tracks;
        self.track_of = track_of;
        self.step_words = step_words;
        self.live = k as u8;
        self.joined = joined;
        self.invert = invert;
    }
}

#[cfg(test)]
#[path = "motor_group_tests.rs"]
mod tests;
