// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A CAN device port: [`CanNode`] plus the transmit scheduling that the
//! firmware duties require (docs/protocol.md, "CAN firmware duties"),
//! HAL-independent so the firmware and the simulator share it.
//!
//! The board code owns the CAN controller and calls:
//!
//! * [`CanPort::on_frame`] for every received frame, with
//!   `Device::host_active()`; a completed node message is in
//!   [`CanPort::message`] for `Device::handle`, `forgotten` means
//!   `Device::host_link_lost`, `filters_changed` means program
//!   [`CanPort::accept_ids`] into the controller's accept filters;
//! * [`CanPort::queue_message`] for each outgoing datagram (dropped and
//!   counted while the node has no id);
//! * [`CanPort::next_frame`] to get the one frame to hand to the controller,
//!   then [`CanPort::tx_done`] once it left, or [`CanPort::tx_failed`] when
//!   it did not leave within [`TX_TIMEOUT_US`] and was cancelled.
//!
//! **One frame in flight.** The STM32 FDCAN transmit queue (TFQM = 1)
//! sends pending buffers in identifier order, but buffers with the *same*
//! identifier in buffer-index order, not write order (RM0444, FDCAN "Tx
//! queue"). Several pending fragments of one message on one id could leave
//! out of order and the receiver's frame counter would see loss. So the
//! port hands out one frame at a time and picks it by identifier (lowest
//! first, as arbitration would): node traffic (`0x101 + 2N`) before
//! discovery replies (`0x7xx`). A discovery reply waits behind at most one
//! node frame (135 bit times, 135 us at 1 Mbit/s).
//!
//! **Rate limit.** `READ_ID` is answered by 11 frames on `0x7E2`; while
//! those are pending a further `READ_ID` is ignored (counted).

use crate::can_node::{CanNode, IDENTITY_MSG_MAX};
use kiseki_link::can::{CanFrame, frames_for};
use kiseki_link::can_discovery::{COMMAND_ID, node_ids};

/// Largest outgoing node message: every device -> host datagram is
/// fixed-size and fits [`kiseki_proto::MIN_LINK_MESSAGE`].
pub const TX_MESSAGE_MAX: usize = kiseki_proto::MIN_LINK_MESSAGE;

/// A frame not sent within this time is cancelled ([`CanPort::tx_failed`]).
/// A frame needs 135 us at 1 Mbit/s (1.1 ms at 125 kbit/s); 50 ms is long
/// enough for any arbitration delay on a printer bus and short enough that
/// a lone node (nobody acknowledges) frees its queue for discovery soon
/// after a host appears. PROPOSED.
pub const TX_TIMEOUT_US: u32 = 50_000;

const NODE_FRAMES: usize = frames_for(TX_MESSAGE_MAX);
const IDENTITY_FRAMES: usize = frames_for(IDENTITY_MSG_MAX);

/// A fixed list of frames sent front to back.
#[derive(Debug, Clone, Copy)]
struct FrameList<const N: usize> {
    frames: [CanFrame; N],
    len: usize,
    next: usize,
}

impl<const N: usize> FrameList<N> {
    const fn new() -> Self {
        Self {
            frames: [CanFrame {
                id: 0,
                len: 0,
                data: [0; 8],
            }; N],
            len: 0,
            next: 0,
        }
    }
    fn is_empty(&self) -> bool {
        self.next >= self.len
    }
    fn peek(&self) -> Option<&CanFrame> {
        if self.is_empty() {
            return None;
        }
        self.frames.get(self.next)
    }
    fn advance(&mut self) {
        self.next = self.next.saturating_add(1);
    }
    fn clear(&mut self) {
        self.len = 0;
        self.next = 0;
    }
    /// Fill from `it`; `false` (and empty) if it has more than `N` frames.
    fn fill(&mut self, it: impl Iterator<Item = CanFrame>) -> bool {
        self.clear();
        for f in it {
            let Some(slot) = self.frames.get_mut(self.len) else {
                self.clear();
                return false;
            };
            *slot = f;
            self.len = self.len.saturating_add(1);
        }
        true
    }
}

