// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device side of a CAN link (HAL-independent): discovery, node id, the
//! node's framing and the identity-by-key reply.
//!
//! Board code:
//!
//! * at boot, [`CanNode::set_identity`] with the reply datagram from
//!   [`identity_reply`] of `Device::identity()` (state-free: discovery must
//!   never count as host traffic, so it never goes through
//!   `Device::handle`);
//! * feeds every received frame to [`CanNode::on_frame`] with
//!   `Device::host_active()` (a device whose host is alive refuses an
//!   unforced reset), sends the reply frame it returns, sends
//!   [`CanNode::identity_frames`] when [`CanRx::read_identity`] is set,
//!   hands completed node messages to `Device::handle`, and calls
//!   `Device::host_link_lost` when the node id was forgotten;
//! * splits outgoing messages with [`CanNode::frames`], which yields
//!   nothing while the device has no node id (a device that reset never
//!   talks on a stale id; drop the outbox then).
//!
//! Firmware duties (docs/protocol.md, "CAN firmware duties"): priority
//! ordered transmit queue, answer discovery within 1 ms, rate-limit
//! `READ_ID`, a nonce from real entropy.

use kiseki_link::can::{CanFrame, Fragmenter, Frames, Reassembler};
use kiseki_link::can_discovery::{DiscoveryNode, IDENTITY_ID, key_bytes, node_ids};

/// What one received frame produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CanRx {
    /// Send this discovery frame.
    pub reply: Option<CanFrame>,
    /// A message of this length is complete in [`CanNode::message`].
    pub message: Option<usize>,
    /// The node id was dropped: treat as a host disconnect.
    pub forgotten: bool,
    /// A host asked for the stable identity by key: send
    /// [`CanNode::identity_frames`].
    pub read_identity: bool,
    /// The framing saw lost node frames (a frame counter or sequence gap,
    /// a length mismatch): the partial message was dropped.
    pub lost: bool,
}

/// Sequence number of the identity-by-key reply datagram.
pub const IDENTITY_SEQ: u8 = 0;

/// Largest identity-by-key message: key (6) + header (3) + `Identity` (57
/// at most, extensions included: [`kiseki_proto::MIN_LINK_MESSAGE`]).
pub const IDENTITY_MSG_MAX: usize = 6 + kiseki_proto::MIN_LINK_MESSAGE;

/// The identify reply datagram (key `0x01`, sequence [`IDENTITY_SEQ`],
/// body `id`) into `buf`; its length (0 if `buf` is too small).
pub fn identity_reply(id: &kiseki_proto::Identity, buf: &mut [u8]) -> usize {
    kiseki_proto::encode(
        buf,
        <kiseki_proto::Identify as kiseki_proto::EndpointId>::RESP_ID,
        IDENTITY_SEQ,
        id,
    )
    .unwrap_or(0)
}

/// A CAN device endpoint.
#[derive(Debug, Clone)]
pub struct CanNode {
    disc: DiscoveryNode,
    rx_id: u32,
    frag: Fragmenter,
    reasm: Reassembler,
    /// `key ++ identify reply datagram`.
    identity: [u8; IDENTITY_MSG_MAX],
    identity_len: usize,
}

impl CanNode {
    /// An unassigned node with discovery key `key`
    /// (`kiseki_proto::identity::discovery_key`) and a per-boot random
    /// `nonce` (twin check at assignment: mix several entropy sources; the
    /// UID must not be the only input).
    pub fn new(key: u64, nonce: u32) -> Self {
        let mut identity = [0u8; IDENTITY_MSG_MAX];
        identity[..6].copy_from_slice(&key_bytes(key));
        Self {
            disc: DiscoveryNode::new(key, nonce),
            rx_id: u32::MAX,
            frag: Fragmenter::new(0),
            reasm: Reassembler::new(),
            identity,
            identity_len: 0,
        }
    }

    /// Set the identify reply datagram sent for `READ_ID` (from
    /// [`identity_reply`]); ignored if too long.
    pub fn set_identity(&mut self, reply: &[u8]) {
        let n = reply.len();
        if let Some(d) = self.identity.get_mut(6..6usize.saturating_add(n)) {
            d.copy_from_slice(reply);
            self.identity_len = 6usize.saturating_add(n);
        }
    }

