// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `burst_group`: the fan-out played through the real
//! `StepBuffer` and `emit` on a simulated board with the SV08 main
//! board's shape (six motors, STEP on four ports, the Z group's members on
//! three of them), every member's STEP edges, direction and DIR setup and
//! hold checked on the pins; join and split between bursts; the refusals;
//! the limit tables pinned.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use super::*;
use crate::motor_group::groups_valid;
use crate::step::{
    BurstChip, DIR_SETUP_NS, F1_BURST_COST, G0_BURST_COST, H7_SLOT_COST, StepBuffer, StepIo,
    StepPin, StepTiming, emit, max_steps_per_tick,
};
use core::cell::RefCell;

const M: usize = 6;
const P: usize = 4;
const TICK_HZ: u64 = 8_000_000;
/// The Z group of the SV08 main board: Z1, Z2, Z3, Z4 (motors 2 to 5).
const Z: u8 = 0b11_1100;
const GROUPS: [u8; 4] = [Z, 0, 0, 0];

/// The SV08 main board's STEP pins as indices into its STEP port list
/// (E, B, D, C): X PE2, Y PB8, Z1 PD3, Z2 PD7, Z3 PC0, Z4 PD11.
fn sv08_pins() -> [StepPin; M] {
    let p = |port: u8, pin: u8| StepPin {
        port,
        pin,
        active_low: false,
    };
    [p(0, 2), p(1, 8), p(2, 3), p(2, 7), p(3, 0), p(2, 11)]
}

/// A board for `emit`: a nanosecond clock advanced by every counter read
/// and store, `P` STEP ports, every STEP edge and DIR store logged.
struct Board {
    ns: u64,
    odr: [u16; P],
    /// (time, port, pin, new level)
    edges: Vec<(u64, usize, u8, bool)>,
    /// (time, motor, forward)
    dirs: Vec<(u64, usize, bool)>,
}

struct Io(RefCell<Board>);

impl StepIo for Io {
    fn now(&self) -> u32 {
        let mut b = self.0.borrow_mut();
        let v = (b.ns * TICK_HZ / 1_000_000_000) as u32;
        b.ns += 40;
        v
    }
    fn write_port(&mut self, index: usize, word: u32) {
        let mut b = self.0.borrow_mut();
        b.ns += 10;
        let old = b.odr[index];
        let new = (old | (word & 0xFFFF) as u16) & !((word >> 16) as u16);
        for pin in 0..16u8 {
            if (old ^ new) & (1 << pin) != 0 {
                let t = b.ns;
                b.edges.push((t, index, pin, new & (1 << pin) != 0));
            }
        }
        b.odr[index] = new;
    }
    fn settle(&mut self, _index: usize) {}
    fn set_dir(&mut self, motor: usize, forward: bool) {
        let mut b = self.0.borrow_mut();
        b.ns += 10;
        let t = b.ns;
        b.dirs.push((t, motor, forward));
    }
}

/// The burst side of a board: the buffer, the grouping, each motor's DIR
/// as driven, as `BoardHal` holds them.
struct Out {
    io: Io,
    pending: StepBuffer<M>,
    groups: BurstGroups,
    forward: [Option<bool>; M],
}

impl Out {
    fn new() -> Self {
        Self {
            io: Io(RefCell::new(Board {
                ns: 1_000_003,
                odr: [0; P],
                edges: Vec::new(),
                dirs: Vec::new(),
            })),
            pending: StepBuffer::new(),
            groups: BurstGroups::new(GROUPS, sv08_limits()),
            forward: [None; M],
        }
    }

    fn emit_one(&mut self, mut p: [i32; M]) {
        self.groups.fan_out(&mut p);
        emit::<M, P, _>(
            &mut self.io,
            &sv08_pins(),
            &mut p,
            &mut self.forward,
            StepTiming::for_tick(TICK_HZ as u32),
        );
    }

    /// One poll: fw-core's samples (a joined member gets none), then the
    /// flush, as `BoardHal::step` and `flush_steps`.
    fn poll(&mut self, samples: &[(usize, i32)]) {
        for &(m, s) in samples {
            if let Some(old) = self.pending.push(m, s) {
                self.emit_one(old);
            }
        }
        while let Some(p) = self.pending.take() {
            self.emit_one(p);
        }
        // A tick later.
        self.io.0.borrow_mut().ns += 100_000;
    }

    fn idle(&self) -> bool {
        self.pending == StepBuffer::new()
    }
}

