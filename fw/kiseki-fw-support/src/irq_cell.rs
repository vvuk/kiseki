// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A value owned by one interrupt handler, installed once from thread mode
//! (`docs/proposals/firmware-contexts-proposal.md` step 3: the motion interrupt owns
//! fw-core's `MotionCtx` and takes no lock).
//!
//! [`IrqCell`] holds the value and a state word (empty, in use, ready).
//! [`IrqCell::install`] stores the value once; [`IrqCell::with`] lends it
//! out while no other access is in progress. Only atomic `load` and
//! `store` are used (the Cortex-M0+ has no compare-and-swap), which is
//! enough on **one core**: a context that preempts another runs to
//! completion before the preempted one resumes. A preempting access that
//! finds the state "in use" gets `None`; one that lands between the other
//! context's load of "ready" and its store of "in use" runs whole (and
//! restores "ready") before the preempted access goes on. So there is never
//! more than one `&mut T` at a time, and the motion interrupt, the only
//! context that calls [`IrqCell::with`] while the motion interrupt runs,
//! always gets it (thread mode uses it only with interrupts masked or when
//! the motion interrupt was never started).
//!
//! **One user while it runs.** The protocol keeps a second user from
//! getting a second `&mut`, but not from being refused: a context that
//! preempts the owner's access gets `None` and its work is skipped. So the
//! owning interrupt must be the only caller while it runs, and thread mode
//! may call only where the owner cannot run (interrupts masked, or the
//! interrupt never started). A refusal is never silent: each `None` given
//! while another access was in progress is counted
//! ([`IrqCell::refusals`]) for the firmware to report, and callers whose
//! skipped work would leave something unsafe check the result and fall
//! back (the firmware's `all_off_masked` forces the safe levels by
//! register writes).
//!
//! **One core, or pinned.** The argument above needs every context that
//! touches the cell to run on one core. Two ways to have that:
//!
//! * [`Unpinned`] (the default): the whole firmware runs on one core.
//!   `Sync` needs the `single-core` feature on a target without an
//!   operating system; the STM32 firmware enables it (every chip it builds
//!   is one core). A dual-core chip (RP2040, thumbv6m like the G0, so the
//!   target alone cannot tell) must not enable it.
//! * Pinned to a core ([`Core`]): the cell names one core that may
//!   install the value ([`Core::INSTALLER`]) and one that may use it
//!   ([`Core::OWNER`]), and checks the calling core on every access
//!   ([`Core::current`], one core-id register read on the RP2040). An
//!   access from another core is refused (`None`, counted as a refusal;
//!   an install returns the value). So each kind of access happens on one
//!   core only, where the one-core argument holds, and the two kinds meet
//!   only through the state word: the installer writes the value only
//!   between its load of "empty" and its Release store of "ready", the
//!   owner touches it only after an Acquire load of "ready", and the state
//!   never returns to "empty", so the installer never writes it again.
//!   `Sync` needs the `pinned-core` feature (the RP2040 firmware) on a
//!   target without an OS; host tests get it to run two threads as two
//!   cores under Miri.
//!
//! Host builds get no `Sync` for an [`Unpinned`] cell (host tests use a
//! local cell and model preemption by nesting).
//!
//! The `unsafe` code (`SAFETY` comments below) is run under Miri
//! (`AGENTS.md`).

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU8, Ordering, compiler_fence};

const EMPTY: u8 = 0;
const BUSY: u8 = 1;
const READY: u8 = 2;

/// A value installed once and then lent to one context at a time (see the
/// module documentation for the one-core argument). `P`: [`Unpinned`]
/// (one core) or a [`Core`] pinning.
pub struct IrqCell<T, P = Unpinned> {
    state: AtomicU8,
    /// `None`s given while another access was in progress, or on a core
    /// that may not use the value (saturating).
    refused: AtomicU8,
    val: UnsafeCell<MaybeUninit<T>>,
    /// The pinning; `fn() -> P` so it adds no auto trait of `P`.
    pin: PhantomData<fn() -> P>,
}

/// A cell used on one core only: no core check (the firmware runs on one
/// core; `Sync` with the `single-core` feature).
pub struct Unpinned;

