// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Single-producer single-consumer rings for passing values between
//! execution contexts (`docs/proposals/firmware-contexts-proposal.md` section 3).
//!
//! * One writer per index: the producer stores `tail`, the consumer stores
//!   `head`. Only atomic `load` and `store` are used (no compare-and-swap,
//!   no read-modify-write), so the ring is correct on the Cortex-M0+
//!   (`thumbv6m-none-eabi` has 32-bit atomic load/store only) and between
//!   two cores. Release on every publishing index store, Acquire on every
//!   load of the other side's index.
//! * Capacity `N` exactly (one spare slot of storage tells full from
//!   empty), indices wrap by compare, never by a division.
//! * [`Consumer::discard`]: the consumer drops everything in O(1)
//!   (`head = tail`), which a motor stop needs inside the motion interrupt.
//!   A value the producer pushes after the consumer read `tail` survives
//!   the discard; users that must drop such late values stamp them (fw-core
//!   stamps segments with the motor's stop epoch).
//! * Soundness of the shared storage rests on there being at most one
//!   [`Producer`] and one [`Consumer`] of a ring at a time. [`Ring::split`]
//!   and [`RingSet::split`] take `&mut self`, so the borrow checker
//!   guarantees it; the handles are a single reference each. Any number of
//!   [`Observer`]s may read the length.
//! * Two ways to use that, both sound: split per access through an
//!   exclusive borrow of the owner (fw-core step 2: one context holds the
//!   whole shared state at a time and re-splits on demand), or split once
//!   for the owner's whole lifetime and move each handle into its own
//!   context (step 3: on a `'static` owner at start-up, the handles live
//!   forever and no second split can be made). Two contexts can never
//!   each re-split per access, since neither can hold `&mut` of the ring
//!   while the other does. `two_threads_pass_values_in_order_with_discards`
//!   and fw-core's `ctx_two_threads_never_acknowledge_a_dropped_segment`
//!   (`Shared::split_ends`) exercise the split-once shape on two threads.
//!
//! The only `unsafe` code is the slot access in this module (`SAFETY`
//! comments below); it is run under Miri (`AGENTS.md`).

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

/// A fixed-capacity SPSC ring of `Copy` values.
pub struct Ring<T, const N: usize> {
    /// `N + 1` slots: one stays unused so `head == tail` means empty.
    slots: [Slot<T>; N],
    spare: Slot<T>,
    /// Next slot to read, `0..=N`; written by the consumer only.
    head: AtomicUsize,
    /// Next slot to write, `0..=N`; written by the producer only.
    tail: AtomicUsize,
}

struct Slot<T>(UnsafeCell<MaybeUninit<T>>);

impl<T> Slot<T> {
    const fn new() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }
}

// SAFETY: values move between contexts through the slots, so `T: Send` is
// required. Every slot is accessed by exactly one side at a time: the
// producer writes only slots in `tail..head-1` (free, the consumer does not
// read them), the consumer reads only slots in `head..tail` (published by
// the producer's Release store of `tail`, read after an Acquire load), and
// at most one producer and one consumer exist (`split` takes `&mut self`).
#[allow(unsafe_code)]
unsafe impl<T: Copy + Send, const N: usize> Sync for Ring<T, N> {}

impl<T: Copy, const N: usize> Default for Ring<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> Ring<T, N> {
    /// Empty ring.
    pub const fn new() -> Self {
        Self {
            slots: [const { Slot::new() }; N],
            spare: Slot::new(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// The two ends. Only one pair can exist at a time.
    pub fn split(&mut self) -> (Producer<'_, T, N>, Consumer<'_, T, N>) {
        let r: &Self = self;
        (Producer { r }, Consumer { r })
    }

    /// A read-only view (length only). Any context may hold one.
    pub fn observer(&self) -> Observer<'_, T, N> {
        Observer { r: self }
    }

    /// Values in the ring, as seen now (exact for the caller's own side's
    /// last operation; the other side may have moved since).
    pub fn len(&self) -> usize {
        let h = self.head.load(Ordering::Acquire);
        let t = self.tail.load(Ordering::Acquire);
        dist(h, t, N)
    }

    /// No values.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.head.load(Ordering::Acquire) == self.tail.load(Ordering::Acquire)
    }

    /// [`Ring::is_empty`] as a hint, without ordering (no barrier: on
    /// ARMv6-M an `Acquire` load is a load and a `dmb`). Only for deciding
    /// whether to look: the values are read by a pop, which acquires.
    #[inline]
    pub fn is_empty_hint(&self) -> bool {
        self.head.load(Ordering::Relaxed) == self.tail.load(Ordering::Relaxed)
    }

    fn slot(&self, i: usize) -> &Slot<T> {
        self.slots.get(i).unwrap_or(&self.spare)
    }
}

/// `t - h` modulo `N + 1`, for `h, t` in `0..=N`.
#[inline(always)]
fn dist(h: usize, t: usize, n: usize) -> usize {
    if t >= h {
        t.wrapping_sub(h)
    } else {
        t.wrapping_add(n).wrapping_add(1).wrapping_sub(h)
    }
}

/// `i + 1` modulo `N + 1`.
#[inline(always)]
fn next(i: usize, n: usize) -> usize {
    if i >= n { 0 } else { i.wrapping_add(1) }
}

/// The producing end of a [`Ring`].
pub struct Producer<'a, T, const N: usize> {
    r: &'a Ring<T, N>,
}

