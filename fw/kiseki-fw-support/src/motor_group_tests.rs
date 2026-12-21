// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of `motor_group` (`docs/proposals/motor-groups-proposal.md` section 9,
//! slice 1): `GroupMerger` with every group split against `Merger`
//! (identical ring events and statistics), the schedule table, the track
//! handover at join and split played on the pins (merger, ring and
//! `RingPlayer` on a test `StepIo`, every write decoded per member), the
//! rewrite refusals, the idle expiry, the limit table pinned.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation
)]

use super::*;
use crate::step_event_ring::{
    F1_RING, F4_RING, G0_RING, H7_RING, H7_RING_PERIOD, Merger, RING_EVENTS, RingPlayer, f1_ring,
    f4_ring, g0_ring, g0_ring_with, h7_ring, h7_ring_with,
};
use crate::step_interval::{CHORD_BITS, LEAD_TICKS, STATS_FULL, SharedPlayStats, StepIo};
extern crate std;
use core::cell::Cell;
use std::boxed::Box;
use std::vec::Vec;

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

const H7: RingTiming = RingTiming::for_h7(8_000_000);
const G0: RingTiming = RingTiming::for_tick(8_000_000);
const H7T: u32 = H7_RING_PERIOD;
const G0T: u32 = crate::step_interval::G0_RING_PERIOD;
const ONE: i64 = 1 << CHORD_BITS;

/// One sample from Q.24 position `p` moving `d1`: (whole steps, chord,
/// new position).
fn chord(p: i64, d1: i32) -> (i32, Chord, i64) {
    let q = p + i64::from(d1);
    let steps = (q.div_euclid(ONE) - p.div_euclid(ONE)) as i32;
    (
        steps,
        Chord {
            frac: p.rem_euclid(ONE) as u32,
            d1,
        },
        q,
    )
}

// ------------------------------------------------------------ maps

/// `"PE1"` -> (port index A = 0, pin).
fn pin(name: &str) -> (u8, u32) {
    let b = name.as_bytes();
    (b[1] - b'A', name[2..].parse().unwrap())
}

/// A pin map of `M` motors on `P` STEP ports: each motor's DIR words, its
/// STEP set word per port and its own STEP pin (port index, bit).
#[derive(Clone, Copy, Debug)]
struct Map<const M: usize, const P: usize> {
    bits: [MotorBits; M],
    step: [[u32; P]; M],
    pins: [(usize, u32); M],
}

/// The map of a board's motors (STEP, DIR pin names), STEP and DIR ports
/// ascending (as `tables::step_ports` and `tables::precise_ring_bits`).
fn map_of<const M: usize, const P: usize>(motors: [(&str, &str); M]) -> Map<M, P> {
    let mut sp: Vec<u8> = motors.iter().map(|m| pin(m.0).0).collect();
    sp.sort_unstable();
    sp.dedup();
    assert_eq!(sp.len(), P, "STEP ports");
    let mut dp: Vec<u8> = motors.iter().map(|m| pin(m.1).0).collect();
    dp.sort_unstable();
    dp.dedup();
    let idx = |v: &[u8], p: u8| v.iter().position(|x| *x == p).unwrap();
    let mut map = Map {
        bits: [MotorBits::default(); M],
        step: [[0u32; P]; M],
        pins: [(0, 0); M],
    };
    for (m, (s, d)) in motors.iter().enumerate() {
        let (s, d) = (pin(s), pin(d));
        let k = idx(&sp, s.0);
        map.step[m][k] |= 1 << s.1;
        map.pins[m] = (k, 1 << s.1);
        map.bits[m] = MotorBits {
            step: 1 << s.1,
            dir_port: idx(&dp, d.0) as u8,
            dir_fwd: 1 << d.1,
            dir_rev: 1 << (d.1 + 16),
        };
    }
    map
}

/// The G0 shape: four motors on one STEP port, DIR on two ports.
fn g0_map() -> Map<4, 1> {
    let bits: [MotorBits; 4] = core::array::from_fn(|m| MotorBits {
        step: 1 << m,
        dir_port: (m & 1) as u8,
        dir_fwd: 1 << (8 + m),
        dir_rev: 1 << (24 + m),
    });
    Map {
        bits,
        step: bits.map(|b| [b.step]),
        pins: bits.map(|b| (0, b.step)),
    }
}

/// The Sovol Zero main board (STEP ports A, D, E; X's DIR on another port).
const ZERO: [(&str, &str); 3] = [("PE1", "PD7"), ("PD3", "PD2"), ("PA5", "PA4")];
/// The Manta M8P V2.0's eight sockets (STEP ports B, C, D, E, G).
const MANTA: [(&str, &str); 8] = [
    ("PE6", "PE5"),
    ("PE2", "PE1"),
    ("PB8", "PB7"),
    ("PB4", "PB3"),
    ("PG13", "PG12"),
    ("PG9", "PD7"),
    ("PD4", "PD3"),
    ("PC7", "PC8"),
];
/// bigfoot's main board: belts on M1, M2 (port E), Z on M3, M4 (port B),
/// M5 (port G); STEP and DIR ports B, E, G.
const BIGFOOT: [(&str, &str); 5] = [
    ("PE6", "PE5"),
    ("PE2", "PE1"),
    ("PB8", "PB7"),
    ("PB4", "PB3"),
    ("PG13", "PG12"),
];
/// bigfoot's Z group (M3, M4, M5).
const BIGFOOT_Z: u8 = 0b1_1100;

/// A group's members other than its leader: the bits a join's inversion
/// mask may have.
fn members(g: u8) -> u8 {
    g & g.wrapping_sub(1)
}

// ------------------------------------------------------------ table

/// Split: every motor its own bits, the values `Merger` is built with;
/// joined with one inverted member on another DIR port: the leader holds
/// every STEP bit per port and one DIR item per DIR port, the inverted
/// member's words swapped, the other members' slots empty. bigfoot's map.
#[test]
fn schedule_table_split_and_joined() {
    let map: Map<5, 3> = map_of(BIGFOOT);
    let split = ScheduleTable::split(&map.bits, &map.step, 0b1_1111);
    for m in 0..5 {
        let s = split.slots[m];
        assert_eq!(s.step, map.step[m]);
        let b = map.bits[m];
        assert_eq!(
            s.dir_items(),
            &[DirItem {
                port: b.dir_port,
                fwd: b.dir_fwd,
                rev: b.dir_rev
            }]
        );
    }
    // Not driven: empty.
    let part = ScheduleTable::split(&map.bits, &map.step, 0b0_0011);
    assert_eq!(part.slots[2].n_dirs, 0);
    assert_eq!(part.slots[2].step, [0; 3]);

    let groups = [BIGFOOT_Z, 0, 0, 0];
    // M5 (slot 4, port G) inverted; the leader's bit (slot 2) and a bit
    // outside the group are not read.
    let j = ScheduleTable::grouped(&map.bits, &map.step, 0b1_1111, &groups, 1, 0b101_0100);
    // STEP ports ascending: B 0, E 1, G 2.
    assert_eq!(j.slots[2].step, [(1 << 8) | (1 << 4), 0, 1 << 13]);
    assert_eq!(j.slots[3], Schedule::EMPTY);
    assert_eq!(j.slots[4], Schedule::EMPTY);
    // DIR ports ascending: B 0, E 1, G 2.
    assert_eq!(
        j.slots[2].dir_items(),
        &[
            DirItem {
                port: 0,
                fwd: (1 << 7) | (1 << 3),
                rev: (1 << 23) | (1 << 19)
            },
            DirItem {
                port: 2,
                fwd: 1 << 28,
                rev: 1 << 12
            },
        ]
    );
    // The belts untouched.
    assert_eq!(j.slots[0], split.slots[0]);
    assert_eq!(j.slots[1], split.slots[1]);
    assert_eq!(live_slots(0b1_1111, &groups, 1), 0b0_0111);
    assert_eq!(schedules(0b1_1111, &groups, 1), 3);
    assert_eq!(schedules(0b1_1111, &groups, 0), 5);
}

#[test]
fn groups_are_validated() {
    assert!(groups_valid(8, 0xFF, &[0b11, 0b1100, 0xF0, 0]));
    assert!(!groups_valid(8, 0xFF, &[0b11, 0b110, 0, 0]), "overlap");
    assert!(!groups_valid(4, 0b1111, &[0b1_0001, 0, 0, 0]), "beyond M");
    assert!(!groups_valid(4, 0b1_1111, &[0, 0, 0, 0]), "driven beyond M");
    assert!(!groups_valid(8, 0b0111, &[0b1100, 0, 0, 0]), "not driven");
    assert!(!groups_valid(9, 0, &[0; 4]));
    let map: Map<5, 3> = map_of(BIGFOOT);
    assert!(
        GroupMerger::with_ports(
            map.bits,
            map.step,
            0b1_1111,
            [0b11, 0b110, 0, 0],
            H7T,
            H7,
            14
        )
        .is_none()
    );
}

// ------------------------------------------------------------ differential

/// Drain `ring` into a list (no player: the events as pushed).
fn drain<const N: usize, const W: usize>(ring: &EventRing<N, W>) -> Vec<RingEvent<W>> {
    let mut v = Vec::new();
    while let Some(e) = ring.peek() {
        v.push(e);
        ring.pop();
    }
    v
}

/// `Merger` and an all-split `GroupMerger` of the same shape fed the same
/// random samples (zero to three per motor and tick, speeds to 30 steps
/// per tick, odd window starts, long idles across the wrap and the
/// expiry window, lock-outs): identical return values, ring events and
/// statistics at every tick.
fn differential<const M: usize, const W: usize, const N: usize>(
    map: Map<M, W>,
    driven: u8,
    groups: [u8; MAX_MOTOR_GROUPS],
    t: RingTiming,
    period: u32,
    budget: u32,
    seed: u64,
    ticks: u32,
) -> u32 {
    let mut a = Merger::with_ports(map.bits, map.step, period, t, budget).unwrap();
    let mut b =
        GroupMerger::with_ports(map.bits, map.step, driven, groups, period, t, budget).unwrap();
    let ra = Box::new(EventRing::<N, W>::new());
    let rb = Box::new(EventRing::<N, W>::new());
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut now = rng(&mut s) as u32;
    let mut p: Vec<i64> = (0..M).map(|_| (rng(&mut s) % (1 << 40)) as i64).collect();
    let mut events = 0u32;
    for _ in 0..ticks {
        let r = rng(&mut s);
        match r % 64 {
            0 => now = now.wrapping_add(rng(&mut s) as u32),
            1 => now = now.wrapping_add((1 << 30) + (rng(&mut s) % (1 << 20)) as u32),
            2 => {
                assert_eq!(a.clear(), b.clear());
                let (da, db) = (drain(&*ra), drain(&*rb));
                assert_eq!(da, db);
            }
            _ => now = now.wrapping_add(period),
        }
        for m in 0..M {
            if driven & (1 << m) == 0 {
                continue;
            }
            let k = match rng(&mut s) % 16 {
                0..=4 => 0,
                5..=13 => 1,
                14 => 2,
                _ => 3,
            };
            for i in 0..k {
                let v = (rng(&mut s) % 61) as i64 - 30;
                let d1 = (v * ONE + (rng(&mut s) % ONE as u64) as i64) as i32;
                let (steps, c, q) = chord(p[m], d1);
                p[m] = q;
                let jitter = (rng(&mut s) % u64::from(period)) as u32;
                let at = now
                    .wrapping_add(LEAD_TICKS * period)
                    .wrapping_add(i * period)
                    .wrapping_add(jitter)
                    .wrapping_sub(period / 2);
                a.stage(m, steps, c, at);
                b.stage(m, steps, c, at);
            }
        }
        assert_eq!(a.tick_end(&*ra, now), b.tick_end(&*rb, now));
        let (ea, eb) = (drain(&*ra), drain(&*rb));
        assert_eq!(ea, eb, "seed {seed}");
        assert_eq!(a.stats, b.stats, "seed {seed}");
        events += ea.len() as u32;
    }
    assert_eq!(b.schedules(), driven.count_ones());
    events
}