/// The pinning of an [`IrqCell`] on a chip with more than one core: which
/// core may install the value and which may use it.
///
/// # Safety
///
/// [`Core::current`] must return the id of the core executing the call,
/// distinct for each core (on the RP2040: SIO `CPUID`, datasheet 2.3.1.1).
/// The `Sync` of a pinned cell rests on it.
#[allow(unsafe_code)]
pub unsafe trait Core {
    /// The only core whose [`IrqCell::with`] gets the value.
    const OWNER: u8;
    /// The only core whose [`IrqCell::install`] may store it.
    const INSTALLER: u8;
    /// The calling core.
    fn current() -> u8;
}

/// Which accesses the calling core may make (one core: all; pinned: by
/// [`Core`]). Implemented for [`Unpinned`] and every [`Core`].
pub trait Access {
    /// [`IrqCell::with`] may lend the value on this core.
    fn may_use() -> bool;
    /// [`IrqCell::install`] may store the value from this core.
    fn may_install() -> bool;
}

impl Access for Unpinned {
    #[inline(always)]
    fn may_use() -> bool {
        true
    }
    #[inline(always)]
    fn may_install() -> bool {
        true
    }
}

impl<P: Core> Access for P {
    #[inline(always)]
    fn may_use() -> bool {
        P::current() == P::OWNER
    }
    #[inline(always)]
    fn may_install() -> bool {
        P::current() == P::INSTALLER
    }
}

// SAFETY: the value moves from the installing context to the using one
// (`T: Send`). Exclusive access is the state word's protocol on one core
// (module documentation): every access stores "in use" before it touches
// the value and "ready" after, and a preempting context runs to completion
// inside the preempted one's window. That argument needs one core: the
// `single-core` feature (enabled by the STM32 firmware, whose chips all
// are) on a target without an OS; host builds and a dual-core chip that
// leaves the feature off get no `Sync`, so a static shared between
// threads or cores cannot be written.
#[cfg(all(target_os = "none", feature = "single-core"))]
#[allow(unsafe_code)]
unsafe impl<T: Send> Sync for IrqCell<T, Unpinned> {}

// SAFETY: the value moves from the installing core to the owning one
// (`T: Send`). Each kind of access runs on one core only, checked on every
// call (`Access for P`, sound by the `Core` contract): `install` on
// `P::INSTALLER`, `with` on `P::OWNER`; on each core the one-core argument
// holds for its own contexts. Across the cores: the installer writes the
// value only while the state is "in use" after its load of "empty", and
// publishes it with a Release store of "ready"; the owner touches the value
// only after an Acquire load of "ready" (so the write happens before), and
// "empty" never comes back, so no install writes again. `ready` and
// `refusals` only load atomics. The `pinned-core` feature is for a chip
// whose firmware pins every cell it shares (RP2040); host tests get it to
// run threads as cores under Miri.
#[cfg(any(test, all(target_os = "none", feature = "pinned-core")))]
#[allow(unsafe_code)]
unsafe impl<T: Send, P: Core> Sync for IrqCell<T, P> {}

impl<T> Default for IrqCell<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> IrqCell<T> {
    /// Empty, one core (uninitialised storage: a static lands in .bss).
    pub const fn new() -> Self {
        Self::empty()
    }
}

impl<T, P: Core> IrqCell<T, P> {
    /// Empty, pinned by `P` (uninitialised storage: a static lands in
    /// .bss).
    pub const fn pinned() -> Self {
        Self::empty()
    }
}

impl<T, P> IrqCell<T, P> {
    const fn empty() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            refused: AtomicU8::new(0),
            val: UnsafeCell::new(MaybeUninit::uninit()),
            pin: PhantomData,
        }
    }
}