    /// Frames of the identity-by-key reply: `key ++ datagram` on
    /// [`IDENTITY_ID`], the framing restarted for every read (counter and
    /// message sequence 0), so the frames depend only on key and identity.
    /// `None` before [`CanNode::set_identity`].
    pub fn identity_frames(&self) -> Option<Frames<'_>> {
        if self.identity_len == 0 {
            return None;
        }
        let msg = self.identity.get(..self.identity_len)?;
        Fragmenter::new(IDENTITY_ID).frames(msg).ok()
    }

    /// Node id, if assigned.
    pub const fn node(&self) -> Option<u8> {
        self.disc.node()
    }

    /// Discovery key.
    pub const fn key(&self) -> u64 {
        self.disc.key()
    }

    /// Handle one received frame; `host_alive`: `Device::host_active()`.
    pub fn on_frame(&mut self, f: &CanFrame, host_alive: bool) -> CanRx {
        let ev = self.disc.on_frame(f, host_alive);
        let mut out = CanRx {
            reply: ev.reply,
            message: None,
            forgotten: ev.forgotten,
            read_identity: ev.read_identity,
            lost: false,
        };
        if let Some(n) = ev.assigned {
            let (host_tx, dev_tx) = node_ids(n);
            self.rx_id = host_tx;
            self.frag = Fragmenter::new(dev_tx);
            self.reasm.reset();
        }
        if ev.forgotten {
            self.rx_id = u32::MAX;
            self.reasm.reset();
        }
        if self.disc.node().is_some() && f.id == self.rx_id {
            let p = self.reasm.push(f);
            out.message = p.complete;
            out.lost = p.lost;
        }
        out
    }

    /// The last completed message.
    pub fn message(&self) -> &[u8] {
        self.reasm.message()
    }

    /// Frames for an outgoing message on the node's id; `None` while
    /// unassigned (or for a message too long for the framing).
    pub fn frames<'a>(&mut self, msg: &'a [u8]) -> Option<Frames<'a>> {
        self.disc.node()?;
        self.frag.frames(msg).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_link::can_discovery::Msg;

    #[test]
    fn silent_until_assigned_then_framed_on_node_ids() {
        let mut n = CanNode::new(0x42, 7);
        assert!(n.identity_frames().is_none());
        let mut b = [0u8; 64];
        let id = kiseki_proto::Identity {
            protocol_version: 1,
            schema_hash: 2,
            build_hash: 3,
            device_id: kiseki_proto::DeviceId::new("x").unwrap(),
            firmware: kiseki_proto::FirmwareVersion::default(),
            image_id: kiseki_proto::ImageId::from_u32(0x0102_0304),
        };
        let len = identity_reply(&id, &mut b);
        n.set_identity(&b[..len]);
        // Deterministic: the same frames on every read.
        let a: heapless_frames::V = n.identity_frames().unwrap().collect();
        let c: heapless_frames::V = n.identity_frames().unwrap().collect();
        assert_eq!(a.1, c.1);
        assert_eq!(a.0, c.0);
        assert_eq!(a.0[0].data[..2], [0x80, 0x00]); // START, counter 0, mseq 0
        assert_eq!(a.0[0].data[3..8], [0, 0, 0, 0, 0]); // key 0x42 begins
        assert!(n.frames(b"hello").is_none());
        let ev = n.on_frame(&Msg::Assign { node: 2, key: 0x42 }.to_frame(), false);
        assert!(ev.reply.is_some());
        let f: heapless_frames::V = n.frames(b"hi").unwrap().collect();
        assert_eq!(f.0[0].id, 0x105);
        // A message from the host on 0x104 completes.
        let mut frag = Fragmenter::new(0x104);
        let mut done = None;
        for fr in frag.frames(b"req").unwrap() {
            done = n.on_frame(&fr, false).message.or(done);
        }
        assert_eq!(done, Some(3));
        assert_eq!(n.message(), b"req");
        // Frames for another node are ignored.
        let mut other = Fragmenter::new(0x106);
        for fr in other.frames(b"x").unwrap() {
            assert_eq!(n.on_frame(&fr, false).message, None);
        }
        assert!(
            n.on_frame(&Msg::Reset { force: false }.to_frame(), false)
                .forgotten
        );
        assert!(n.frames(b"hi").is_none());
        for fr in frag.frames(b"req").unwrap() {
            assert_eq!(n.on_frame(&fr, false).message, None);
        }
    }

    /// A tiny fixed collector (no alloc in this crate's tests either).
    mod heapless_frames {
        use super::CanFrame;
        pub struct V(pub [CanFrame; 4], pub usize);
        impl FromIterator<CanFrame> for V {
            fn from_iter<I: IntoIterator<Item = CanFrame>>(it: I) -> Self {
                let mut v = V([CanFrame::default(); 4], 0);
                for f in it {
                    v.0[v.1] = f;
                    v.1 += 1;
                }
                v
            }
        }
    }
}
