// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Waiting for a free transmit slot, bounded by the host session
//! (ksk-t9n3, review round 4 major 1).
//!
//! A firmware task that answers a request waits for a free slot in the
//! outgoing channel first, so the reply is never dropped. The wait must not
//! outlive the session it answers: when the host goes away (USB port
//! closed, unplugged, bus reset; CAN node id forgotten) the waiting task
//! has to learn it at once, so the old session's motion stops and nothing
//! queued for it reaches the next session.
//!
//! [`TxRoom`] holds a session number and the wakers of every waiting task:
//! * [`TxRoom::poll_room`]: ready with `Ok` once the channel has a free slot,
//!   with `Err(SessionEnded)` once the session it started in has ended;
//! * [`TxRoom::room_freed`]: the transmit task took a datagram (wakes the
//!   waiters; no polling timer);
//! * [`TxRoom::end_session`]: a new session number, the channel cleared
//!   (the caller's closure) and every waiter woken, in one critical section;
//! * [`TxRoom::poll_session_ended`]: the transmit task drops a datagram it
//!   took for an ended session (also mid-write).
//!
//! Generic over the mutex so the host tests run without statics.

use core::cell::RefCell;
use core::task::{Context, Poll};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::waitqueue::MultiWakerRegistration;

/// The session the wait started in has ended: drop the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SessionEnded;

struct Inner<const W: usize> {
    session: u32,
    wakers: MultiWakerRegistration<W>,
}

/// Session number and waiters for one transmit channel (`W`: tasks that
/// may wait at once; more still work, at the cost of a wake-all).
pub struct TxRoom<M: RawMutex, const W: usize> {
    inner: Mutex<M, RefCell<Inner<W>>>,
}

