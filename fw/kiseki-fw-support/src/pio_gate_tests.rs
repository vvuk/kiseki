// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Host tests of the step output's gate: the sequences of `kiseki-fw-rp`
//! (boot, moves, lock-outs, forces of both kinds) and every interleaving
//! of a force from the other core with core 1's arm, on a model of the
//! machines that records what the registers would hold.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

use super::*;
extern crate std;
use std::vec::Vec;

/// A step of the other core's force (its stores, in program order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Other {
    /// Terminal: the pads overridden to the safe levels.
    Overrides,
    /// Either kind: the note.
    Note,
    /// Terminal: `CTRL` = 0.
    CtrlOff,
}

const TERMINAL: [Other; 3] = [Other::Overrides, Other::Note, Other::CtrlOff];
const RECOVERABLE: [Other; 1] = [Other::Note];

/// The machines as the registers would hold them, and the other core's
/// force run at chosen points between core 1's steps.
struct Model<'a> {
    note: &'a ForceNote,
    enabled: bool,
    /// Words in the FIFOs (stale words a drain must remove).
    words: u32,
    overridden: bool,
    drains: u32,
    halts: u32,
    enables: u32,
    /// The other core's steps, and the slot each runs at (core 1's
    /// `slot`-th point: before or after each register step).
    other: Vec<(Other, u32)>,
    slot: u32,
    /// The drain fails to empty the FIFOs (a part that does not drain).
    stuck: bool,
}

impl<'a> Model<'a> {
    fn new(note: &'a ForceNote) -> Self {
        Self {
            note,
            enabled: false,
            words: 0,
            overridden: false,
            drains: 0,
            halts: 0,
            enables: 0,
            other: Vec::new(),
            slot: 0,
            stuck: false,
        }
    }

    /// Runs the other core's steps due at the present slot, then moves on.
    fn point(&mut self) {
        let s = self.slot;
        let due: Vec<Other> = self
            .other
            .iter()
            .filter(|(_, at)| *at == s)
            .map(|(o, _)| *o)
            .collect();
        for o in due {
            self.other_step(o);
        }
        self.slot += 1;
    }

    fn other_step(&mut self, o: Other) {
        match o {
            Other::Overrides => self.overridden = true,
            Other::Note => self.note.note(),
            Other::CtrlOff => self.enabled = false,
        }
    }

    /// The other core's steps not yet run (scheduled past core 1's last
    /// point), in order.
    fn finish_other(&mut self) {
        let s = self.slot;
        let rest: Vec<Other> = self
            .other
            .iter()
            .filter(|(_, at)| *at >= s)
            .map(|(o, _)| *o)
            .collect();
        for o in rest {
            self.other_step(o);
        }
        self.other.clear();
    }
}

impl Machines for Model<'_> {
    fn drain(&mut self) -> bool {
        self.point();
        self.drains += 1;
        if !self.stuck {
            self.words = 0;
        }
        let ok = self.words == 0;
        self.point();
        ok
    }

    fn prepare(&mut self) {
        self.point();
        assert!(
            !self.enabled,
            "words written to running machines at the arm"
        );
        self.words += 3;
        self.point();
    }

    fn enable(&mut self) {
        // Between the gate's second read of the note and this store.
        self.point();
        self.enabled = true;
        self.enables += 1;
        self.point();
    }

    fn halt(&mut self) {
        self.point();
        self.enabled = false;
        self.halts += 1;
        // The FIFOs are not trusted empty after a halt (the join toggle's
        // flush is not relied on): the next arm drains them.
        self.point();
    }

    fn levels(&mut self) {
        self.point();
    }
}

/// K-1113: after boot the output arms at the first move. The boot's safe
/// levels do not note a force; the first tick drains, writes, enables.
/// With a force noted at boot (the K-1113 wiring: `safe::after_init`
/// called the recoverable force) the output never arms and every sample
/// is lost, which latched `InternalError` at the first move after every
/// boot.
#[test]
fn boot_then_first_move_arms() {
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    assert_eq!(g.phase(), Phase::Idle);
    assert!(!g.writable());
    g.begin(&note, &mut m);
    assert_eq!(g.phase(), Phase::Armed);
    assert!(g.writable() && m.enabled);
    assert_eq!((m.drains, m.enables, m.halts), (1, 1, 0));
    // Further ticks run.
    for _ in 0..5 {
        g.begin(&note, &mut m);
        assert!(g.writable() && m.enabled);
    }
    assert_eq!(m.enables, 1);

    // The K-1113 wiring: a force noted at boot.
    let note = ForceNote::new();
    note.note();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    for _ in 0..5 {
        g.begin(&note, &mut m);
        assert_eq!(g.phase(), Phase::Off);
        assert!(!g.writable() && !m.enabled);
    }
    assert_eq!((m.drains, m.enables), (0, 0));
}