/// Per motor, from the pins: the signed steps (each rising edge counted
/// with the DIR the motor had at that edge), and the pulse and DIR rules
/// (high and low at least their waits, every DIR store at least the DIR
/// setup before the motor's next rising edge and at least the low time
/// after its last falling edge).
fn played(b: &Board) -> [i64; M] {
    let t = StepTiming::for_tick(TICK_HZ as u32);
    let min_ns = |ticks: u32| u64::from(ticks - 1) * 1_000_000_000 / TICK_HZ;
    let mut out = [0i64; M];
    for (m, p) in sv08_pins().iter().enumerate() {
        let e: Vec<_> = b
            .edges
            .iter()
            .filter(|x| x.1 == usize::from(p.port) && x.2 == p.pin)
            .collect();
        for w in e.windows(2) {
            let need = if w[0].3 {
                min_ns(t.high_ticks)
            } else {
                min_ns(t.low_ticks)
            };
            assert!(w[1].0 - w[0].0 >= need.max(250), "motor {m}: pulse rule");
        }
        let dirs: Vec<_> = b.dirs.iter().filter(|d| d.1 == m).collect();
        for d in &dirs {
            if let Some(next) = e.iter().find(|x| x.0 > d.0 && x.3) {
                assert!(
                    next.0 - d.0 >= u64::from(DIR_SETUP_NS),
                    "motor {m}: DIR setup {} ns",
                    next.0 - d.0
                );
            }
            if let Some(last) = e.iter().rev().find(|x| x.0 < d.0 && !x.3) {
                assert!(
                    d.0 - last.0 >= min_ns(t.low_ticks).max(250),
                    "motor {m}: DIR hold {} ns",
                    d.0 - last.0
                );
            }
        }
        for x in e.iter().filter(|x| x.3) {
            let fwd = dirs
                .iter()
                .rev()
                .find(|d| d.0 < x.0)
                .map(|d| d.2)
                .expect("DIR written before the first step");
            out[m] += if fwd { 1 } else { -1 };
        }
    }
    out
}

fn sv08_limits() -> [u8; GROUPINGS] {
    burst_grouping_limits(
        BurstModel::Cost(F1_BURST_COST.at_ports(4)),
        0b11_1111,
        &GROUPS,
    )
}

/// The SV08 main board on burst, every motor driven, Z joined with Z3
/// inverted relative to Z1: the members step on the leader's samples
/// (Z3 the other way), with every DIR rule on their own pins, through
/// catch-up ticks that merge and reverse; X and Y step on their own. A
/// split between ticks: each member then follows its own samples; a
/// join again with no inversion.
#[test]
fn members_step_with_the_leader_on_every_pin() {
    let mut o = Out::new();
    let mut want = [0i64; M];
    let apply = |want: &mut [i64; M], samples: &[(usize, i32)], inv: u8, joined: bool| {
        for &(m, s) in samples {
            want[m] += i64::from(s);
            if joined && m == 2 {
                for f in 3..6 {
                    want[f] += if inv & (1 << f) != 0 {
                        -i64::from(s)
                    } else {
                        i64::from(s)
                    };
                }
            }
        }
    };
    // Split (boot): every motor its own samples, the members apart.
    let split_moves: [&[(usize, i32)]; 3] = [
        &[(2, 3), (3, -2), (4, 1), (5, 2)],
        &[(0, 2), (2, -1), (3, 2), (4, -1), (5, 1)],
        &[(3, 1), (5, -3)],
    ];
    for s in split_moves {
        o.poll(s);
        apply(&mut want, s, 0, false);
    }
    assert_eq!(played(&o.io.0.borrow()), want);
    // Join with Z3 (motor 4) inverted: every member's DIR is its own
    // until the first group burst writes the leader's direction to each.
    assert!(o.idle());
    assert_eq!(
        o.groups.switch(0, Some(1 << 4), o.idle()),
        Ok(sv08_limits()[1])
    );
    let joined_moves: [&[(usize, i32)]; 6] = [
        &[(0, 1), (1, -1), (2, 2)],
        // A catch-up tick: two samples of the leader in one direction.
        &[(2, 2), (2, 1), (0, 1), (0, 1)],
        // A reversal inside a catch-up tick: two bursts.
        &[(2, 2), (2, -2), (1, 1)],
        &[(2, -1)],
        // Three directions in one poll (the buffer flushes the first).
        &[(2, 1), (2, -1), (2, 1)],
        &[(1, 2), (2, -2)],
    ];
    for s in joined_moves {
        o.poll(s);
        apply(&mut want, s, 1 << 4, true);
    }
    assert_eq!(played(&o.io.0.borrow()), want);
    // Split, members on their own (opposite directions), join again with
    // no inversion: Z3's DIR is rewritten by its next burst.
    assert_eq!(o.groups.switch(0, None, o.idle()), Ok(sv08_limits()[0]));
    for s in [&[(2, 1), (3, -1), (4, 2), (5, -2)][..], &[(4, -1)][..]] {
        o.poll(s);
        apply(&mut want, s, 0, false);
    }
    assert_eq!(o.groups.switch(0, Some(0), o.idle()), Ok(sv08_limits()[1]));
    for s in [&[(2, 3)][..], &[(2, -3), (0, 1)][..]] {
        o.poll(s);
        apply(&mut want, s, 0, true);
    }
    assert_eq!(played(&o.io.0.borrow()), want);
}