/// Finding 3: `GroupMerger` with every group split equals `Merger`, on
/// the shapes of the proposal's section 7 (G0 with four motors and a
/// pair, the Sovol Zero, bigfoot's five motors on the Manta, the Manta
/// with AWD and four Z), with an ample ring and with a small one (the
/// ring-full path).
#[test]
fn group_merger_all_split_equals_merger() {
    let mut total = 0;
    for seed in 1..=12u64 {
        total += differential::<4, 1, RING_EVENTS>(
            g0_map(),
            0b1111,
            [0b0011, 0, 0, 0],
            G0,
            G0T,
            g0_ring(4, 4).event_budget,
            seed,
            400,
        );
        total += differential::<4, 1, 16>(
            g0_map(),
            0b1111,
            [0b0011, 0, 0, 0],
            G0,
            G0T,
            g0_ring(4, 4).event_budget,
            seed,
            200,
        );
        total += differential::<3, 3, RING_EVENTS>(
            map_of(ZERO),
            0b111,
            [0; 4],
            H7,
            H7T,
            h7_ring(3, 3, 3).event_budget,
            seed,
            400,
        );
        total += differential::<5, 3, RING_EVENTS>(
            map_of(BIGFOOT),
            0b1_1111,
            [BIGFOOT_Z, 0, 0, 0],
            H7,
            H7T,
            h7_ring(5, 8, 3).event_budget,
            seed,
            400,
        );
        total += differential::<8, 5, RING_EVENTS>(
            map_of(MANTA),
            0xFF,
            [0b0000_0011, 0b0000_1100, 0b1111_0000, 0],
            H7,
            H7T,
            h7_ring(8, 8, 5).event_budget,
            seed,
            300,
        );
        total += differential::<8, 5, 16>(
            map_of(MANTA),
            0xFF,
            [0b0000_0011, 0b0000_1100, 0b1111_0000, 0],
            H7,
            H7T,
            h7_ring(8, 8, 5).event_budget,
            seed,
            100,
        );
    }
    // bigfoot's map on the Manta's eight slots, three of them inert.
    let manta: Map<8, 5> = map_of(MANTA);
    for seed in 1..=6u64 {
        total += differential::<8, 5, RING_EVENTS>(
            manta,
            0b1_1111,
            [BIGFOOT_Z, 0, 0, 0],
            H7,
            H7T,
            h7_ring(5, 8, 5).event_budget,
            seed,
            300,
        );
    }
    std::println!("events compared: {total}");
    assert!(total > 100_000);
}

// ------------------------------------------------------------ played pins

struct Io {
    t: Cell<u32>,
    armed: Option<u32>,
    pended: bool,
    log: Vec<(u32, Wr)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wr {
    Step(usize, u32),
    Dir(usize, u32),
    Settle,
}

impl StepIo for Io {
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
        self.log.push((self.t.get(), Wr::Step(0, w)));
    }
    fn dir_word(&mut self, port: usize, w: u32) {
        self.log.push((self.t.get(), Wr::Dir(port, w)));
    }
    fn step_port_word(&mut self, port: usize, w: u32) {
        self.log.push((self.t.get(), Wr::Step(port, w)));
    }
    fn settle(&mut self) {
        self.log.push((self.t.get(), Wr::Settle));
    }
}

/// A group merger, its ring and player on a virtual counter; per motor
/// the directions of the steps it must make (pin level: an inverted
/// member's opposite to its leader's).
struct Rig<const M: usize, const P: usize> {
    merger: GroupMerger<M, P>,
    ring: Box<EventRing<RING_EVENTS, P>>,
    player: RingPlayer<P>,
    map: Map<M, P>,
    t: u32,
    timing: RingTiming,
    shared: SharedPlayStats,
    io: Io,
    /// Every compare entry this late (device ticks).
    late: u32,
    want: [Vec<i8>; M],
}

impl<const M: usize, const P: usize> Rig<M, P> {
    fn new(
        map: Map<M, P>,
        driven: u8,
        groups: [u8; MAX_MOTOR_GROUPS],
        t: u32,
        timing: RingTiming,
        budget: u32,
        base: u32,
        late: u32,
    ) -> Self {
        Self {
            merger: GroupMerger::with_ports(map.bits, map.step, driven, groups, t, timing, budget)
                .unwrap(),
            ring: Box::default(),
            player: RingPlayer::new(timing),
            map,
            t,
            timing,
            shared: SharedPlayStats::new(),
            io: Io {
                t: Cell::new(base),
                armed: None,
                pended: false,
                log: Vec::new(),
            },
            late,
            want: core::array::from_fn(|_| Vec::new()),
        }
    }

    /// One sample of the schedule of slot `slot` from `p` moving `d1`,
    /// window at `at`: staged; every member's expected steps recorded.
    fn sample(&mut self, slot: usize, p: i64, d1: i32, at: u32) -> i64 {
        let (steps, c, q) = chord(p, d1);
        if steps != 0 {
            let groups = *self.merger.groups();
            let (joined, invert) = (self.merger.joined(), self.merger.invert());
            for m in 0..M {
                if usize::from(schedule_of(m as u8, &groups, joined)) != slot {
                    continue;
                }
                let inv = m != slot && invert & (1 << m) != 0;
                let d = steps.signum() as i8 * if inv { -1 } else { 1 };
                for _ in 0..steps.unsigned_abs() {
                    self.want[m].push(d);
                }
            }
            self.merger.stage(slot, steps, c, at);
        }
        q
    }

    fn end_tick(&mut self, now: u32) {
        if (now.wrapping_sub(self.io.t.get()) as i32) > 0 {
            self.io.t.set(now);
        }
        if self.merger.tick_end(&*self.ring, now) {
            self.ring.arm_idle(&mut self.io, self.timing.lead);
        }
        self.play(now.wrapping_add(self.t));
    }

    fn play(&mut self, horizon: u32) {
        for _ in 0..100_000 {
            let at = if self.io.pended {
                self.io.pended = false;
                self.io.t.get()
            } else if let Some(a) = self.io.armed {
                let a = a.wrapping_add(self.late);
                if (a.wrapping_sub(horizon) as i32) >= 0 {
                    return;
                }
                a
            } else {
                return;
            };
            if (at.wrapping_sub(self.io.t.get()) as i32) > 0 {
                self.io.t.set(at);
            }
            self.io.armed = None;
            self.player.service::<STATS_FULL, RING_EVENTS, Io>(
                &*self.ring,
                &mut self.io,
                &self.shared,
            );
        }
        panic!("player did not settle");
    }

    fn drain(&mut self, mut now: u32) -> u32 {
        for _ in 0..8 {
            self.end_tick(now);
            now = now.wrapping_add(self.t);
        }
        assert!(self.ring.is_empty());
        now
    }
}

/// One motor's pins decoded: its steps (rise, DIR level at the rise) and
/// its DIR writes (time, level).
#[derive(Debug, Default)]
struct Pins {
    steps: Vec<(u32, i8)>,
    dirs: Vec<(u32, i8)>,
}

/// Every write of the log decoded per motor (its own STEP pin, its own
/// DIR bits), every rule checked: no set while high, the high time, the
/// low time after any falling edge, the least period, DIR known, DIR
/// setup before each step, DIR hold after the last falling edge, no DIR
/// write while STEP is high.
fn decode<const M: usize, const P: usize>(rig: &Rig<M, P>) -> Vec<Pins> {
    let t = rig.timing;
    let mut out: Vec<Pins> = (0..M).map(|_| Pins::default()).collect();
    let mut level = [false; M];
    let mut dir = [0i8; M];
    let mut last_rise: [Option<u32>; M] = [None; M];
    let mut last_fall: [Option<u32>; M] = [None; M];
    let mut last_dir: [Option<u32>; M] = [None; M];
    let mut any_fall: Option<u32> = None;
    for &(at, w) in &rig.io.log {
        match w {
            Wr::Step(port, word) => {
                for m in 0..M {
                    let (sp, b) = rig.map.pins[m];
                    if sp != port {
                        continue;
                    }
                    if word & b != 0 {
                        assert!(!level[m], "motor {m}: set while high");
                        if let Some(f) = any_fall {
                            assert!(at.wrapping_sub(f) >= t.low, "low time at {at}");
                        }
                        if let Some(r) = last_rise[m] {
                            assert!(
                                at.wrapping_sub(r) >= t.min_period,
                                "motor {m}: period {} at {at}",
                                at.wrapping_sub(r)
                            );
                        }
                        if let Some(d) = last_dir[m] {
                            assert!(
                                at.wrapping_sub(d) >= t.dir_setup,
                                "motor {m}: DIR setup {}",
                                at.wrapping_sub(d)
                            );
                        }
                        assert_ne!(dir[m], 0, "motor {m}: step with DIR unknown");
                        level[m] = true;
                        last_rise[m] = Some(at);
                        out[m].steps.push((at, dir[m]));
                    }
                    if word & b.rotate_left(16) != 0 {
                        assert!(level[m]);
                        let r = last_rise[m].unwrap();
                        assert!(at.wrapping_sub(r) >= t.high, "motor {m}: high");
                        level[m] = false;
                        last_fall[m] = Some(at);
                        any_fall = Some(at);
                    }
                }
            }
            Wr::Dir(port, word) => {
                for m in 0..M {
                    let b = rig.map.bits[m];
                    if usize::from(b.dir_port) != port {
                        continue;
                    }
                    let d = if word & b.dir_fwd != 0 {
                        1
                    } else if word & b.dir_rev != 0 {
                        -1
                    } else {
                        continue;
                    };
                    assert!(
                        word & b.dir_fwd == 0 || word & b.dir_rev == 0,
                        "motor {m}: both DIR halves"
                    );
                    assert!(!level[m], "motor {m}: DIR while STEP high");
                    if let Some(f) = last_fall[m] {
                        assert!(
                            at.wrapping_sub(f) >= t.dir_hold,
                            "motor {m}: DIR hold {}",
                            at.wrapping_sub(f)
                        );
                    }
                    dir[m] = d;
                    last_dir[m] = Some(at);
                    out[m].dirs.push((at, d));
                }
            }
            Wr::Settle => {}
        }
    }
    assert!(level.iter().all(|l| !l), "a pulse left high");
    out
}

/// Counts and directions exact per motor (every member of a group too).
fn check<const M: usize, const P: usize>(rig: &Rig<M, P>) -> Vec<Pins> {
    let pins = decode(rig);
    for m in 0..M {
        let got: Vec<i8> = pins[m].steps.iter().map(|s| s.1).collect();
        assert_eq!(got, rig.want[m], "motor {m}: steps and directions");
    }
    assert_eq!(rig.merger.stats.lost, 0);
    pins
}

fn bigfoot_rig(base: u32, late: u32) -> Rig<5, 3> {
    Rig::new(
        map_of(BIGFOOT),
        0b1_1111,
        [BIGFOOT_Z, 0, 0, 0],
        H7T,
        H7,
        h7_ring(5, 5, 3).event_budget,
        base,
        late,
    )
}

const LEAD: u32 = LEAD_TICKS * H7T;

/// A group on two STEP ports (B for M3 and M4, G for M5) and two DIR
/// ports (B, G), M5 inverted relative to the leader M3, the belts moving
/// too: every member steps on the same instants (one event, bits on both
/// ports), M5's DIR level always opposite to M3's and M4's, counts and
/// DIR exact per member, every pin rule per member; the step statistics
/// count the schedule once.
#[test]
fn group_inverted_member_dir_swapped() {
    let base = 7_000u32;
    let mut rig = bigfoot_rig(base, 0);
    rig.merger.join(0, 1 << 4).unwrap();
    assert_eq!(rig.merger.schedules(), 3);
    let (mut z, mut a, mut b) = (ONE / 3, 5 * ONE, ONE / 7);
    let mut now = base;
    for k in 0..40u32 {
        let v = if k < 20 { 3 * ONE / 2 } else { -(5 * ONE / 4) };
        z = rig.sample(2, z, v as i32, now + LEAD);
        a = rig.sample(0, a, (2 * ONE + 1234) as i32, now + LEAD);
        b = rig.sample(1, b, -(ONE + 99) as i32, now + LEAD);
        rig.end_tick(now);
        now += H7T;
    }
    rig.drain(now);
    let pins = check(&rig);
    assert!(pins[2].steps.len() > 50);
    for k in 0..pins[2].steps.len() {
        let (r2, d2) = pins[2].steps[k];
        assert_eq!(pins[3].steps[k], (r2, d2), "M4 with M3");
        assert_eq!(pins[4].steps[k], (r2, -d2), "M5 inverted, same instant");
    }
    // One DIR event per DIR port at each reversal of the group (the first
    // move and one reversal: 2 x 2), plus the belts' first DIR.
    assert_eq!(pins[2].dirs.len(), 2);
    assert_eq!(pins[4].dirs.len(), 2);
    let z_steps = pins[2].steps.len() as u32;
    let belt_steps = (pins[0].steps.len() + pins[1].steps.len()) as u32;
    assert_eq!(rig.merger.stats.steps, z_steps + belt_steps);
    assert_eq!(rig.merger.stats.dirs, 2 * 2 + 2);
}

