// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device side of a CAN link (HAL-independent): discovery, node id and the
//! node's framing.
//!
//! Board code feeds every received frame to [`CanNode::on_frame`], sends
//! the reply frame it returns, hands completed messages to
//! `Device::handle`, and calls `Device::host_link_lost` when the node id
//! was forgotten (reset broadcast or forget). Outgoing messages are split
//! with [`CanNode::frames`], which yields nothing while the device has no
//! node id: a device that reset or was told to forget never talks on a
//! stale id. When [`CanRx::read_identity`] is set, board code passes
//! [`identify_request`] to `Device::handle` and sends the reply datagram
//! with [`CanNode::identity_frames`] (identity by key, no node id needed).

use kiseki_link::can::{CanFrame, Fragmenter, Frames, Reassembler};
use kiseki_link::can_discovery::{DiscoveryNode, IDENTITY_ID, node_ids};

/// What one received frame produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CanRx {
    /// Send this discovery frame.
    pub reply: Option<CanFrame>,
    /// A message of this length is complete in [`CanNode::message`].
    pub message: Option<usize>,
    /// The node id was dropped: treat as a host disconnect.
    pub forgotten: bool,
    /// A host asked for the stable identity by key: answer it with
    /// [`CanNode::identity_frames`].
    pub read_identity: bool,
}

/// Sequence number of the identify request [`identify_request`] builds.
pub const IDENTITY_SEQ: u8 = 0;

/// The stable identify request datagram (`key 0x01`, sequence
/// [`IDENTITY_SEQ`], empty body): feed it to `Device::handle` to produce the
/// reply for [`CanNode::identity_frames`].
pub fn identify_request() -> [u8; 3] {
    let mut b = [0u8; 3];
    let _ = kiseki_proto::encode(
        &mut b,
        <kiseki_proto::Identify as kiseki_proto::EndpointId>::REQ_ID,
        IDENTITY_SEQ,
        &(),
    );
    b
}

/// A CAN device endpoint.
#[derive(Debug, Clone)]
pub struct CanNode {
    disc: DiscoveryNode,
    rx_id: u32,
    frag: Fragmenter,
    reasm: Reassembler,
    id_frag: Fragmenter,
}

impl CanNode {
    /// An unassigned node with discovery key `key`
    /// (`kiseki_proto::identity::discovery_key`) and a per-boot random
    /// `nonce` (twin check; take it from real entropy, e.g. ADC noise).
    pub const fn new(key: u64, nonce: u32) -> Self {
        Self {
            disc: DiscoveryNode::new(key, nonce),
            rx_id: u32::MAX,
            frag: Fragmenter::new(0),
            reasm: Reassembler::new(),
            id_frag: Fragmenter::new(IDENTITY_ID),
        }
    }

    /// Frames of the identify reply datagram `msg` on the identity-by-key
    /// id (any time, assigned or not).
    pub fn identity_frames<'a>(&mut self, msg: &'a [u8]) -> Option<Frames<'a>> {
        self.id_frag.frames(msg).ok()
    }

    /// Node id, if assigned.
    pub const fn node(&self) -> Option<u8> {
        self.disc.node()
    }

    /// Discovery key.
    pub const fn key(&self) -> u64 {
        self.disc.key()
    }

    /// Handle one received frame.
    pub fn on_frame(&mut self, f: &CanFrame) -> CanRx {
        let ev = self.disc.on_frame(f);
        let mut out = CanRx {
            reply: ev.reply,
            message: None,
            forgotten: ev.forgotten,
            read_identity: ev.read_identity,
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
            out.message = self.reasm.push(f).complete;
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
        let req = identify_request();
        assert_eq!(&req[1..], &[0x01, IDENTITY_SEQ]);
        assert!(n.frames(b"hello").is_none());
        let ev = n.on_frame(&Msg::Assign { node: 2, key: 0x42 }.to_frame());
        assert!(ev.reply.is_some());
        let f: heapless_frames::V = n.frames(b"hi").unwrap().collect();
        assert_eq!(f.0[0].id, 0x105);
        // A message from the host on 0x104 completes.
        let mut frag = Fragmenter::new(0x104);
        let mut done = None;
        for fr in frag.frames(b"req").unwrap() {
            done = n.on_frame(&fr).message.or(done);
        }
        assert_eq!(done, Some(3));
        assert_eq!(n.message(), b"req");
        // Frames for another node are ignored.
        let mut other = Fragmenter::new(0x106);
        for fr in other.frames(b"x").unwrap() {
            assert_eq!(n.on_frame(&fr).message, None);
        }
        assert!(n.on_frame(&Msg::Reset.to_frame()).forgotten);
        assert!(n.frames(b"hi").is_none());
        for fr in frag.frames(b"req").unwrap() {
            assert_eq!(n.on_frame(&fr).message, None);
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
