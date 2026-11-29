// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A value owned by one interrupt handler, installed once from thread mode
//! (`docs/firmware-contexts-proposal.md` step 3: the motion interrupt owns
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
//! **Single core only.** `Sync` needs the `single-core` feature on a target
//! without an operating system; the STM32 firmware enables it (every chip
//! it builds is one core). Host builds get no `Sync` (host tests use a
//! local cell and model preemption by nesting). A dual-core chip (RP2040,
//! thumbv6m like the G0, so the target alone cannot tell) must not enable
//! the feature: there the two cores' load and store can interleave, and
//! the cell would need an atomic claim across cores (the RP2040's SIO
//! hardware spinlocks, or pinning the owner and every user to one core and
//! proving the other never touches it).
//!
//! The `unsafe` code (`SAFETY` comments below) is run under Miri
//! (`AGENTS.md`).

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU8, Ordering, compiler_fence};

const EMPTY: u8 = 0;
const BUSY: u8 = 1;
const READY: u8 = 2;

/// A value installed once and then lent to one context at a time (see the
/// module documentation for the single-core argument).
pub struct IrqCell<T> {
    state: AtomicU8,
    /// `None`s given while another access was in progress (saturating).
    refused: AtomicU8,
    val: UnsafeCell<MaybeUninit<T>>,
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
unsafe impl<T: Send> Sync for IrqCell<T> {}

impl<T> Default for IrqCell<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> IrqCell<T> {
    /// Empty (uninitialised storage: a static lands in .bss).
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(EMPTY),
            refused: AtomicU8::new(0),
            val: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Store `v`. `Err(v)` if a value is already there (or an access is in
    /// progress): the first value stays.
    #[allow(unsafe_code)]
    pub fn install(&self, v: T) -> Result<(), T> {
        if self.state.load(Ordering::Acquire) != EMPTY {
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
        if self.state.load(Ordering::Acquire) != EMPTY {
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

    /// Run `f` on the value. `None` before [`IrqCell::install`] or while
    /// another access is in progress (a nested call from `f`, or a
    /// preempted context's access): `f` did not run, its work is skipped.
    /// The second case is counted ([`IrqCell::refusals`]); a caller whose
    /// skipped work matters must check the result.
    #[allow(unsafe_code)]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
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
    fn install_during_access_is_refused() {
        let c: IrqCell<i32> = IrqCell::new();
        // No value yet: a nested install from a failed access does nothing.
        assert_eq!(c.with(|_| c.install(3)), None);
        assert_eq!(c.install(4), Ok(()));
        assert_eq!(c.with(|v| *v), Some(4));
    }
}
