// SPDX-License-Identifier: MIT OR Apache-2.0

//! The controller on a simulated bus, with a conventional controller and
//! with others of its kind.

mod common;

use common::Rng;
use common::frames::{extended, random, standard};
use common::world::{BIT, Controller, Fault, Place, US, Wire, World, cancel, recover};
use rp_pio_can::{BusError, BusState, Config, ExtendedId, Filter, Frame, Id, Outcome, StandardId};

#[derive(Clone, Copy, Debug)]
struct Setting {
    place: Place,
    peer: Place,
    cable: i64,
    latency: (i64, i64),
    access: (i64, i64),
    /// The other node is one of ours, not the reference.
    ours: bool,
    forced_keeps_delay: bool,
}

impl Default for Setting {
    fn default() -> Self {
        Self {
            place: Place::default(),
            peer: Place::default(),
            cable: 0,
            latency: (2 * US, 2 * US),
            access: (24_000, 80_000),
            ours: false,
            forced_keeps_delay: false,
        }
    }
}

impl Setting {
    fn world(&self) -> World {
        let mut w = World::new();
        w.cable = self.cable;
        w.add_pio(self.place);
        if self.ours {
            w.add_pio(self.peer);
        } else {
            w.add_reference(self.peer);
        }
        for i in 0..=usize::from(self.ours) {
            w.pio(i).latency = self.latency;
            w.pio(i).access = self.access;
            w.pio(i).pio.forced_keeps_delay = self.forced_keeps_delay;
        }
        w
    }
}

fn sorted(frames: &[Frame]) -> Vec<String> {
    let mut v: Vec<_> = frames.iter().map(|f| format!("{f:?}")).collect();
    v.sort();
    v
}

/// Send `counts` frames from node 0 and node 1, all at once, and return
/// them.
fn exchange(w: &mut World, seed: u64, counts: [usize; 2]) -> [Vec<Frame>; 2] {
    let mut rng = Rng(seed);
    [0, 1].map(|i| {
        let frames: Vec<_> = (0..counts[i]).map(|_| random(&mut rng, i as u32)).collect();
        frames.iter().for_each(|f| w.send(i, *f));
        frames
    })
}

/// Everything arrives once and nobody sees an error.
fn clean(s: Setting, seed: u64, counts: [usize; 2]) -> Result<(), String> {
    let mut w = s.world();
    let sent = exchange(&mut w, seed, counts);
    // The longest frame is 160 bits with its gap.
    w.run((counts[0] + counts[1] + 2) as i64 * 175 * BIT);
    let story = format!("{s:?} seed {seed}\n{}\n{}", w.story(0), w.story(1));
    for (from, to) in [(0, 1), (1, 0)] {
        if sorted(w.received(to)) != sorted(&sent[from]) {
            return Err(format!("{from} to {to}: {story}"));
        }
    }
    let quiet = w.pio(0).errors.is_empty()
        && if s.ours {
            w.pio(1).errors.is_empty()
        } else {
            let r = w.reference(1);
            r.errors.is_empty() && r.overloads == 0
        };
    if quiet { Ok(()) } else { Err(story) }
}

/// One way, the other way, and both at once.
fn clean_every_way(s: Setting) -> Result<(), String> {
    for ours in [false, true] {
        let s = Setting { ours, ..s };
        clean(s, 1, [12, 0])?;
        clean(s, 2, [0, 12])?;
        clean(s, 3, [10, 10])?;
    }
    Ok(())
}

/// Two crystals differ by about 0.01 %.
#[test]
fn clocks_that_differ() {
    for ppm in [
        -15_000, -10_000, -5_000, -1_000, -100, 100, 1_000, 5_000, 10_000, 15_000,
    ] {
        let peer = Place {
            ppm,
            ..Place::default()
        };
        clean_every_way(Setting {
            peer,
            ..Setting::default()
        })
        .unwrap();
    }
}

/// Transceivers and cable, up to 750 ns there and back.
#[test]
fn propagation_delay() {
    for loop_ in [50, 100, 150, 200, 250] {
        for cable in [0, 50, 100, 150, 200] {
            if 2 * (loop_ + cable) > 750 {
                continue;
            }
            let place = Place {
                ppm: 0,
                loop_delay: (loop_ * 1_000, loop_ * 1_000 + 30_000),
            };
            let peer = Place { ppm: 300, ..place };
            clean_every_way(Setting {
                place,
                peer,
                cable: cable * 1_000,
                ..Setting::default()
            })
            .unwrap();
        }
    }
}

/// Both nodes always have something to send, with everything else drawn at
/// random.
#[test]
fn a_saturated_bus() {
    for seed in 0..48 {
        let mut r = Rng(1000 + seed);
        let delay = r.range(6, 22) * 10_000;
        let place = Place {
            ppm: 0,
            loop_delay: (delay, delay + r.range(0, 59) * 1_000),
        };
        let s = Setting {
            place,
            access: (24_000, 80_000),
            peer: Place {
                ppm: r.range(-10_000, 10_000),
                ..place
            },
            cable: [0, 20_000, 50_000, 100_000][r.range(0, 3) as usize],
            latency: (US / 2, r.range(1, 8) * US),
            ours: seed % 2 == 0,
            forced_keeps_delay: seed % 4 < 2,
        };
        clean(s, seed, [40, 40]).unwrap();
    }
}

