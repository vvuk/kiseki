// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sending lost segments again (`docs/protocol.md`, "Lost segments").
//!
//! A device takes a stream's segments strictly in order. One that does not
//! follow is refused with the number the device expects
//! ([`kiseki_proto::EnqueueError::SequenceGap`]) and changes nothing, so
//! the host can go back to that number and send on from there.
//! [`Delivery`] keeps one stream's account of it: what the device is known
//! to have, what went out, and since when an answer is missing.
//!
//! * **Rounds.** Every request carries the round it was sent in. Going back
//!   starts a new round, and only an answer to the current one can start
//!   the next: the refusals of everything that was under way behind a lost
//!   segment start nothing.
//! * **One at a time.** Until the device has everything that had been sent
//!   when the loss was found, a stream has one unanswered request at most.
//!   A burst may be what the link loses, and a request alone either arrives
//!   or is the only one lost, so every answer is progress. What the planner
//!   made meanwhile follows with at most [`BACKLOG_WINDOW`] unanswered, not
//!   as one burst.

use crate::machine::{Inner, link_stats_text};
use kiseki_proto::LinkStatsEp;
use std::time::{Duration, Instant};

/// No answer from the device for this long while one is due: the request or
/// its answer is lost. A gap is found at once by the next segment; this is
/// for a request that nothing follows.
pub(crate) const ANSWER_LIMIT: Duration = Duration::from_millis(30);
/// [`ANSWER_LIMIT`] for a segment sent again: it goes out alone, so its
/// answer waits for nothing.
const RESENT_ANSWER_LIMIT: Duration = Duration::from_millis(10);
/// A segment sent again for this long without the device taking it ends
/// the run.
const GIVE_UP: Duration = Duration::from_secs(1);
/// How long the device's queue must have been empty, by the host's account,
/// before the host ends the run itself. A device that can be heard has
/// reported its `QueueUnderrun` by then.
pub(crate) const DRY_MARGIN: Duration = Duration::from_millis(50);
/// Most unanswered requests of a stream that has caught up while segments
/// from the time of the loss still wait.
const BACKLOG_WINDOW: u64 = 3;
/// Longest wait of the motion thread while a stream catches up.
pub(crate) const CATCH_UP_WAKE: Duration = Duration::from_micros(250);
/// One warning event per device in this time; what is lost meanwhile is
/// summed up in the next.
const LOG_EVERY: Duration = Duration::from_secs(10);
/// Longest wait for the link counters that go with a warning.
const STATS_WAIT: Duration = Duration::from_millis(200);

/// A request for a segment, as it waits for its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sent {
    /// The stream's slot.
    pub slot: usize,
    /// The segment's place in the stream, from 0.
    pub k: u64,
    /// [`Delivery`]'s round it went out in.
    pub round: u32,
}

/// One stream's segments on their way to the device.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Delivery {
    /// The device has every segment before this one.
    pub accepted: u64,
    /// The next segment to send; behind the stream's count of segments
    /// sent while some go out again.
    pub next: u64,
    round: u32,
    /// Catching up until the device has every segment before this one.
    until: u64,
    /// Segments made while it caught up may still wait to be sent.
    backlog: bool,
    /// Since when the oldest unanswered request waits.
    waiting: Instant,
    /// A segment is lost and the device has taken none since.
    lost_since: Option<Instant>,
}

impl Delivery {
    pub fn new(now: Instant) -> Self {
        Self {
            accepted: 0,
            next: 0,
            round: 0,
            until: 0,
            backlog: false,
            waiting: now,
            lost_since: None,
        }
    }

    /// Lost segments are still being sent again.
    pub fn catching_up(&self) -> bool {
        self.accepted < self.until
    }

    /// Something went out again since the stream began.
    pub fn sent_again(&self) -> bool {
        self.round > 0
    }

    /// Another segment may go out.
    pub fn may_send(&self) -> bool {
        let open = self.next - self.accepted;
        if self.catching_up() {
            open == 0
        } else {
            !self.backlog || open < BACKLOG_WINDOW
        }
    }

    /// It holds segments back because of a loss.
    pub fn paced(&self) -> bool {
        self.catching_up() || self.backlog
    }

    /// Every segment there is has been sent.
    pub fn nothing_waits(&mut self) {
        self.backlog = self.catching_up();
    }

    /// Segment `next` goes out now; its place and round.
    pub fn send(&mut self, slot: usize, now: Instant) -> Sent {
        if self.next == self.accepted {
            self.waiting = now;
        }
        let s = Sent {
            slot,
            k: self.next,
            round: self.round,
        };
        self.next += 1;
        s
    }

    /// The device has every segment before `to`.
    pub fn has(&mut self, to: u64, now: Instant) {
        if to > self.accepted {
            self.accepted = to;
            self.waiting = now;
            self.lost_since = None;
        }
        self.next = self.next.max(self.accepted);
    }