/// Where the frame in flight came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Node,
    Reply,
    Identity,
    /// Its queue was dropped while it was in flight (node id forgotten).
    Discarded,
}

/// Counters for logs (and later the wire).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CanCounters {
    /// Outgoing datagrams dropped because the node had no id.
    pub dropped_unassigned: u32,
    /// Outgoing datagrams dropped because they did not fit the framing.
    pub dropped_too_long: u32,
    /// Discovery replies replaced by a newer one before they were sent.
    pub replies_replaced: u32,
    /// `READ_ID` ignored because an identity reply was still being sent.
    pub read_id_ignored: u32,
    /// Frames cancelled after [`TX_TIMEOUT_US`].
    pub tx_timeouts: u32,
    /// Frames the controller lost because its receive FIFO was full
    /// ([`CanPort::note_rx_lost`]).
    pub rx_lost: u32,
    /// Bus-off events ([`CanPort::note_bus_off`]).
    pub bus_off: u32,
    /// Node messages the framing dropped because frames were missing
    /// (whatever lost them: a hardware FIFO overrun, a full software
    /// receive buffer, a cancelled frame at the sender).
    pub rx_gaps: u32,
    /// Times the node id changed from one id to another while assigned
    /// (treated as forgotten, then assigned).
    pub reassigned: u32,
}

/// What one received frame asks the board code to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PortRx {
    /// A node message of this length is in [`CanPort::message`].
    pub message: Option<usize>,
    /// The node id was dropped, or replaced by a different one (an
    /// `ASSIGN` of another id while assigned is "forgotten, then
    /// assigned"): `Device::host_link_lost`, and clear any outgoing
    /// datagrams the board code still holds for the old session.
    pub forgotten: bool,
    /// [`CanPort::accept_ids`] changed: reprogram the accept filters.
    pub filters_changed: bool,
    /// A frame to send is waiting ([`CanPort::next_frame`]).
    pub tx_ready: bool,
    /// The reassembly dropped a partial message with this frame (a gap
    /// in the frame sequence; also counted in the port's `rx_gaps`).
    pub lost: bool,
}

/// Result of [`CanPort::queue_message`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queued {
    /// The message is queued as frames.
    Queued,
    /// Dropped (no node id, or too long); counted.
    Dropped,
    /// The previous message is still being sent: keep it and retry.
    Busy,
}

/// Device side of a CAN link (see the module docs).
#[derive(Debug, Clone)]
pub struct CanPort {
    node: CanNode,
    reply: Option<CanFrame>,
    identity: FrameList<IDENTITY_FRAMES>,
    out: FrameList<NODE_FRAMES>,
    in_flight: Option<Source>,
    counters: CanCounters,
}

/// The identifiers the controller must accept; everything else is
/// rejected in hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptIds {
    /// Discovery commands (`0x7E0`), always.
    pub discovery: u32,
    /// The node's host -> device id, once assigned.
    pub node: Option<u32>,
}

impl CanPort {
    /// An unassigned port (see [`CanNode::new`]).
    pub fn new(key: u64, nonce: u32) -> Self {
        Self {
            node: CanNode::new(key, nonce),
            reply: None,
            identity: FrameList::new(),
            out: FrameList::new(),
            in_flight: None,
            counters: CanCounters::default(),
        }
    }

    /// Set the identify reply datagram ([`CanNode::set_identity`]).
    pub fn set_identity(&mut self, reply: &[u8]) {
        self.node.set_identity(reply);
    }

    /// The node (key, node id).
    pub const fn node(&self) -> &CanNode {
        &self.node
    }

    /// Counters so far.
    pub const fn counters(&self) -> CanCounters {
        self.counters
    }

    /// Ids to accept.
    pub fn accept_ids(&self) -> AcceptIds {
        AcceptIds {
            discovery: COMMAND_ID,
            node: self.node.node().map(|n| node_ids(n).0),
        }
    }