/// Two nodes start at nearly the same time, on a bus that was free.
#[test]
fn starts_that_collide() {
    for ours in [false, true] {
        for offset in (-3_000..3_000).step_by(75) {
            let mut w = Setting {
                ours,
                ..Setting::default()
            }
            .world();
            w.run(60 * US);
            for (id, first) in [(0x155, true), (0x156, false), (0x155, false), (0x156, true)] {
                let frames = [
                    standard(id, &[1]),
                    standard(if id == 0x155 { 0x156 } else { 0x155 }, &[2]),
                ];
                let i = usize::from(!first);
                w.send(i, frames[i]);
                w.run((3_000 + offset) * 1_000);
                w.send(1 - i, frames[1 - i]);
                w.run(400 * US);
                assert_eq!(w.received(1).last(), Some(&frames[0]), "{offset}");
                assert_eq!(w.received(0).last(), Some(&frames[1]), "{offset}");
            }
            assert!(w.pio(0).errors.is_empty(), "{offset} {}", w.story(0));
            if !ours {
                assert!(w.reference(1).errors.is_empty(), "{offset} {}", w.story(1));
            }
        }
    }
}

/// The only receiver acknowledges every frame as long as its interrupt has
/// begun and decoded the bits within 11 us.
#[test]
fn the_time_for_an_acknowledge() {
    for ns in [1_000, 5_000, 9_000, 11_000] {
        let s = Setting {
            latency: (ns * 1_000, ns * 1_000),
            access: (0, 0),
            ..Setting::default()
        };
        clean(s, 7, [0, 60]).unwrap();
    }
}

/// Later than that an acknowledge is missed, and nothing worse: the sender
/// repeats, and no frame is taken twice or wrong.
#[test]
fn a_late_interrupt_costs_repeats() {
    for us in [10, 14, 20] {
        let mut w = Setting {
            latency: (3 * US, us * US),
            ..Setting::default()
        }
        .world();
        let sent = exchange(&mut w, 8, [0, 60]);
        w.run_to(60_000 * US, |w| w.reference(1).outbox.is_empty());
        w.run(200 * US);
        assert_eq!(w.received(0), sent[1], "{}", w.story(0));
        let c = w.pio(0).node.counters();
        assert!(us < 20 || c.late_acknowledges > 0, "{c:?}");
        assert!(w.reference(1).errors.iter().all(|e| *e == "ack"));
    }
}

/// With another node to acknowledge, a late interrupt disturbs nobody.
#[test]
fn a_late_interrupt_disturbs_nobody() {
    let mut w = World::new();
    let a = w.add_pio(Place::default());
    let b = w.add_reference(Place::default());
    let c = w.add_reference(Place::default());
    w.pio(a).latency = (3 * US, 25 * US);
    let mut rng = Rng(9);
    let frames: Vec<_> = (0..60).map(|_| random(&mut rng, 1)).collect();
    frames.iter().for_each(|f| w.send(b, *f));
    w.run_to(20_000 * US, |w| w.reference(b).outbox.is_empty());
    w.run(200 * US);
    for i in [a, c] {
        assert_eq!(w.received(i), frames, "{}", w.story(i));
    }
    assert!(w.reference(b).errors.is_empty() && w.reference(c).errors.is_empty());
}

/// Traffic of nodes 1 and 0 with node 2 to acknowledge, while one interrupt
/// in 20 of node 0 is held up for so long.
fn held_up(time: i64) -> (World, [Vec<Frame>; 2]) {
    let mut w = World::new();
    let a = w.add_pio(Place::default());
    let b = w.add_reference(Place::default());
    let c = w.add_reference(Place::default());
    w.pio(a).stall = Some(time);
    let mut rng = Rng(10);
    let theirs: Vec<_> = (0..200).map(|_| random(&mut rng, 1)).collect();
    theirs.iter().for_each(|f| w.send(b, *f));
    let ours: Vec<_> = (0..60).map(|_| random(&mut rng, 0)).collect();
    ours.iter().for_each(|f| w.send(a, *f));
    w.run_to(200_000 * US, |w| {
        w.reference(b).outbox.is_empty() && w.pio(a).done.len() == 60
    });
    w.run(2_000 * US);
    assert!(w.reference(b).errors.is_empty(), "{}", w.story(b));
    assert!(w.reference(c).errors.is_empty(), "{}", w.story(c));
    (w, [theirs, ours])
}

/// Interrupts held up for up to 800 us lose nothing, and no frame arrives
/// twice.
#[test]
fn held_up_interrupts() {
    for us in [30, 100, 300, 800] {
        let (mut w, [theirs, ours]) = held_up(us * US);
        assert_eq!(w.received(0), theirs, "{us} us: {}", w.story(0));
        assert_eq!(sorted(w.received(2)), sorted(&[theirs, ours].concat()));
        assert!(w.pio(0).errors.is_empty(), "{us} us: {}", w.story(0));
        assert_eq!(w.pio(0).node.counters().overruns, 0);
    }
}

/// Longer ones lose frames, and are over when they are over.
#[test]
fn overruns() {
    let (mut w, [_, ours]) = held_up(1_500 * US);
    assert!(w.pio(0).node.counters().overruns > 5, "{}", w.story(0));
    // Ours may arrive twice, and none is missing.
    let got = w.received(2).to_vec();
    assert!(ours.iter().all(|f| got.contains(f)));

    w.pio(0).stall = None;
    w.run(500 * US);
    let before = w.received(0).len();
    let mut rng = Rng(11);
    let last: Vec<_> = (0..20).map(|_| random(&mut rng, 1)).collect();
    last.iter().for_each(|f| w.send(1, *f));
    w.run_to(6_000 * US, |w| w.reference(1).outbox.is_empty());
    w.run(200 * US);
    assert_eq!(w.received(0)[before..], last);
}

/// Our extended frame waits for the bus and loses against a standard one that
/// is over soon after: there is still time to acknowledge that one.
#[test]
fn a_short_frame_wins() {
    for ns in [1_000, 4_000, 7_000] {
        for offset in 0..40 {
            let mut w = Setting {
                latency: (ns * 1_000, ns * 1_000),
                ..Setting::default()
            }
            .world();
            w.run((60 + offset) * US);
            let id = ExtendedId::new(0x123 << 18 | 0x155).unwrap();
            let long = Frame::new_data(id, &[1, 2]).unwrap();
            let [first, short] = [standard(0x100, &[9; 3]), standard(0x123, &[])];
            w.send(1, first);
            w.run(40 * US);
            w.send(0, long);
            w.send(1, short);
            w.run(500 * US);
            assert_eq!(w.received(0), [first, short], "{ns} {offset}");
            assert_eq!(w.received(1), [long], "{ns} {offset}");
            assert!(w.reference(1).errors.is_empty(), "{}", w.story(1));
        }
    }
}