    /// Request `s` was refused: the device expects `expected`. `sent`: the
    /// segments sent so far. Returns whether a segment is lost that is not
    /// being sent again already ([`Delivery::again`] is then due).
    pub fn refused(
        &mut self,
        s: Sent,
        expected: u8,
        sent: u64,
        now: Instant,
    ) -> Result<bool, String> {
        // `expected` below `accepted` is never a stale answer: one that a
        // later answer overtook is dropped before it comes here
        // (`InFlight::answer_passing`), so what was accepted came from
        // answers to older requests. The device has lost its state.
        // At most a queue's depth (127) apart, either way.
        let d = i64::from(expected.wrapping_sub(s.k as u8) as i8);
        let e = s
            .k
            .checked_add_signed(d)
            .filter(|&e| d != 0 && e >= self.accepted && e <= sent)
            .ok_or_else(|| {
                format!(
                    "segment {} refused: the device expects number {expected}, which does not fit the {} it has taken",
                    s.k, self.accepted
                )
            })?;
        self.has(e, now);
        // Ahead of the request: the device had it already.
        Ok(e < s.k && self.is_lost(s))
    }

    /// `s` got no answer, or was refused: whether that is news, so that the
    /// stream has to go back.
    pub fn is_lost(&self, s: Sent) -> bool {
        s.k >= self.accepted && s.round == self.round
    }

    /// Go back to the first segment the device does not have, of `sent`.
    /// Returns whether this is a new loss (not another try).
    pub fn again(&mut self, sent: u64, now: Instant) -> bool {
        self.round = self.round.wrapping_add(1);
        self.next = self.accepted;
        self.until = sent;
        self.backlog = true;
        let new = self.lost_since.is_none();
        self.lost_since.get_or_insert(now);
        new
    }

    /// The device owes an answer for too long. `heard`: its last answer to
    /// any segment; `rtt`: the link's round trip.
    pub fn overdue(&self, now: Instant, heard: Instant, rtt: Duration) -> bool {
        let limit = if self.catching_up() {
            RESENT_ANSWER_LIMIT.max(rtt * 2)
        } else {
            answer_limit(rtt)
        };
        self.next > self.accepted && now.saturating_duration_since(self.waiting.max(heard)) >= limit
    }

    /// How long a lost segment has been tried without progress.
    pub fn lost_for(&self, now: Instant) -> Option<Duration> {
        self.lost_since.map(|t| now.saturating_duration_since(t))
    }

    /// It has been tried for long enough.
    pub fn given_up(&self, now: Instant) -> bool {
        self.lost_for(now).is_some_and(|d| d >= GIVE_UP)
    }
}

/// [`ANSWER_LIMIT`] on a link with round trip `rtt`.
pub(crate) fn answer_limit(rtt: Duration) -> Duration {
    ANSWER_LIMIT.max(rtt * 3)
}

/// The losses of one device that no warning event told of yet.
#[derive(Debug, Default)]
pub(crate) struct SegmentLoss {
    /// Losses found.
    times: u32,
    /// Segments sent again.
    pub resent: u64,
    /// The first of them: stepper and segment.
    first: String,
    /// When it was found.
    since: Option<Instant>,
    /// A stream of the device is catching up.
    pub catching_up: bool,
    /// The link counters were asked for.
    asked: Option<Instant>,
    /// The last warning.
    logged: Option<Instant>,
    /// Clock samples and position reads sent again
    /// ([`kiseki_host::Client::take_asked_again`]).
    asked_again: u32,
}

impl SegmentLoss {
    pub fn found(&mut self, stepper: &str, segment: u64, now: Instant) {
        if self.times == 0 {
            self.first = format!("stepper `{stepper}`: segment {segment}");
            self.since = Some(now);
        }
        self.times = self.times.saturating_add(1);
    }
}