impl<T: Copy, const N: usize> Producer<'_, T, N> {
    /// Append `v`; gives it back if the ring is full.
    pub fn push(&mut self, v: T) -> Result<(), T> {
        push(self.r, v)
    }
    /// Values in the ring (the consumer may have taken some since).
    pub fn len(&self) -> usize {
        self.r.len()
    }
    /// No values.
    pub fn is_empty(&self) -> bool {
        self.r.is_empty()
    }
}

/// The consuming end of a [`Ring`].
pub struct Consumer<'a, T, const N: usize> {
    r: &'a Ring<T, N>,
}

impl<T: Copy, const N: usize> Consumer<'_, T, N> {
    /// Take the oldest value.
    pub fn pop(&mut self) -> Option<T> {
        pop(self.r)
    }
    /// The oldest value, without taking it.
    pub fn peek(&self) -> Option<T> {
        peek(self.r)
    }
    /// Drop every value published so far, in O(1).
    pub fn discard(&mut self) {
        discard(self.r);
    }
    /// Values in the ring (the producer may have added some since).
    pub fn len(&self) -> usize {
        self.r.len()
    }
    /// No values.
    pub fn is_empty(&self) -> bool {
        self.r.is_empty()
    }
}

/// A read-only view of a [`Ring`]: its length.
pub struct Observer<'a, T, const N: usize> {
    r: &'a Ring<T, N>,
}

impl<T, const N: usize> Clone for Observer<'_, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, const N: usize> Copy for Observer<'_, T, N> {}

impl<T: Copy, const N: usize> Observer<'_, T, N> {
    /// Values in the ring, as seen now.
    pub fn len(&self) -> usize {
        self.r.len()
    }
    /// No values.
    pub fn is_empty(&self) -> bool {
        self.r.is_empty()
    }
}

#[inline]
fn push<T: Copy, const N: usize>(r: &Ring<T, N>, v: T) -> Result<(), T> {
    // Own index: no other writer, Relaxed is exact.
    let t = r.tail.load(Ordering::Relaxed);
    let n = next(t, N);
    // Acquire: the consumer's reads of the slot it freed happen before our
    // write to it.
    if n == r.head.load(Ordering::Acquire) {
        return Err(v);
    }
    let p = r.slot(t).0.get();
    // SAFETY: slot `t` is the free slot at `tail`, outside `head..tail`
    // (the ring is not full: `next(t) != head`), so the consumer
    // does not read it until the Release store of `tail` below publishes
    // it, and no other producer exists. The pointer comes from a live
    // `UnsafeCell`, so it is valid and aligned.
    #[allow(unsafe_code)]
    unsafe {
        p.write(MaybeUninit::new(v));
    }
    r.tail.store(n, Ordering::Release);
    Ok(())
}

#[inline]
fn peek<T: Copy, const N: usize>(r: &Ring<T, N>) -> Option<T> {
    let h = r.head.load(Ordering::Relaxed);
    // Acquire: the producer's write of the slot happens before our read.
    if h == r.tail.load(Ordering::Acquire) {
        return None;
    }
    let p = r.slot(h).0.get();
    // SAFETY: slot `h` is in `head..tail`: the producer initialised it
    // before its Release store of `tail` (seen by the Acquire load above)
    // and does not write it again until our Release store of `head` moves
    // past it; no other consumer exists. `T: Copy`, so reading leaves the
    // slot valid.
    #[allow(unsafe_code)]
    let v = unsafe { p.read().assume_init() };
    Some(v)
}