/// One pulse to either level, at the sender, the receiver or both, over
/// every bit of a frame and what follows it. The frame arrives. It may
/// arrive twice when the sender cannot know that it did, as with any CAN
/// controller.
///
/// It is lost in one rare case, when one of ours receives: the pulse starts
/// or ends in the 75 ns between the pin reads of its receive and its
/// acknowledge machine, in the CRC. Then one of them sees a good frame and
/// acknowledges it, and the other a bad one.
#[test]
fn one_pulse() {
    let f = standard(0x2A5, &[0x12, 0x34, 0x56]);
    let mut lost = 0;
    for (from, ours) in [(0, false), (1, false), (0, true)] {
        for node in [None, Some(0), Some(1)] {
            for wire in [Wire::Low, Wire::High] {
                for (at, width) in (0..90).flat_map(|at| [(at, 600), (at, 2_500)]) {
                    let mut w = Setting {
                        ours,
                        ..Setting::default()
                    }
                    .world();
                    w.run(30 * US);
                    w.send(from, f);
                    let start = w.now + at * BIT + at * 7_000;
                    w.faults.push(Fault {
                        node,
                        from: start,
                        to: start + width * 1_000,
                        wire,
                    });
                    w.run(360 * US);
                    let got = w.received(1 - from);
                    let story = format!("{from} {ours} {node:?} {wire:?} {at} {width}");
                    if got.is_empty() {
                        let ours_received = from == 1 || ours;
                        assert!(ours_received && (45..65).contains(&at), "{story}");
                        lost += 1;
                    } else {
                        assert!(got == [f] || got == [f, f], "{story}: {got:?}");
                    }
                }
            }
        }
    }
    println!("{lost} of 3240 lost");
    assert!(lost <= 2, "{lost} of 3240 lost");
}

/// Pulses of 0.1 to 3 us, everywhere or at one node: the frames arrive, but
/// for the rare case of `one_pulse`, none is damaged, and the bus comes to
/// rest.
#[test]
fn noise() {
    let mut lost = 0;
    for seed in 0..40 {
        let mut w = Setting {
            ours: seed % 2 == 0,
            forced_keeps_delay: seed % 4 < 2,
            latency: (US / 2, (1 + seed as i64 % 8) * US),
            ..Setting::default()
        }
        .world();
        let mut r = Rng(2000 + seed);
        let mut t = 100 * US;
        for _ in 0..12 {
            t += r.range(50, 1_500) * US / 2;
            w.faults.push(Fault {
                node: [None, Some(0), Some(1)][r.range(0, 2) as usize],
                from: t,
                to: t + r.range(100, 3_000) * 1_000,
                wire: [Wire::Low, Wire::High][r.range(0, 1) as usize],
            });
        }
        let sent = exchange(&mut w, seed, [25, 25]);
        w.run_to(40_000 * US, |w| {
            w.pio(0).done.len() == 25
                && if seed % 2 == 0 {
                    w.pio(1).done.len() == 25
                } else {
                    w.reference(1).outbox.is_empty()
                }
        });
        w.run(500 * US);
        let story = format!("seed {seed}\n{}\n{}", w.story(0), w.story(1));
        for (from, to) in [(0, 1), (1, 0)] {
            let got = sorted(w.received(to));
            let all = sorted(&sent[from]);
            assert!(got.iter().all(|f| all.contains(f)), "damaged: {story}");
            lost += all.iter().filter(|f| !got.contains(f)).count();
        }
        assert_eq!(w.pio(0).node.state(), BusState::Active, "{story}");
        w.run((10_000 * US - w.now).max(0));
        let polls = w.pio(0).polls;
        w.run(1_000 * US);
        assert_eq!(w.pio(0).polls, polls, "not at rest: {story}");
    }
    println!("{lost} of 2000 frames lost to 480 pulses");
    assert!(lost <= 2, "{lost} of 2000 frames lost to 480 pulses");
}

/// A receiver that hears a frame wrong makes everybody drop it, so that it
/// is sent again. Without its error flag it would miss the frame, because
/// the other receiver has acknowledged it.
#[test]
fn an_error_at_one_receiver() {
    let (mut hit, mut missed) = (0, 0);
    for at in 0..90 {
        let mut w = World::new();
        let a = w.add_pio(Place::default());
        let b = w.add_reference(Place::default());
        let c = w.add_reference(Place::default());
        let f = standard(0x2A5, &[0x12, 0x34, 0x56, 0x78, 0x9A]);
        w.run(60 * US);
        w.send(b, f);
        let from = 60 * US + at * BIT + BIT / 2;
        w.faults.push(Fault {
            node: Some(a),
            from,
            to: from + BIT,
            wire: Wire::Inverted,
        });
        w.run(1_000 * US);
        assert!(w.received(c).ends_with(&[f]), "{at} {}", w.story(c));
        assert!(w.received(a).iter().all(|g| *g == f), "{at}");
        if !w.pio(a).errors.is_empty() {
            hit += 1;
            missed += usize::from(w.received(a).is_empty());
        }
        assert_eq!(w.pio(a).node.state(), BusState::Active);
    }
    println!("{hit} frames hit, {missed} missed");
    assert!(hit > 70 && missed <= 18, "{hit} hit, {missed} missed");
}

