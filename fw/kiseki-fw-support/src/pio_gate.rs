// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! When the RP2040's run-word step output (`step-output "precise-pio"`,
//! [`crate::pio_run`]) may run: its state ([`Gate`]), the force note
//! ([`ForceNote`]) and the decisions core 1 takes on them at a tick's
//! start and at a discard. `kiseki-fw-rp`'s `pio_step` does the register
//! work these decisions name ([`Machines`]); the host tests run the same
//! decisions through every sequence, and every interleaving with the other
//! core that its writes allow (`pio_gate_tests.rs`).
//!
//! **States** ([`Phase`]; core 1 alone reads and writes it):
//!
//! | phase | state machines | STEP and DIR | entered |
//! |---|---|---|---|
//! | `Idle` | disabled, at `top`, FIFOs empty or drained at the next arm | FUNCSEL PIO0, STEP latch low, DIR at its level | at boot (`pio_step::init`, core 0, before core 1 starts); by a halt without a force noted (core 1) |
//! | `Armed` | enabled together, fed every tick | PIO0, driven by the program | by an arm (core 1, a tick's start, no force noted) |
//! | `Off` | disabled (halted exactly if they ran) | PIO0, STEP low; after a terminal force the pads are overridden to the safe levels | by core 1's first tick start or arm that finds a force noted, until reset |
//!
//! **The force note** ([`ForceNote`]): one byte, set by a fault force
//! from either core, never cleared until reset. The recoverable force
//! (stall layer 2 on core 0; the tick guard on core 1) sets the SIO levels
//! and notes; the terminal force (panic, HardFault, an unhandled
//! exception, the bootloader entry; either core) overrides the pads to
//! the safe levels, notes, then disables every machine (`CTRL` = 0). The
//! boot's safe levels (`safe::after_init`, before `pio_step::init`, STEP
//! and DIR still on SIO) are not a force and do not note.
//!
//! **Transitions** (core 1, [`Gate::begin`] and [`Gate::discard`]):
//!
//! | from | event | done ([`Machines`]) | to |
//! |---|---|---|---|
//! | `Idle` | tick start, no note | arm: FIFOs drained and read back empty, the first words, the wait for the start tick, the note read again, the machines enabled | `Armed` |
//! | `Idle` | the arm reads the note set before its enable | nothing enabled | `Off` |
//! | `Idle` | the arm finds a FIFO not empty after the drain | nothing written or enabled (samples lost: `InternalError`) | `Idle` |
//! | `Idle` | tick start, note set | nothing | `Off` |
//! | `Armed` | tick start, no note | the tick's flags and FIFO levels | `Armed` |
//! | `Armed` | tick start, note set | the exact halt | `Off` |
//! | `Armed` | discard (a lock-out, a `Shutdown` fault) | the exact halt | `Idle`, or `Off` if the note is set |
//! | `Idle`, `Off` | discard | nothing (the machines are not running) | the same |
//! | `Off` | anything | nothing | `Off` |
//!
//! Samples are written only while `Armed` ([`Gate::writable`]); any
//! other sample is counted lost, which latches `InternalError`
//! (`kiseki-fw-rp`'s `motion.rs`, through [`LostWatch`]).
//!
//! **The other core.** Core 0 writes the note, the pads and `CTRL` = 0
//! (terminal); it reads nothing of the gate. In an image with a CAN link
//! it also runs the driver's own line on state machine 3 of the same
//! block ([`crate::pio_line`]), whose enable bit is in the same register.
//!
//! So outside the terminal force each core changes only its own
//! machines' bits ([`ctrl`]), by one store to the register's atomic set or
//! clear address (RP2040 datasheet 2.1.2, printed p. 17: performed in the
//! peripheral, in the time of an ordinary write), never by a read and a
//! write back, which could restore an enable bit the other core has just
//! cleared: a halted machine would step again. The bus orders the stores,
//! and whatever the order, the step machines' bits are those of core 1's
//! last store, or 0 after a terminal force's plain store of 0, which stops
//! every machine of the block. A force can land between any two of core
//! 1's steps:
//!
//! * Before the arm's second read of the note: core 1 reads it, goes
//!   `Off` and enables nothing.
//! * Between that read and the enable store: a byte load, a compare and
//!   branch, stack and literal loads, then the store to `CTRL`'s set
//!   address, about a dozen cycles. If core 0's `CTRL` = 0 lands
//!   there, core 1's enable starts the machines again.
//!   - Terminal force: the pad overrides hold STEP low whatever the
//!     machines drive. Core 1's next tick start finds the note, halts
//!     exactly and goes `Off`. After a core 0 panic, core 1 is held in
//!     reset and core 0 writes `CTRL` = 0 a second time.
//!   - Recoverable force (no `CTRL` store, STEP still on PIO0): the
//!     samples written in that tick start at the newest window's start,
//!     200 us after the tick's scheduled time, and core 1's next tick
//!     start (100 us after it) halts them. So a step plays only if that
//!     tick comes more than about 100 us late. If core 1 does not tick
//!     again, the machines run for at most the dead-man bound, about
//!     800 us ([`crate::pio_run`], "Late runs"). The same force has
//!     already driven ENABLE inactive through SIO, so a driver ignores
//!     those steps.
//!
//! A compiler fence keeps the second read after `prepare`'s spin; it
//! emits no instruction, and the order seen in the image is the code's.