impl<T, P: Access> IrqCell<T, P> {
    /// Store `v`. `Err(v)` if a value is already there (or an access is in
    /// progress), or on a core that may not install (pinned): the first
    /// value stays.
    #[allow(unsafe_code)]
    pub fn install(&self, v: T) -> Result<(), T> {
        if !P::may_install() || self.state.load(Ordering::Acquire) != EMPTY {
            return Err(v);
        }
        self.state.store(BUSY, Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
        // SAFETY: the state was "empty" and is now "in use": no other
        // access to the storage can be in progress (a context preempting
        // this one finds "in use" and leaves the storage alone; one that
        // ran between the load and the store found "empty" and also left
        // it alone), and nothing was stored before, so nothing is
        // overwritten without being dropped.
        unsafe {
            (*self.val.get()).write(v);
        }
        compiler_fence(Ordering::SeqCst);
        self.state.store(READY, Ordering::Release);
        Ok(())
    }

    /// [`IrqCell::install`] of `f()`, built straight into the storage
    /// (no copy of a large value through the stack). `false`, and `f` not
    /// called, if a value is already there (or an access is in progress).
    #[allow(unsafe_code)]
    pub fn install_with(&self, f: impl FnOnce() -> T) -> bool {
        if !P::may_install() || self.state.load(Ordering::Acquire) != EMPTY {
            return false;
        }
        self.state.store(BUSY, Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
        // SAFETY: as in `install`: "empty" then "in use", so no other
        // access to the storage is in progress and nothing is overwritten.
        unsafe {
            (*self.val.get()).write(f());
        }
        compiler_fence(Ordering::SeqCst);
        self.state.store(READY, Ordering::Release);
        true
    }

    /// Whether a value is installed (and not lent out right now).
    pub fn ready(&self) -> bool {
        self.state.load(Ordering::Acquire) == READY
    }

    /// `None`s [`IrqCell::with`] gave while another access was in
    /// progress (a second user: a bug), saturating at 255. Not counted:
    /// `None` before the value was installed.
    pub fn refusals(&self) -> u8 {
        self.refused.load(Ordering::Relaxed)
    }

    /// Run `f` on the value. `None` before [`IrqCell::install`], while
    /// another access is in progress (a nested call from `f`, or a
    /// preempted context's access), or on a core other than the owner
    /// (pinned): `f` did not run, its work is skipped. The last two cases
    /// are counted ([`IrqCell::refusals`]); a caller whose skipped work
    /// matters must check the result.
    #[allow(unsafe_code)]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        if !P::may_use() {
            // A pinned cell on a core that may not use it (a bug).
            count_refusal(&self.refused);
            return None;
        }
        let st = self.state.load(Ordering::Acquire);
        if st != READY {
            if st == BUSY {
                count_refusal(&self.refused);
            }
            return None;
        }
        self.state.store(BUSY, Ordering::Relaxed);
        compiler_fence(Ordering::SeqCst);
        // SAFETY: "ready" means installed (initialised, never moved out);
        // this access set "in use", so no other `&mut` exists until it
        // stores "ready" again below (module documentation: on one core a
        // preempting access either sees "in use" or runs whole before this
        // one continues). A nested call from `f` sees "in use".
        let r = f(unsafe { (*self.val.get()).assume_init_mut() });
        compiler_fence(Ordering::SeqCst);
        self.state.store(READY, Ordering::Release);
        Some(r)
    }
}

/// The owning interrupt's entry state beside its [`IrqCell`]: running,
/// tripped (the overrun guard: the body stops for good), or an entry was
/// refused and the fault for it is owed. Written by the owning interrupt
/// only (plain load and store: no read-modify-write on the M0+); read by
/// thread mode (LED, statistics).
///
/// **A refused entry latches a fault** (ksk-q35o): a refusal skips the
/// whole tick, and the next tick would otherwise go on with the stream,
/// steps silently lost. The refused entry cannot record the fault itself
/// (the value that holds the fault state is the one it was refused), so it
/// notes the refusal here ([`TickHold::run`]); the next entry that gets the
/// value runs `latch` first (the firmware latches
/// `FaultCode::InternalError`, which stops motion until reset) and only
/// then the body. The note stays until a `latch` ran.
pub struct TickHold(AtomicU8);

const HOLD_TRIPPED: u8 = 1;
const HOLD_REFUSED: u8 = 2;

/// What one [`TickHold::run`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// The body ran (after `latch`, if a refusal was owed).
    Ran,
    /// The cell refused this entry: nothing ran, the refusal is noted for
    /// the next entry. The caller makes its outputs safe.
    Refused,
    /// Tripped ([`TickHold::trip`]): nothing ran; the caller runs its
    /// tripped path.
    Tripped,
}