/// A receiver that reads a frame longer than it is finds an error only where
/// the frame has ended. Its error flag must not hit the next one.
#[test]
fn a_length_read_wrong() {
    let (mut hit, mut flags, mut spoilt, mut missed) = (0, 0, 0, 0);
    for id in [0x123, 0x2AA, 0x555, 0x0F1] {
        for dlc in 0..4 {
            let f = standard(id, &[0xA5, 0x5A, 0x99][..dlc]);
            let next = standard(id + 1, &[7; 8]);
            for (at, n) in (15..21).flat_map(|at| (0..16).map(move |n| (at, n))) {
                let (phase, late) = (n / 2, 1 + n % 2 * 7);
                let mut w = World::new();
                let a = w.add_pio(Place::default());
                w.pio(a).latency = (late * US, (late + 4) * US);
                let b = w.add_reference(Place::default());
                let c = w.add_reference(Place::default());
                w.run((25 + phase) * US);
                w.send(b, f);
                w.send(b, next);
                for _ in 0..1_000 {
                    if !w.reference(b).out {
                        break;
                    }
                    w.run(US / 20);
                }
                let from = w.now + at * BIT;
                w.faults.push(Fault {
                    node: Some(a),
                    from,
                    to: from + BIT,
                    wire: Wire::Inverted,
                });
                w.run(1_000 * US);
                if w.pio(a).errors.is_empty() {
                    continue;
                }
                hit += 1;
                let lost = !w.received(a).contains(&f);
                missed += usize::from(lost);
                let disturbed = !w.reference(b).errors.is_empty();
                flags += usize::from(disturbed);
                // In time, it makes the sender repeat the first frame.
                let twice = w.received(c).len() > 2;
                spoilt += usize::from(disturbed && lost || twice);
            }
        }
    }
    println!("{hit} hit, {flags} flags, {spoilt} spoilt the next frame, {missed} missed");
    assert!(flags > 300 && spoilt == 0, "{flags} flags, {spoilt} spoilt");
}

/// Without room a frame is not acknowledged, so the sender keeps it.
#[test]
fn no_room() {
    let mut w = Setting::default().world();
    let sent = exchange(&mut w, 11, [0, 5]);
    w.pio(0).room = false;
    w.run(2_000 * US);
    assert!(w.received(0).is_empty());
    assert!(w.pio(0).node.counters().refused > 5);
    w.pio(0).room = true;
    w.run_to(3_000 * US, |w| w.reference(1).outbox.is_empty());
    w.run(200 * US);
    assert_eq!(w.received(0), sent[1]);
}

/// Alone on the bus a node repeats its frame, gets no further than error
/// passive, and is heard by the first node that comes.
#[test]
fn alone_on_the_bus() {
    let mut w = Setting::default().world();
    let f = standard(0x100, &[1, 2, 3, 4]);
    w.reference(1).acknowledges = false;
    w.send(0, f);
    w.run(10_000 * US);
    let c = w.pio(0);
    assert_eq!(c.node.state(), BusState::Passive);
    assert_eq!(c.node.error_counters().0, 128);
    assert!(c.errors.iter().all(|e| *e == BusError::Acknowledge));
    // As long as it was active its error flags came in time.
    let active = w.reference(1).errors.len();
    assert!(active >= 15, "{}", w.story(1));
    w.reference(1).acknowledges = true;
    w.reference(1).received.clear();
    w.run(1_000 * US);
    // The last copy, and perhaps the one under way at the change: a passive
    // node cannot make others drop what nobody acknowledged.
    assert!(w.received(1) == [f] || w.received(1) == [f, f]);
    let c = w.pio(0);
    assert_eq!(c.done.len(), 1);
    assert_eq!(c.node.state(), BusState::Active);
}

/// A missing acknowledge is signalled at the bit the standard gives, without
/// the CPU, so no receiver takes a frame that will be repeated.
#[test]
fn an_unacknowledged_frame_is_not_taken() {
    let mut w = Setting {
        latency: (20 * US, 20 * US),
        ..Setting::default()
    }
    .world();
    w.reference(1).acknowledges = false;
    w.send(0, standard(0x100, &[1, 2, 3, 4]));
    w.run(1_000 * US);
    assert!(w.pio(0).node.counters().transmit_errors > 3);
    assert!(w.received(1).is_empty(), "{}", w.story(1));
}

/// Whatever its length, a frame nobody acknowledges leaves the bus free.
#[test]
fn an_unacknowledged_frame_frees_the_bus() {
    let mut w = Setting::default().world();
    w.reference(1).acknowledges = false;
    let mut rng = Rng(13);
    let mut errors = 0;
    for _ in 0..120 {
        w.send(0, random(&mut rng, 0));
        w.run(250 * US);
        let token = *w.pio(0).tokens.last().unwrap();
        cancel(&mut w, 0, token);
        w.run(400 * US);
        assert!(w.pio(0).pio.tx);
        w.run(20 * US);
        assert!(w.level(1, w.now) && w.level(0, w.now), "{}", w.story(0));
        errors += std::mem::take(&mut w.pio(0).errors).len();
        if w.pio(0).node.state() != BusState::Active {
            w.reset(0);
            w.run(20 * US);
        }
    }
    assert!(errors > 200, "{errors}");
}

/// A receiver path that is dead: the node hears nothing of what it sends,
/// ends bus-off, and comes back when told to.
#[test]
fn bus_off_and_back() {
    let mut w = Setting::default().world();
    let f = standard(0x100, &[1]);
    w.faults.push(Fault {
        node: Some(0),
        from: 0,
        to: 20_000 * US,
        wire: Wire::High,
    });
    w.send(0, f);
    w.run(20_000 * US);
    assert_eq!(w.pio(0).node.state(), BusState::Off, "{}", w.story(0));
    assert_eq!(w.pio(0).node.counters().transmit_errors, 32);
    // Off means off: it neither sends nor acknowledges.
    w.reference(1).received.clear();
    w.send(1, standard(0x200, &[2]));
    w.run(1_000 * US);
    assert!(w.received(1).is_empty());
    assert_eq!(w.reference(1).sent, 0);
    w.reference(1).outbox.clear();
    w.run(1_000 * US);

    recover(&mut w, 0);
    w.run(1_300 * US);
    assert_eq!(w.pio(0).node.state(), BusState::Off, "too early");
    w.run(700 * US);
    assert_eq!(w.pio(0).node.state(), BusState::Active, "{}", w.story(0));
    assert_eq!(w.received(1), [f]);
    assert_eq!(w.pio(0).done.len(), 1);
}