/// Seeded sequences of joins (random inversion masks), splits and
/// catch-up polls on the SV08 shape: every motor's pins match the steps
/// the host derives (leader plus its offset, the inverted members the
/// other way) and every pulse and DIR rule holds.
#[test]
fn random_joins_splits_and_polls_keep_every_member() {
    for seed in 1..=12u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rnd = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let mut o = Out::new();
        let mut want = [0i64; M];
        for _ in 0..60 {
            if rnd(5) == 0 {
                let join = rnd(2) == 0;
                let inv = (rnd(8) as u8) << 3; // members 3, 4, 5
                let mismatch = join && o.groups.joined() & 1 != 0 && o.groups.invert() != inv;
                let r = o.groups.switch(0, join.then_some(inv), o.idle());
                if mismatch {
                    assert_eq!(r, Err(MotorGroupError::Mismatch));
                } else {
                    assert!(r.is_ok());
                    assert_eq!(o.groups.joined() & 1 != 0, join);
                }
                continue;
            }
            let joined = o.groups.joined() & 1 != 0;
            let inv = o.groups.invert();
            let mut samples = Vec::new();
            for m in 0..M {
                if joined && m > 2 {
                    continue; // fw-core hands a joined member nothing
                }
                for _ in 0..=rnd(2) {
                    let s = rnd(9) as i32 - 4;
                    if s != 0 {
                        samples.push((m, s));
                    }
                }
            }
            o.poll(&samples);
            for &(m, s) in &samples {
                want[m] += i64::from(s);
                if joined && m == 2 {
                    for f in 3..6 {
                        let s = i64::from(s);
                        want[f] += if inv & (1 << f) != 0 { -s } else { s };
                    }
                }
            }
        }
        assert_eq!(played(&o.io.0.borrow()), want, "seed {seed}");
    }
}

/// Refusals change nothing; repeats answer as they stand; the limit in
/// force follows the grouping.
#[test]
fn switch_refusals_and_repeats() {
    let l = sv08_limits();
    let mut g = BurstGroups::new(GROUPS, l);
    let before = g;
    assert_eq!(g.limit(), l[0]);
    for (group, join, idle, e) in [
        (1, Some(0), true, MotorGroupError::NoSuchGroup),
        (4, None, true, MotorGroupError::NoSuchGroup),
        (255, Some(0), true, MotorGroupError::NoSuchGroup),
        // The leader's bit, a motor outside the group.
        (0, Some(1 << 2), true, MotorGroupError::BadInvert),
        (0, Some(1 << 1), true, MotorGroupError::BadInvert),
        (0, Some(1 << 6), true, MotorGroupError::BadInvert),
        // Something buffered.
        (0, Some(0), false, MotorGroupError::Busy),
    ] {
        assert_eq!(g.switch(group, join, idle), Err(e), "{group} {join:?}");
        assert_eq!(g, before);
    }
    // A split of a split group: as it stands, even with steps buffered.
    assert_eq!(g.switch(0, None, false), Ok(l[0]));
    assert_eq!(g.switch(0, Some(1 << 3), true), Ok(l[1]));
    assert_eq!((g.joined(), g.invert(), g.limit()), (1, 1 << 3, l[1]));
    let joined = g;
    assert_eq!(g.switch(0, Some(1 << 3), false), Ok(l[1]), "repeat");
    assert_eq!(
        g.switch(0, Some(1 << 4), true),
        Err(MotorGroupError::Mismatch)
    );
    assert_eq!(g.switch(0, None, false), Err(MotorGroupError::Busy));
    assert_eq!(g, joined);
    assert_eq!(g.switch(0, None, true), Ok(l[0]));
    assert_eq!((g.joined(), g.invert(), g.limit()), (0, 0, l[0]));
    // Bits past the table are ignored.
    assert_eq!(g.grouping_limit(0x11), l[1]);
}