/// A move, a lock-out (or a cleared `Shutdown` fault), the next move: the
/// halt stops the machines, the gate is armable again, the next tick
/// drains what the halt left and arms.
#[test]
fn move_lock_out_clear_next_move() {
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    g.begin(&note, &mut m);
    assert_eq!(g.phase(), Phase::Armed);
    // Words left in the FIFOs at the halt.
    m.words = 5;
    g.discard(&note, &mut m);
    assert_eq!(g.phase(), Phase::Idle);
    assert!(!m.enabled && !g.writable());
    assert_eq!(m.halts, 1);
    // A second discard (the fault raised again) does nothing.
    g.discard(&note, &mut m);
    assert_eq!(m.halts, 1);
    // The next move: drained (the 5 stale words gone), armed.
    g.begin(&note, &mut m);
    assert_eq!(g.phase(), Phase::Armed);
    assert_eq!((m.drains, m.enables), (2, 2));
    assert_eq!(m.words, 3, "stale words survived the arm");
}

/// A FIFO that will not drain: nothing is enabled, the gate stays
/// armable (the samples are lost: `InternalError`), and tries again.
#[test]
fn a_fifo_that_does_not_drain_is_never_enabled() {
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    m.words = 2;
    m.stuck = true;
    for _ in 0..3 {
        g.begin(&note, &mut m);
        assert_eq!(g.phase(), Phase::Idle);
        assert!(!m.enabled && !g.writable());
    }
    assert_eq!((m.drains, m.enables), (3, 0));
}

/// A recoverable force (stall layer 2 on core 0, or the guard on core 1)
/// while moving: core 1's next tick halts exactly, then the output stays
/// off until reset whatever follows (as built: a cleared `MotionStalled`
/// does not re-arm precise-pio).
#[test]
fn recoverable_force_then_next_move() {
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    g.begin(&note, &mut m);
    note.note();
    // Until core 1's next tick the machines run (the dead-man bounds them).
    assert!(m.enabled);
    g.begin(&note, &mut m);
    assert_eq!(g.phase(), Phase::Off);
    assert!(!m.enabled);
    assert_eq!(m.halts, 1);
    for _ in 0..5 {
        g.begin(&note, &mut m);
        g.discard(&note, &mut m);
        assert_eq!(g.phase(), Phase::Off);
        assert!(!m.enabled && !g.writable());
    }
    assert_eq!((m.halts, m.enables, m.drains), (1, 1, 1));
}

/// The guard's trip on core 1: the note, then fw-core's lock-out discards
/// in the same tick: the halt, and `Off` at once.
#[test]
fn guard_trip_halts_and_stays_off() {
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    g.begin(&note, &mut m);
    note.note();
    g.discard(&note, &mut m);
    assert_eq!(g.phase(), Phase::Off);
    assert!(!m.enabled);
    g.begin(&note, &mut m);
    assert_eq!((m.halts, m.enables), (1, 1));
}

/// A terminal force (core 0): overrides, note, `CTRL` = 0; then whatever
/// core 1 does, the machines are never enabled again, and the one halt
/// counts what the stopped machines held.
#[test]
fn terminal_force_then_anything() {
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    g.begin(&note, &mut m);
    for o in TERMINAL {
        m.other_step(o);
    }
    assert!(!m.enabled && m.overridden);
    for k in 0..6 {
        if k % 2 == 0 {
            g.begin(&note, &mut m);
        } else {
            g.discard(&note, &mut m);
        }
        assert_eq!(g.phase(), Phase::Off);
        assert!(!m.enabled && !g.writable());
    }
    assert_eq!((m.halts, m.enables), (1, 1));
    // Before the first move: never armed at all.
    let note = ForceNote::new();
    let mut g = Gate::new();
    let mut m = Model::new(&note);
    for o in TERMINAL {
        m.other_step(o);
    }
    g.begin(&note, &mut m);
    g.begin(&note, &mut m);
    assert_eq!((g.phase(), m.enables, m.halts), (Phase::Off, 0, 0));
}