/// Finding 1: M3 and M4 moved forward and M5 backward while split, then
/// joined (no inversion), then the group forward: the first group entry
/// writes DIR on every DIR port of its list (B and G), each at least
/// `dir_setup` before the first group step, so M5 steps forward (it would
/// step backward with its pin carried over: the leader's planned level is
/// already forward). Counts and DIR exact per member.
#[test]
fn group_join_writes_every_dir_port_first() {
    let base = 1_000u32;
    let mut rig = bigfoot_rig(base, 0);
    let mut p = [0i64, 0, 10 * ONE, 10 * ONE, 10 * ONE];
    let mut now = base;
    for _ in 0..6 {
        p[2] = rig.sample(2, p[2], (2 * ONE) as i32, now + LEAD);
        p[3] = rig.sample(3, p[3], (2 * ONE) as i32, now + LEAD);
        p[4] = rig.sample(4, p[4], -(2 * ONE) as i32, now + LEAD);
        rig.end_tick(now);
        now += H7T;
    }
    now = rig.drain(now);
    rig.merger.join(0, 0).unwrap();
    let mark = rig.io.log.len();
    for _ in 0..6 {
        p[2] = rig.sample(2, p[2], (2 * ONE) as i32, now + LEAD);
        rig.end_tick(now);
        now += H7T;
    }
    rig.drain(now);
    let pins = check(&rig);
    // After the join: DIR on port B (0) and port G (2), then the step.
    let after = &rig.io.log[mark..];
    let first_step = after
        .iter()
        .position(|w| matches!(w.1, Wr::Step(..)))
        .unwrap();
    let dirs: Vec<(u32, usize)> = after[..first_step]
        .iter()
        .filter_map(|&(t, w)| match w {
            Wr::Dir(port, _) => Some((t, port)),
            _ => None,
        })
        .collect();
    assert_eq!(dirs.iter().map(|d| d.1).collect::<Vec<_>>(), [0, 2]);
    let step_at = after[first_step].0;
    for (t, port) in &dirs {
        assert!(
            step_at.wrapping_sub(*t) >= H7.dir_setup,
            "port {port}: setup {}",
            step_at.wrapping_sub(*t)
        );
    }
    // M5 reversed by the join's DIR write: its last 12 steps forward.
    assert!(pins[4].steps[12..].iter().all(|s| s.1 == 1));
    assert!(pins[4].steps[..12].iter().all(|s| s.1 == -1));
}

/// Finding 1: a split right after a group step whose falling edge is the
/// last thing played, and an immediate reversal of M4: its DIR write is
/// at least `high + dir_hold` after the group's last step (the bound is
/// the binding one here: the reversal's first step is due at the group's
/// last step), and its first step at least the least period after it.
#[test]
fn group_split_reversal_waits_dir_hold() {
    let base = 50_000u32;
    let mut rig = bigfoot_rig(base, 0);
    rig.merger.join(0, 0).unwrap();
    let mut now = base;
    // From 0.5 at 2.5 steps per tick: steps at 0.2, 0.6 and 1.0 of the
    // window, the last at its end.
    let at = now + LEAD;
    let z = rig.sample(2, ONE / 2, (5 * ONE / 2) as i32, at);
    assert_eq!(z, 3 * ONE);
    rig.end_tick(now);
    now += H7T;
    rig.merger.split(0).unwrap();
    assert_eq!(rig.merger.schedules(), 5);
    // M4 back from 3.0 at 2.5 steps per tick: its first step at the
    // window start, the group's last step.
    rig.sample(3, 3 * ONE, -(5 * ONE / 2) as i32, at + H7T);
    rig.end_tick(now);
    now += H7T;
    rig.drain(now);
    let pins = check(&rig);
    let last_group = pins[2].steps.last().unwrap().0;
    assert_eq!(pins[3].steps[2].0, last_group, "M4's last group step");
    let (dir_at, level) = *pins[3].dirs.last().unwrap();
    assert_eq!(level, -1);
    let gap = dir_at.wrapping_sub(last_group);
    assert!(
        gap >= H7.high + H7.dir_hold,
        "DIR {gap} after the last step"
    );
    assert!(gap <= H7.high + H7.dir_hold + 1, "the hold binds: {gap}");
    let first_back = pins[3].steps[3].0;
    assert!(first_back.wrapping_sub(last_group) >= H7.min_period);
    // M3 and M5 stood still after the split.
    assert_eq!(pins[2].steps.len(), 3);
    assert_eq!(pins[4].steps.len(), 3);
}

/// Finding 1, the join side of the instants: M5's last step (at its
/// window's end) is later than the leader M3's, then the joined group
/// reverses at once: every DIR write waits `high + dir_hold` after M5's
/// last step (the latest member's), not the leader's.
#[test]
fn group_join_keeps_the_latest_members_hold() {
    let base = 70_000u32;
    let mut rig = bigfoot_rig(base, 0);
    let mut now = base;
    let at = now + LEAD;
    // M3 from 0.0 at 1.5 per tick: one step at 2/3 of the window; M4 and
    // M5 from 0.5 at 2.5: steps at 0.2, 0.6, 1.0, the last at its end.
    rig.sample(2, 0, (3 * ONE / 2) as i32, at);
    rig.sample(3, ONE / 2, (5 * ONE / 2) as i32, at);
    rig.sample(4, ONE / 2, (5 * ONE / 2) as i32, at);
    rig.end_tick(now);
    now += H7T;
    rig.merger.join(0, 0).unwrap();
    // The group back from 3.0: its first step due at the window start.
    rig.sample(2, 3 * ONE, -(5 * ONE / 2) as i32, at + H7T);
    rig.end_tick(now);
    now += H7T;
    rig.drain(now);
    let pins = check(&rig);
    let last5 = pins[4].steps[2].0;
    assert!(last5 > pins[2].steps[0].0, "M5 stepped last");
    for m in 2..5 {
        let (dir_at, level) = *pins[m].dirs.last().unwrap();
        assert_eq!(level, -1);
        assert!(
            dir_at.wrapping_sub(last5) >= H7.high + H7.dir_hold,
            "motor {m}"
        );
    }
}

/// The precondition: a join or split with steps staged on an affected
/// track is refused and changes nothing; after the tick it goes through.
/// Also: unknown and empty groups, inversion masks naming the leader or
/// a motor outside the group, idempotent repeats, another mask on a
/// joined group, a non-leader's stream while joined (lost, never
/// played), a staged belt does not block the Z group.
#[test]
fn group_rewrite_refused_with_pending_steps() {
    let base = 9_000u32;
    let mut rig = bigfoot_rig(base, 0);
    let table = *rig.merger.table();
    let now = base;
    rig.sample(4, 0, (2 * ONE) as i32, now + LEAD);
    assert_eq!(rig.merger.join(0, 0), Err(RewriteError::Busy));
    assert_eq!(rig.merger.joined(), 0);
    assert_eq!(rig.merger.schedules(), 5);
    assert_eq!(*rig.merger.table(), table);
    assert_eq!(rig.merger.join(1, 0), Err(RewriteError::NoSuchGroup));
    assert_eq!(rig.merger.join(7, 0), Err(RewriteError::NoSuchGroup));
    assert_eq!(rig.merger.split(4), Err(RewriteError::NoSuchGroup));
    // The mask is relative to the leader (M3, slot 2): its bit, or a bit
    // outside the group, is refused before anything else (K-810 review 2).
    assert_eq!(rig.merger.join(0, 1 << 2), Err(RewriteError::BadInvert));
    assert_eq!(rig.merger.join(0, 0b1001), Err(RewriteError::BadInvert));
    assert_eq!(rig.merger.joined(), 0);
    assert_eq!(*rig.merger.table(), table);
    rig.end_tick(now);
    // A belt with steps staged does not block the group.
    rig.sample(0, 0, (2 * ONE) as i32, now + H7T + LEAD);
    rig.merger.join(0, 1 << 3).unwrap();
    assert_eq!(rig.merger.join(0, 1 << 3), Ok(()), "idempotent");
    assert_eq!(rig.merger.join(0, 0), Err(RewriteError::Mismatch));
    assert_eq!(rig.merger.join(0, 0b1100), Err(RewriteError::BadInvert));
    assert_eq!(rig.merger.invert(), 1 << 3);
    rig.end_tick(now + H7T);
    // A member's stream while joined is lost, nothing staged for it.
    let lost = rig.merger.stats.lost;
    rig.merger
        .stage(3, 2, chord(0, (2 * ONE) as i32).1, now + 2 * H7T + LEAD);
    assert_eq!(rig.merger.stats.lost, lost + 2);
    rig.merger.stats.lost = lost;
    rig.sample(2, 0, (2 * ONE) as i32, now + 2 * H7T + LEAD);
    let joined = *rig.merger.table();
    assert_eq!(rig.merger.split(0), Err(RewriteError::Busy));
    assert_eq!(rig.merger.joined(), 1);
    assert_eq!(*rig.merger.table(), joined);
    rig.end_tick(now + 2 * H7T);
    rig.merger.split(0).unwrap();
    assert_eq!(rig.merger.split(0), Ok(()), "idempotent");
    assert_eq!(*rig.merger.table(), table);
    assert_eq!(rig.merger.invert(), 0);
    rig.drain(now + 3 * H7T);
    check(&rig);
}

/// K-802 in `GroupMerger`: a joined group moves, an idle of 2^32 - 2^29
/// ticks with idle ticks in between (strides of 2^22), a move: the
/// instants of the move before are forgotten, nothing clamped or lost,
/// the move plays on time, every member exact.
#[test]
fn group_idle_near_a_wrap_forgets_the_last_move() {
    let base = 1000u32;
    let mut rig = bigfoot_rig(base, 0);
    rig.merger.join(0, 1 << 4).unwrap();
    let mut z = 0i64;
    let mut now = base;
    for k in 0..12 {
        if k < 6 {
            z = rig.sample(2, z, (3 * ONE) as i32, now.wrapping_add(LEAD));
        }
        rig.end_tick(now);
        now = now.wrapping_add(H7T);
    }
    let idle_end = base.wrapping_add(896 << 22);
    for i in 1..896u32 {
        rig.end_tick(base.wrapping_add(i << 22));
    }
    now = idle_end;
    let clamped = rig.merger.stats.clamped;
    for k in 0..10 {
        if k < 4 {
            z = rig.sample(2, z, (2 * ONE) as i32, now.wrapping_add(LEAD));
        }
        rig.end_tick(now);
        now = now.wrapping_add(H7T);
    }
    assert_eq!(rig.merger.stats.clamped, clamped, "held by a stale instant");
    let pins = check(&rig);
    for m in 2..5 {
        let last = pins[m].steps.last().unwrap().0;
        assert!(last.wrapping_sub(idle_end) < 10 * H7T, "played on time");
    }
}