use core::sync::atomic::{AtomicBool, Ordering, compiler_fence};

/// The bits of a PIO block's `CTRL` (RP2040 datasheet 3.7, Table 377,
/// printed p. 356) that belong to the state machines of `mask` (bit n =
/// machine n), for a store to the register's set or clear address (module
/// doc, "The other core").
pub mod ctrl {
    /// `SM_ENABLE`. Set: they run. Cleared: they stop, in one cycle.
    pub const fn enable(mask: u8) -> u32 {
        (mask & 0xF) as u32
    }

    /// `SM_RESTART` (self-clearing). Set: their internal state cleared.
    pub const fn restart(mask: u8) -> u32 {
        enable(mask) << 4
    }

    /// `CLKDIV_RESTART` (self-clearing). Set: their clock dividers at
    /// phase 0, together.
    pub const fn clkdiv_restart(mask: u8) -> u32 {
        enable(mask) << 8
    }
}

/// The step output's state (module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Machines stopped, armable.
    Idle,
    /// Machines running.
    Armed,
    /// Stopped for good (a force was noted): until reset.
    Off,
}

/// The fault forces' note (module doc): one byte, plain stores and loads
/// from either core (no read-modify-write, no critical section).
pub struct ForceNote(AtomicBool);

impl ForceNote {
    /// Not noted (reset).
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// A fault force (either core, any context).
    #[inline(always)]
    pub fn note(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// A fault force was noted since reset.
    #[inline(always)]
    pub fn noted(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl Default for ForceNote {
    fn default() -> Self {
        Self::new()
    }
}

/// The register work the gate's decisions name (`kiseki-fw-rp`'s
/// `pio_step::Steps`; a model in the host tests).
pub trait Machines {
    /// The arm's first step: every machine's FIFOs emptied, `true` when
    /// they read back empty.
    fn drain(&mut self) -> bool;
    /// The arm's words (the encoder armed, the first runs written) and
    /// the wait for the device tick the machines start on.
    fn prepare(&mut self);
    /// Every machine enabled, their clock dividers restarted together.
    fn enable(&mut self);
    /// The exact halt (stop, count, STEP low).
    fn halt(&mut self);
    /// An armed tick's start: the FIFOs' flags and levels.
    fn levels(&mut self);
}

/// The output's state machine (module doc), core 1's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gate {
    phase: Phase,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate {
    /// After boot: `Idle`, armable.
    pub const fn new() -> Self {
        Self { phase: Phase::Idle }
    }

    /// The present phase.
    #[inline(always)]
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Samples may be written (the machines run).
    #[inline(always)]
    pub fn writable(&self) -> bool {
        self.phase == Phase::Armed
    }

    /// A tick's start (core 1): arm, run, halt or nothing (module doc).
    #[inline(always)]
    pub fn begin<H: Machines>(&mut self, note: &ForceNote, hw: &mut H) {
        match self.phase {
            Phase::Armed if note.noted() => {
                hw.halt();
                self.phase = Phase::Off;
            }
            Phase::Armed => hw.levels(),
            Phase::Idle if note.noted() => self.phase = Phase::Off,
            Phase::Idle => self.arm(note, hw),
            Phase::Off => {}
        }
    }

    /// The arm (module doc). Out of line: rare, and its locals stay out
    /// of the tick's hot path.
    #[inline(never)]
    fn arm<H: Machines>(&mut self, note: &ForceNote, hw: &mut H) {
        if !hw.drain() {
            return;
        }
        hw.prepare();
        // Read again right before the enable: a force noted meanwhile (the
        // other core) keeps every machine stopped. The fence keeps the
        // compiler from hoisting this `Relaxed` load above `prepare`'s
        // spin; it emits no instruction.
        compiler_fence(Ordering::SeqCst);
        if note.noted() {
            self.phase = Phase::Off;
            return;
        }
        hw.enable();
        self.phase = Phase::Armed;
    }

    /// The boot check failed ([`check_before`], [`check_after`]; core 0,
    /// before core 1 starts): `Off` from boot, so no tick arms the
    /// machines, whose set-up may not have completed, and no discard halts
    /// them.
    pub fn refuse(&mut self) {
        self.phase = Phase::Off;
    }

    /// fw-core's discard (a lock-out or a `Shutdown` fault; core 1): the
    /// exact halt if the machines run, then `Idle`, or `Off` once a force
    /// is noted.
    #[inline(always)]
    pub fn discard<H: Machines>(&mut self, note: &ForceNote, hw: &mut H) {
        if self.phase == Phase::Armed {
            hw.halt();
            self.phase = if note.noted() {
                Phase::Off
            } else {
                Phase::Idle
            };
        }
    }
}

/// The boot check of the output's set-up (`kiseki-fw-rp`'s
/// `pio_step::init`, core 0, before core 1 starts), as
/// `kiseki_proto::boot_check::STEP_OUTPUT`'s value: the cause in the low
/// byte, the GPIO in the next. Any failure locks the device out (its link
/// up) and keeps the output `Off` ([`Gate::refuse`]): it never arms.
pub mod boot {
    /// A fault force noted before the set-up.
    pub const FORCE: u32 = 1;
    /// A driven STEP pin high on its pad before the hand-over (the set-up
    /// does not run).
    pub const STEP_HIGH_BEFORE: u32 = 2;
    /// A driven STEP pin high on its pad or in PIO0's latch after it.
    pub const STEP_HIGH_AFTER: u32 = 3;
    /// A driver ENABLE pin not on SIO after the set-up, or its SIO output
    /// or output enable changed by it.
    pub const ENABLE: u32 = 4;
    /// A driven STEP or DIR pin, or the driver line's pin where the line is
    /// on PIO0, not on PIO0 after the set-up, or another pin on PIO0.
    pub const PIO0_PINS: u32 = 5;
}

/// What the boot check reads before the set-up (bit per GPIO).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootBefore {
    /// A fault force was noted.
    pub force_noted: bool,
    /// Driven STEP pins high on their pads (SIO `GPIO_IN`).
    pub step_high: u32,
}

/// What the boot check reads after the set-up and a settle (bit per GPIO).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootAfter {
    /// Driven STEP pins high on their pads or in PIO0's latch
    /// (`DBG_PADOUT`).
    pub step_high: u32,
    /// Pins whose `FUNCSEL` is PIO0.
    pub pio0: u32,
    /// Driver ENABLE pins whose `FUNCSEL` is not SIO.
    pub enable_not_sio: u32,
    /// Driver ENABLE pins whose SIO output or output enable differs from
    /// before the set-up.
    pub enable_changed: u32,
}

/// `Err((cause, gpio))` for the first failed check: the lowest pin of
/// the offending set.
fn fail(cause: u32, pins: u32) -> Result<(), u32> {
    if pins == 0 {
        Ok(())
    } else {
        Err(cause | (pins.trailing_zeros() & 0xFF) << 8)
    }
}

/// The checks before the set-up (module [`boot`]): `Err` with the value,
/// and the set-up must not run.
pub fn check_before(b: &BootBefore) -> Result<(), u32> {
    if b.force_noted {
        return Err(boot::FORCE);
    }
    fail(boot::STEP_HIGH_BEFORE, b.step_high)
}

/// The checks after the set-up (module [`boot`]); `pio0` the pins that
/// must be PIO0's and the only ones: the driven motors' STEP and DIR, and
/// the driver line's in an image that has it there.
pub fn check_after(a: &BootAfter, pio0: u32) -> Result<(), u32> {
    fail(boot::STEP_HIGH_AFTER, a.step_high)?;
    fail(boot::PIO0_PINS, a.pio0 ^ pio0)?;
    fail(boot::ENABLE, a.enable_not_sio | a.enable_changed)
}

/// The step output's losses turned into the value that latches
/// `InternalError` (`INTERNAL_STEPS_LOST`): the encoder's lost steps (not
/// written: no FIFO room, or the output not armed), TXOVER flags (a word
/// lost) and halts whose count was unknown, each a running count since
/// boot. A TXOVER or an unknown count is "not known", 0xFFFF.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LostWatch {
    lost: u32,
    txover: u32,
    unknown: u32,
}

