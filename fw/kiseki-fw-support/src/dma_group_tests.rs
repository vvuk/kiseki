// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor groups in the precise-dma output: every member's pins against
//! the leader's, joins and splits at any point of the play-out, the
//! refusals and the limit tables.

use super::*;
use crate::step_interval::{Chord, Filler};
use crate::step_ring::{
    Decoder, EMPTY_RING, H7_SLOT_TICKS, H7_TICK_SLOTS, RING, h7_dma, step_off_words,
};
use core::sync::atomic::Ordering;
use kiseki_motion_eval::{Evaluator, ONE as Q55, Prepared};
use std::boxed::Box;
use std::vec::Vec;

const ST: u32 = H7_SLOT_TICKS;
const TS: u32 = H7_TICK_SLOTS;
const T: u32 = ST * TS;

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

/// Eight motors over five ports, DIRs and STEPs mixed across ports, one
/// inverted DIR and one active-low STEP (as `step_ring_tests`).
fn octopus_pins() -> [MotorPins; 8] {
    [
        MotorPins::new(0, 13, false, 1, 12, false),
        MotorPins::new(1, 0, false, 2, 1, true),
        MotorPins::new(2, 11, false, 3, 10, false),
        MotorPins::new(3, 3, true, 3, 4, false),
        MotorPins::new(4, 7, false, 4, 6, false),
        MotorPins::new(2, 2, false, 0, 4, false),
        MotorPins::new(0, 8, false, 0, 9, false),
        MotorPins::new(4, 15, false, 1, 14, false),
    ]
}

/// Groups of the tests: Z (motors 1, 2, 5: three STEP ports, motor 5 on
/// motor 2's STEP port) and a pair (3, 6).
const GROUPS: [u8; 4] = [0b0010_0110, 0b0100_1000, 0, 0];

fn rings<const P: usize>() -> Box<[Ring; P]> {
    Box::new([const { EMPTY_RING }; P])
}

fn words<const P: usize>(rings: &[Ring; P], s: u32) -> [Option<u32>; P] {
    core::array::from_fn(|k| Some(rings[k][(s as usize) % RING].load(Ordering::Relaxed)))
}

fn limits(pins: &[MotorPins; 8], groups: &[u8; 4]) -> [u8; GROUPINGS] {
    dma_grouping_limits(&step_rings(pins), 0xFF, groups, true)
}

/// A random segment for a motor.
fn segment(s: &mut u64) -> (Evaluator, u32) {
    let d1 = (rng(s) % (40 * Q55 as u64)) as i64 - 20 * Q55;
    let dur = 5 + (rng(s) % 60) as u32;
    let d2 = if rng(s).is_multiple_of(2) {
        -2 * d1 / i64::from(dur)
    } else {
        0
    };
    let mut e = Evaluator::new(0);
    e.load_prepared(&Prepared {
        d1,
        d2,
        d3: 0,
        duration: dur,
    })
    .ok();
    (e, dur)
}

