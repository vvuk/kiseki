// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Statistics handed from the motion interrupt to thread mode without
//! stopping it (`docs/proposals/firmware-contexts-proposal.md` step 3).
//!
//! The interrupt owns its statistics (maxima since the last take, running
//! means) as plain values. Thread mode asks for a snapshot
//! ([`Mailbox::request`]); the interrupt, on its next run
//! ([`Mailbox::serve`]), copies the values into the mailbox's words, resets
//! its maxima itself (one writer, no read-modify-write across contexts) and
//! acknowledges; thread mode then reads the words ([`Mailbox::read`]).
//! Every word has one writer: the request counter is thread mode's, the
//! acknowledgement and the words are the interrupt's. Load/store atomics
//! only (Cortex-M0+), no `unsafe`.
//!
//! A reading is consistent when [`Mailbox::answered`] holds for the
//! request *before* the words are read: the interrupt writes the words
//! only while serving a new request, and the next request comes from the
//! reader. A reader that gave up on a request must not read the words
//! (they may be the previous snapshot's, or half of a new one) and must
//! not ask again before the old request is answered: the interrupt may
//! have served it meanwhile, and the next snapshot would overwrite its
//! words unread, with the maxima it reset. `tick_stats::HostWindow::take`
//! is that sequence.

use core::sync::atomic::{AtomicU32, Ordering};

/// `N` statistics words with a request/acknowledge handshake.
pub struct Mailbox<const N: usize> {
    req: AtomicU32,
    ack: AtomicU32,
    words: [AtomicU32; N],
}

impl<const N: usize> Default for Mailbox<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Mailbox<N> {
    /// No request yet, every word 0.
    pub const fn new() -> Self {
        Self {
            req: AtomicU32::new(0),
            ack: AtomicU32::new(0),
            words: [const { AtomicU32::new(0) }; N],
        }
    }

    /// A mailbox whose last request was `n` and served (tests: the
    /// request counter near its wrap).
    #[cfg(test)]
    pub(crate) const fn starting_at(n: u32) -> Self {
        Self {
            req: AtomicU32::new(n),
            ack: AtomicU32::new(n),
            words: [const { AtomicU32::new(0) }; N],
        }
    }

    /// Reader: ask for a snapshot. Returns the request number for
    /// [`Mailbox::answered`].
    pub fn request(&self) -> u32 {
        let g = self.req.load(Ordering::Relaxed).wrapping_add(1);
        self.req.store(g, Ordering::Release);
        g
    }

    /// Reader: request `g` was served (the words are its snapshot).
    pub fn answered(&self, g: u32) -> bool {
        self.ack.load(Ordering::Acquire) == g
    }

    /// Reader: the words (the last served snapshot).
    pub fn read(&self) -> [u32; N] {
        let mut out = [0u32; N];
        for (o, w) in out.iter_mut().zip(self.words.iter()) {
            *o = w.load(Ordering::Relaxed);
        }
        out
    }

    /// Writer (the interrupt, every run): when a request is outstanding
    /// (`seen`: the last one served, the writer's own copy), `fill` writes
    /// the snapshot (and resets the writer's maxima), the words are stored
    /// and the request acknowledged. One load when nothing is asked.
    /// Returns whether it served.
    #[inline]
    pub fn serve(&self, seen: &mut u32, fill: impl FnOnce(&mut [u32; N])) -> bool {
        let g = self.req.load(Ordering::Acquire);
        if g == *seen {
            return false;
        }
        let mut s = [0u32; N];
        fill(&mut s);
        for (w, v) in self.words.iter().zip(s) {
            w.store(v, Ordering::Relaxed);
        }
        self.ack.store(g, Ordering::Release);
        *seen = g;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_served_without_a_request() {
        let m: Mailbox<2> = Mailbox::new();
        let mut seen = 0;
        assert!(!m.serve(&mut seen, |_| panic!("not asked")));
        assert_eq!(m.read(), [0, 0]);
    }

    #[test]
    fn request_served_once_then_read() {
        let m: Mailbox<2> = Mailbox::new();
        let mut seen = 0;
        let mut max = 7u32;
        let g = m.request();
        assert!(!m.answered(g));
        assert!(m.serve(&mut seen, |w| {
            w[0] = core::mem::take(&mut max);
            w[1] = 3;
        }));
        assert!(m.answered(g));
        assert_eq!(m.read(), [7, 3]);
        assert_eq!(max, 0);
        // Served once per request.
        assert!(!m.serve(&mut seen, |_| panic!("served twice")));
        let g2 = m.request();
        assert!(!m.answered(g2));
        assert!(m.serve(&mut seen, |w| w[0] = 1));
        assert_eq!(m.read(), [1, 0]);
    }

    #[test]
    fn two_threads_handshake_sees_consistent_snapshots() {
        use std::sync::atomic::AtomicBool;
        let m: Mailbox<2> = Mailbox::new();
        let stop = AtomicBool::new(false);
        let rounds = if cfg!(miri) { 5 } else { 500 };
        /// Stops the writer however the reader ends (a failed assertion
        /// included).
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        std::thread::scope(|s| {
            s.spawn(|| {
                let mut seen = 0;
                let mut n = 0u32;
                let mut left = rounds * 100_000;
                while !stop.load(Ordering::Acquire) && left > 0 {
                    left -= 1;
                    n = n.wrapping_add(1);
                    m.serve(&mut seen, |w| {
                        w[0] = n;
                        w[1] = n.wrapping_mul(2);
                    });
                    std::thread::yield_now();
                }
            });
            let _stop = Stop(&stop);
            for _ in 0..rounds {
                let g = m.request();
                let mut spins = 0u32;
                while !m.answered(g) && spins < 1_000_000 {
                    spins += 1;
                    std::thread::yield_now();
                }
                assert!(m.answered(g));
                let [a, b] = m.read();
                assert_eq!(b, a.wrapping_mul(2));
            }
        });
    }
}
