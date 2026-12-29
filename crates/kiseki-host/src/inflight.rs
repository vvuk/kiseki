// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Requests sent without waiting (stream enqueues), matched with their
//! replies.
//!
//! Request sequence numbers are one byte, so a reply names its request
//! only among the last 256 sent. Two rules keep the match exact:
//!
//! * at most [`MAX_IN_FLIGHT`] tracked requests are outstanding (callers
//!   check [`InFlight::has_room`] before sending), well below 256 with
//!   untracked requests (clock samples, keepalives) interleaved;
//! * a device answers requests in the order it received them, so a reply
//!   answers the oldest tracked request with its seq, and every older one
//!   lost its reply ([`InFlight::lost`]). Matching by seq alone, a stale
//!   entry whose reply was lost would capture a later reply with the same
//!   seq, 256 requests on, and credit the wrong stream (hardware bug,
//!   2026-11-29: four motors over USB, ksk-t9n3).
//!
//! A device does not drop replies (`docs/protocol.md` "Transmit queue"),
//! but a link can lose a request or its reply. The requests a later reply
//! passed over are handed back, so that the caller can send them again.

use std::collections::VecDeque;

/// Most tracked requests outstanding at once (the protocol's
/// [`kiseki_proto::MAX_REQUESTS_IN_FLIGHT`]: a UART device's receive ring
/// is sized from it).
pub const MAX_IN_FLIGHT: usize = kiseki_proto::MAX_REQUESTS_IN_FLIGHT;

/// Outstanding tracked requests, oldest first, each with a tag (the
/// stream it belongs to).
#[derive(Debug, Clone)]
pub struct InFlight<T> {
    q: VecDeque<(u8, T)>,
    lost: u64,
}

impl<T> Default for InFlight<T> {
    fn default() -> Self {
        Self {
            q: VecDeque::new(),
            lost: 0,
        }
    }
}

impl<T> InFlight<T> {
    /// Nothing outstanding.
    pub fn new() -> Self {
        Self::default()
    }

    /// Another tracked request may be sent.
    pub fn has_room(&self) -> bool {
        self.q.len() < MAX_IN_FLIGHT
    }

    /// A request `seq` with `tag` was sent.
    ///
    /// An outstanding entry with the same seq is at least 256 requests old
    /// (untracked ones count too): its reply was lost, and it would take
    /// the new request's reply. It and everything older are dropped and
    /// counted as lost (review round 4, minor 6). Returns their tags,
    /// oldest first.
    pub fn push(&mut self, seq: u8, tag: T) -> Vec<T> {
        let n = self.q.iter().position(|x| x.0 == seq).map_or(0, |p| p + 1);
        let passed = self.pass(n);
        self.q.push_back((seq, tag));
        passed
    }

    /// Drop the `n` oldest as lost.
    fn pass(&mut self, n: usize) -> Vec<T> {
        self.lost += n as u64;
        self.q.drain(..n).map(|x| x.1).collect()
    }

    /// The tag of the request a reply with `seq` answers: the oldest
    /// outstanding one with that seq. Older ones are dropped and counted
    /// as lost replies. `None` (nothing changed): no tracked request has
    /// that seq.
    pub fn answer(&mut self, seq: u8) -> Option<T> {
        self.answer_passing(seq).map(|(t, _)| t)
    }

    /// [`InFlight::answer`], with the tags of the older requests it passed
    /// over, oldest first.
    pub fn answer_passing(&mut self, seq: u8) -> Option<(T, Vec<T>)> {
        let pos = self.q.iter().position(|x| x.0 == seq)?;
        let passed = self.pass(pos);
        self.q.pop_front().map(|x| (x.1, passed))
    }

    /// Forget every outstanding request: a reply that still comes answers
    /// none. They count as lost.
    pub fn clear(&mut self) {
        self.pass(self.q.len());
    }

    /// Replies that never came (requests passed over by a later reply).
    pub fn lost(&self) -> u64 {
        self.lost
    }

    /// Outstanding requests.
    pub fn len(&self) -> usize {
        self.q.len()
    }

    /// Nothing outstanding.
    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_answers_the_oldest_request_with_its_seq() {
        let mut f = InFlight::new();
        // 300 requests: seqs wrap; requests 0..=4 lose their replies.
        for n in 0..300u32 {
            f.push(n as u8, n);
            if f.len() > 200 {
                break;
            }
        }
        assert_eq!(f.answer(5), Some(5));
        assert_eq!(f.lost(), 5);
        assert_eq!(f.answer_passing(6), Some((6, vec![])));
        assert_eq!(f.answer_passing(9), Some((9, vec![7, 8])));
        assert_eq!(f.lost(), 7);
        // A seq nobody holds changes nothing.
        let mut g: InFlight<u32> = InFlight::new();
        g.push(1, 1);
        assert_eq!(g.answer(2), None);
        assert_eq!((g.len(), g.lost()), (1, 0));
    }

    /// A lost reply, then 256 or more untracked requests (clock samples,
    /// keepalives), then a tracked request with the same seq: the new
    /// reply goes to the new request, the old entry counts as lost.
    #[test]
    fn a_lost_reply_past_untracked_traffic_does_not_alias() {
        let mut f = InFlight::new();
        f.push(7u8, 1u8); // its reply is lost
        // 256 untracked requests: nothing pushed; seqs wrap to 7 again.
        assert_eq!(f.push(7, 0), [1]);
        assert_eq!((f.len(), f.lost()), (1, 1));
        assert_eq!(f.answer(7), Some(0));
    }

    #[test]
    fn a_stale_entry_never_takes_a_later_reply_for_another_stream() {
        // The 2026-11-29 failure: motor 1's request seq 7 lost its reply;
        // 256 requests later motor 0's request reuses seq 7. Its reply
        // must go to motor 0.
        let mut f = InFlight::new();
        f.push(7u8, 1u8);
        for s in 8..=255u8 {
            f.push(s, 2);
        }
        for s in 0..7u8 {
            f.push(s, 2);
        }
        for s in 8..=255u8 {
            assert_eq!(f.answer(s), Some(2));
        }
        for s in 0..7u8 {
            assert_eq!(f.answer(s), Some(2));
        }
        f.push(7, 0);
        // In order: the lost one went when seq 8's reply passed it.
        assert_eq!(f.answer(7), Some(0));
        assert_eq!(f.lost(), 1);
    }
}
