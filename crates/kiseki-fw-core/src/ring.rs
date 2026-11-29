// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fixed-capacity FIFO.

/// A fixed-capacity FIFO ring buffer of `Copy` items.
#[derive(Debug, Clone)]
pub struct Ring<T, const N: usize> {
    buf: [Option<T>; N],
    head: usize,
    len: usize,
}

impl<T: Copy, const N: usize> Default for Ring<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> Ring<T, N> {
    /// Empty ring.
    pub const fn new() -> Self {
        Self {
            buf: [None; N],
            head: 0,
            len: 0,
        }
    }
    /// Number of items.
    pub const fn len(&self) -> usize {
        self.len
    }
    /// True if empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// True if full.
    pub const fn is_full(&self) -> bool {
        self.len == N
    }
    /// Append; gives the item back if full.
    pub fn push(&mut self, v: T) -> Result<(), T> {
        if self.len == N || N == 0 {
            return Err(v);
        }
        // head < N and len < N, so the sum cannot overflow; N > 0 checked above.
        let idx = self.head.wrapping_add(self.len).checked_rem(N).unwrap_or(0);
        match self.buf.get_mut(idx) {
            Some(slot) => {
                *slot = Some(v);
                self.len = self.len.saturating_add(1);
                Ok(())
            }
            None => Err(v),
        }
    }
    /// The oldest item, not removed.
    pub fn peek(&self) -> Option<&T> {
        if self.len == 0 {
            return None;
        }
        self.buf.get(self.head).and_then(Option::as_ref)
    }
    /// Remove the oldest item.
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let v = self.buf.get_mut(self.head).and_then(Option::take);
        self.head = self.head.wrapping_add(1).checked_rem(N).unwrap_or(0);
        self.len = self.len.saturating_sub(1);
        v
    }
    /// Remove everything. O(1): only the indices are reset. The stale
    /// slots are unreachable (`pop` reads only the `len` slots from `head`,
    /// each written by `push` since), so they need no zeroing; zeroing a
    /// 64-deep segment queue per motor made a halt cost thousands of
    /// cycles inside the motion interrupt (host-loss action, ksk-2v2n).
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}