    /// The last completed node message.
    pub fn message(&self) -> &[u8] {
        self.node.message()
    }

    /// Handle one received frame; `host_alive`: `Device::host_active()`.
    pub fn on_frame(&mut self, f: &CanFrame, host_alive: bool) -> PortRx {
        let before = self.node.node();
        let r = self.node.on_frame(f, host_alive);
        let after = self.node.node();
        // An ASSIGN of a different id while assigned ends the old session
        // exactly as a FORGET would (the node framing was already
        // restarted by the assignment).
        let reassigned = before.is_some() && after.is_some() && before != after;
        if reassigned {
            self.counters.reassigned = self.counters.reassigned.saturating_add(1);
        }
        if r.lost {
            self.counters.rx_gaps = self.counters.rx_gaps.saturating_add(1);
        }
        let mut out = PortRx {
            message: r.message,
            forgotten: r.forgotten || reassigned,
            filters_changed: after != before,
            tx_ready: false,
            lost: r.lost,
        };
        if out.filters_changed {
            // A new or dropped node id: nothing queued for the old one may
            // go out (a device never talks on a stale id).
            self.out.clear();
            if self.in_flight == Some(Source::Node) {
                self.in_flight = Some(Source::Discarded);
            }
        }
        if let Some(reply) = r.reply
            && self.reply.replace(reply).is_some()
        {
            self.counters.replies_replaced = self.counters.replies_replaced.saturating_add(1);
        }
        if r.read_identity {
            if self.identity.is_empty() && self.in_flight != Some(Source::Identity) {
                let filled = match self.node.identity_frames() {
                    Some(frames) => self.identity.fill(frames),
                    None => false,
                };
                if !filled {
                    // Unreachable today (IDENTITY_FRAMES is derived from
                    // IDENTITY_MSG_MAX); counted, never silent.
                    self.counters.dropped_too_long =
                        self.counters.dropped_too_long.saturating_add(1);
                }
            } else {
                self.counters.read_id_ignored = self.counters.read_id_ignored.saturating_add(1);
            }
        }
        out.tx_ready = self.has_pending();
        out
    }

    /// Whether the frame in flight belongs to the dropped queue of a node
    /// id that was just forgotten or replaced: the board code may cancel it.
    pub fn in_flight_is_stale(&self) -> bool {
        self.in_flight == Some(Source::Discarded)
    }

    /// Queue an outgoing datagram.
    pub fn queue_message(&mut self, msg: &[u8]) -> Queued {
        if self.node.node().is_none() {
            self.counters.dropped_unassigned = self.counters.dropped_unassigned.saturating_add(1);
            return Queued::Dropped;
        }
        if !self.out.is_empty() {
            return Queued::Busy;
        }
        let ok = match self.node.frames(msg) {
            Some(frames) => self.out.fill(frames),
            None => false,
        };
        if ok {
            Queued::Queued
        } else {
            self.counters.dropped_too_long = self.counters.dropped_too_long.saturating_add(1);
            Queued::Dropped
        }
    }

    /// Whether [`CanPort::queue_message`] would take a message now.
    pub fn can_queue(&self) -> bool {
        self.out.is_empty()
    }

    fn has_pending(&self) -> bool {
        self.reply.is_some() || !self.identity.is_empty() || !self.out.is_empty()
    }

    /// Whether a frame is in flight.
    pub const fn busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// The next frame to transmit, lowest identifier first; `None` while a
    /// frame is in flight or nothing is pending.
    pub fn next_frame(&mut self) -> Option<CanFrame> {
        if self.in_flight.is_some() {
            return None;
        }
        let mut best: Option<(Source, CanFrame)> = None;
        let cands = [
            (Source::Node, self.out.peek().copied()),
            (Source::Reply, self.reply),
            (Source::Identity, self.identity.peek().copied()),
        ];
        for (src, f) in cands {
            if let Some(f) = f
                && best.is_none_or(|(_, b)| f.id < b.id)
            {
                best = Some((src, f));
            }
        }
        let (src, f) = best?;
        self.in_flight = Some(src);
        Some(f)
    }