/// The bus is held dominant for a while, as by a short circuit.
#[test]
fn a_bus_held_dominant() {
    for ours in [false, true] {
        let mut w = Setting {
            ours,
            ..Setting::default()
        }
        .world();
        w.faults.push(Fault {
            node: None,
            from: 500 * US,
            to: 3_000 * US,
            wire: Wire::Low,
        });
        let sent = exchange(&mut w, 12, [15, 15]);
        w.run(2_000 * US);
        assert_ne!(w.pio(0).node.state(), BusState::Active);
        w.run(3_000 * US);
        for i in 0..=usize::from(ours) {
            recover(&mut w, i);
        }
        // The other node keeps trying, so the 11 recessive bits recovery
        // counts come once per frame.
        w.run(60_000 * US);
        let story = format!("{}\n{}", w.story(0), w.story(1));
        for (from, to) in [(0, 1), (1, 0)] {
            let mut got = sorted(w.received(to));
            got.dedup();
            let mut all = sorted(&sent[from]);
            all.dedup();
            assert_eq!(got, all, "{story}");
        }
    }
}

/// Noise all the time, up to several edges a bit, with gaps in which a frame
/// seems to start, or an error in every 20 bits. A transmitter tries to send,
/// and the CPU can be too slow for it. Every interrupt ends, and when the
/// noise is over the bus works again at once.
#[test]
fn continuous_noise() {
    for seed in 0..16 {
        let mut w = Setting {
            ours: seed % 2 == 1,
            ..Setting::default()
        }
        .world();
        w.pio(0).decoding = [0, 5 * US][seed as usize / 2 % 2];
        let mut rng = Rng(seed + 1);
        let shortest = [150, 700, 2_000][seed as usize % 3];
        let mut t = 100 * US;
        while t < 8_000 * US {
            let wire = [Wire::Low, Wire::High][w.faults.len() % 2];
            let gap = matches!(wire, Wire::High) && rng.range(1, 8) == 1;
            let to = t + if seed >= 12 {
                [7, 13][w.faults.len() % 2] * US
            } else if gap {
                13 * US
            } else {
                rng.range(shortest, 4_000) * 1_000
            };
            w.faults.push(Fault {
                node: None,
                from: t,
                to,
                wire,
            });
            t = to;
        }
        w.run(150 * US);
        let mut f = random(&mut rng, 0);
        w.send(0, f);
        w.run(t - w.now);
        let polls = w.pio(0).polls;
        assert!(polls < 2_500, "{polls} interrupts in 8 ms");
        let longest = w.pio(0).longest / US;
        assert!(longest < 1_000, "{longest} us in one interrupt");
        w.pio(0).decoding = 0;
        if w.pio(0).node.state() == BusState::Off {
            recover(&mut w, 0);
        } else {
            w.run_to(12_000 * US, |w| !w.pio(0).done.is_empty());
        }
        w.run(2_000 * US);
        for from in [1, 0] {
            f = random(&mut rng, from as u32);
            w.send(from, f);
            w.run(1_000 * US);
            let story = format!("seed {seed}\n{}\n{}", w.story(0), w.story(1));
            assert!(w.received(1 - from).ends_with(&[f]), "{story}");
        }
    }
}

/// Frames without data and without a pause, which another node acknowledges,
/// and a CPU that takes longer for them than the bus. Every interrupt ends.
#[test]
fn frames_too_fast_for_the_cpu() {
    for ns in [2_500, 5_000] {
        let mut w = World::new();
        let a = w.add_pio(Place::default());
        let b = w.add_reference(Place::default());
        w.add_reference(Place::default());
        w.pio(a).access = (ns * 1_000, ns * 1_000);
        w.pio(a).decoding = ns * 1_000;
        (0..400).for_each(|i| w.send(b, standard(i, &[])));
        w.run(25_000 * US);
        assert!(w.reference(b).outbox.is_empty(), "{}", w.story(b));
        let longest = w.pio(a).longest / US;
        assert!(longest < 2_500, "{longest} us in one interrupt");

        w.pio(a).access = (24_000, 80_000);
        w.pio(a).decoding = 0;
        w.run(500 * US);
        let f = standard(0x123, &[1, 2, 3]);
        w.send(b, f);
        w.run(300 * US);
        assert!(w.received(a).ends_with(&[f]), "{}", w.story(a));
    }
}

/// The only receiver is late and does not acknowledge. A sender that is error
/// passive says so with recessive bits only, and repeats the frame: it must
/// not count the first time.
#[test]
fn twice_from_a_passive_sender() {
    for (us, dlc) in [(30, 0), (40, 0), (100, 0), (40, 8), (100, 8)] {
        for seed in 0..4 {
            let mut w = Setting {
                ours: true,
                ..Setting::default()
            }
            .world();
            w.pio(0).latency = (2 * US, us * US);
            w.pio(0).pio.forced_keeps_delay = seed % 2 == 0;
            let mut rng = Rng(seed + 1_000);
            let sent: Vec<_> = (0..40)
                .map(|i| standard(0x100 + i, &[rng.next() as u8; 8][..dlc]))
                .collect();
            sent.iter().for_each(|f| w.send(1, *f));
            w.run_to(100_000 * US, |w| w.pio(1).done.len() == 40);
            w.run(1_000 * US);
            let story = format!("{us} {dlc} {seed} {}", w.story(0));
            assert_eq!(sorted(w.received(0)), sorted(&sent), "{story}");
        }
    }
}