/// Random moves with joins and splits between them (every motor idle),
/// random inversion masks, a late player: every member's count and DIR
/// exact, every pin rule per motor. bigfoot, and the Manta with AWD and
/// four Z (three groups).
#[test]
fn group_seeded_joins_and_splits_keep_every_rule() {
    fn run<const M: usize, const P: usize>(mut rig: Rig<M, P>, seed: u64, ngroups: usize) {
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut now = rig.io.t.get();
        let mut p: Vec<i64> = (0..M).map(|_| (rng(&mut s) % (1 << 36)) as i64).collect();
        let mut v = [0i64; M];
        for _ in 0..12 {
            for g in 0..ngroups {
                if rng(&mut s) % 2 == 0 {
                    let inv = rng(&mut s) as u8 & members(rig.merger.groups()[g]);
                    // Another mask on a joined group: split first.
                    if rig.merger.join(g, inv) == Err(RewriteError::Mismatch) {
                        rig.merger.split(g).unwrap();
                        rig.merger.join(g, inv).unwrap();
                    }
                } else {
                    rig.merger.split(g).unwrap();
                }
            }
            let live = live_slots(0xFF, rig.merger.groups(), rig.merger.joined());
            let vmax = 3 * ONE;
            for k in 0..30 {
                for m in 0..M {
                    if live & (1 << m) == 0 {
                        continue;
                    }
                    if k % 6 == 0 {
                        v[m] = (rng(&mut s) % (2 * vmax as u64)) as i64 - vmax;
                    }
                    if k >= 26 {
                        v[m] = 0;
                    }
                    p[m] = rig.sample(m, p[m], v[m] as i32, now.wrapping_add(LEAD_TICKS * rig.t));
                }
                rig.end_tick(now);
                now = now.wrapping_add(rig.t);
            }
            now = rig.drain(now);
        }
        check(&rig);
    }
    for seed in 1..=8u64 {
        let late = if seed % 2 == 0 { 0 } else { 160 };
        run(bigfoot_rig(0xFFF0_0000 + seed as u32 * 77, late), seed, 1);
        let manta: Map<8, 5> = map_of(MANTA);
        let rig = Rig::new(
            manta,
            0xFF,
            [0b0000_0011, 0b0000_1100, 0b1111_0000, 0],
            H7T,
            H7,
            h7_ring(8, 8, 5).event_budget,
            seed as u32 * 1_000_003,
            late,
        );
        run(rig, seed, 3);
    }
}

/// K-810 review 1: the ring fills after the first of the joined Z's two
/// DIR items (ports B and G). That item is in the ring and plays, so the
/// schedule's DIR is unknown afterwards (the next entry writes every item
/// first), not the old level; the steps are lost.
#[test]
fn group_partial_dir_list_leaves_dir_unknown() {
    let map: Map<5, 3> = map_of(BIGFOOT);
    let budget = h7_ring(5, 5, 3).event_budget;
    let groups = [BIGFOOT_Z, 0, 0, 0];
    let mut g =
        GroupMerger::with_ports(map.bits, map.step, 0b1_1111, groups, H7T, H7, budget).unwrap();
    g.join(0, 0).unwrap();
    let ring = EventRing::<8, 3>::new();
    let now = 5_000u32;
    // The group back: DIR on both ports, then its steps.
    let (steps, c, _) = chord(10 * ONE, -(2 * ONE) as i32);
    g.stage(2, steps, c, now + LEAD);
    assert!(g.tick_end(&ring, now));
    let k = usize::from(g.track_of[2]);
    assert_eq!(g.tracks[k].pin, -1);
    assert_eq!(g.stats.dirs, 2);
    drain(&ring);
    // Fill the ring to one free slot.
    let filler = RingEvent {
        due: now,
        words: [0; 3],
        port: STEP_EVENT,
        steps: 0,
    };
    while ring.push(&filler) {}
    ring.pop();
    // The group forward: the first DIR item fits, the second does not.
    let (steps, c, _) = chord(0, (2 * ONE) as i32);
    g.stage(2, steps, c, now + H7T + LEAD);
    assert!(!g.tick_end(&ring, now + H7T));
    assert_eq!(g.tracks[k].pin, 0, "DIR unknown after a partial list");
    assert_eq!(g.stats.dirs, 3, "the pushed item counts");
    assert_eq!(g.stats.lost, steps.unsigned_abs());
}

/// K-810 review 6: with DIR setup and hold short enough that
/// `high + dir_hold + dir_setup` is below the least period, the
/// instants a join and a split hand over (the earliest next step, not
/// only the last step) are what keep every member's least period across
/// the rewrite. The shipped timings do not need it (const assert in
/// `motor_group.rs`); this pins the handover itself.
#[test]
fn group_handover_keeps_the_least_period_with_short_dir_times() {
    let t = RingTiming {
        dir_setup: 1,
        dir_hold: 1,
        ..H7
    };
    assert!(t.valid());
    assert!(t.high + t.dir_hold + t.dir_setup < t.min_period);
    let budget = h7_ring(5, 5, 3).event_budget;
    let groups = [BIGFOOT_Z, 0, 0, 0];
    // Join: M5 steps last (at its window's end), the group reverses at
    // once.
    let base = 70_000u32;
    let mut rig = Rig::new(
        map_of::<5, 3>(BIGFOOT),
        0b1_1111,
        groups,
        H7T,
        t,
        budget,
        base,
        0,
    );
    let mut now = base;
    let at = now + LEAD;
    rig.sample(2, 0, (3 * ONE / 2) as i32, at);
    rig.sample(3, ONE / 2, (5 * ONE / 2) as i32, at);
    rig.sample(4, ONE / 2, (5 * ONE / 2) as i32, at);
    rig.end_tick(now);
    now += H7T;
    rig.merger.join(0, 0).unwrap();
    rig.sample(2, 3 * ONE, -(5 * ONE / 2) as i32, at + H7T);
    rig.end_tick(now);
    now += H7T;
    rig.drain(now);
    check(&rig);
    // Split: the group steps last at its window's end, M4 reverses at
    // once.
    let base = 50_000u32;
    let mut rig = Rig::new(
        map_of::<5, 3>(BIGFOOT),
        0b1_1111,
        groups,
        H7T,
        t,
        budget,
        base,
        0,
    );
    rig.merger.join(0, 0).unwrap();
    let mut now = base;
    let at = now + LEAD;
    rig.sample(2, ONE / 2, (5 * ONE / 2) as i32, at);
    rig.end_tick(now);
    now += H7T;
    rig.merger.split(0).unwrap();
    rig.sample(3, 3 * ONE, -(5 * ONE / 2) as i32, at + H7T);
    rig.end_tick(now);
    now += H7T;
    rig.drain(now);
    check(&rig);
}

// ------------------------------------------------------------ limits

/// The Octopus V1.1's eight sockets (STEP ports C, E, F, G; MOTOR7's DIR
/// on PA14).
const OCTOPUS: [(&str, &str); 8] = [
    ("PF13", "PF12"),
    ("PG0", "PG1"),
    ("PF11", "PG3"),
    ("PG4", "PC1"),
    ("PF9", "PF10"),
    ("PC13", "PF0"),
    ("PE2", "PE3"),
    ("PE6", "PA14"),
];

/// Per group the DIR ports of a map's members.
fn dirs_of<const M: usize, const P: usize>(map: &Map<M, P>, groups: &[u8; 4]) -> [u8; 4] {
    group_dir_ports(&motor_dir_ports(&map.bits), groups)
}

/// The limit table of the proposal's section 7, every grouping pinned
/// (main's `H7_RING_COST` after the K-803 refit; `G0_RING_COST`), with
/// the group merger's own costs (`group_extra`, K-857/K-858 review
/// finding 4): a joined group's DIR events beyond one, the G0's reset of
/// every track.
#[test]
fn group_limits_per_grouping() {
    let h7 = |ports| RingChip::new(H7_RING, 8, ports);
    // bigfoot: five motors on three STEP ports, Z of three on two DIR
    // ports (B, G). The plain image counts eight slots: 3.
    let bfg = [BIGFOOT_Z, 0, 0, 0];
    let bf_dirs = dirs_of(&map_of::<5, 3>(BIGFOOT), &bfg);
    assert_eq!(bf_dirs, [2, 0, 0, 0]);
    let bf = grouping_limits(h7(3), 0b1_1111, &bfg, &bf_dirs);
    // Joined: 13 (14 without the extra DIR event: one port write over the
    // player's 396 of 400 and the tick's 698 of 700 at 14).
    assert_eq!((bf[0], bf[1]), (3, 13));
    assert_eq!(grouping_limits(h7(3), 0b1_1111, &bfg, &[1, 0, 0, 0])[1], 14);
    let l = grouping_limit(h7(3), 0b1_1111, &bfg, &bf_dirs, 1);
    assert_eq!((l.handler, l.tick_cost, l.catch_up_cost), (398, 689, 980));
    assert_eq!(h7_ring(5, 8, 3).steps_per_tick, 3, "plain image");
    // A mask naming an empty group: as without it.
    assert!((0..GROUPINGS).all(|j| bf[j] == bf[j & 1]));
    // AWD CoreXY + 4 Z: groups A (bit 0), B (bit 1), Z (bit 2).
    let awd = [0b0000_0011, 0b0000_1100, 0b1111_0000, 0];
    let manta_dirs = dirs_of(&map_of::<8, 5>(MANTA), &awd);
    let octo_dirs = dirs_of(&map_of::<8, 4>(OCTOPUS), &awd);
    assert_eq!(manta_dirs, [1, 1, 3, 0]);
    assert_eq!(octo_dirs, [2, 2, 3, 0]);
    let manta = grouping_limits(h7(5), 0xFF, &awd, &manta_dirs);
    let octo = grouping_limits(h7(4), 0xFF, &awd, &octo_dirs);
    std::println!("bigfoot {bf:?}\nmanta {manta:?}\noctopus {octo:?}");
    // all split, A, B, A + B, Z, A + Z, B + Z, all joined.
    assert_eq!(manta[..8], [1, 1, 1, 2, 3, 7, 7, 11]);
    assert_eq!(octo[..8], [1, 1, 1, 2, 3, 7, 7, 12]);
    assert_eq!(manta[8..], manta[..8]);
    // A G0 with four motors, one pair (the SKR's X+Y: one DIR port).
    let g0c = RingChip::new(G0_RING, 4, 1);
    let g0 = grouping_limits(g0c, 0b1111, &[0b0011, 0, 0, 0], &[1, 0, 0, 0]);
    assert_eq!((g0[0], g0[1]), (5, 8));
    assert_eq!(g0[0], g0_ring(4, 4).steps_per_tick as u8, "boot = plain");
    // The pair on two DIR ports (a whole event more per window).
    let g0d = grouping_limits(g0c, 0b1111, &[0b0011, 0, 0, 0], &[2, 0, 0, 0]);
    assert_eq!((g0d[0], g0d[1]), (5, 8));
    // A motor not driven: one track more reset each tick.
    let g0u = grouping_limits(g0c, 0b0111, &[0b0011, 0, 0, 0], &[1, 0, 0, 0]);
    assert_eq!((g0u[0], g0u[1]), (8, 12));
    // The table and `h7_ring` / `g0_ring` agree; the Zero (no group) is
    // its plain limit.
    assert_eq!(
        grouping_limits(h7(3), 0b111, &[0; 4], &[0; 4]),
        [h7_ring(3, 3, 3).steps_per_tick as u8; GROUPINGS]
    );
    assert_eq!(h7_ring(3, 3, 3).steps_per_tick, 14);
}

/// `group_extra`'s terms (finding 4): nothing without an extra DIR event
/// on the H7; per extra DIR event the H7's port write and push, the G0's
/// whole event and push; the G0's `tracks - s` track passes per tick.
#[test]
fn group_extra_terms() {
    let h7 = RingChip::new(H7_RING, 8, 3);
    assert_eq!(group_extra(h7, 3, 0), RingExtra::NONE);
    assert_eq!(
        group_extra(h7, 3, 2),
        RingExtra {
            player: 4,
            merge: 2,
            tick: 0
        }
    );
    let g0 = RingChip::new(G0_RING, 8, 1);
    assert_eq!(
        group_extra(g0, 3, 1),
        RingExtra {
            player: 25,
            merge: 6,
            tick: 10
        }
    );
    assert_eq!(
        group_extra(RingChip::new(G0_RING, 4, 1), 4, 0),
        RingExtra::NONE
    );
    // Extra DIR events: joined groups only, one less than the ports.
    let g = [0b11, 0b1100, 0b11_0000, 0];
    let d = [2, 1, 3, 0];
    assert_eq!(extra_dir_events(&g, &d, 0), 0);
    assert_eq!(extra_dir_events(&g, &d, 0b001), 1);
    assert_eq!(extra_dir_events(&g, &d, 0b010), 0);
    assert_eq!(extra_dir_events(&g, &d, 0b111), 3);
    assert_eq!(extra_dir_events(&g, &d, 0b1111), 3, "empty group");
    // With no extra the derivation is the plain one.
    for s in 1..=8 {
        for p in 1..=MAX_STEP_PORTS as u32 {
            assert_eq!(h7_ring_with(s, s, p, RingExtra::NONE), h7_ring(s, s, p));
        }
        assert_eq!(g0_ring_with(s, s, RingExtra::NONE), g0_ring(s, s));
    }
}