impl LostWatch {
    /// Nothing seen.
    pub const fn new() -> Self {
        Self {
            lost: 0,
            txover: 0,
            unknown: 0,
        }
    }

    /// The counts now; `Some` (steps lost since the last call, or 0xFFFF)
    /// when any grew.
    pub fn take(&mut self, lost: u32, txover: u32, unknown: u32) -> Option<u32> {
        let new = lost.wrapping_sub(self.lost);
        let over = txover != self.txover || unknown != self.unknown;
        *self = Self {
            lost,
            txover,
            unknown,
        };
        if over {
            return Some(0xFFFF);
        }
        (new != 0).then_some(new)
    }
}

/// Bench images: the host's request for a lock-out during motion, read
/// from the order of `kiseki/system/timing` page requests (core 0), so no
/// message is added: the last page without the reset, directly followed by
/// the last page with it. A reader of the pages asks for them in order,
/// first to last, and repeats a request with the same reset flag, so it
/// never sends this pair (`ks-device halt-test --during-motion` does).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Knock {
    /// The previous request was the last page without the reset.
    primed: bool,
}

impl Knock {
    /// Nothing seen.
    pub const fn new() -> Self {
        Self { primed: false }
    }

    /// A request for `page` (`reset` as the handler sees it) of `last + 1`
    /// pages: `true` when it completes the pair.
    pub fn request(&mut self, page: u8, reset: bool, last: u8) -> bool {
        let fire = self.primed && page == last && reset;
        self.primed = page == last && !reset;
        fire
    }
}

