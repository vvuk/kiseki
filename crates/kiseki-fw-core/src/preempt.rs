// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Preemption points (tests only): where a context can be interrupted
//! mid-operation on a chip, so the adversarial suite (`tests_ctx_schedule`)
//! can run another context exactly there.
//!
//! L (thread mode) calls [`point`] after each announcement it makes to M
//! or H (a shared-word write, a segment or command pushed) and between the
//! steps of its transmit path; M and H call it just before they take a
//! command off their ring. Outside tests [`point`] is empty and inlined
//! away: no firmware image contains a hook.

/// A preemption point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Point {
    /// L is about to write one of its shared words (`LinkPort::tok`).
    LWrite,
    /// L pushed a segment (before its credit bookkeeping).
    PushSeg,
    /// L queued a command for M.
    SendM,
    /// L queued a command for H.
    SendH,
    /// L's pump committed a datagram of the ring to the board outbox
    /// (before the topic number advances).
    PumpCommit,
    /// L's pump advanced the topic number (before the ring's head goes).
    PumpAdvance,
    /// L's enqueue between the two loads of its idle decision (the ring
    /// length, then the motor's status word).
    IdleCheck,
    /// L's enqueue of a stream start, on an image with motor groups, after
    /// a joined leader's member checks and before the push.
    GroupMembers,
    /// M applied a command and published its words, before the pop.
    MPop,
    /// H applied a command and published its words, before the pop.
    HPop,
}

/// A preemption point (see the module documentation).
#[inline(always)]
pub(crate) fn point(_p: Point) {
    #[cfg(test)]
    hook::call(_p);
}

#[cfg(test)]
pub(crate) use hook::set;

#[cfg(test)]
mod hook {
    extern crate std;
    use super::Point;
    use core::cell::RefCell;
    use std::boxed::Box;

    type Hook = Box<dyn FnMut(Point)>;

    std::thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(crate) fn call(p: Point) {
        HOOK.with(|h| {
            // A point reached from inside the hook itself is skipped.
            if let Ok(mut h) = h.try_borrow_mut()
                && let Some(f) = h.as_mut()
            {
                f(p);
            }
        });
    }

    /// Install `f` as this thread's hook until the guard drops.
    pub(crate) fn set(f: Hook) -> Guard {
        HOOK.with(|h| *h.borrow_mut() = Some(f));
        Guard
    }

    /// Clears the hook when dropped.
    pub(crate) struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            HOOK.with(|h| {
                if let Ok(mut h) = h.try_borrow_mut() {
                    *h = None;
                }
            });
        }
    }
}