impl Default for TickHold {
    fn default() -> Self {
        Self::new()
    }
}

impl TickHold {
    /// Running, nothing owed.
    pub const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    /// The overrun guard tripped (until reset).
    pub fn tripped(&self) -> bool {
        self.0.load(Ordering::Relaxed) & HOLD_TRIPPED != 0
    }

    /// A refused entry's fault is owed (no entry got the value since).
    pub fn refusal_owed(&self) -> bool {
        self.0.load(Ordering::Relaxed) & HOLD_REFUSED != 0
    }

    /// Trip (owning interrupt only): later entries return
    /// [`Entry::Tripped`].
    pub fn trip(&self) {
        let v = self.0.load(Ordering::Relaxed);
        self.0.store(v | HOLD_TRIPPED, Ordering::Relaxed);
    }

    /// One entry of the owning interrupt: `body` on `cell`'s value, with
    /// `latch(value, refusals)` before it if an earlier entry was refused.
    /// The running case costs one byte load and a branch more than
    /// [`IrqCell::with`].
    #[inline(always)]
    pub fn run<T, P: Access>(
        &self,
        cell: &IrqCell<T, P>,
        latch: impl FnOnce(&mut T, u8),
        body: impl FnOnce(&mut T),
    ) -> Entry {
        let st = self.0.load(Ordering::Relaxed);
        if st != 0
            && let Some(e) = self.run_held(st, cell, latch)
        {
            return e;
        }
        // `body` appears once (inlined into the caller: the firmware's
        // fast path stays in the interrupt handler).
        if cell.with(body).is_none() {
            self.note_refused();
            return Entry::Refused;
        }
        Entry::Ran
    }

    /// Tripped, or a refusal owed: `latch` (then `None`: the body runs),
    /// or the entry's result.
    #[cold]
    #[inline(never)]
    fn run_held<T, P: Access>(
        &self,
        st: u8,
        cell: &IrqCell<T, P>,
        latch: impl FnOnce(&mut T, u8),
    ) -> Option<Entry> {
        if st & HOLD_TRIPPED != 0 {
            return Some(Entry::Tripped);
        }
        let n = cell.refusals();
        if cell.with(|v| latch(v, n)).is_none() {
            return Some(Entry::Refused);
        }
        // Cleared only once `latch` ran (this interrupt is the only
        // writer: nothing else stores between this load and the store).
        self.0.store(st & !HOLD_REFUSED, Ordering::Relaxed);
        None
    }

    #[cold]
    #[inline(never)]
    fn note_refused(&self) {
        let st = self.0.load(Ordering::Relaxed);
        self.0.store(st | HOLD_REFUSED, Ordering::Relaxed);
    }
}