// ------------------------------------------------------------ review (K-810)
//
// The review's experiments, kept as regression tests.

/// Joins, splits and immediate reversals with the ring still full
/// (no drain between a move and a rewrite: the rewrite comes the tick
/// after the last staged sample), random groups including one-motor
/// groups and members on other DIR ports, random inversion masks
/// (relative to the leader), a late
/// player. Busy is checked between stage and tick_end (nothing changes).
/// Every member's played steps and DIR levels exact, every pin rule.
#[test]
fn group_rewrites_right_after_a_merge_keep_every_rule() {
    fn run<const M: usize, const P: usize>(
        map: Map<M, P>,
        groups: [u8; 4],
        t: u32,
        timing: RingTiming,
        budget: u32,
        seed: u64,
        late: u32,
        vmax: i64,
    ) -> (u32, u32) {
        let mut rig = Rig::new(
            map,
            ((1u16 << M) - 1) as u8,
            groups,
            t,
            timing,
            budget,
            (seed as u32).wrapping_mul(2_654_435_761),
            late,
        );
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut now = rig.io.t.get();
        let mut p: Vec<i64> = (0..M).map(|_| (rng(&mut s) % (1 << 36)) as i64).collect();
        let mut rewrites = 0u32;
        let mut busy = 0u32;
        for _ in 0..400 {
            // A rewrite on most ticks, right after the previous tick's
            // merge (tracks idle, the ring not drained).
            if rng(&mut s) % 3 != 0 {
                let g = (rng(&mut s) % 4) as usize;
                if groups[g] != 0 {
                    let before = (
                        *rig.merger.table(),
                        rig.merger.joined(),
                        rig.merger.invert(),
                    );
                    let r = if rng(&mut s) % 2 == 0 {
                        let inv = rng(&mut s) as u8 & members(groups[g]);
                        match rig.merger.join(g, inv) {
                            Err(RewriteError::Mismatch) => {
                                rig.merger.split(g).unwrap();
                                rig.merger.join(g, inv)
                            }
                            r => r,
                        }
                    } else {
                        rig.merger.split(g)
                    };
                    r.unwrap();
                    if (
                        *rig.merger.table(),
                        rig.merger.joined(),
                        rig.merger.invert(),
                    ) != before
                    {
                        rewrites += 1;
                    }
                }
            }
            let live = live_slots(0xFF, rig.merger.groups(), rig.merger.joined());
            let mut staged = 0u8;
            for m in 0..M {
                if live & (1 << m) == 0 || rng(&mut s) % 3 == 0 {
                    continue;
                }
                let v = (rng(&mut s) % (2 * vmax as u64)) as i64 - vmax;
                let at = now
                    .wrapping_add(LEAD_TICKS * t)
                    .wrapping_add((rng(&mut s) % 7) as u32);
                let (steps, _, _) = chord(p[m], v as i32);
                p[m] = rig.sample(m, p[m], v as i32, at);
                if steps != 0 {
                    staged |= 1 << m;
                }
            }
            // A rewrite of a group with a staged schedule: Busy, nothing changed.
            for g in 0..4 {
                let gm = groups[g];
                if gm == 0 {
                    continue;
                }
                let joined = rig.merger.joined() & (1 << g) != 0;
                let affected = if joined { gm & (gm.wrapping_neg()) } else { gm };
                if staged & affected == 0 {
                    continue;
                }
                let before = (
                    *rig.merger.table(),
                    rig.merger.joined(),
                    rig.merger.invert(),
                    rig.merger.schedules(),
                );
                let r = if joined {
                    rig.merger.split(g)
                } else {
                    rig.merger.join(g, 0)
                };
                assert_eq!(r, Err(RewriteError::Busy));
                assert_eq!(
                    before,
                    (
                        *rig.merger.table(),
                        rig.merger.joined(),
                        rig.merger.invert(),
                        rig.merger.schedules()
                    )
                );
                busy += 1;
            }
            rig.end_tick(now);
            now = now.wrapping_add(t);
        }
        rig.drain(now);
        check(&rig);
        (rewrites, busy)
    }
    let (mut rw, mut by) = (0, 0);
    for seed in 1..=24u64 {
        let late = [0, 37, 160, 400][(seed % 4) as usize];
        // G0 shape: four motors, DIR on alternate ports; a pair on two DIR
        // ports and a one-motor group.
        let (a, b) = run(
            g0_map(),
            [0b0101, 0b1000, 0, 0],
            G0T,
            G0,
            g0_ring(4, 4).event_budget,
            seed,
            late,
            5 * ONE,
        );
        rw += a;
        by += b;
        let (a, b) = run(
            g0_map(),
            [0b1111, 0, 0, 0],
            G0T,
            G0,
            g0_ring(4, 4).event_budget,
            seed,
            late,
            5 * ONE,
        );
        rw += a;
        by += b;
        let (a, b) = run(
            map_of::<5, 3>(BIGFOOT),
            [BIGFOOT_Z, 0b11, 0, 0],
            H7T,
            H7,
            h7_ring(5, 5, 3).event_budget,
            seed,
            late,
            4 * ONE,
        );
        rw += a;
        by += b;
        let (a, b) = run(
            map_of::<8, 5>(MANTA),
            [0b11, 0b1100, 0b1111_0000, 0],
            H7T,
            H7,
            h7_ring(8, 8, 5).event_budget,
            seed,
            late,
            2 * ONE,
        );
        rw += a;
        by += b;
        // Manta, one group over every motor.
        let (a, b) = run(
            map_of::<8, 5>(MANTA),
            [0, 0, 0, 0xFF],
            H7T,
            H7,
            h7_ring(8, 8, 5).event_budget,
            seed,
            late,
            2 * ONE,
        );
        rw += a;
        by += b;
    }
    std::println!("rewrites {rw}, busy refusals {by}");
    assert!(rw > 1000 && by > 100);
}

/// The differential at the edges the random generator above reaches
/// rarely: idle jumps inside [2^32 - 2^30, 2^32] and at its ends, samples
/// above i16 (lost), very fast samples (coarsening, min-period clamps),
/// every motor with the same chord at the same instant, a tiny ring.
#[test]
fn group_merger_equals_merger_at_the_edges() {
    fn diff<const M: usize, const W: usize, const N: usize>(
        map: Map<M, W>,
        t: RingTiming,
        period: u32,
        budget: u32,
        seed: u64,
        ticks: u32,
    ) -> u32 {
        let mut a = Merger::with_ports(map.bits, map.step, period, t, budget).unwrap();
        let driven = ((1u16 << M) - 1) as u8;
        let mut b =
            GroupMerger::with_ports(map.bits, map.step, driven, [0; 4], period, t, budget).unwrap();
        let ra = Box::new(EventRing::<N, W>::new());
        let rb = Box::new(EventRing::<N, W>::new());
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut now = rng(&mut s) as u32;
        let mut p: Vec<i64> = (0..M).map(|_| (rng(&mut s) % (1 << 40)) as i64).collect();
        let mut ev = 0;
        for _ in 0..ticks {
            match rng(&mut s) % 16 {
                0 => now = now.wrapping_add((1u32 << 31).wrapping_add(1 << 30)), // 2^32 - 2^30
                1 => {
                    now = now.wrapping_add(
                        (1u32 << 31)
                            .wrapping_add(1 << 30)
                            .wrapping_add((rng(&mut s) as u32) % (1 << 30)),
                    )
                }
                2 => now = now.wrapping_add(u32::MAX), // 2^32 - 1
                3 => now = now.wrapping_add((1u32 << 31).wrapping_add(1 << 30).wrapping_sub(1)),
                4 => {
                    assert_eq!(a.clear(), b.clear());
                    assert_eq!(drain(&*ra), drain(&*rb));
                }
                _ => now = now.wrapping_add(period),
            }
            let same = rng(&mut s) % 3 == 0;
            let v0 = (rng(&mut s) % 241) as i64 - 120;
            let j0 = (rng(&mut s) % u64::from(period)) as u32;
            for m in 0..M {
                let k = (rng(&mut s) % 4) as u32;
                for i in 0..k {
                    let (steps, c, q, at) = if rng(&mut s) % 40 == 0 {
                        // above i16: excess lost
                        let st = 40_000 * if rng(&mut s) % 2 == 0 { 1 } else { -1 };
                        (
                            st,
                            Chord {
                                frac: 0,
                                d1: (st as i32) << 8,
                            },
                            p[m],
                            now.wrapping_add(LEAD_TICKS * period),
                        )
                    } else {
                        let v = if same {
                            v0
                        } else {
                            (rng(&mut s) % 241) as i64 - 120
                        };
                        let d1 = (v * ONE
                            + if same {
                                0
                            } else {
                                (rng(&mut s) % ONE as u64) as i64
                            }) as i32;
                        let pp = if same { 0 } else { p[m] };
                        let (st, c, q) = chord(pp, d1);
                        let j = if same {
                            j0
                        } else {
                            (rng(&mut s) % u64::from(period)) as u32
                        };
                        (
                            st,
                            c,
                            if same { p[m] } else { q },
                            now.wrapping_add(LEAD_TICKS * period)
                                .wrapping_add(i * period)
                                .wrapping_add(j),
                        )
                    };
                    p[m] = q;
                    a.stage(m, steps, c, at);
                    b.stage(m, steps, c, at);
                }
            }
            assert_eq!(a.tick_end(&*ra, now), b.tick_end(&*rb, now));
            let (ea, eb) = (drain(&*ra), drain(&*rb));
            assert_eq!(ea, eb, "seed {seed}");
            assert_eq!(a.stats, b.stats, "seed {seed}");
            ev += ea.len() as u32;
        }
        ev
    }
    let mut total = 0;
    for seed in 1..=10u64 {
        total +=
            diff::<4, 1, RING_EVENTS>(g0_map(), G0, G0T, g0_ring(4, 4).event_budget, seed, 300);
        total += diff::<4, 1, 8>(g0_map(), G0, G0T, g0_ring(4, 4).event_budget, seed, 200);
        total += diff::<8, 5, RING_EVENTS>(
            map_of(MANTA),
            H7,
            H7T,
            h7_ring(8, 8, 5).event_budget,
            seed,
            200,
        );
        total += diff::<5, 3, 32>(
            map_of(BIGFOOT),
            H7,
            H7T,
            h7_ring(5, 8, 3).event_budget,
            seed,
            200,
        );
    }
    std::println!("events {total}");
    assert!(total > 50_000);
}

/// A sample for a slot that is not driven: `Merger` stages it (its track
/// exists), `GroupMerger` counts it lost (the board then latches
/// InternalError instead of pulsing an unconfigured socket). The one
/// input on which an all-split `GroupMerger` differs from `Merger`.
#[test]
fn group_sample_on_an_undriven_slot_is_lost() {
    let map: Map<8, 5> = map_of(MANTA);
    let mut a = Merger::with_ports(map.bits, map.step, H7T, H7, 14).unwrap();
    let mut b = GroupMerger::with_ports(
        map.bits,
        map.step,
        0b1_1111,
        [BIGFOOT_Z, 0, 0, 0],
        H7T,
        H7,
        14,
    )
    .unwrap();
    let (_, c, _) = chord(0, (2 * ONE) as i32);
    a.stage(6, 2, c, 10_000);
    b.stage(6, 2, c, 10_000);
    assert_eq!((a.stats.lost, a.stats.entries), (0, 1));
    assert_eq!((b.stats.lost, b.stats.entries), (2, 0));
}