/// Bench images, core 1: the lock-out the host asked for ([`Knock`]),
/// raised once, during motion: at the [`Provoke::TICKS`]-th tick with
/// motor 0 moving after the first tick in which the output wrote steps
/// since the request was seen. A stream queued ahead does not count until
/// its first steps are written (`ks-device`'s streams start 300 ms after
/// they are sent, longer than the countdown), so the halt lands in the
/// move, with steps in flight. `halt-test --during-motion` moves motor 0
/// alone, so the output's written steps are motor 0's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Provoke {
    /// Requested: `Some(base)`, the written steps at the request, until
    /// steps are written.
    asked: Option<u32>,
    /// Moving ticks left once steps were written; `None`: not counting.
    left: Option<u32>,
    /// Raised already (once per boot: the lock-out holds until reset).
    fired: bool,
}

impl Provoke {
    /// Ticks with motor 0 moving before the lock-out, after its first
    /// written steps: 0.2 s at 10 kHz.
    pub const TICKS: u32 = 2_000;

    /// Not requested.
    pub const fn new() -> Self {
        Self {
            asked: None,
            left: None,
            fired: false,
        }
    }

    /// The tick's check: `requested` the host's request (core 0's flag),
    /// `written` the output's steps written since boot (wrapping),
    /// `moving` motor 0 has a stream this tick. `true` once: raise the
    /// lock-out now.
    pub fn tick(&mut self, requested: bool, written: u32, moving: bool) -> bool {
        if self.fired {
            return false;
        }
        match (self.asked, self.left) {
            (None, _) if requested => self.asked = Some(written),
            (Some(base), None) if written != base => self.left = Some(Self::TICKS),
            (_, Some(n)) if moving => {
                let n = n.saturating_sub(1);
                self.left = Some(n);
                self.fired = n == 0;
            }
            _ => {}
        }
        self.fired
    }

    /// The lock-out was raised.
    pub const fn fired(&self) -> bool {
        self.fired
    }
}

#[cfg(test)]
#[path = "pio_gate_tests.rs"]
mod tests;