    fn finish(&mut self) {
        match self.in_flight.take() {
            Some(Source::Node) => self.out.advance(),
            Some(Source::Reply) => self.reply = None,
            Some(Source::Identity) => self.identity.advance(),
            Some(Source::Discarded) | None => {}
        }
    }

    /// The frame in flight was sent.
    pub fn tx_done(&mut self) {
        self.finish();
    }

    /// The frame in flight was not sent within [`TX_TIMEOUT_US`] and was
    /// cancelled: drop the rest of its message (the receiver's frame
    /// counter sees the gap) or the reply.
    pub fn tx_failed(&mut self) {
        self.counters.tx_timeouts = self.counters.tx_timeouts.saturating_add(1);
        match self.in_flight.take() {
            Some(Source::Node) => self.out.clear(),
            Some(Source::Reply) => self.reply = None,
            Some(Source::Identity) => self.identity.clear(),
            Some(Source::Discarded) | None => {}
        }
    }

    /// The controller reported `n` received frames lost (receive FIFO
    /// full). A lost node frame is caught by the framing's frame counter
    /// (the partial message is dropped, the next START resyncs); a lost
    /// discovery command is retried by the host.
    pub fn note_rx_lost(&mut self, n: u32) {
        self.counters.rx_lost = self.counters.rx_lost.saturating_add(n);
    }

    /// The controller went bus-off. It recovers by itself after 128
    /// occurrences of 11 recessive bits; nothing is dropped here: the
    /// frame in flight stays pending and goes out after recovery, or times
    /// out. Heaters and motion are not the link's business: the device's
    /// host-loss timer and heater deadlines act without any frame.
    pub fn note_bus_off(&mut self) {
        self.counters.bus_off = self.counters.bus_off.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::can_node::identity_reply;
    use kiseki_link::can::{Fragmenter, Reassembler};
    use kiseki_link::can_discovery::{ACK_ID, IDENTITY_ID, Msg};
    use std::vec::Vec;

    const KEY: u64 = 0x3a00_0000_0001;

    fn identity() -> Vec<u8> {
        let id = kiseki_proto::Identity {
            protocol_version: 1,
            schema_hash: 2,
            build_hash: 3,
            device_id: kiseki_proto::DeviceId::new("tool").unwrap(),
            firmware: kiseki_proto::FirmwareVersion::default(),
            image_id: kiseki_proto::ImageId::from_u32(0x0102_0304),
        };
        let mut b = [0u8; 80];
        let n = identity_reply(&id, &mut b);
        b[..n].to_vec()
    }

    fn port() -> CanPort {
        let mut p = CanPort::new(KEY, 0x1234_5678);
        p.set_identity(&identity());
        p
    }

    /// Send everything pending, one frame at a time.
    fn drain(p: &mut CanPort) -> Vec<CanFrame> {
        let mut v = Vec::new();
        while let Some(f) = p.next_frame() {
            assert!(p.next_frame().is_none(), "one frame in flight");
            v.push(f);
            p.tx_done();
        }
        v
    }

    fn assign(p: &mut CanPort, n: u8) {
        let r = p.on_frame(&Msg::Assign { node: n, key: KEY }.to_frame(), false);
        assert!(r.filters_changed && r.tx_ready);
        assert_eq!(drain(p)[0].id, ACK_ID);
    }

    #[test]
    fn silent_and_dropping_until_assigned() {
        let mut p = port();
        assert_eq!(p.accept_ids().node, None);
        assert_eq!(p.queue_message(b"hello"), Queued::Dropped);
        assert_eq!(p.counters().dropped_unassigned, 1);
        assert!(p.next_frame().is_none());
        assign(&mut p, 3);
        assert_eq!(p.accept_ids().node, Some(0x106));
        assert_eq!(p.queue_message(b"hello"), Queued::Queued);
        let f = drain(&mut p);
        assert_eq!((f.len(), f[0].id), (1, 0x107));
    }

    #[test]
    fn discovery_never_reaches_the_device_and_is_answered_at_once() {
        let mut p = port();
        let q = Msg::Query {
            scope: kiseki_link::can_discovery::Scope::Unassigned,
            k: 0,
            prefix: 0,
        }
        .to_frame();
        let r = p.on_frame(&q, false);
        assert_eq!(r.message, None);
        assert!(r.tx_ready);
        let f = drain(&mut p);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, 0x7D3);
    }