/// No panic on hostile input (debug build: overflow checks on).
#[test]
fn group_hostile_inputs_never_panic() {
    let mut s = 0x1234_5678_9abc_def1u64;
    let map: Map<8, 5> = map_of(MANTA);
    let ring = Box::new(EventRing::<16, 5>::new());
    let mut made = 0u32;
    for _ in 0..20_000 {
        let groups = [
            rng(&mut s) as u8,
            rng(&mut s) as u8,
            rng(&mut s) as u8,
            rng(&mut s) as u8,
        ];
        let driven = rng(&mut s) as u8;
        let joined = rng(&mut s) as u8;
        let inv = rng(&mut s) as u8;
        let _ = ScheduleTable::grouped(&map.bits, &map.step, driven, &groups, joined, inv);
        let _ = ScheduleTable::<3, 1>::grouped(
            &[MotorBits::default(); 3],
            &[[1]; 3],
            driven,
            &groups,
            joined,
            inv,
        );
        let _ = live_slots(driven, &groups, joined);
        let dirs = [
            rng(&mut s) as u8,
            rng(&mut s) as u8,
            rng(&mut s) as u8,
            rng(&mut s) as u8,
        ];
        let _ = grouping_limits(
            RingChip::new(H7_RING, 8, (rng(&mut s) % 7) as u32),
            driven,
            &groups,
            &dirs,
        );
        let _ = grouping_limits(
            RingChip::new(G0_RING, rng(&mut s) as u32, 1),
            driven,
            &groups,
            &dirs,
        );
        let _ = group_dir_ports(&[rng(&mut s) as u8; 8], &groups);
        let _ = groups_valid((rng(&mut s) % 12) as usize, driven, &groups);
        let mut vg = [0u8; 4];
        let mut seen = 0u8;
        for k in 0..4 {
            vg[k] = groups[k] & driven & !seen;
            seen |= vg[k];
        }
        let groups = if rng(&mut s) % 4 == 0 { groups } else { vg };
        if let Some(mut g) =
            GroupMerger::with_ports(map.bits, map.step, driven, groups, H7T, H7, 14)
        {
            made += 1;
            for _ in 0..8 {
                let gi = match rng(&mut s) % 4 {
                    0 => usize::MAX,
                    1 => (rng(&mut s) % 300) as usize,
                    _ => (rng(&mut s) % 4) as usize,
                };
                let _ = if rng(&mut s) % 2 == 0 {
                    g.join(gi, rng(&mut s) as u8)
                } else {
                    g.split(gi)
                };
                let m = match rng(&mut s) % 3 {
                    0 => usize::MAX,
                    1 => (rng(&mut s) % 20) as usize,
                    _ => (rng(&mut s) % 8) as usize,
                };
                let st = match rng(&mut s) % 4 {
                    0 => i32::MIN,
                    1 => i32::MAX,
                    _ => (rng(&mut s) % 81) as i32 - 40,
                };
                let c = Chord {
                    frac: rng(&mut s) as u32,
                    d1: rng(&mut s) as i32,
                };
                g.stage(m, st, c, rng(&mut s) as u32);
                g.stage(m, st, c, rng(&mut s) as u32);
                g.stage(m, st, c, rng(&mut s) as u32);
                let _ = g.tick_end(&*ring, rng(&mut s) as u32);
                if rng(&mut s) % 3 == 0 {
                    let _ = drain(&*ring);
                }
                if rng(&mut s) % 5 == 0 {
                    let _ = g.clear();
                }
            }
        }
    }
    std::println!("mergers built {made}");
    assert!(made > 10_000);
}

/// Finding 3: two members on one DIR pin (PB3), one inverted relative to
/// the other: the joined DIR word would set and reset that pin (BSRR's
/// set wins, so the inverted member would turn the wrong way). `join`
/// refuses it with nothing changed; without the inversion it joins.
#[test]
fn group_join_refuses_an_inverted_member_on_a_shared_dir_pin() {
    let map: Map<2, 1> = map_of([("PB4", "PB3"), ("PB5", "PB3")]);
    let t = ScheduleTable::grouped(&map.bits, &map.step, 0b11, &[0b11, 0, 0, 0], 1, 0b10);
    let d = t.slots[0].dir_items()[0];
    assert!(
        d.fwd & (d.fwd >> 16) != 0,
        "both halves of one pin in one word"
    );
    let mut g =
        GroupMerger::with_ports(map.bits, map.step, 0b11, [0b11, 0, 0, 0], G0T, G0, 4).unwrap();
    let table = *g.table();
    assert_eq!(g.join(0, 0b10), Err(RewriteError::BadInvert));
    assert_eq!(
        (*g.table(), g.joined(), g.invert(), g.schedules()),
        (table, 0, 0, 2)
    );
    g.join(0, 0).unwrap();
    assert_eq!(g.schedules(), 1);
    // Joined: another mask that cannot be honoured is still BadInvert.
    assert_eq!(g.join(0, 0b10), Err(RewriteError::BadInvert));
    assert_eq!(g.invert(), 0);
}

/// Rewrites of one group while other schedules have samples
/// staged and their track index shifts (Manta AWD + 4 Z: joining or
/// splitting A moves B's and Z's tracks), random order of stage and
/// rewrite within a tick, a late player: every motor exact.
#[test]
fn group_rewrite_with_other_tracks_staged() {
    for seed in 1..=40u64 {
        let groups = [0b11, 0b1100, 0b1111_0000, 0];
        let mut rig = Rig::new(
            map_of::<8, 5>(MANTA),
            0xFF,
            groups,
            H7T,
            H7,
            h7_ring(8, 8, 5).event_budget,
            seed as u32 * 7919,
            [0, 160][(seed % 2) as usize],
        );
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut now = rig.io.t.get();
        let mut p = [0i64; 8];
        let mut moved = 0u32;
        for _ in 0..300 {
            let live = live_slots(0xFF, rig.merger.groups(), rig.merger.joined());
            let mut staged = 0u8;
            for m in 0..8 {
                if live & (1 << m) == 0 || rng(&mut s) % 2 == 0 {
                    continue;
                }
                let v = (rng(&mut s) % (4 * ONE as u64)) as i64 - 2 * ONE;
                let (st, _, _) = chord(p[m], v as i32);
                p[m] = rig.sample(m, p[m], v as i32, now.wrapping_add(LEAD_TICKS * H7T));
                if st != 0 {
                    staged |= 1 << m;
                }
            }
            // Rewrite every group whose schedules have nothing staged.
            for g in 0..3 {
                let gm = groups[g];
                let joined = rig.merger.joined() & (1 << g) != 0;
                let affected = if joined { gm & gm.wrapping_neg() } else { gm };
                if staged & affected != 0 || rng(&mut s) % 2 == 0 {
                    continue;
                }
                if joined {
                    rig.merger.split(g).unwrap();
                } else {
                    rig.merger.join(g, rng(&mut s) as u8 & members(gm)).unwrap();
                }
                if staged != 0 {
                    moved += 1;
                }
            }
            rig.end_tick(now);
            now = now.wrapping_add(H7T);
        }
        rig.drain(now);
        check(&rig);
        assert!(moved > 20);
    }
}

/// Delta review: a partial DIR list (ring fills after port B's item),
/// no lock-out, the ring plays out and the group moves on, both the same
/// way as the lost move and the other way, a late player: every pin rule
/// per member, counts and DIR exact for the moves that were placed.
#[test]
fn group_partial_dir_list_then_the_move_continues() {
    for (late, second) in [(0u32, 1i64), (0, -1), (160, 1), (160, -1)] {
        let base = 9_000u32;
        let mut rig = bigfoot_rig(base, late);
        rig.merger.join(0, 1 << 4).unwrap();
        let mut now = base;
        let mut z = 10 * ONE;
        // Group backward: DIR on B and G.
        for _ in 0..3 {
            z = rig.sample(2, z, -(2 * ONE) as i32, now + LEAD);
            rig.end_tick(now);
            now += H7T;
        }
        now = rig.drain(now);
        // Fill the ring to one free slot with empty STEP events, armed.
        let filler = RingEvent {
            due: now,
            words: [0; 3],
            port: STEP_EVENT,
            steps: 0,
        };
        while rig.ring.push(&filler) {}
        rig.ring.pop();
        rig.ring.arm_idle(&mut rig.io, rig.timing.lead);
        // Group forward: only port B's item fits; the steps are lost (not
        // recorded as wanted).
        let (st, c, q) = chord(z, (2 * ONE) as i32);
        rig.merger.stage(2, st, c, now + LEAD);
        rig.merger.tick_end(&*rig.ring, now);
        rig.play(now + H7T);
        assert_eq!(rig.merger.stats.lost, st.unsigned_abs());
        rig.merger.stats.lost = 0;
        z = q;
        now += H7T;
        for _ in 0..4 {
            z = rig.sample(2, z, (second * 2 * ONE) as i32, now + LEAD);
            rig.end_tick(now);
            now += H7T;
        }
        rig.drain(now);
        let pins = check(&rig);
        let n = pins[2].steps.len();
        assert_eq!(pins[3].steps.len(), n);
        for k in 0..n {
            assert_eq!(pins[3].steps[k], pins[2].steps[k]);
            assert_eq!(pins[4].steps[k], (pins[2].steps[k].0, -pins[2].steps[k].1));
        }
    }
}

// ------------------------------------------------------------ firmware glue (slice 4)

/// The limit in force lives in the merger (review finding 1): it is the
/// table's entry of the joined mask, so it follows every join and split
/// (`switch_grouping` returns it, the firmware's `Late` check reads it), a
/// refused switch leaves merger and limit as they were, `grouping_limit`
/// is the table's entry, and a merger built without the table has limit
/// 0 (every sample `Late`: the safe direction). A switch that left the
/// `Late` check at the split limit after a join, or one that kept a
/// stale copy after a refusal, fails here.
#[test]
fn group_limit_in_force_follows_the_grouping() {
    use kiseki_proto::MotorGroupError as E;
    let map = map_of::<8, 5>(MANTA);
    let awd = [0b0000_0011, 0b0000_1100, 0b1111_0000, 0];
    let chip = RingChip::new(H7_RING, 8, 5);
    let dirs = group_dir_ports(&motor_dir_ports(&map.bits), &awd);
    let limits = grouping_limits(chip, 0xFF, &awd, &dirs);
    let budget = grouping_limit(chip, 0xFF, &awd, &dirs, 0).event_budget;
    let bare = GroupMerger::with_ports(map.bits, map.step, 0xFF, awd, H7T, H7, budget).unwrap();
    assert_eq!((bare.limit(), bare.grouping_limit(7)), (0, 0));
    let mut g = bare.with_limits(limits);
    assert_eq!(g.limits(), &limits);
    for j in 0..=255u8 {
        assert_eq!(g.grouping_limit(j), limits[usize::from(j) % GROUPINGS]);
    }
    assert_eq!(g.limit(), limits[0]);
    // Join Z, then A, then split Z: the entry of each mask in turn.
    assert_eq!(switch_grouping(&mut g, 2, Some(0)), Ok(limits[0b100]));
    assert_eq!(g.limit(), limits[0b100]);
    assert_eq!(switch_grouping(&mut g, 0, Some(0)), Ok(limits[0b101]));
    assert_eq!(g.limit(), limits[0b101]);
    assert_ne!(limits[0b101], limits[0], "a join raises the limit");
    // Refusals: nothing changes, the limit included.
    let (table, joined) = (*g.table(), g.joined());
    assert_eq!(
        switch_grouping(&mut g, 2, Some(0b10_0000)),
        Err(E::Mismatch)
    );
    assert_eq!(switch_grouping(&mut g, 1, Some(0b1)), Err(E::BadInvert));
    assert_eq!(switch_grouping(&mut g, 3, None), Err(E::NoSuchGroup));
    let (st, c, _) = chord(0, (2 * ONE) as i32);
    g.stage(2, st, c, 100);
    assert_eq!(switch_grouping(&mut g, 1, Some(0)), Err(E::Busy));
    assert_eq!(
        (*g.table(), g.joined(), g.limit()),
        (table, joined, limits[0b101])
    );
    g.clear();
    assert_eq!(switch_grouping(&mut g, 2, None), Ok(limits[0b001]));
    assert_eq!(switch_grouping(&mut g, 0, None), Ok(limits[0]));
    assert_eq!(g.limit(), limits[0]);
}