#[inline]
fn pop<T: Copy, const N: usize>(r: &Ring<T, N>) -> Option<T> {
    let v = peek(r)?;
    let h = r.head.load(Ordering::Relaxed);
    // Release: our read of the slot happens before the producer reuses it.
    r.head.store(next(h, N), Ordering::Release);
    Some(v)
}

#[inline]
fn discard<T: Copy, const N: usize>(r: &Ring<T, N>) {
    let t = r.tail.load(Ordering::Acquire);
    r.head.store(t, Ordering::Release);
}

/// `M` rings of capacity `N`, split together: one pointer per handle, so
/// handing a context its end of every ring costs nothing.
pub struct RingSet<T, const N: usize, const M: usize> {
    rings: [Ring<T, N>; M],
}

impl<T: Copy, const N: usize, const M: usize> Default for RingSet<T, N, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize, const M: usize> RingSet<T, N, M> {
    /// Every ring empty.
    pub const fn new() -> Self {
        Self {
            rings: [const { Ring::new() }; M],
        }
    }

    /// The producing and consuming ends of every ring. Only one pair can
    /// exist at a time.
    pub fn split(&mut self) -> (Producers<'_, T, N, M>, Consumers<'_, T, N, M>) {
        let s: &Self = self;
        (Producers { s }, Consumers { s })
    }

    /// The producing and consuming ends of every ring and a read-only
    /// view for a third context. Only one pair can exist at a time.
    #[allow(clippy::type_complexity)]
    pub fn split_observed(
        &mut self,
    ) -> (
        Producers<'_, T, N, M>,
        Consumers<'_, T, N, M>,
        Observers<'_, T, N, M>,
    ) {
        let s: &Self = self;
        (Producers { s }, Consumers { s }, Observers { s })
    }

    /// A read-only view (lengths).
    pub fn observer(&self) -> Observers<'_, T, N, M> {
        Observers { s: self }
    }

    /// Values in ring `i` (0 for a ring that does not exist).
    pub fn len(&self, i: usize) -> usize {
        self.rings.get(i).map_or(0, Ring::len)
    }
}

/// The producing ends of a [`RingSet`].
pub struct Producers<'a, T, const N: usize, const M: usize> {
    s: &'a RingSet<T, N, M>,
}

impl<T: Copy, const N: usize, const M: usize> Producers<'_, T, N, M> {
    /// Append `v` to ring `i`; gives it back if full or `i` out of range.
    pub fn push(&mut self, i: usize, v: T) -> Result<(), T> {
        match self.s.rings.get(i) {
            Some(r) => push(r, v),
            None => Err(v),
        }
    }
    /// Values in ring `i`.
    pub fn len(&self, i: usize) -> usize {
        self.s.len(i)
    }
}

/// The consuming ends of a [`RingSet`].
pub struct Consumers<'a, T, const N: usize, const M: usize> {
    s: &'a RingSet<T, N, M>,
}

impl<T: Copy, const N: usize, const M: usize> Consumers<'_, T, N, M> {
    /// Take the oldest value of ring `i`.
    pub fn pop(&mut self, i: usize) -> Option<T> {
        self.s.rings.get(i).and_then(pop)
    }
    /// The oldest value of ring `i`, without taking it.
    pub fn peek(&self, i: usize) -> Option<T> {
        self.s.rings.get(i).and_then(peek)
    }
    /// Drop every value of ring `i` published so far, in O(1).
    pub fn discard(&mut self, i: usize) {
        if let Some(r) = self.s.rings.get(i) {
            discard(r);
        }
    }
    /// Values in ring `i`.
    pub fn len(&self, i: usize) -> usize {
        self.s.len(i)
    }
}

/// A read-only view of a [`RingSet`].
pub struct Observers<'a, T, const N: usize, const M: usize> {
    s: &'a RingSet<T, N, M>,
}

impl<T, const N: usize, const M: usize> Clone for Observers<'_, T, N, M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, const N: usize, const M: usize> Copy for Observers<'_, T, N, M> {}