/// One refused access (cold, out of line: one copy for every caller).
/// Load and store (no read-modify-write on the M0+): a count lost to a
/// race still leaves it non-zero.
#[cold]
#[inline(never)]
fn count_refusal(n: &AtomicU8) {
    let v = n.load(Ordering::Relaxed);
    n.store(v.saturating_add(1), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_until_installed_then_lent() {
        let c: IrqCell<u32> = IrqCell::new();
        assert!(!c.ready());
        assert_eq!(c.with(|v| *v), None);
        assert_eq!(c.install(5), Ok(()));
        assert!(c.ready());
        assert_eq!(
            c.with(|v| {
                *v += 1;
                *v
            }),
            Some(6)
        );
        assert_eq!(c.with(|v| *v), Some(6));
    }

    #[test]
    fn second_install_is_refused_and_keeps_the_first() {
        let c = IrqCell::new();
        assert_eq!(c.install([1u8; 3]), Ok(()));
        assert_eq!(c.install([2u8; 3]), Err([2u8; 3]));
        assert_eq!(c.with(|v| *v), Some([1u8; 3]));
    }

    #[test]
    fn nested_access_models_preemption_and_is_refused() {
        let c = IrqCell::new();
        assert_eq!(c.install(1i32), Ok(()));
        let r = c.with(|v| {
            *v = 2;
            // A preempting context during this access.
            let inner = c.with(|w| *w);
            let inst = c.install(9).is_err();
            (inner, inst)
        });
        assert_eq!(r, Some((None, true)));
        assert_eq!(c.with(|v| *v), Some(2));
        // The refused nested access was counted.
        assert_eq!(c.refusals(), 1);
    }

    #[test]
    fn refusals_count_only_accesses_during_another_and_saturate() {
        let c: IrqCell<u8> = IrqCell::new();
        // Before install: refused but not counted.
        assert_eq!(c.with(|v| *v), None);
        assert_eq!(c.refusals(), 0);
        assert!(c.install_with(|| 7));
        for _ in 0..300 {
            assert_eq!(c.with(|_| c.with(|w| *w)), Some(None));
        }
        assert_eq!(c.refusals(), u8::MAX);
        assert_eq!(c.with(|v| *v), Some(7));
    }

    #[test]
    fn install_with_builds_once_and_not_during_access() {
        let c: IrqCell<[u32; 4]> = IrqCell::new();
        assert!(c.install_with(|| [1, 2, 3, 4]));
        let mut called = false;
        assert!(!c.install_with(|| {
            called = true;
            [0; 4]
        }));
        assert!(!called);
        assert_eq!(c.with(|_| c.install_with(|| [9; 4])), Some(false));
        assert_eq!(c.with(|v| v[3]), Some(4));
    }

    #[test]
    fn a_refused_entry_latches_once_on_the_next_entry_then_runs() {
        // (latched faults, body runs)
        let c: IrqCell<(u32, u32)> = IrqCell::new();
        let h = TickHold::new();
        assert!(c.install((0, 0)).is_ok());
        let latch = |v: &mut (u32, u32), n: u8| {
            assert_eq!(n, 1, "the refusal count reaches the latch");
            v.0 += 1;
        };
        assert_eq!(h.run(&c, latch, |v| v.1 += 1), Entry::Ran);
        assert!(!h.refusal_owed());
        // An entry preempting another access to the cell (a second user).
        let inner = c.with(|_| h.run(&c, latch, |v| v.1 += 100));
        assert_eq!(inner, Some(Entry::Refused));
        assert!(h.refusal_owed());
        // Refused again while the refusal is owed: still owed, once.
        let again = c.with(|_| h.run(&c, latch, |v| v.1 += 100));
        assert_eq!(again, Some(Entry::Refused));
        assert!(h.refusal_owed());
        // The next entry that gets the value: latch, then the body.
        let latch2 = |v: &mut (u32, u32), n: u8| {
            assert_eq!(n, 2);
            v.0 += 1;
        };
        assert_eq!(h.run(&c, latch2, |v| v.1 += 1), Entry::Ran);
        assert!(!h.refusal_owed());
        assert_eq!(h.run(&c, latch, |v| v.1 += 1), Entry::Ran);
        assert_eq!(c.with(|v| *v), Some((1, 3)));
    }

    #[test]
    fn a_trip_in_the_body_after_the_latch_is_kept() {
        let c: IrqCell<u32> = IrqCell::new();
        let h = TickHold::new();
        assert!(c.install(0).is_ok());
        assert_eq!(
            c.with(|_| h.run(&c, |_, _| {}, |_| {})),
            Some(Entry::Refused)
        );
        assert_eq!(h.run(&c, |v, _| *v += 1, |_| h.trip()), Entry::Ran);
        assert!(h.tripped() && !h.refusal_owed());
    }

    #[test]
    fn a_tripped_hold_runs_nothing_and_keeps_an_owed_refusal() {
        let c: IrqCell<u32> = IrqCell::new();
        let h = TickHold::new();
        assert!(c.install(0).is_ok());
        assert_eq!(
            c.with(|_| h.run(&c, |_, _| {}, |_| {})),
            Some(Entry::Refused)
        );
        h.trip();
        assert!(h.tripped() && h.refusal_owed());
        assert_eq!(h.run(&c, |v, _| *v += 1, |v| *v += 1), Entry::Tripped);
        assert_eq!(c.with(|v| *v), Some(0));
    }

    #[test]
    fn install_during_access_is_refused() {
        let c: IrqCell<i32> = IrqCell::new();
        // No value yet: a nested install from a failed access does nothing.
        assert_eq!(c.with(|_| c.install(3)), None);
        assert_eq!(c.install(4), Ok(()));
        assert_eq!(c.with(|v| *v), Some(4));
    }

    // ---- pinned cells: threads stand for cores (each sets its own id).

    std::thread_local! {
        static CORE_ID: core::cell::Cell<u8> = const { core::cell::Cell::new(0) };
    }

    fn on_core(id: u8) {
        CORE_ID.with(|c| c.set(id));
    }

    /// Installed by core 0, used by core 1 (the RP2040 motion tick).
    struct OnCore1;

    // SAFETY: each test thread that touches a pinned cell sets a distinct
    // id first (`on_core`), so `current` names the calling "core".
    #[allow(unsafe_code)]
    unsafe impl Core for OnCore1 {
        const OWNER: u8 = 1;
        const INSTALLER: u8 = 0;
        fn current() -> u8 {
            CORE_ID.with(|c| c.get())
        }
    }

    #[test]
    fn a_pinned_cell_installs_on_the_installer_and_lends_on_the_owner_only() {
        let c: IrqCell<u32, OnCore1> = IrqCell::pinned();
        on_core(1);
        // Not the installer: refused, the value handed back, nothing stored.
        assert_eq!(c.install(7), Err(7));
        assert!(!c.install_with(|| 8));
        assert!(!c.ready());
        on_core(0);
        assert_eq!(c.install(5), Ok(()));
        // The installer is not the owner: refused and counted.
        assert_eq!(c.with(|v| *v), None);
        assert_eq!(c.refusals(), 1);
        on_core(1);
        assert_eq!(c.with(|v| *v + 1), Some(6));
        // A second install, even on the installer, keeps the first value.
        on_core(0);
        assert_eq!(c.install(9), Err(9));
        on_core(1);
        assert_eq!(c.with(|v| *v), Some(5));
        assert_eq!(c.refusals(), 1);
    }

    #[test]
    fn a_tick_hold_on_the_wrong_core_is_refused_and_latched_on_the_owner() {
        let c: IrqCell<(u32, u32), OnCore1> = IrqCell::pinned();
        let h = TickHold::new();
        on_core(0);
        assert!(c.install((0, 0)).is_ok());
        // An entry on core 0 (a SysTick that should not run there).
        assert_eq!(h.run(&c, |v, _| v.0 += 1, |v| v.1 += 1), Entry::Refused);
        on_core(1);
        assert_eq!(h.run(&c, |v, _| v.0 += 1, |v| v.1 += 1), Entry::Ran);
        assert_eq!(c.with(|v| *v), Some((1, 1)));
    }

    /// Two threads as the two cores: core 0 installs and then keeps
    /// trying to use the value (always refused), core 1 waits for it and
    /// uses it. Under Miri a missing Acquire/Release on the hand-over, or
    /// a second `&mut`, is a data race.
    #[test]
    fn two_cores_hand_the_value_over_once_and_never_share_it() {
        const ROUNDS: u32 = if cfg!(miri) { 50 } else { 5_000 };
        let c: IrqCell<[u32; 4], OnCore1> = IrqCell::pinned();
        std::thread::scope(|s| {
            s.spawn(|| {
                on_core(0);
                assert!(c.install_with(|| [1, 2, 3, 4]));
                for _ in 0..ROUNDS {
                    assert_eq!(c.with(|v| v[0]), None);
                    assert!(c.install([0; 4]).is_err());
                    std::thread::yield_now();
                }
            });
            s.spawn(|| {
                on_core(1);
                // Bounded wait for the install (the other thread runs).
                let mut n = 0u32;
                while !c.ready() {
                    n += 1;
                    assert!(n < 1_000_000, "never installed");
                    std::thread::yield_now();
                }
                for i in 0..ROUNDS {
                    let r = c.with(|v| {
                        assert_eq!(v[1..], [2 + i, 3 + i, 4 + i]);
                        for x in v.iter_mut() {
                            *x += 1;
                        }
                        v[0]
                    });
                    assert_eq!(r, Some(2 + i));
                }
            });
        });
        on_core(1);
        assert_eq!(
            c.with(|v| *v),
            Some([1 + ROUNDS, 2 + ROUNDS, 3 + ROUNDS, 4 + ROUNDS])
        );
        assert_eq!(u32::from(c.refusals()), ROUNDS.min(255));
    }
}