/// A board's precise-ring map as the firmware gets it: the words
/// `tables::precise_ring_words` gives `build.rs` (rendered as
/// `board::RING_BITS` and `board::RING_STEP_WORDS`), turned into the
/// merger's `MotorBits` as `precise_ring.rs` does, with the motors of
/// `unused` parked; and the group table of the `motor-groups` value.
#[cfg(feature = "build")]
fn board_map<const M: usize, const P: usize>(
    file: &str,
    unused: &[&str],
    groups: &str,
) -> (Map<M, P>, u8, [u8; MAX_MOTOR_GROUPS]) {
    let p = std::format!("{}/../../configs/boards/{file}", env!("CARGO_MANIFEST_DIR"));
    let board = kiseki_board::Board::load(&p).unwrap();
    let d = board
        .resolve(&kiseki_board::DeviceChoices::default())
        .unwrap();
    let mut r = crate::tables::resources(&d, &[], None).unwrap();
    crate::tables::park_motors(&mut r, unused).unwrap();
    let w = crate::tables::precise_ring_words(&r, &[]).unwrap();
    assert_eq!(w.step_ports.len(), P);
    assert_eq!(r.motors.len(), M);
    let mut map = Map {
        bits: [MotorBits::default(); M],
        step: [[0u32; P]; M],
        pins: [(0, 0); M],
    };
    let mut driven = 0u8;
    for m in 0..M {
        let (_, di, fwd, rev) = w.rows[m];
        map.bits[m] = MotorBits {
            step: w.words[m][0],
            dir_port: di as u8,
            dir_fwd: fwd,
            dir_rev: rev,
        };
        for (k, x) in w.words[m].iter().enumerate() {
            map.step[m][k] = *x;
            if *x != 0 {
                map.pins[m] = (k, *x);
            }
        }
        if !r.motors[m].unused {
            driven |= 1 << m;
        }
    }
    let g = crate::tables::motor_groups(&r.motors, groups).unwrap();
    (map, driven, g)
}

/// The firmware's glue on bigfoot's Manta (motor groups slice 4): the
/// words the image is built with are slice 1's bigfoot map for M1..M5
/// (so slice 1's played-pin tests hold for the image's words), the group
/// table is the Z group, the limit table 3 split and 13 joined (the Z
/// group's DIR on ports B and G: one extra DIR event per reversal); then a
/// sequence through `switch_grouping` (the firmware's and the simulator's
/// switch) played on the pins: a split correction with the Z motors in
/// opposite directions at the split limit, a join refused while a member
/// has steps staged (nothing changed), the join with M5 inverted, joined
/// moves at the joined limit with the belts, a repeated join (same mask
/// accepted, another `Mismatch`), a split and a rejoin without inversion.
/// Every pin rule per motor, counts and directions exact per member, the
/// joined members on the leader's instants; every sample within the limit
/// in force (the image's `Late` check).
#[cfg(feature = "build")]
#[test]
fn firmware_glue_on_bigfoots_manta() {
    use kiseki_proto::MotorGroupError as E;
    let (map, driven, groups) = board_map::<8, 3>(
        "btt-manta-m8p-v2.0.board.kdl",
        &["M6", "M7", "M8"],
        "M3+M4+M5",
    );
    assert_eq!(driven, 0b1_1111);
    assert_eq!(groups, [BIGFOOT_Z, 0, 0, 0]);
    let hand: Map<5, 3> = map_of(BIGFOOT);
    // (`MotorBits::step` is the port-0 word, which a merger with a word
    // per STEP port does not read.)
    for m in 0..5 {
        let (a, b) = (map.bits[m], hand.bits[m]);
        assert_eq!(
            (a.dir_port, a.dir_fwd, a.dir_rev),
            (b.dir_port, b.dir_fwd, b.dir_rev)
        );
        assert_eq!(map.step[m], hand.step[m], "M{}", m + 1);
    }
    for m in 5..8 {
        assert_eq!(map.step[m], [0; 3]);
    }
    let chip = RingChip::new(H7_RING, 8, 3);
    let dirs = group_dir_ports(&motor_dir_ports(&map.bits), &groups);
    let limits = grouping_limits(chip, driven, &groups, &dirs);
    assert_eq!((limits[0], limits[1]), (3, 13));
    let budget = grouping_limit(chip, driven, &groups, &dirs, 0).event_budget;
    let base = 3_000u32;
    let mut rig: Rig<8, 3> = Rig::new(map, driven, groups, H7T, H7, budget, base, 0);
    rig.merger = rig.merger.with_limits(limits);
    assert_eq!(rig.merger.limit(), 3);
    let mut limit = limits[0];
    let mut now = base;
    let mut pos = [0i64; 8];
    // One tick: each (slot, velocity) sampled, the limit in force checked.
    fn tick(
        rig: &mut Rig<8, 3>,
        now: &mut u32,
        pos: &mut [i64; 8],
        moves: &[(usize, i64)],
        limit: u8,
    ) {
        for &(slot, v) in moves {
            let before = pos[slot].div_euclid(ONE);
            pos[slot] = rig.sample(slot, pos[slot], v as i32, *now + LEAD);
            let steps = (pos[slot].div_euclid(ONE) - before).unsigned_abs();
            assert!(steps <= u64::from(limit), "slot {slot}: {steps} > {limit}");
        }
        rig.end_tick(*now);
        *now += H7T;
    }
    // Split: a Z tilt correction, M3 and M4 up, M5 down, at the split limit.
    for _ in 0..30 {
        tick(
            &mut rig,
            &mut now,
            &mut pos,
            &[(2, 5 * ONE / 2), (3, 2 * ONE), (4, -(3 * ONE))],
            limit,
        );
    }
    // A join with a member's steps staged: Busy, nothing changed.
    pos[3] = rig.sample(3, pos[3], (ONE + 1) as i32, now + LEAD);
    let staged = rig.merger.table().clone();
    assert_eq!(
        switch_grouping(&mut rig.merger, 0, Some(1 << 4)),
        Err(E::Busy)
    );
    assert_eq!(rig.merger.table(), &staged);
    assert_eq!(rig.merger.joined(), 0);
    now = rig.drain(now);
    // The join (M5 inverted relative to M3): the joined limit.
    limit = switch_grouping(&mut rig.merger, 0, Some(1 << 4)).unwrap();
    assert_eq!(limit, 13);
    assert_eq!(switch_grouping(&mut rig.merger, 0, Some(1 << 4)), Ok(13));
    assert_eq!(
        switch_grouping(&mut rig.merger, 0, Some(0)),
        Err(E::Mismatch)
    );
    assert_eq!(
        switch_grouping(&mut rig.merger, 0, Some(1 << 2)),
        Err(E::BadInvert)
    );
    assert_eq!(
        switch_grouping(&mut rig.merger, 1, None),
        Err(E::NoSuchGroup)
    );
    let at_join = [rig.want[2].len(), rig.want[3].len(), rig.want[4].len()];
    for k in 0..60u32 {
        let v = if k < 30 {
            6 * ONE + 77
        } else {
            -(13 * ONE / 2)
        };
        tick(
            &mut rig,
            &mut now,
            &mut pos,
            &[(2, v), (0, 5 * ONE + 3), (1, -(4 * ONE + 9))],
            limit,
        );
    }
    now = rig.drain(now);
    let joined_steps = rig.want[2].len() - at_join[0];
    // Split, then each Z motor alone again, then a rejoin without inversion.
    limit = switch_grouping(&mut rig.merger, 0, None).unwrap();
    assert_eq!(limit, 3);
    for _ in 0..20 {
        tick(
            &mut rig,
            &mut now,
            &mut pos,
            &[(2, -(2 * ONE)), (3, 3 * ONE), (4, ONE / 2)],
            limit,
        );
    }
    now = rig.drain(now);
    limit = switch_grouping(&mut rig.merger, 0, Some(0)).unwrap();
    assert_eq!(limit, 13);
    for _ in 0..20 {
        tick(&mut rig, &mut now, &mut pos, &[(2, 4 * ONE)], limit);
    }
    rig.drain(now);
    let pins = check(&rig);
    // Joined: M4 and M5 on M3's instants, M5 opposite (inverted).
    assert!(joined_steps > 300, "{joined_steps}");
    for k in 0..joined_steps {
        let (t, d) = pins[2].steps[at_join[0] + k];
        assert_eq!(
            pins[3].steps[at_join[1] + k],
            (t, d),
            "M4 with M3, step {k}"
        );
        assert_eq!(
            pins[4].steps[at_join[2] + k],
            (t, -d),
            "M5 inverted, step {k}"
        );
    }
    assert_eq!(rig.merger.stats.lost, 0);
}

/// The firmware's glue on the SKR Mini E3 V3.0 (one STEP port, the G0
/// player): X+Y a group of two, limits 5 split and 8 joined (proposal
/// section 7), a join and joined moves at the joined limit, a split and
/// independent moves; every pin rule, counts exact per motor.
#[cfg(feature = "build")]
#[test]
fn firmware_glue_on_the_skr_with_a_pair() {
    let (map, driven, groups) = board_map::<4, 1>("btt-skr-mini-e3-v3.0.board.kdl", &[], "X+Y");
    assert_eq!((driven, groups), (0b1111, [0b11, 0, 0, 0]));
    let chip = RingChip::new(G0_RING, 4, 1);
    let dirs = group_dir_ports(&motor_dir_ports(&map.bits), &groups);
    assert_eq!(dirs, [1, 0, 0, 0], "X and Y DIR on port B");
    let limits = grouping_limits(chip, driven, &groups, &dirs);
    assert_eq!((limits[0], limits[1]), (5, 8));
    let budget = grouping_limit(chip, driven, &groups, &dirs, 0).event_budget;
    let base = 9_000u32;
    let mut rig: Rig<4, 1> = Rig::new(map, driven, groups, G0T, G0, budget, base, 0);
    rig.merger = rig.merger.with_limits(limits);
    let mut now = base;
    let mut pos = [0i64; 4];
    let lead = LEAD_TICKS * G0T;
    let limit = switch_grouping(&mut rig.merger, 0, Some(0)).unwrap();
    assert_eq!(limit, 8);
    for k in 0..40u32 {
        let v = if k < 20 { 15 * ONE / 2 } else { -(7 * ONE) };
        for (slot, v) in [(0usize, v), (2, 3 * ONE + 5), (3, -(2 * ONE))] {
            let before = pos[slot].div_euclid(ONE);
            pos[slot] = rig.sample(slot, pos[slot], v as i32, now + lead);
            assert!((pos[slot].div_euclid(ONE) - before).unsigned_abs() <= u64::from(limit));
        }
        rig.end_tick(now);
        now += G0T;
    }
    now = rig.drain(now);
    assert_eq!(switch_grouping(&mut rig.merger, 0, None), Ok(5));
    for _ in 0..20 {
        for (slot, v) in [(0usize, 4 * ONE), (1, -(4 * ONE))] {
            pos[slot] = rig.sample(slot, pos[slot], v as i32, now + lead);
        }
        rig.end_tick(now);
        now += G0T;
    }
    rig.drain(now);
    let pins = check(&rig);
    assert!(pins[0].steps.len() > 200);
}