/// The queue goes by identifier, and by age among equal ones.
#[test]
fn the_order_of_the_queue() {
    let mut w = Setting::default().world();
    let first = standard(0x700, &[0]);
    let rest = [
        standard(0x300, &[1]),
        extended(0x300 << 18, &[2]),
        standard(0x300, &[3]),
        Frame::new_remote(StandardId::new(0x300).unwrap(), 0).unwrap(),
        standard(0x2FF, &[4]),
        extended(0x1FFF_FFF0, &[5]),
    ];
    w.send(0, first);
    rest.iter().for_each(|f| w.send(0, *f));
    w.run(2_000 * US);
    let order = [first, rest[4], rest[0], rest[2], rest[3], rest[1], rest[5]];
    assert_eq!(w.received(1), order);
    let c = w.pio(0);
    assert!(c.done.iter().all(|(_, o)| *o == Outcome::Sent));
    assert_eq!(c.done.len(), order.len());
}

/// A cancelled frame leaves the queue at once, or when its attempt is over.
#[test]
fn cancelling() {
    let mut w = Setting::default().world();
    w.reference(1).acknowledges = false;
    for id in [0x100, 0x200, 0x300] {
        w.send(0, standard(id, &[1]));
    }
    w.run(300 * US);
    let tokens = w.pio(0).tokens.clone();
    // Not on the bus: gone at once, and only once.
    assert!(cancel(&mut w, 0, tokens[1]));
    assert!(!cancel(&mut w, 0, tokens[1]));
    // Being tried again and again.
    assert!(!cancel(&mut w, 0, tokens[0]));
    w.run(200 * US);
    assert_eq!(w.pio(0).done, [(tokens[0], Outcome::Cancelled)]);
    w.reference(1).acknowledges = true;
    w.run(400 * US);
    assert_eq!(w.received(1), [standard(0x300, &[1])]);

    // The bus is held dominant, so the frame cannot start.
    let now = w.now;
    w.faults.push(Fault {
        node: None,
        from: now,
        to: now + 300 * US,
        wire: Wire::Low,
    });
    w.run(100 * US);
    w.send(0, standard(0x400, &[1]));
    w.run(20 * US);
    let token = *w.pio(0).tokens.last().unwrap();
    assert!(cancel(&mut w, 0, token));
    w.send(0, standard(0x500, &[1]));
    w.run(1_000 * US);
    assert_eq!(w.received(1).last(), Some(&standard(0x500, &[1])));
    assert_eq!(w.received(1).len(), 2);
}

/// A free bus costs no interrupts.
#[test]
fn an_idle_bus_costs_nothing() {
    let mut w = Setting::default().world();
    w.run(100 * US);
    let before = w.pio(0).polls;
    w.run(20_000 * US);
    assert_eq!(w.pio(0).polls, before);
    // And the first frame after it is received, or sent at once.
    w.send(1, standard(0x123, &[1]));
    w.run(200 * US);
    assert_eq!(w.received(0).len(), 1);
    w.run(1_000 * US);
    w.send(0, standard(0x124, &[]));
    w.run(62 * US);
    assert_eq!(w.received(1).len(), 1);
}

/// A node that only listens drives nothing, whatever happens.
#[test]
fn listening_only() {
    let mut w = World::new();
    let c = Controller::new(Config {
        listen_only: true,
        ..Config::default()
    });
    let a = w.add_controller(Place::default(), c);
    let b = w.add_reference(Place::default());
    let c = w.add_reference(Place::default());
    w.send(b, standard(0x123, &[1]));
    w.run(400 * US);
    assert_eq!(w.received(a).len(), 1);
    // Nobody acknowledges, and one bit is wrong for this node only.
    w.reference(c).acknowledges = false;
    w.send(b, standard(0x123, &[2]));
    let now = w.now;
    w.faults.push(Fault {
        node: Some(a),
        from: now + 30 * US,
        to: now + 36 * US,
        wire: Wire::Low,
    });
    for _ in 0..4_000 {
        w.run(US / 4);
        assert!(w.pio(a).pio.tx);
    }
    assert!(w.reference(b).errors.iter().all(|e| *e == "ack"));
    assert_eq!(w.reference(b).sent, 1);
}

/// Frames no filter accepts are acknowledged, room or not, and dropped.
#[test]
fn filters() {
    let mut w = World::new();
    let id = |id| Id::from(StandardId::new(id).unwrap());
    let a = Controller::new(Config {
        filters: [
            Some(Filter {
                id: id(0x120),
                mask: 0x7F0,
            }),
            None,
            Some(Filter {
                id: id(0x7E0),
                mask: 0x7FF,
            }),
            None,
        ],
        ..Config::default()
    });
    let a = w.add_controller(Place::default(), a);
    let b = w.add_reference(Place::default());
    let frames = [
        standard(0x12F, &[1]),
        standard(0x130, &[2]),
        standard(0x7E0, &[3]),
        extended(0x120, &[4]),
    ];
    frames.iter().for_each(|f| w.send(b, *f));
    w.run(800 * US);
    assert_eq!(w.received(a), [frames[0], frames[2]]);
    assert_eq!(w.reference(b).sent, 4);
    w.pio(a).room = false;
    w.send(b, frames[1]);
    w.run(200 * US);
    assert_eq!(w.reference(b).sent, 5);
}
/// Traffic with a pulse in every other frame, for a CPU that misbehaves.
fn disturbed(change: impl FnOnce(&mut Controller)) -> World {
    let mut w = Setting::default().world();
    for i in 0..6 {
        let from = (100 + i * 175) * US;
        w.faults.push(Fault {
            node: [None, Some(0)][i as usize % 2],
            from,
            to: from + 1_500_000,
            wire: [Wire::Low, Wire::High][i as usize / 2 % 2],
        });
    }
    change(w.pio(0));
    exchange(&mut w, 3, [4, 4]);
    w.run(900 * US);
    if let Some(token) = w.pio(0).tokens.last().copied() {
        cancel(&mut w, 0, token);
    }
    w.run(600 * US);
    w
}