    #[test]
    fn node_frames_go_before_discovery_and_one_at_a_time_in_order() {
        let mut p = port();
        assign(&mut p, 0);
        let msg = [7u8; 40];
        assert_eq!(p.queue_message(&msg), Queued::Queued);
        assert_eq!(p.queue_message(&msg), Queued::Busy);
        // A READ_ID arrives mid-message: its frames wait for the node's.
        p.on_frame(&Msg::ReadId { key: KEY }.to_frame(), true);
        let f = drain(&mut p);
        let n = frames_for(40);
        assert!(f[..n].iter().all(|f| f.id == 0x101));
        assert!(f[n..].iter().all(|f| f.id == IDENTITY_ID));
        // The node message reassembles in order.
        let mut ra = Reassembler::new();
        let done = f[..n].iter().fold(None, |d, f| d.or(ra.push(f).complete));
        assert_eq!(done, Some(40));
        assert_eq!(ra.message(), &msg);
        // The identity reply is key ++ identify datagram.
        let mut ra = Reassembler::new();
        let done = f[n..].iter().fold(None, |d, f| d.or(ra.push(f).complete));
        assert_eq!(&ra.message()[6..], identity().as_slice());
        assert_eq!(done, Some(6 + identity().len()));
    }

    #[test]
    fn read_id_rate_limited() {
        let mut p = port();
        let rd = Msg::ReadId { key: KEY }.to_frame();
        p.on_frame(&rd, false);
        let first = p.next_frame().unwrap();
        p.tx_done();
        // Repeated reads while the reply is pending are ignored.
        for _ in 0..5 {
            p.on_frame(&rd, false);
        }
        assert_eq!(p.counters().read_id_ignored, 5);
        let rest = drain(&mut p);
        assert_eq!(
            rest.len() + 1,
            IDENTITY_FRAMES.min(frames_for(6 + identity().len()))
        );
        // Then a read is answered again, with identical frames.
        p.on_frame(&rd, false);
        assert_eq!(p.next_frame(), Some(first));
    }

    #[test]
    fn forget_drops_queued_frames_and_marks_the_one_in_flight() {
        let mut p = port();
        assign(&mut p, 1);
        p.queue_message(&[1u8; 30]);
        let _ = p.next_frame().unwrap();
        let r = p.on_frame(&Msg::Forget { node: 1 }.to_frame(), false);
        assert!(r.forgotten && r.filters_changed);
        assert!(p.in_flight_is_stale());
        p.tx_done();
        assert!(drain(&mut p).is_empty());
        assert_eq!(p.accept_ids().node, None);
        assert_eq!(p.queue_message(b"x"), Queued::Dropped);
    }