impl Inner {
    /// Tell of device `i`'s lost segments and of the reads it was asked for
    /// again: one warning event with the device's link counters, once its
    /// streams have caught up, at most every [`LOG_EVERY`]. `end`: the machine faults, so now, and the
    /// counters are waited for.
    pub(crate) fn report_segment_loss(&mut self, i: usize, end: bool) {
        let now = self.clock().now();
        let Some(l) = self.segment_loss.get_mut(i) else {
            return;
        };
        l.asked_again += self.devs[i].client.take_asked_again();
        if l.times == 0 && l.asked_again == 0 {
            return;
        }
        let past = |t: Option<Instant>, d| t.is_none_or(|t| now.saturating_duration_since(t) >= d);
        let stats = if end {
            self.read_link_stats(i)
        } else {
            if !past(l.logged, LOG_EVERY) || (l.catching_up && !past(l.since, GIVE_UP)) {
                return;
            }
            let Some(asked) = l.asked else {
                l.asked = Some(now);
                let _ = self.devs[i].client.send_request::<LinkStatsEp>(&());
                return;
            };
            let read = self.link_stats[i].filter(|(at, _)| *at >= asked);
            if read.is_none() && !past(Some(asked), STATS_WAIT) {
                return;
            }
            read.map(|(_, s)| s)
        };
        let l = std::mem::take(&mut self.segment_loss[i]);
        self.segment_loss[i].logged = Some(now);
        self.segment_loss[i].catching_up = l.catching_up;
        let more = match l.times {
            0 | 1 => String::new(),
            n => format!(" (the first of {n} losses since the last such message)"),
        };
        let mut what = match l.times {
            0 => "requests or their answers were lost or late on the link".into(),
            _ => format!(
                "{} or its answer was lost on the link{more}\n  segments sent again: {}",
                l.first, l.resent
            ),
        };
        if l.asked_again > 0 {
            what += &format!(
                "\n  clock samples and position reads sent again: {}",
                l.asked_again
            );
        }
        let msg = format!(
            "device `{}`: {what}{}",
            self.dname(i),
            link_stats_text(stats.as_ref(), self.devs[i].clock.rate)
        );
        note!("machine: {msg}");
        self.late_warnings.push(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Instant {
        use std::sync::OnceLock;
        static T: OnceLock<Instant> = OnceLock::new();
        #[allow(clippy::disallowed_methods)] // an origin; only differences count
        let t = *T.get_or_init(Instant::now);
        t + Duration::from_millis(ms)
    }

    /// `n` segments sent, the device has `accepted`.
    fn sent(n: u64, accepted: u64) -> (Delivery, Vec<Sent>) {
        let mut d = Delivery::new(at(0));
        let s = (0..n).map(|_| d.send(0, at(0))).collect();
        d.has(accepted, at(0));
        (d, s)
    }

    #[test]
    fn one_gap_goes_back_once() {
        let (mut d, s) = sent(35, 29);
        // 29 is lost; 30 to 34 are refused.
        assert!(d.refused(s[30], 29, 35, at(1)).unwrap());
        assert!(d.again(35, at(1)));
        for r in &s[31..] {
            assert!(!d.refused(*r, 29, 35, at(1)).unwrap());
        }
        // One at a time until 34 is there.
        for k in 29..35 {
            assert!(d.catching_up() && d.may_send());
            let r = d.send(0, at(2));
            assert_eq!(r.k, k);
            assert!(!d.may_send());
            d.has(k + 1, at(2));
        }
        assert_eq!((d.accepted, d.next), (35, 35));
        // Then three, until nothing waits.
        assert!(!d.catching_up() && d.paced());
        for _ in 0..3 {
            assert!(d.may_send());
            d.send(0, at(3));
        }
        assert!(!d.may_send());
        d.nothing_waits();
        assert!(d.may_send() && !d.paced());
    }

    #[test]
    fn a_segment_the_device_had_is_not_sent_again() {
        let (mut d, _) = sent(10, 7);
        assert!(!d.overdue(at(29), at(0), Duration::ZERO));
        assert!(d.overdue(at(30), at(0), Duration::ZERO));
        assert!(!d.overdue(at(30), at(1), Duration::ZERO));
        d.again(10, at(30));
        // The answers to 7, 8 and 9 were lost, not the requests.
        let r = d.send(0, at(30));
        assert!(!d.refused(r, 10, 10, at(31)).unwrap());
        assert_eq!((d.accepted, d.next), (10, 10));
        assert!(!d.catching_up() && d.lost_for(at(40)).is_none());
    }

    #[test]
    fn the_expected_number_wraps() {
        let (mut d, s) = sent(300, 254);
        assert!(d.refused(s[258], 0, 300, at(1)).unwrap());
        assert_eq!(d.accepted, 256);
        d.again(300, at(1));
        let r = d.send(0, at(1));
        assert_eq!(r.k, 256);
        // It had come after all, and so had the next three.
        assert!(!d.refused(r, 4, 300, at(1)).unwrap());
        assert_eq!((d.accepted, d.next), (260, 260));
    }

    #[test]
    fn a_number_that_cannot_be_is_an_error() {
        let (mut d, s) = sent(20, 10);
        // A device that forgot segments it had, one that has segments
        // never sent, one that refuses what it expects.
        for (k, e) in [(12, 5), (19, 30), (12, 12)] {
            assert!(d.refused(s[k], e, 20, at(1)).is_err(), "{k} {e}");
        }
        assert_eq!(d.accepted, 10);
    }

    #[test]
    fn it_gives_up_without_progress_only() {
        let (mut d, _) = sent(3, 1);
        assert!(d.again(3, at(0)));
        d.send(0, at(0));
        assert!(!d.again(3, at(500)));
        assert!(!d.given_up(at(999)) && d.given_up(at(1000)));
        d.has(2, at(1000));
        assert!(!d.given_up(at(5000)));
        // Lost again.
        assert!(d.again(3, at(5000)));
        assert!(!d.given_up(at(5999)));
    }
}