/// Whenever the CPU stops for good, the bus is free afterwards.
#[test]
fn a_dead_cpu_does_not_hold_the_bus() {
    let accesses = disturbed(|_| ()).pio(0).accesses;
    assert!(accesses > 400, "{accesses}");
    for n in 0..accesses {
        let mut w = disturbed(|c| c.dies_at = Some(n));
        assert!(w.pio(0).pio.tx, "before access {n}");
    }
}

/// The same while the CPU stops a transmitter: a dominant bit of our frame
/// reads recessive.
#[test]
fn a_cpu_that_dies_stopping_the_transmitter() {
    let mut errors = 0;
    for at in (0..60).map(|n| 101 * US + n * 900_000) {
        let run = |dies_at| {
            let mut w = Setting::default().world();
            w.run(100 * US);
            w.pio(0).dies_at = dies_at;
            w.send(0, standard(0x2A5, &[0, 0, 0x18]));
            w.faults.push(Fault {
                node: None,
                from: at,
                to: at + 750_000,
                wire: Wire::High,
            });
            w.run(at - w.now);
            let before = w.pio(0).accesses;
            // The interrupt that sees it.
            w.run(12 * US);
            let after = w.pio(0).accesses;
            w.run(200 * US);
            (before..after, w)
        };
        let (accesses, mut w) = run(None);
        errors += w.pio(0).errors.len();
        for n in accesses {
            let (_, mut w) = run(Some(n));
            assert!(w.pio(0).pio.tx, "pulse at {at}, before access {n}");
        }
    }
    assert!(errors > 20, "{errors}");
}

/// The CPU is held up once, before any of its accesses. Whatever that
/// costs, all frames arrive, none is damaged, and nobody sees an error but
/// a missing acknowledge.
#[test]
fn a_cpu_that_is_held_up() {
    for time in [300, 700, 1_500, 4_000, 12_000, 25_000] {
        let run = |hold_up| {
            let mut w = Setting::default().world();
            w.pio(0).hold_up = hold_up;
            let mut rng = Rng(17);
            let sent: Vec<_> = (0..6)
                .map(|i| {
                    let pair = [
                        standard(0x700 + 2 * i, &[i as u8]),
                        if i % 2 == 0 {
                            standard(0x7E1, &[i as u8])
                        } else {
                            random(&mut rng, 1)
                        },
                    ];
                    w.send(1, pair[1]);
                    w.run((60 + 31 * i64::from(i)) * US);
                    w.send(0, pair[0]);
                    w.run(20 * US);
                    pair
                })
                .collect();
            w.run(1_500 * US);
            let story = format!("{hold_up:?}\n{}\n{}", w.story(0), w.story(1));
            for to in [0, 1] {
                let got = sorted(w.received(to));
                let all = sorted(&sent.iter().map(|p| p[1 - to]).collect::<Vec<_>>());
                assert_eq!(got, all, "{story}");
            }
            let r = w.reference(1);
            assert!(r.errors.iter().all(|e| *e == "ack"), "{story}");
            w.pio(0).accesses
        };
        for n in 0..run(None) {
            run(Some((n, time * 1_000)));
        }
    }
}

/// Another node starts just as our transmitter has counted to the end, and
/// the frame is cancelled just then, by a CPU of any speed.
#[test]
fn cancelled_at_the_start() {
    let f = standard(0x123, &[1]);
    let world = || {
        let mut w = Setting::default().world();
        w.faults.push(Fault {
            node: None,
            from: 60 * US,
            to: 80 * US,
            wire: Wire::Low,
        });
        w.run(75 * US);
        w.send(0, f);
        w
    };
    let mut w = world();
    while w.pio(0).pio.tx {
        w.run(US / 40);
    }
    let start = w.now;
    let mut gone = 0;
    for edge in (-24..8).map(|n| start + n * US / 40) {
        for at in (-24..8).map(|n| start + n * US / 40) {
            for (n, hold_up) in [2, 3]
                .into_iter()
                .flat_map(|n| [0, 125, 300, 3_000].map(|t| (n, t)))
            {
                let mut w = world();
                w.faults.push(Fault {
                    node: None,
                    from: edge,
                    to: edge + BIT,
                    wire: Wire::Low,
                });
                w.run(at - w.now);
                let c = w.pio(0);
                c.access = (0, 0);
                // After the level and the address have been read.
                c.hold_up = Some((c.accesses + n, hold_up * 1_000));
                let token = c.tokens[0];
                gone += usize::from(cancel(&mut w, 0, token));
                w.run(400 * US);
                assert!(w.pio(0).pio.tx, "{edge} {at} {hold_up}");
                assert!(w.received(1).len() <= 1);
            }
        }
    }
    assert!(gone > 100, "{gone}");
}

/// Frames that start with recessive bits, on a bus that was free, against a
/// CPU of any speed: loading a frame takes several bits, and the bus may be
/// taken meanwhile.
#[test]
fn starts_with_a_slow_cpu() {
    for access in [10, 50, 75, 100, 150, 250, 500] {
        for offset in (0..15_000).step_by(100) {
            let mut w = Setting::default().world();
            w.pio(0).access = (access * 1_000, access * 1_000);
            // The longest that `exec_if_quiet` allows.
            w.pio(0).look = BIT / 2;
            w.run(100 * US);
            let frames = [standard(0x7A4, &[1]), standard(0x7A5, &[2])];
            // The other node starts at whole bits of its own.
            if offset < 11_000 {
                w.run(offset * 1_000);
                w.send(0, frames[0]);
                w.run((11_000 - offset) * 1_000);
                w.send(1, frames[1]);
            } else {
                w.run(11 * US);
                w.send(1, frames[1]);
                w.run((offset - 11_000) * 1_000);
                w.send(0, frames[0]);
            }
            w.run(300 * US);
            let story = format!("{access} {offset} {}", w.story(1));
            assert_eq!(w.received(1), [frames[0]], "{story}");
            assert_eq!(w.received(0), [frames[1]], "{story}");
            assert!(w.reference(1).errors.is_empty(), "{story}");
        }
    }
}