impl<T: Copy, const N: usize, const M: usize> Observers<'_, T, N, M> {
    /// Values in ring `i`.
    pub fn len(&self, i: usize) -> usize {
        self.s.len(i)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests {
    use super::*;
    extern crate std;
    use std::collections::VecDeque;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug)]
    enum Op {
        Push,
        Pop,
        Discard,
    }

    /// Every sequence of up to `depth` operations against a model queue,
    /// for capacities 1..=3: values, lengths, full and empty edges and
    /// index wrap all agree. Operation granularity: each operation is one
    /// side's whole step; the two-thread test below covers the orderings
    /// inside the operations.
    #[test]
    fn every_operation_sequence_matches_a_model_queue() {
        fn run<const N: usize>(depth: usize) {
            let ops = [Op::Push, Op::Pop, Op::Discard];
            let total = 3usize.pow(depth as u32);
            for code in 0..total {
                let mut ring = Ring::<u32, N>::new();
                let (mut p, mut c) = ring.split();
                let mut model = VecDeque::new();
                let mut next_v = 0u32;
                let mut k = code;
                for _ in 0..depth {
                    let op = ops[k % 3];
                    k /= 3;
                    match op {
                        Op::Push => {
                            let r = p.push(next_v);
                            if model.len() < N {
                                assert!(r.is_ok());
                                model.push_back(next_v);
                            } else {
                                assert_eq!(r, Err(next_v));
                            }
                            next_v += 1;
                        }
                        Op::Pop => {
                            assert_eq!(c.peek(), model.front().copied());
                            assert_eq!(c.pop(), model.pop_front());
                        }
                        Op::Discard => {
                            c.discard();
                            model.clear();
                        }
                    }
                    assert_eq!(p.len(), model.len());
                    assert_eq!(c.len(), model.len());
                    assert_eq!(c.is_empty(), model.is_empty());
                }
            }
        }
        // Miri is slow: shorter sequences there.
        let depth = if cfg!(miri) { 5 } else { 9 };
        run::<1>(depth);
        run::<2>(depth);
        run::<3>(depth);
    }

    /// Two threads: every value pushed arrives once, in order, intact
    /// (multi-word values detect a torn slot); the consumer discards now
    /// and then. Under Miri this also checks the data-race freedom of the
    /// slot accesses and the Release/Acquire pairing.
    #[test]
    fn two_threads_pass_values_in_order_with_discards() {
        #[derive(Clone, Copy)]
        struct Wide([u64; 4]);
        let n: u64 = if cfg!(miri) { 300 } else { 100_000 };
        let mut ring = Ring::<Wide, 4>::new();
        let (mut p, mut c) = ring.split();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let done = &done;
            s.spawn(move || {
                let mut v = 0u64;
                while v < n {
                    if p.push(Wide([v, !v, v ^ 0x5555, v.rotate_left(7)])).is_ok() {
                        v += 1;
                    } else {
                        std::thread::yield_now();
                    }
                }
                done.store(true, Ordering::Release);
            });
            let mut last: Option<u64> = None;
            let mut seen = Vec::new();
            let mut polls = 0u64;
            loop {
                let finished = done.load(Ordering::Acquire);
                polls += 1;
                if polls % 97 == 0 {
                    c.discard();
                }
                match c.pop() {
                    Some(Wide(w)) => {
                        assert_eq!(w, [w[0], !w[0], w[0] ^ 0x5555, w[0].rotate_left(7)]);
                        if let Some(l) = last {
                            assert!(w[0] > l, "out of order");
                        }
                        last = Some(w[0]);
                        seen.push(w[0]);
                    }
                    // Producer finished before this pop found nothing:
                    // every value was taken or discarded.
                    None if finished => break,
                    None => std::thread::yield_now(),
                }
            }
            assert!(!seen.is_empty());
        });
    }

    #[test]
    fn ring_set_routes_by_index_and_refuses_out_of_range() {
        let mut set = RingSet::<u8, 2, 3>::new();
        let (mut p, mut c) = set.split();
        assert!(p.push(1, 7).is_ok());
        assert_eq!(p.push(3, 9), Err(9));
        assert_eq!(c.len(1), 1);
        assert_eq!(c.pop(0), None);
        assert_eq!(c.peek(1), Some(7));
        c.discard(1);
        assert_eq!(c.pop(1), None);
        assert_eq!(c.pop(5), None);
        assert_eq!(set.observer().len(1), 0);
    }
}