/// The fan-out touches only the members of joined groups: a split group
/// and the other motors keep their counts, a member's own count is
/// replaced, a leader at `i32::MIN` saturates, a group naming motors past
/// the buffer is cut at the buffer.
#[test]
fn fan_out_touches_only_joined_members() {
    let mut g = BurstGroups::new([0b0000_0011, 0b0011_0100, 0, 0], [5; GROUPINGS]);
    let p0 = [7, -3, 2, 9, -4, 1];
    let mut p = p0;
    g.fan_out(&mut p);
    assert_eq!(p, p0, "every group split");
    g.switch(1, Some(0b0010_0000), true).unwrap();
    let mut p = p0;
    g.fan_out(&mut p);
    assert_eq!(p, [7, -3, 2, 9, 2, -2]);
    g.switch(0, Some(0b10), true).unwrap();
    let mut p = p0;
    g.fan_out(&mut p);
    assert_eq!(p, [7, -7, 2, 9, 2, -2]);
    let mut p = [i32::MIN, 0, 0, 0, 0, 0];
    g.fan_out(&mut p);
    assert_eq!(p[1], i32::MAX);
    // A group reaching past a short buffer.
    let mut short = [3, 0, 4];
    g.fan_out(&mut short);
    assert_eq!(short, [3, -3, 4]);
    let mut g = BurstGroups::new([0b1100_0000, 0, 0, 0], [1; GROUPINGS]);
    g.switch(0, Some(0b1000_0000), true).unwrap();
    let mut short = [1, 2, 3];
    g.fan_out(&mut short);
    assert_eq!(short, [1, 2, 3]);
}

/// The limit tables (ESTIMATES, the burst cost models' terms): the SV08
/// main board's six motors on four STEP ports, Z joined and split; a G0
/// with four motors, two grouped; the H7 and F4 tables flat. Every
/// grouping of every shape is at least the split limit (a join never
/// lowers it), and with every motor its own schedule the grouped model is
/// the plain one.
#[test]
fn limit_tables_pinned() {
    let sv08 = sv08_limits();
    // Split: six schedules (the plain image's limit); joined: X, Y and Z.
    assert_eq!(
        sv08[0] as u32,
        max_steps_per_tick(BurstChip::F1, 4, 6).unwrap()
    );
    assert_eq!((sv08[0], sv08[1]), (2, 8));
    assert!(sv08[2..].iter().step_by(2).all(|&l| l == sv08[0]));
    assert!(sv08[1..].iter().step_by(2).all(|&l| l == sv08[1]));
    // The joined tick at the limit and one above (device ticks).
    let c = F1_BURST_COST.at_ports(4);
    assert!(c.grouped_tick_cost(3, 6, 8) <= c.advertised_budget());
    assert!(c.grouped_worst_catch_up_cost(3, 6, 8) <= c.catch_up_budget());
    assert!(
        c.grouped_tick_cost(3, 6, 9) > c.advertised_budget()
            || c.grouped_worst_catch_up_cost(3, 6, 9) > c.catch_up_budget()
    );
    // A G0 on one port, four motors, X+Y and Z+E pairs.
    let g0 = burst_grouping_limits(
        BurstModel::Cost(G0_BURST_COST.at_ports(1)),
        0b1111,
        &[0b0011, 0b1100, 0, 0],
    );
    assert_eq!(&g0[..4], &[12, 23, 23, 25]);
    // H7 burst: the slot loop decides, whatever the grouping.
    let h7 = burst_grouping_limits(
        BurstModel::Slot(H7_SLOT_COST.limit(3)),
        0b1_1111,
        &[0b1_1100, 0, 0, 0],
    );
    assert_eq!(h7, [17; GROUPINGS]);
    for chip in [G0_BURST_COST, F1_BURST_COST] {
        for ports in 1..=5 {
            let c = chip.at_ports(ports);
            for d in 0..=8u32 {
                assert_eq!(c.grouped_advertised(d, d), c.advertised(d));
                for s in 1..=d {
                    assert!(c.grouped_advertised(s, d) >= c.advertised(d), "{s} {d}");
                    if s > 1 {
                        assert!(c.grouped_advertised(s - 1, d) >= c.grouped_advertised(s, d));
                    }
                }
            }
        }
    }
    // Every grouping table: a join never lowers the limit.
    for groups in [
        [Z, 0, 0, 0],
        [0b11, 0b1100, 0b11_0000, 0],
        [0b111, 0, 0b11_1000, 0],
    ] {
        assert!(groups_valid(8, 0b11_1111, &groups));
        let t = burst_grouping_limits(
            BurstModel::Cost(F1_BURST_COST.at_ports(4)),
            0b11_1111,
            &groups,
        );
        for j in 0..GROUPINGS {
            for g in 0..MAX_MOTOR_GROUPS {
                assert!(t[j | (1 << g)] >= t[j], "{groups:?} {j} {g}");
            }
        }
    }
}