/// After interrupts that were late in every way, the acknowledge works
/// again.
#[test]
fn acknowledges_after_lateness() {
    for seed in 0..30 {
        let mut w = World::new();
        let a = w.add_pio(Place::default());
        let b = w.add_reference(Place::default());
        let c = w.add_reference(Place::default());
        w.pio(a).latency = (US, 45 * US);
        let mut rng = Rng(seed);
        (0..12).for_each(|_| w.send(b, random(&mut rng, 1)));
        w.run_to(4_000 * US, |w| w.reference(b).outbox.is_empty());
        w.run(200 * US);
        w.pio(a).latency = (2 * US, 2 * US);
        w.reference(c).acknowledges = false;
        w.reference(b).errors.clear();
        (0..10).for_each(|_| w.send(b, random(&mut rng, 1)));
        w.run(2_000 * US);
        let story = format!("{seed} {}\n{}", w.story(a), w.story(b));
        let r = w.reference(b);
        assert!(r.sent == 22 && r.errors.is_empty(), "{story}");
    }
}

/// However late the interrupt, short of an overrun, a node knows its own
/// frames: it neither delivers nor repeats them.
#[test]
fn own_frames_are_known() {
    for us in [12, 20, 27, 30, 31] {
        // As short as a frame can be: 35 bits.
        for id in [0x084, 0x08E, 0x092, 0x099, 0x0A2] {
            for offset in 0..16 {
                let mut w = Setting {
                    latency: (us * US, us * US),
                    access: (0, 0),
                    ..Setting::default()
                }
                .world();
                // It acknowledges, for us too.
                let other = w.add_reference(Place::default());
                w.run(100 * US);
                // The one before moves the start of ours within a word.
                w.send(other, standard(0x010, &[0x55; 8][..offset / 2]));
                w.run(5 * US + (offset % 2) as i64 * US);
                let frames = [id, id + 1].map(|id| standard(id, &[]));
                frames.iter().for_each(|f| w.send(0, *f));
                w.run(700 * US);
                let story = format!("{us} {id:X} {offset} {}", w.story(0));
                assert_eq!(w.received(1)[1..], frames, "{story}");
                assert!(w.received(0).len() <= 1, "{story}");
            }
        }
    }
}

/// Another node's frame starts at any moment around the one at which the
/// receiver is put to sleep, or is woken for a frame of ours. No forced
/// instruction meets the receiver in a bit, where it could move the sample.
#[test]
fn sleep_and_wake() {
    let f = standard(0x0F0, &[1]);
    for n in 0..1_500 {
        // The other node starts at whole bits of its own.
        let (offset, phase) = (n / 25 * 1_000, n % 25 * 40);
        for ours in [false, true] {
            let latency = (2_000 + phase) * 1_000;
            let mut w = Setting {
                latency: (latency, latency),
                ..Setting::default()
            }
            .world();
            w.pio(0).look = 0;
            w.run(20 * US);
            w.send(1, f);
            w.run(65 * US + if ours { 100 * US } else { offset * 1_000 });
            w.send(1, f);
            if ours {
                w.run((offset / 4 + phase) * 1_000);
                w.send(0, standard(0x0F1, &[]));
            }
            w.run(250 * US);
            let story = format!("{n} {ours} {}\n{}", w.story(0), w.story(1));
            assert_eq!(w.received(0), [f, f], "{story}");
            assert!(w.pio(0).errors.is_empty(), "{story}");
            assert!(w.reference(1).errors.is_empty(), "{story}");
            assert_eq!(w.pio(0).pio.cuts, 0, "{story}");
        }
    }
}

/// A frame of ours is cancelled at any moment of another node's, also while
/// we acknowledge that one.
#[test]
fn cancelled_during_another_frame() {
    let mut gone = 0;
    for at in (0..80_000).step_by(100) {
        let mut w = Setting::default().world();
        w.run(60 * US);
        let f = standard(0x123, &[1]);
        w.send(1, f);
        w.run(5 * US);
        w.send(0, standard(0x700, &[]));
        w.run(at * 1_000);
        let token = w.pio(0).tokens.last().copied();
        gone += usize::from(token.is_some_and(|t| cancel(&mut w, 0, t)));
        w.run(200 * US);
        assert_eq!(w.received(0), [f], "{at} {}", w.story(0));
        assert!(w.reference(1).errors.is_empty(), "{at} {}", w.story(1));
    }
    assert!(gone > 150, "{gone}");
}

/// A pulse on a free bus while our frame waits to start: whatever error flag
/// that brings, the frame goes out once and is known as ours.
#[test]
fn a_pulse_before_our_frame() {
    let f = standard(0x2A5, &[1]);
    for node in [None, Some(0)] {
        for us in [1, 3, 5, 7] {
            // Before the receiver sleeps, so that a word begins anywhere.
            for at in (85_000..110_000).step_by(100) {
                let mut w = Setting {
                    latency: (us * US, us * US),
                    ..Setting::default()
                }
                .world();
                w.run(20 * US);
                let before = standard(0x0F0, &[1]);
                w.send(1, before);
                let from = at * 1_000;
                w.faults.push(Fault {
                    node,
                    from,
                    to: from + 900_000,
                    wire: Wire::Low,
                });
                w.run(from + US / 2 - w.now);
                w.send(0, f);
                w.run(400 * US);
                let story = format!("{node:?} {us} {at} {}\n{}", w.story(0), w.story(1));
                assert_eq!(w.received(1), [f], "{story}");
                assert_eq!(w.received(0), [before], "{story}");
                assert_eq!(w.pio(0).done.len(), 1, "{story}");
            }
        }
    }
}