/// A force from the other core racing core 1's arm, at every interleaving
/// of its stores with core 1's steps (before and after each register step
/// of the arm, also between the arm's second read of the note and its
/// enable store), then core 1's next tick. In every case:
///
/// * the machines are disabled and the gate `Off` after core 1's next
///   tick start (nothing written or enabled afterwards);
/// * they were enabled after the note only where the note landed between
///   the arm's second read and its enable, and then, for a terminal force,
///   with the pads already overridden at that tick's start;
/// * the gate never arms twice.
#[test]
fn force_racing_an_arm_from_the_other_core() {
    // The arm's points: before and after its drain, its words and its
    // enable store (the gate's second read of the note comes between the
    // words and the enable's first point); 6 is after the arm.
    const POINTS: u32 = 6;
    let mut placements: Vec<(&[Other], Vec<u32>)> = Vec::new();
    for a in 0..=POINTS {
        placements.push((&RECOVERABLE, std::vec![a]));
        for b in a..=POINTS {
            for c in b..=POINTS {
                placements.push((&TERMINAL, std::vec![a, b, c]));
            }
        }
    }
    // 84 placements of the terminal force's 3 stores, 7 of the note alone.
    assert_eq!(placements.len(), 84 + 7);
    let mut ran_after_note = 0;
    for (force, at) in placements {
        let note = ForceNote::new();
        let mut g = Gate::new();
        let mut m = Model::new(&note);
        m.words = 4;
        m.other = force.iter().copied().zip(at.iter().copied()).collect();
        g.begin(&note, &mut m);
        m.finish_other();
        assert!(note.noted());
        if m.enabled {
            // Only an enable after the gate's second read of the note.
            assert_eq!(g.phase(), Phase::Armed, "{force:?} at {at:?}");
            assert!(at[force.len() - 1] >= 4 || force.len() == 1);
            ran_after_note += 1;
        }
        let pads = m.overridden;
        g.begin(&note, &mut m);
        assert_eq!(g.phase(), Phase::Off, "{force:?} at {at:?}");
        assert!(!m.enabled && !g.writable(), "{force:?} at {at:?}");
        if force.len() == TERMINAL.len() {
            assert!(pads, "terminal: pads not overridden at the next tick");
        }
        for _ in 0..3 {
            g.begin(&note, &mut m);
            g.discard(&note, &mut m);
            assert!(!m.enabled);
        }
        assert!(m.enables <= 1);
    }
    assert!(ran_after_note > 0, "the window was never modelled");
}

/// The losses latch: new lost steps, a TXOVER, an unknown halt count.
#[test]
fn lost_watch_reports_each_new_loss() {
    let mut w = LostWatch::new();
    assert_eq!(w.take(0, 0, 0), None);
    assert_eq!(w.take(1, 0, 0), Some(1));
    assert_eq!(w.take(1, 0, 0), None);
    assert_eq!(w.take(31, 0, 0), Some(30));
    assert_eq!(w.take(31, 1, 0), Some(0xFFFF));
    assert_eq!(w.take(31, 1, 0), None);
    assert_eq!(w.take(31, 1, 1), Some(0xFFFF));
    assert_eq!(w.take(40, 1, 1), Some(9));
    // Wrapping counts.
    let mut w = LostWatch::new();
    assert_eq!(w.take(u32::MAX, 0, 0), Some(u32::MAX));
    assert_eq!(w.take(2, 0, 0), Some(3));
}

/// The knock: only the last page without the reset directly followed by
/// it with the reset; the readers' sequences never knock.
#[test]
fn knock_only_on_the_pair() {
    let last = 5;
    let mut k = Knock::new();
    // `ks-device`'s reader: pages in order, the reset on the last only,
    // read without and with the reset in turn, a request repeated.
    let mut seen = false;
    for reset in [false, true, false, false, true, true] {
        for page in 0..=last {
            seen |= k.request(page, reset && page == last, last);
        }
    }
    for _ in 0..3 {
        seen |= k.request(last, false, last);
    }
    assert!(!seen);
    let mut k = Knock::new();
    assert!(!k.request(last, true, last));
    assert!(!k.request(last, false, last));
    assert!(k.request(last, true, last));
    // A retried reset request of the last page does not knock again (the
    // pair primes only on the request without the reset).
    assert!(!k.request(last, true, last));
    assert!(!k.request(last, true, last));
    // A retried member of the pair: the request without the reset twice,
    // then with it: the pair (the last two).
    let mut k = Knock::new();
    assert!(!k.request(last, false, last));
    assert!(!k.request(last, false, last));
    assert!(k.request(last, true, last));
    assert!(!k.request(last, true, last));
    // Something in between breaks the pair.
    assert!(!k.request(last, false, last));
    assert!(!k.request(0, false, last));
    assert!(!k.request(last, true, last));
}