/// Random streams on every schedule of the grouping in force, joins and
/// splits between ticks at random (every motor idle in fw-core's sense:
/// no stream, though the rings still play out what was placed), random
/// lock-outs: every step on the pins in the slot rules (no violation,
/// whatever the switches), a joined member's every step in the slot of
/// the leader's step with the leader's direction (opposite when
/// inverted), and the unplayed count per motor exact at every stop.
fn joined_property(seed: u64) {
    let pins = octopus_pins();
    let mut s = seed;
    let t_s = rng(&mut s) as u32;
    let mut g: DmaGroups<8, 5> = DmaGroups::new(pins, GROUPS, limits(&pins, &GROUPS));
    let mut r: Renderer<8, 5, ST> = Renderer::new(pins, TS).unwrap();
    let ring = rings::<5>();
    r.arm(&ring, t_s);
    let mut dec: Decoder<8, 5> = Decoder::new(pins);
    let mut filler: Filler<8> = Filler::new(T).unwrap();
    let mut played = 0u32;
    let mut placed = [0i64; 8];
    let mut net = [0i64; 8];
    let mut ev: Vec<Evaluator> = (0..8).map(|_| Evaluator::new(0)).collect();
    let mut now = t_s;
    let mut joined_steps = 0u32;
    let mut switches = 0u32;
    let mut stops = 0u32;
    let mut idle_until = 0u32;
    let mut pause_until = 0u32;
    let mut quiet = false;
    let mut stop_at = 100 + (rng(&mut s) % 200) as u32;
    for k in 0..1500u32 {
        let late = (rng(&mut s) % u64::from(3 * T / 4)) as u32;
        let t = now.wrapping_add(late);
        // Play to the tick: per slot, every step with its motor; a joined
        // member's step must sit in the slot of its leader's.
        let end = r.slot_of(t).wrapping_add(1);
        while (end.wrapping_sub(played) as i32) > 0 {
            let sl = played;
            let mut at = [0i8; 8];
            dec.play(sl, &words(&ring, sl), |m, d| at[m] = d);
            for m in 0..8 {
                net[m] += i64::from(at[m]);
            }
            for (gi, &mask) in GROUPS.iter().enumerate() {
                if g.joined() & (1 << gi) == 0 || mask == 0 {
                    continue;
                }
                let lead = mask.trailing_zeros() as usize;
                let inv = g.words[gi].invert;
                for m in 0..8 {
                    if mask & (1 << m) == 0 || m == lead {
                        continue;
                    }
                    // A group joined at this tick may still play its
                    // members' own earlier steps: compare only where the
                    // leader stepped while joined (both or neither).
                    if at[lead] != 0 || at[m] != 0 {
                        if at[lead] != 0 && at[m] != 0 {
                            let want = if inv & (1 << m) != 0 {
                                -at[lead]
                            } else {
                                at[lead]
                            };
                            assert_eq!(at[m], want, "seed {seed} slot {sl} motor {m}");
                            joined_steps += 1;
                        } else {
                            // A step of one without the other: only in the
                            // play-out of a switch (before `idle_until`).
                            assert!(
                                (idle_until.wrapping_sub(sl) as i32) > 0,
                                "seed {seed} slot {sl}: motor {m} and leader {lead} out of step"
                            );
                        }
                    }
                }
            }
            played = sl.wrapping_add(1);
        }
        r.advance(t);
        r.clear(&ring);
        if k == stop_at {
            // A lock-out: the unplayed steps per motor, exactly.
            let pos = [played; 5];
            let pend = r.pending(&ring, &pos);
            for m in 0..8 {
                assert_eq!(
                    i64::from(pend[m]),
                    placed[m] - net[m],
                    "seed {seed} tick {k} motor {m}"
                );
            }
            r.drop_all(&ring, &pos);
            dec.write(&step_off_words(&pins));
            let rearm = t.wrapping_add(T);
            r.arm(&ring, rearm);
            played = 0;
            dec = Decoder::new(pins);
            placed = [0; 8];
            net = [0; 8];
            now = rearm;
            idle_until = 0;
            stop_at = k + 100 + (rng(&mut s) % 200) as u32;
            stops += 1;
            continue;
        }
        // Every 80 ticks a quiet phase: no new stream until every motor
        // is idle, then sometimes a group is switched.
        if k % 80 == 0 {
            quiet = true;
        }
        if quiet && ev.iter().all(|e| e.is_idle()) {
            quiet = false;
            if !rng(&mut s).is_multiple_of(4) {
                let gi = (rng(&mut s) % 2) as u8;
                let mask = GROUPS[usize::from(gi)];
                let followers = mask & mask.wrapping_sub(1);
                let join = if g.joined() & (1 << gi) != 0 {
                    None
                } else {
                    Some((rng(&mut s) as u8) & followers)
                };
                assert!(g.switch(gi, join).is_ok(), "seed {seed}");
                switches += 1;
                // What was placed before the switch plays out within the
                // lead and the tick: members and leader may differ there.
                idle_until = r.slot_of(t).wrapping_add(4 * TS);
            }
            // A pause of a few ticks, sometimes none.
            pause_until = k + (rng(&mut s) % 3) as u32;
        }
        let limit = i32::from(g.limit());
        for m in 0..8usize {
            // Joined members other than the leader get no sample.
            let joined_follower = GROUPS.iter().enumerate().any(|(gi, &mask)| {
                g.joined() & (1 << gi) != 0
                    && mask & (1 << m) != 0
                    && mask.trailing_zeros() as usize != m
            });
            if joined_follower {
                continue;
            }
            if ev[m].is_idle() {
                if quiet || k < pause_until || !rng(&mut s).is_multiple_of(4) {
                    continue;
                }
                ev[m] = segment(&mut s).0;
            }
            let steps = ev[m].advance();
            if steps == 0 {
                continue;
            }
            let steps = steps.clamp(-limit, limit);
            let (f, d) = ev[m].chord_before_last();
            let at = now.wrapping_add(2 * T);
            let e = filler.entry(m, steps, Chord::from_q55(f, d), at).unwrap();
            let n = g.render(&mut r, &ring, m, &e, t);
            assert_eq!(n, steps.unsigned_abs(), "seed {seed} tick {k} motor {m}");
            let members = g.joined_of(m).map_or(1u8 << m, |(_, w)| w.members);
            let inv = g.joined_of(m).map_or(0, |(_, w)| w.invert);
            for x in 0..8 {
                if members & (1 << x) != 0 {
                    let sg = if inv & (1 << x) != 0 { -1 } else { 1 };
                    placed[x] += sg * i64::from(steps.signum()) * i64::from(n);
                }
            }
        }
        now = now.wrapping_add(T);
    }
    assert!(
        stops >= 3 && switches >= 3,
        "seed {seed}: {stops} stops, {switches} switches"
    );
    assert!(joined_steps > 0, "seed {seed}");
    assert_eq!(dec.violations, 0, "seed {seed}");
    assert_eq!(r.stats.lost, 0, "seed {seed}");
}