impl<M: RawMutex, const W: usize> Default for TxRoom<M, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex, const W: usize> TxRoom<M, W> {
    /// Session 0, no waiters.
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(RefCell::new(Inner {
                session: 0,
                wakers: MultiWakerRegistration::new(),
            })),
        }
    }

    /// The current session number.
    pub fn session(&self) -> u32 {
        self.inner.lock(|i| i.try_borrow().map_or(0, |i| i.session))
    }

    /// End the current session: a new number, `clear` (the channel's queued
    /// datagrams) and every waiter woken, under the lock.
    pub fn end_session(&self, clear: impl FnOnce()) {
        self.inner.lock(|i| {
            clear();
            // The lock is never re-entered (no callback runs under it but
            // `clear`), so the borrow always succeeds; no panic path.
            if let Ok(mut i) = i.try_borrow_mut() {
                i.session = i.session.wrapping_add(1);
                i.wakers.wake();
            }
        });
    }

    /// A slot may have become free: wake the waiters (they look again).
    pub fn room_freed(&self) {
        self.inner.lock(|i| {
            if let Ok(mut i) = i.try_borrow_mut() {
                i.wakers.wake();
            }
        });
    }

    /// Ready with `Ok` when `full()` is false, with `Err` once the session
    /// is no longer `start`; otherwise registers `cx` and is pending.
    /// The check and the registration happen under one lock, so a
    /// [`Self::room_freed`] or [`Self::end_session`] after it wakes `cx`.
    pub fn poll_room(
        &self,
        start: u32,
        full: impl FnOnce() -> bool,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), SessionEnded>> {
        self.inner.lock(|i| {
            let Ok(mut i) = i.try_borrow_mut() else {
                return Poll::Ready(Ok(()));
            };
            if i.session != start {
                Poll::Ready(Err(SessionEnded))
            } else if !full() {
                Poll::Ready(Ok(()))
            } else {
                i.wakers.register(cx.waker());
                Poll::Pending
            }
        })
    }

    /// Ready once the session is no longer `start`.
    pub fn poll_session_ended(&self, start: u32, cx: &mut Context<'_>) -> Poll<()> {
        self.inner.lock(|i| {
            let Ok(mut i) = i.try_borrow_mut() else {
                return Poll::Ready(());
            };
            if i.session != start {
                Poll::Ready(())
            } else {
                i.wakers.register(cx.waker());
                Poll::Pending
            }
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    extern crate std;
    use super::*;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    use embassy_sync::channel::Channel;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Wake, Waker};
    use std::vec::Vec;

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn waker() -> (Arc<Count>, Waker) {
        let c = Arc::new(Count(AtomicUsize::new(0)));
        (c.clone(), Waker::from(c))
    }

    /// A datagram: (session it was queued in, request it answers).
    type Ch = Channel<NoopRawMutex, (u32, u8), 4>;
    type Room = TxRoom<NoopRawMutex, 4>;

    fn fill(ch: &Ch, room: &Room) {
        let s = room.session();
        let mut n = 0;
        while ch.try_send((s, n)).is_ok() {
            n += 1;
        }
    }

    #[test]
    fn room_freed_wakes_waiter_and_room_is_granted() {
        let (ch, room) = (Ch::new(), Room::new());
        fill(&ch, &room);
        let (c, w) = waker();
        let mut cx = Context::from_waker(&w);
        let s = room.session();
        assert_eq!(room.poll_room(s, || ch.is_full(), &mut cx), Poll::Pending);
        ch.try_receive().unwrap();
        room.room_freed();
        assert_eq!(c.0.load(Ordering::SeqCst), 1, "woken, no timer");
        assert_eq!(
            room.poll_room(s, || ch.is_full(), &mut cx),
            Poll::Ready(Ok(()))
        );
    }

    /// The host leaves while the device waits for room: the wait ends
    /// with `SessionEnded` (the task drops the request and stops the old
    /// session's motion), and the old replies are gone.
    #[test]
    fn host_leaves_while_device_waits_for_room() {
        let (ch, room) = (Ch::new(), Room::new());
        fill(&ch, &room);
        let (c1, w1) = waker();
        let (c2, w2) = waker();
        let s = room.session();
        // Two tasks wait (receive loop and a driver-bus task).
        assert!(
            room.poll_room(s, || ch.is_full(), &mut Context::from_waker(&w1))
                .is_pending()
        );
        assert!(
            room.poll_room(s, || ch.is_full(), &mut Context::from_waker(&w2))
                .is_pending()
        );
        room.end_session(|| ch.clear());
        assert_eq!(c1.0.load(Ordering::SeqCst), 1);
        assert_eq!(c2.0.load(Ordering::SeqCst), 1);
        assert!(ch.is_empty());
        // Even with room now, a wait from the old session reports the end.
        assert_eq!(
            room.poll_room(s, || ch.is_full(), &mut Context::from_waker(&w1)),
            Poll::Ready(Err(SessionEnded))
        );
    }

    /// New session receives nothing from the old one: queued replies are
    /// cleared, and the transmit task drops the one it had already taken
    /// (mid-write) because its session ended.
    #[test]
    fn new_session_receives_nothing_from_the_old_one() {
        let (ch, room) = (Ch::new(), Room::new());
        fill(&ch, &room);
        // The transmit task took one and is writing it (host not reading).
        let held = ch.try_receive().unwrap();
        let held_session = room.session();
        room.room_freed();
        let (tc, tw) = waker();
        let mut tcx = Context::from_waker(&tw);
        assert!(room.poll_session_ended(held_session, &mut tcx).is_pending());
        // The receive loop answers one more request into the freed slot.
        let s = room.session();
        let (_, rw) = waker();
        assert_eq!(
            room.poll_room(s, || ch.is_full(), &mut Context::from_waker(&rw)),
            Poll::Ready(Ok(()))
        );
        ch.try_send((s, 9)).unwrap();
        // Port closed / unplugged: end of session.
        room.end_session(|| ch.clear());
        assert_eq!(tc.0.load(Ordering::SeqCst), 1, "transmit task woken");
        assert_eq!(
            room.poll_session_ended(held_session, &mut tcx),
            Poll::Ready(())
        );
        // The transmit task drops `held`; the new session answers one request.
        let _ = held;
        let new = room.session();
        assert_ne!(new, held_session);
        ch.try_send((new, 0)).unwrap();
        let mut seen = Vec::new();
        while let Ok(d) = ch.try_receive() {
            seen.push(d);
        }
        assert_eq!(seen, [(new, 0)], "nothing of the old session");
    }
}
