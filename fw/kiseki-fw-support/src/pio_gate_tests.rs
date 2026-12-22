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

/// One access to `CTRL`, as the register takes it.
#[derive(Clone, Copy, Debug)]
enum Store {
    /// The normal address.
    Plain(u32),
    /// The atomic set address.
    Set(u32),
    /// The atomic clear address.
    Clear(u32),
    /// A read and, as a later access, a write back of what it gave with
    /// these bits cleared and set: what no user of the block may do.
    Read,
    WriteBack(u32, u32),
}

/// Every order of `a` (core 1) and `b` (core 0), each in its own order:
/// `true` for core 1's turn.
fn interleavings(a: usize, b: usize) -> Vec<Vec<bool>> {
    (0u32..1 << (a + b))
        .filter(|w| w.count_ones() as usize == a)
        .map(|w| (0..a + b).map(|i| w >> i & 1 != 0).collect())
        .collect()
}

/// The enable bits after each access of one order. The restart bits clear
/// themselves; `restarted` collects them.
fn play(order: &[bool], core1: &[Store], core0: &[Store]) -> (Vec<(bool, u32)>, u32) {
    let (mut reg, mut held, mut restarted) = (0u32, 0u32, 0u32);
    let (mut i, mut j) = (0, 0);
    let mut seen = Vec::new();
    for &one in order {
        let s = if one {
            i += 1;
            core1[i - 1]
        } else {
            j += 1;
            core0[j - 1]
        };
        reg = match s {
            Store::Plain(v) => v,
            Store::Set(v) => reg | v,
            Store::Clear(v) => reg & !v,
            Store::Read => {
                held = reg;
                reg
            }
            Store::WriteBack(clear, set) => held & !clear | set,
        };
        restarted |= reg & 0xFF0;
        reg &= 0xF;
        seen.push((one, reg));
    }
    (seen, restarted)
}

const STEP_SMS: u8 = 0b0111;
const LINE_SM: u8 = 1 << crate::pio_line::SM;

/// Core 1's accesses (`pio_step.rs`): arm, exact halt, restart, arm, halt.
const STEP_SIDE: [Store; 5] = [
    Store::Set(ctrl::enable(STEP_SMS) | ctrl::clkdiv_restart(STEP_SMS)),
    Store::Clear(ctrl::enable(STEP_SMS)),
    Store::Set(ctrl::restart(STEP_SMS)),
    Store::Set(ctrl::enable(STEP_SMS) | ctrl::clkdiv_restart(STEP_SMS)),
    Store::Clear(ctrl::enable(STEP_SMS)),
];

/// Core 0's for one frame of the driver line (`pio_line.rs`).
const LINE_SIDE: [Store; 3] = [
    Store::Clear(ctrl::enable(LINE_SM)),
    Store::Set(ctrl::restart(LINE_SM) | ctrl::clkdiv_restart(LINE_SM)),
    Store::Set(ctrl::enable(LINE_SM)),
];

/// The two cores' machines on one block, in every order of the two cores'
/// accesses: the step machines run exactly between core 1's own enable
/// and halt, whatever the driver line does, and the other way round.
#[test]
fn neither_core_changes_the_other_ones_machines() {
    let line: Vec<Store> = LINE_SIDE.iter().chain(&LINE_SIDE).copied().collect();
    let orders = interleavings(STEP_SIDE.len(), line.len());
    assert_eq!(orders.len(), 462);
    for o in &orders {
        let (seen, restarted) = play(o, &STEP_SIDE, &line);
        let (mut step, mut lines) = (0usize, 0usize);
        for (k, (one, reg)) in seen.iter().enumerate() {
            if *one {
                step += 1;
            } else {
                lines += 1;
            }
            let steps_run = matches!(step, 1 | 4);
            let line_runs = lines == 3 || lines == 6;
            let want = u32::from(steps_run) * u32::from(STEP_SMS)
                | u32::from(line_runs) * u32::from(LINE_SM);
            assert_eq!(*reg, want, "{o:?} at {k}");
        }
        assert_eq!(
            restarted,
            ctrl::restart(STEP_SMS | LINE_SM) | ctrl::clkdiv_restart(STEP_SMS | LINE_SM)
        );
    }
}

/// Why: a read and a write back on core 0 starts halted step machines
/// again in some order (the test above can see it).
#[test]
fn a_write_back_would_undo_a_halt() {
    let line = [
        Store::Read,
        Store::WriteBack(ctrl::enable(LINE_SM), 0),
        Store::Read,
        Store::WriteBack(0, ctrl::enable(LINE_SM)),
    ];
    let undone = interleavings(STEP_SIDE.len(), line.len())
        .iter()
        .filter(|o| {
            let (seen, _) = play(o, &STEP_SIDE, &line);
            seen.last().unwrap().1 & u32::from(STEP_SMS) != 0
        })
        .count();
    assert!(undone > 0);
}