/// The provocation fires once, at the `TICKS`-th moving tick after the
/// first tick with steps written since the request, never without it,
/// never again.
#[test]
fn provoke_fires_once_after_the_moving_ticks() {
    let mut p = Provoke::new();
    for w in 0..10_000 {
        assert!(!p.tick(false, w, true));
    }
    assert!(!p.tick(true, 50, false));
    let mut fired_at = None;
    for i in 1..=3 * Provoke::TICKS {
        // Steps written from the first tick on; idle every third tick:
        // only moving ticks count.
        let moving = i % 3 != 0;
        if p.tick(true, 50 + i, moving) {
            assert!(fired_at.is_none());
            fired_at = Some(i);
        }
    }
    let at = fired_at.unwrap() - 1;
    assert_eq!(at - (at + 1) / 3, Provoke::TICKS);
    assert!(p.fired());
    assert!(!p.tick(true, 0, true));
}

/// K-1132: a stream queued ahead (`ks-device` starts its streams 300 ms
/// after sending them; fw-core's `next_sample` is `Some` from the moment
/// the stream is taken in) does not start the countdown: only the first
/// written steps do, so the lock-out lands 2 000 moving ticks into the
/// move, with steps in flight. Written steps that wrap count too.
#[test]
fn provoke_counts_from_the_first_written_step_not_a_queued_stream() {
    for base in [0u32, 1_234, u32::MAX] {
        let mut p = Provoke::new();
        assert!(!p.tick(true, base, false));
        // 300 ms with the stream queued: "moving", nothing written.
        for _ in 0..3_000 {
            assert!(!p.tick(true, base, true));
        }
        // The first steps written, then the move.
        let mut w = base;
        let mut ticks = 0;
        loop {
            w = w.wrapping_add(7);
            ticks += 1;
            if p.tick(true, w, true) {
                break;
            }
            assert!(ticks <= Provoke::TICKS + 1);
        }
        assert_eq!(ticks, Provoke::TICKS + 1);
    }
}

/// Item 2 of the fix round: each boot check's cause, and the gate it
/// leaves: refused, the output never arms (no drain, no enable) and no
/// discard halts machines whose set-up may not have run.
#[test]
fn every_boot_check_failure_keeps_the_output_off() {
    let step_dir = 1 << 11 | 1 << 10 | 1 << 6 | 1 << 5;
    let ok_after = BootAfter {
        pio0: step_dir,
        ..BootAfter::default()
    };
    assert_eq!(check_before(&BootBefore::default()), Ok(()));
    assert_eq!(check_after(&ok_after, step_dir), Ok(()));
    let cases: [(Result<(), u32>, u32); 7] = [
        (
            check_before(&BootBefore {
                force_noted: true,
                step_high: 0,
            }),
            boot::FORCE,
        ),
        (
            check_before(&BootBefore {
                force_noted: false,
                step_high: 1 << 11,
            }),
            boot::STEP_HIGH_BEFORE | 11 << 8,
        ),
        (
            check_after(
                &BootAfter {
                    step_high: 1 << 6,
                    ..ok_after
                },
                step_dir,
            ),
            boot::STEP_HIGH_AFTER | 6 << 8,
        ),
        // A DIR pin left on SIO.
        (
            check_after(
                &BootAfter {
                    pio0: step_dir & !(1 << 5),
                    ..ok_after
                },
                step_dir,
            ),
            boot::PIO0_PINS | 5 << 8,
        ),
        // Another pin on PIO0.
        (
            check_after(
                &BootAfter {
                    pio0: step_dir | 1 << 24,
                    ..ok_after
                },
                step_dir,
            ),
            boot::PIO0_PINS | 24 << 8,
        ),
        (
            check_after(
                &BootAfter {
                    enable_not_sio: 1 << 12,
                    ..ok_after
                },
                step_dir,
            ),
            boot::ENABLE | 12 << 8,
        ),
        (
            check_after(
                &BootAfter {
                    enable_changed: 1 << 7,
                    ..ok_after
                },
                step_dir,
            ),
            boot::ENABLE | 7 << 8,
        ),
    ];
    for (got, want) in cases {
        assert_eq!(got, Err(want));
        // `pio_step::init`'s `Err`: the gate refused before core 1 starts.
        let note = ForceNote::new();
        let mut g = Gate::new();
        g.refuse();
        let mut m = Model::new(&note);
        for k in 0..6 {
            if k % 2 == 0 {
                g.begin(&note, &mut m);
            } else {
                g.discard(&note, &mut m);
            }
            assert_eq!(g.phase(), Phase::Off);
            assert!(!g.writable() && !m.enabled);
        }
        assert_eq!((m.drains, m.enables, m.halts), (0, 0, 0), "cause {want:#x}");
    }
}