#[test]
fn members_step_with_the_leader_on_every_pin() {
    for seed in 1..=24u64 {
        joined_property(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    }
}

/// A group of the leader alone renders exactly what the plain renderer
/// does: the same words in every ring, the same statistics.
#[test]
fn group_of_one_equals_the_plain_render() {
    let pins = octopus_pins();
    for seed in 1..=8u64 {
        let mut s = seed * 7919;
        let t_s = rng(&mut s) as u32;
        let (ra, rb) = (rings::<5>(), rings::<5>());
        let mut a: Renderer<8, 5, ST> = Renderer::new(pins, TS).unwrap();
        let mut b = a;
        a.arm(&ra, t_s);
        b.arm(&rb, t_s);
        let mut filler: Filler<8> = Filler::new(T).unwrap();
        let mut ev = Evaluator::new(0);
        let mut now = t_s;
        for m in [0usize, 1, 3, 7] {
            let g = GroupPins::<5>::new(&pins, 1 << m, 0).unwrap();
            for k in 0..300u32 {
                let late = (rng(&mut s) % u64::from(3 * T / 4)) as u32;
                let t = now.wrapping_add(late);
                a.advance(t);
                a.clear(&ra);
                b.advance(t);
                b.clear(&rb);
                if ev.is_idle() {
                    ev = segment(&mut s).0;
                }
                let steps = ev.advance().clamp(-21, 21);
                if steps != 0 {
                    let (f, d) = ev.chord_before_last();
                    let e = filler
                        .entry(m, steps, Chord::from_q55(f, d), now.wrapping_add(2 * T))
                        .unwrap();
                    assert_eq!(a.render(&ra, m, &e, t), b.render_group(&rb, &g, &e, t));
                }
                for x in 0..5 {
                    for w in 0..RING {
                        assert_eq!(
                            ra[x][w].load(Ordering::Relaxed),
                            rb[x][w].load(Ordering::Relaxed),
                            "seed {seed} motor {m} tick {k} ring {x} word {w}"
                        );
                    }
                }
                assert_eq!(a.stats, b.stats);
                now = now.wrapping_add(T);
            }
        }
    }
}

#[test]
fn switch_refusals_and_repeats() {
    let pins = octopus_pins();
    let l = limits(&pins, &GROUPS);
    let mut g: DmaGroups<8, 5> = DmaGroups::new(pins, GROUPS, l);
    assert_eq!(g.switch(2, Some(0)), Err(MotorGroupError::NoSuchGroup));
    assert_eq!(g.switch(9, None), Err(MotorGroupError::NoSuchGroup));
    // The leader's bit, a motor outside the group.
    assert_eq!(g.switch(0, Some(0b10)), Err(MotorGroupError::BadInvert));
    assert_eq!(g.switch(0, Some(0b1000)), Err(MotorGroupError::BadInvert));
    assert_eq!(g.joined(), 0);
    assert_eq!(g.switch(0, None), Ok(l[0]));
    assert_eq!(g.switch(0, Some(0b0010_0000)), Ok(l[1]));
    assert_eq!(g.switch(0, Some(0b0010_0000)), Ok(l[1]));
    assert_eq!(g.switch(0, Some(0)), Err(MotorGroupError::Mismatch));
    assert_eq!(g.switch(1, Some(0b0100_0000)), Ok(l[3]));
    assert_eq!(g.limit(), l[3]);
    assert_eq!(g.switch(0, None), Ok(l[2]));
    assert_eq!(g.switch(1, None), Ok(l[0]));
    // Two members on one DIR pin, one inverted: one word would set and
    // reset it.
    let mut shared = pins;
    shared[2] = MotorPins::new(2, 11, false, 2, 1, true);
    let mut g: DmaGroups<8, 5> = DmaGroups::new(shared, GROUPS, l);
    assert_eq!(g.switch(0, Some(0b0100)), Err(MotorGroupError::BadInvert));
    assert_eq!(g.joined(), 0);
    assert_eq!(g.switch(0, Some(0)), Ok(l[1]));
}

/// A sample for a joined member other than the leader cannot reach the
/// pins: counted lost, nothing written.
#[test]
fn follower_sample_is_lost() {
    let pins = octopus_pins();
    let mut g: DmaGroups<8, 5> = DmaGroups::new(pins, GROUPS, limits(&pins, &GROUPS));
    g.switch(0, Some(0)).unwrap();
    let ring = rings::<5>();
    let mut r: Renderer<8, 5, ST> = Renderer::new(pins, TS).unwrap();
    r.arm(&ring, 0);
    let mut filler: Filler<8> = Filler::new(T).unwrap();
    let e = filler
        .entry(2, 3, Chord::from_q55(0, 3 * Q55), 2 * T)
        .unwrap();
    assert_eq!(g.render(&mut r, &ring, 2, &e, 0), 0);
    assert_eq!(r.stats.lost, 3);
    assert!(
        ring.iter()
            .all(|x| x.iter().all(|w| w.load(Ordering::Relaxed) == 0))
    );
}

#[test]
fn limit_tables_pinned() {
    let pins = octopus_pins();
    let l = limits(&pins, &GROUPS);
    // Split: the plain image's limit (eight motors, DIR across ports).
    assert_eq!(u32::from(l[0]), h7_dma(8, true).steps_per_tick);
    assert_eq!(l, [21; 16]);
    // A model below the reversal rule: every grouping from the fill's
    // model, a join never lower.
    let mut s = 99u64;
    for _ in 0..2000 {
        let mut groups = [0u8; 4];
        let mut free = 0xFFu8;
        for g in &mut groups {
            let m = (rng(&mut s) as u8) & free;
            if m.count_ones() >= 2 {
                *g = m;
                free &= !m;
            }
        }
        let rings = core::array::from_fn(|_| (rng(&mut s) % 5) as u8);
        for j in 0..16u8 {
            let a = dma_grouping_limit(&rings, 0xFF, &groups, j, true);
            assert!(a >= 1);
            for b in 0..4 {
                if j & (1 << b) == 0 {
                    let c = dma_grouping_limit(&rings, 0xFF, &groups, j | (1 << b), true);
                    assert!(c >= a, "{groups:?} {j:#b} + {b}: {c} < {a}");
                }
            }
        }
    }
    // The fill's model at its edge: 30 placements with 8 schedules does
    // not fit 21, the joined grouping with fewer schedules does.
    assert!(h7_dma_grouped(8, 30, 0, true) < 21);
    assert_eq!(h7_dma_grouped(4, 8, 2, true), 21);
}

/// A joined group with one member's DIR on another ring than its STEP
/// (the leader here on rings 0 and 1, the inverted member on 2 and 2):
/// up to [`crate::step_ring::SKEW`] slots behind on any one ring (a stream
/// that lost pacing requests, which the position check cannot see), every
/// member's steps still go in their commanded direction and keep the DIR
/// hold and setup: the group's DIR words keep the cross-ring skew for
/// every member.
#[test]
fn group_ring_behind_by_the_skew_keeps_dir_and_step_in_order() {
    use crate::step_ring::SKEW;
    let pins = [
        MotorPins::new(0, 1, false, 1, 7, false),
        MotorPins::new(2, 3, false, 2, 2, false),
    ];
    let g = GroupPins::<3>::new(&pins, 0b11, 0b10).unwrap();
    for lag_ring in 0..3usize {
        for lag in 0..=SKEW {
            let rg = rings::<3>();
            let mut r: Renderer<2, 3, ST> = Renderer::new(pins, TS).unwrap();
            r.arm(&rg, 0);
            let mut filler: Filler<2> = Filler::new(T).unwrap();
            let mut dec = Decoder::<2, 3>::new(pins);
            let mut log = Vec::new();
            let mut cmd: Vec<i8> = Vec::new();
            let mut played = 0u32;
            for k in 0..60u32 {
                let now = k * T;
                let s = r.slot_of(now);
                while played <= s {
                    let w: [Option<u32>; 3] = core::array::from_fn(|x| {
                        let at = if x == lag_ring {
                            played.checked_sub(lag)
                        } else {
                            Some(played)
                        };
                        at.map(|a| rg[x][(a as usize) % RING].load(Ordering::Relaxed))
                    });
                    dec.play(played, &w, |m, d| log.push((m, d)));
                    played += 1;
                }
                r.advance(now.saturating_sub(lag * ST));
                r.clear(&rg);
                r.advance(now);
                if k < 50 {
                    let sign = if (k / 3) % 2 == 0 { 1 } else { -1 };
                    let steps = sign * 8;
                    let e = filler
                        .entry(
                            0,
                            steps,
                            Chord {
                                frac: 0,
                                d1: steps << 24,
                            },
                            (k + 2) * T,
                        )
                        .unwrap();
                    assert_eq!(r.render_group(&rg, &g, &e, now), 8);
                    cmd.extend(core::iter::repeat_n(sign as i8, 8));
                }
            }
            let of =
                |m: usize| -> Vec<i8> { log.iter().filter(|e| e.0 == m).map(|e| e.1).collect() };
            assert_eq!(of(0), cmd, "ring {lag_ring} {lag} slots late");
            let inv: Vec<i8> = cmd.iter().map(|d| -d).collect();
            assert_eq!(of(1), inv, "ring {lag_ring} {lag} slots late");
            assert_eq!(dec.violations, 0, "ring {lag_ring} {lag} slots late");
        }
    }
}