    #[test]
    fn assign_of_another_id_while_live_is_forgotten_then_assigned() {
        let mut p = port();
        assign(&mut p, 1);
        // A half-received host message on node 1.
        let mut host = Fragmenter::new(node_ids(1).0);
        let fs: Vec<_> = host.frames(&[5u8; 30]).unwrap().collect();
        assert!(p.on_frame(&fs[0], true).message.is_none());
        // Queued replies of the old session, one frame in flight.
        p.queue_message(&[1u8; 30]);
        let _ = p.next_frame().unwrap();
        // A (second) host assigns node 4 to our key while the host is live.
        let r = p.on_frame(&Msg::Assign { node: 4, key: KEY }.to_frame(), true);
        assert!(r.forgotten && r.filters_changed && r.tx_ready);
        assert_eq!(p.counters().reassigned, 1);
        assert!(p.in_flight_is_stale());
        p.tx_done();
        // Only the acknowledgement goes out: nothing of the old session.
        let out = drain(&mut p);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, ACK_ID);
        assert_eq!(p.accept_ids().node, Some(node_ids(4).0));
        // The rest of the old message on the old id is not accepted; a
        // fresh message on the new id starts from frame counter 0.
        for f in &fs[1..] {
            assert!(p.on_frame(f, true).message.is_none());
        }
        let mut host = Fragmenter::new(node_ids(4).0);
        let done = host
            .frames(b"new")
            .unwrap()
            .fold(None, |d, f| d.or(p.on_frame(&f, true).message));
        assert_eq!(done, Some(3));
        assert_eq!(p.message(), b"new");
        // New replies leave on the new id from frame counter 0.
        p.queue_message(b"r");
        let out = drain(&mut p);
        assert_eq!(out[0].id, node_ids(4).1);
        let mut ra = Reassembler::new();
        assert_eq!(ra.push(&out[0]).complete, Some(1));
        // An ASSIGN of the same id is not a session change.
        let r = p.on_frame(&Msg::Assign { node: 4, key: KEY }.to_frame(), true);
        assert!(!r.forgotten && !r.filters_changed);
        assert_eq!(p.counters().reassigned, 1);
    }

    #[test]
    fn lost_node_frames_are_counted_as_gaps() {
        let mut p = port();
        assign(&mut p, 0);
        let mut host = Fragmenter::new(node_ids(0).0);
        let fs: Vec<_> = host.frames(&[9u8; 30]).unwrap().collect();
        // Frame 1 lost (an overrun): the message is dropped and counted.
        let mut got = None;
        for (i, f) in fs.iter().enumerate() {
            if i != 1 {
                got = got.or(p.on_frame(f, true).message);
            }
        }
        assert_eq!(got, None);
        assert_eq!(p.counters().rx_gaps, 1);
        // The next message resyncs.
        let done = host
            .frames(b"ok")
            .unwrap()
            .fold(None, |d, f| d.or(p.on_frame(&f, true).message));
        assert_eq!(done, Some(2));
    }

    #[test]
    fn busy_host_keeps_the_node_on_unforced_reset() {
        let mut p = port();
        assign(&mut p, 2);
        let r = p.on_frame(&Msg::Reset { force: false }.to_frame(), true);
        assert!(!r.forgotten && !r.filters_changed);
        assert_eq!(drain(&mut p)[0].id, 0x7E3);
        let r = p.on_frame(&Msg::Reset { force: true }.to_frame(), true);
        assert!(r.forgotten);
    }

    #[test]
    fn timeout_drops_the_rest_of_the_message_and_the_receiver_sees_the_gap() {
        let mut p = port();
        assign(&mut p, 0);
        let mut ra = Reassembler::new();
        p.queue_message(&[1u8; 30]);
        let f = p.next_frame().unwrap();
        assert!(ra.push(&f).complete.is_none());
        p.tx_done();
        let _ = p.next_frame().unwrap();
        p.tx_failed(); // nobody acknowledged: cancelled
        assert_eq!(p.counters().tx_timeouts, 1);
        assert!(p.next_frame().is_none());
        // The next message gets through; the receiver reports the loss.
        p.queue_message(b"ok");
        let f = drain(&mut p);
        let pushed = ra.push(&f[0]);
        assert!(pushed.lost);
        assert_eq!(pushed.complete, Some(2));
    }

    #[test]
    fn reassembly_on_the_node_id_only() {
        let mut p = port();
        assign(&mut p, 0);
        let mut host = Fragmenter::new(0x100);
        let mut got = None;
        for f in host.frames(&[9u8; 20]).unwrap() {
            got = p.on_frame(&f, false).message.or(got);
        }
        assert_eq!(got, Some(20));
        let mut other = Fragmenter::new(0x102);
        for f in other.frames(b"no").unwrap() {
            assert_eq!(p.on_frame(&f, false).message, None);
        }
    }
}