/// The terminal force's plain store stops every machine of the block,
/// from either core, at any point: afterwards only an access that was
/// still to come enables any, and only its own core's.
#[test]
fn the_terminal_force_stops_the_whole_block() {
    // Core 0 forces after the first frame; it never returns to the line.
    let mut line: Vec<Store> = LINE_SIDE.to_vec();
    line.push(Store::Plain(0));
    let arm = &STEP_SIDE[..1];
    for o in interleavings(arm.len(), line.len()) {
        let (seen, _) = play(&o, arm, &line);
        let last = seen.last().unwrap().1;
        // Core 1's arm came after the force: its machines alone.
        let late_arm = *o.last().unwrap();
        assert_eq!(last, u32::from(late_arm) * u32::from(STEP_SMS), "{o:?}");
    }
    // Core 1 forces: the line may finish starting its frame, no step
    // machine runs again.
    let force = [STEP_SIDE[0], Store::Plain(0)];
    for o in interleavings(force.len(), LINE_SIDE.len()) {
        let (seen, _) = play(&o, &force, &LINE_SIDE);
        assert_eq!(seen.last().unwrap().1 & u32::from(STEP_SMS), 0, "{o:?}");
    }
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
    // With the driver line on PIO0 its pin is expected too.
    let line = 1 << 15;
    let with_line = BootAfter {
        pio0: step_dir | line,
        ..ok_after
    };
    assert_eq!(check_after(&with_line, step_dir | line), Ok(()));
    let cases: [(Result<(), u32>, u32); 9] = [
        (
            check_after(&ok_after, step_dir | line),
            boot::PIO0_PINS | 15 << 8,
        ),
        (check_after(&with_line, step_dir), boot::PIO0_PINS | 15 << 8),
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

/// The uses of a PIO block's `CTRL` in the source `text` of `file` that the
/// module doc ("The other core") does not allow. `GPIOn_CTRL`, behind
/// `gpio(..)`, is another register; every other `ctrl()` in the RP2040 crate
/// is a PIO block's.
#[cfg(feature = "build")]
fn ctrl_misuses(file: &str, text: &str) -> Vec<std::string::String> {
    use std::string::String;
    let code: String = text
        .lines()
        .flat_map(|l| l.split("//").next().unwrap().chars())
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut bad = Vec::new();
    for (i, _) in code.match_indices(".ctrl()") {
        let (before, after) = code.split_at(i);
        // The call in front, `gpio(..)`, back to its opening bracket.
        let mut depth = 0;
        let open = before.char_indices().rev().find(|(_, c)| {
            depth += i32::from(*c == ')') - i32::from(*c == '(');
            depth <= 0
        });
        if before.ends_with(')') && open.is_some_and(|(o, _)| before[..o].ends_with(".gpio")) {
            continue;
        }
        let ok = match file {
            // The atomic addresses.
            "pio_ctrl.rs" => after.starts_with(".ctrl().as_ptr().wrapping_byte_add(alias)"),
            // The terminal force.
            "pio_step.rs" => {
                before.ends_with("pubfnforce_terminal(){FORCE.note();pac::PIO0")
                    && after.starts_with(".ctrl().write(|_|{});}")
            }
            // The bench image's pulse counter, on PIO1.
            "pio_halt_test.rs" => {
                before.ends_with("p1")
                    && code.matches("letp1=").count() == code.matches("letp1=pac::PIO1;").count()
            }
            _ => false,
        };
        if !ok {
            let from = before.char_indices().rev().nth(30).map_or(0, |(n, _)| n);
            bad.push(std::format!("{file}: {}", &code[from..i + 7]));
        }
    }
    bad
}

/// The firmware changes `CTRL` as the interleaving tests above assume
/// (their stores are written out here, not taken from the firmware): by
/// `pio_ctrl`, and whole only in the terminal force.
#[cfg(feature = "build")]
#[test]
fn the_firmware_changes_ctrl_only_through_pio_ctrl() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kiseki-fw-rp/src");
    let mut read = std::collections::BTreeMap::new();
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "rs") {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            read.insert(name, std::fs::read_to_string(&p).unwrap());
        }
    }
    let bad: Vec<_> = read.iter().flat_map(|(f, t)| ctrl_misuses(f, t)).collect();
    assert!(bad.is_empty(), "PIO CTRL not through pio_ctrl: {bad:#?}");
    // The files it is about are there, and the scan sees their accesses.
    for f in ["pio_line.rs", "neopixel.rs"] {
        assert!(read[f].contains("pio_ctrl::set("), "{f}");
    }
    for f in ["pio_ctrl.rs", "pio_step.rs", "pio_halt_test.rs"] {
        assert!(!ctrl_misuses("other.rs", &read[f]).is_empty(), "{f}");
    }
    // Each way back to a read and a write back, or a whole store, is seen.
    let enable = "\npio\n    .ctrl() // x\n    .modify(|w| w.set_sm_enable(1));\n";
    let whole = "\npac::PIO0.ctrl().write(|_| {});\n";
    for f in ["pio_step.rs", "pio_line.rs", "neopixel.rs", "stepper.rs"] {
        let text = read.get(f).unwrap();
        for wrong in [enable, whole] {
            let n = ctrl_misuses(f, &std::format!("{text}{wrong}")).len();
            assert_eq!(n, 1, "{f}: {wrong}");
        }
    }
    let halt = &read["pio_halt_test.rs"];
    assert!(!ctrl_misuses("pio_halt_test.rs", &std::format!("{halt}{whole}")).is_empty());
}