/// The firmware's glue on the Octopus V1.1 H723 test image
/// (`full/octopus-precise-ring-groups`, review note 7): the words
/// `tables` gives `build.rs` from the board file are the map read by hand
/// from the same file (STEP ports C, E, F, G; MOTOR7's DIR on PA14), the
/// group table is A, B and the Z group, the DIR ports per group 2, 2, 3,
/// the limit table 1 split, 12 all joined; then every group joined (Z
/// with MOTOR6 inverted), joined moves at the joined limit with
/// reversals, Z split and its members alone; every pin rule per motor,
/// counts and directions exact.
#[cfg(feature = "build")]
#[test]
fn firmware_glue_on_the_octopus_with_three_groups() {
    let (map, driven, groups) = board_map::<8, 4>(
        "btt-octopus-v1.1-h723.board.kdl",
        &[],
        "MOTOR0+MOTOR1,MOTOR2+MOTOR3,MOTOR4+MOTOR5+MOTOR6+MOTOR7",
    );
    assert_eq!(driven, 0xFF);
    assert_eq!(groups, [0b11, 0b1100, 0b1111_0000, 0]);
    let hand: Map<8, 4> = map_of(OCTOPUS);
    for m in 0..8 {
        let (a, b) = (map.bits[m], hand.bits[m]);
        assert_eq!(
            (a.dir_port, a.dir_fwd, a.dir_rev),
            (b.dir_port, b.dir_fwd, b.dir_rev),
            "MOTOR{m} DIR"
        );
        assert_eq!(map.step[m], hand.step[m], "MOTOR{m} STEP");
    }
    let chip = RingChip::new(H7_RING, 8, 4);
    let dirs = group_dir_ports(&motor_dir_ports(&map.bits), &groups);
    assert_eq!(dirs, [2, 2, 3, 0]);
    let limits = grouping_limits(chip, driven, &groups, &dirs);
    assert_eq!(limits[..8], [1, 1, 1, 2, 3, 7, 7, 12]);
    let budget = grouping_limit(chip, driven, &groups, &dirs, 0).event_budget;
    let base = 5_000u32;
    let mut rig: Rig<8, 4> = Rig::new(map, driven, groups, H7T, H7, budget, base, 0);
    rig.merger = rig.merger.with_limits(limits);
    let mut now = base;
    let mut pos = [0i64; 8];
    fn tick(rig: &mut Rig<8, 4>, now: &mut u32, pos: &mut [i64; 8], moves: &[(usize, i64)]) {
        let limit = rig.merger.limit();
        for &(slot, v) in moves {
            let before = pos[slot].div_euclid(ONE);
            pos[slot] = rig.sample(slot, pos[slot], v as i32, *now + LEAD);
            let steps = (pos[slot].div_euclid(ONE) - before).unsigned_abs();
            assert!(steps <= u64::from(limit), "slot {slot}: {steps} > {limit}");
        }
        rig.end_tick(*now);
        *now += H7T;
    }
    assert_eq!(switch_grouping(&mut rig.merger, 0, Some(0)), Ok(1));
    assert_eq!(switch_grouping(&mut rig.merger, 1, Some(0)), Ok(2));
    assert_eq!(switch_grouping(&mut rig.merger, 2, Some(1 << 6)), Ok(12));
    for k in 0..60u32 {
        let s = if (k / 15) % 2 == 0 { 1 } else { -1 };
        tick(
            &mut rig,
            &mut now,
            &mut pos,
            &[
                (0, s * (11 * ONE + 13)),
                (2, -s * (23 * ONE / 2)),
                (4, s * (12 * ONE - 7)),
            ],
        );
    }
    now = rig.drain(now);
    assert_eq!(switch_grouping(&mut rig.merger, 2, None), Ok(2));
    for _ in 0..20 {
        tick(
            &mut rig,
            &mut now,
            &mut pos,
            &[(4, ONE / 2), (5, -ONE), (6, ONE), (7, -(ONE / 3))],
        );
    }
    rig.drain(now);
    let pins = check(&rig);
    // Joined: MOTOR6 opposite to MOTOR4, the others with their leader.
    let n = pins[4].steps.len();
    assert!(n > 500, "{n}");
    assert_eq!(pins[1].steps, pins[0].steps);
    assert_eq!(pins[3].steps, pins[2].steps);
    assert_eq!(rig.merger.stats.lost, 0);
}

// ------------------------------------------------------------ pinned limits

/// FNV-1a over 32-bit words.
fn fnv(h: &mut u64, v: u32) {
    for b in v.to_le_bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

fn fnv_limits(h: &mut u64, l: &RingLimits) {
    for v in [
        l.steps_per_tick,
        l.motors,
        l.event_budget,
        l.share,
        l.budget,
        l.handler,
        l.tick_cost,
        l.catch_up_budget,
        l.catch_up_cost,
    ] {
        fnv(h, v);
    }
}

/// Group shapes the pinned tables cover (driven mask, groups, DIR port
/// per motor).
const PIN_SHAPES: [(u8, [u8; 4], [u8; 8]); 5] = [
    (0b1111, [0b1100, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0, 0]),
    (0b1111, [0b1100, 0, 0, 0], [0, 0, 1, 2, 0, 0, 0, 0]),
    (
        0b0011_1111,
        [0b0011_1100, 0, 0, 0],
        [0, 1, 2, 3, 2, 3, 0, 0],
    ),
    (
        0b1111_1111,
        [0b0000_0011, 0b0000_1100, 0b0011_0000, 0b1100_0000],
        [0, 1, 2, 3, 4, 0, 1, 2],
    ),
    (0b0111, [0b0110, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0, 0]),
];

/// The G0 and H7 precise-ring limits as built before the family table
/// (stage 4 of the step-output consolidation): every field of every
/// plain limit for every motor, track and STEP port count a board can
/// have, and every grouping table of the shapes above, hashed. A change
/// of any G0 or H7 limit changes the hash.
#[test]
fn g0_and_h7_ring_limits_are_pinned() {
    let mut g = 0xcbf2_9ce4_8422_2325u64;
    let mut h = g;
    for m in 1..=8u32 {
        for k in m..=8u32 {
            fnv_limits(&mut g, &g0_ring(m, k));
            for p in 1..=MAX_STEP_PORTS as u32 {
                fnv_limits(&mut h, &h7_ring(m, k, p));
            }
        }
    }
    let mut gg = 0xcbf2_9ce4_8422_2325u64;
    let mut hg = gg;
    for (driven, groups, dir_port) in PIN_SHAPES {
        let dirs = group_dir_ports(&dir_port, &groups);
        for tracks in 4..=8u32 {
            for j in 0..GROUPINGS as u8 {
                fnv_limits(
                    &mut gg,
                    &grouping_limit(RingChip::new(G0_RING, tracks, 1), driven, &groups, &dirs, j),
                );
            }
        }
        for p in 1..=MAX_STEP_PORTS as u32 {
            for j in 0..GROUPINGS as u8 {
                fnv_limits(
                    &mut hg,
                    &grouping_limit(RingChip::new(H7_RING, 8, p), driven, &groups, &dirs, j),
                );
            }
        }
    }
    // Readable anchors: the SKR (four motors, four tracks) 5, the EBB36
    // (one motor) 26, the Sovol Zero (three motors, three ports) 14.
    assert_eq!(g0_ring(4, 4).steps_per_tick, 5);
    assert_eq!(g0_ring(1, 1).steps_per_tick, 26);
    assert_eq!(h7_ring(3, 3, 3).steps_per_tick, 14);
    assert_eq!(h7_ring(3, 3, 3).event_budget, 14);
    assert_eq!(
        [g, h, gg, hg],
        [
            0x70f6104ce3088b82,
            0xdd6af13137ca7c55,
            0x281614578490d36b,
            0xfaffd013e2e54d55
        ]
    );
}

/// The F4 and GD32F425 ring limits (ESTIMATES, `F4_RING_COST`): the
/// proposal's figures. A four-motor board with four STEP ports and four
/// tracks 4 steps per 10 kHz tick; eight motors 1; the SV06 ACE main
/// (X, Y and a Z group of two on two ports, three schedules) 6; one motor
/// 19. Every grouping of the SV06 shape and of the Octopus's AWD shape at
/// least 1, a join never lower.
#[test]
fn f4_ring_limits_are_pinned() {
    assert_eq!(f4_ring(4, 4, 4).steps_per_tick, 4);
    assert_eq!(f4_ring(4, 4, 4).event_budget, 13);
    assert_eq!(f4_ring(8, 8, 4).steps_per_tick, 1);
    assert_eq!(f4_ring(3, 3, 2).steps_per_tick, 6);
    assert_eq!(f4_ring(1, 1, 1).steps_per_tick, 19);
    // Four motors on an eight-slot merger (the Octopus board with four
    // driven): 3.
    assert_eq!(f4_ring(4, 8, 4).steps_per_tick, 3);
    let l = f4_ring(4, 4, 4);
    assert_eq!((l.share, l.budget, l.catch_up_budget), (400, 700, 1_200));
    assert!(l.handler <= l.share && l.tick_cost <= l.budget);
    // SV06 ACE main: X, Y, Z1 + Z2 joined on two DIR ports.
    let sv06 = [0b1100, 0, 0, 0];
    let t = grouping_limits(RingChip::new(F4_RING, 4, 2), 0b1111, &sv06, &[2, 0, 0, 0]);
    assert_eq!((t[0], t[1]), (4, 6));
    let awd = [0b0000_0011, 0b0000_1100, 0b1111_0000, 0];
    let t = grouping_limits(RingChip::new(F4_RING, 8, 4), 0xFF, &awd, &[2, 2, 3, 0]);
    for j in 0..GROUPINGS {
        assert!(t[j] >= 1);
        for g in 0..4 {
            assert!(t[j | (1 << g)] >= t[j]);
        }
    }
    std::println!("octopus awd f4 {t:?}");
}

/// The STM32F103 ring's limits (`F1_RING_COST`, ESTIMATES until hwtest
/// 490) at its 5 kHz tick: the SV08 main board (six motors on four STEP
/// ports) split and with its Z group joined, an F103CB toolhead's one
/// motor, and the rules every family's table keeps.
#[test]
fn f1_ring_limits_are_pinned() {
    // An F103CB with one motor on one STEP port (the fixture image; a
    // toolhead's extruder): 16, the event budget.
    let one = f1_ring(1, 1, 1);
    assert_eq!((one.steps_per_tick, one.event_budget), (16, 16));
    // The SV08 main board, every motor its own schedule: 2 (10 000
    // steps/s per motor at 5 kHz), the tick budget's bound.
    let sv08 = f1_ring(6, 6, 4);
    assert_eq!((sv08.steps_per_tick, sv08.event_budget), (2, 13));
    assert_eq!(f1_ring(6, 6, 4).tick_cost, 1312);
    assert_eq!(f1_ring(4, 4, 4).steps_per_tick, 4);
    assert_eq!(f1_ring(3, 3, 4).steps_per_tick, 6);
    assert_eq!(f1_ring(2, 2, 2).steps_per_tick, 11);
    // A merger of fewer tracks is not cheaper than four (`min_tracks`).
    assert_eq!(f1_ring(1, 3, 1), one);
    let l = f1_ring(6, 6, 4);
    assert_eq!((l.share, l.budget, l.catch_up_budget), (800, 1_400, 2_400));
    assert!(l.handler <= l.share && l.tick_cost <= l.budget);
    assert!(l.catch_up_cost <= l.catch_up_budget);
    // The SV08 main board with Z1..Z4 as one group (DIR on ports D and
    // E): 2 split, 6 joined (30 000 steps/s per motor).
    let sv08 = [0b11_1100, 0, 0, 0];
    let t = grouping_limits(
        RingChip::new(F1_RING, 6, 4),
        0b11_1111,
        &sv08,
        &[2, 0, 0, 0],
    );
    assert_eq!((t[0], t[1]), (2, 6));
    for j in 0..GROUPINGS {
        assert!(t[j] >= 1);
        for g in 0..4 {
            assert!(t[j | (1 << g)] >= t[j]);
        }
    }
    // The F103 player: the G0's rules at 8 MHz with the G0's run cap and
    // the M3's entry overhead.
    let ft = F1_RING.timing(8_000_000);
    let gt = G0_RING.timing(8_000_000);
    assert_eq!(
        (ft.high, ft.low, ft.dir_setup, ft.dir_hold, ft.min_period),
        (gt.high, gt.low, gt.dir_setup, gt.dir_hold, gt.min_period)
    );
    assert_eq!(
        (ft.max_events, ft.overhead, ft.lead, ft.near),
        (4, 2, 5, 16)
    );
}
