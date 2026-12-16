// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Katapult on CAN (flash slice 4): the admin messages on `0x3F0`/`0x3F1`
//! and the per-node byte stream that carries slice 2's framed protocol.
//!
//! Facts from the user's description (2026-12-01, `docs/katapult-interface.md`
//! "CAN identifiers and node id assignment"; no Katapult code or tool read):
//! standard 11-bit ids; admin host -> all on [`ADMIN_ID`], replies on
//! [`ADMIN_REPLY_ID`]; query `[0x00]` answered only by nodes without a
//! node id with `[0x20, uuid0..5, 0x11]`; set node id
//! `[0x11, uuid0..5, nodeid]` (the node with that UUID takes the id, a node
//! with another UUID holding it drops it); clear `[0x12]` (every Katapult
//! node drops its id; never sent by this tool). Node `n` listens on
//! `0x100 + 2n` and answers on `0x100 + 2n + 1`; ids from 128. The framed
//! protocol travels as a byte stream cut into pieces of up to 8 bytes.
//! What the description leaves open is in [`super::assumed`] (questions 7
//! to 10).
//!
//! Another firmware's admin messages (K-925; user-provided excerpt of
//! Katapult's flashtool, 2026-12-16, interface facts only): its nodes
//! answer the query with `[0x20, uuid0..5, x]`, `x` not `0x11` (its own
//! set-id command, `0x01`), and reboot into the bootloader on
//! `[0x02, uuid0..5]` on [`ADMIN_ID`], the UUID in wire order (the order
//! Katapult prints it). Katapult ignores that command.

use super::assumed;
use super::client::{Port, SendError};
use kiseki_link::can::CanFrame;
use kiseki_link::can_discovery as kd;
use kiseki_time::Clock;
use std::collections::VecDeque;
use std::time::Duration;

/// Admin commands, host to every Katapult node.
pub const ADMIN_ID: u32 = 0x3F0;
/// Admin replies, node to host.
pub const ADMIN_REPLY_ID: u32 = 0x3F1;
/// Query unassigned nodes.
pub const CMD_QUERY: u8 = 0x00;
/// Set node id by UUID.
pub const CMD_SET_ID: u8 = 0x11;
/// Clear every node's id (bus-wide; NOT sent by this tool).
pub const CMD_CLEAR: u8 = 0x12;
/// Another firmware's (Klipper's) request to reboot into the bootloader:
/// `[0x02, uuid0..5]`, only the node with that UUID reboots (K-925).
pub const CMD_OTHER_REBOOT: u8 = 0x02;
/// First byte of a query reply: "I need a node id".
pub const REPLY_NEED_ID: u8 = 0x20;
/// Last byte of a query reply from a Katapult node: the set-id command it
/// understands. Replies with another last byte come from another
/// firmware's nodes and are ignored.
pub const KATAPULT_SET_ID: u8 = 0x11;
/// The node id this tool gives the Katapult node it flashes (the first id
/// Katapult's own tool uses).
pub const NODE_ID: u8 = 128;

/// CAN ids of Katapult node `n`: (host sends, node sends).
pub const fn node_ids(n: u8) -> (u32, u32) {
    let base = 0x100 + 2 * n as u32;
    (base, base + 1)
}

// Kiseki's own identifiers stay clear of Katapult's (user-stated ids,
// `docs/protocol.md` "CAN identifier map"): the admin pair and every
// Katapult node pair from 128 up lie outside Kiseki's node pairs
// (0x100..0x180) and below its first discovery id (0x700).
const _: () = {
    assert!(!kd::is_node_id(ADMIN_ID) && !kd::is_node_id(ADMIN_REPLY_ID));
    assert!(!kd::is_discovery_id(ADMIN_ID) && !kd::is_discovery_id(ADMIN_REPLY_ID));
    assert!(ADMIN_ID >= kd::NODE_END_ID && ADMIN_REPLY_ID < kd::PROBE_BASE_ID);
    // Katapult node ids are 128..=255: 0x200..=0x2FF.
    assert!(node_ids(128).0 >= kd::NODE_END_ID);
    assert!(node_ids(255).1 < ADMIN_ID);
    assert!(node_ids(NODE_ID).0 == 0x200 && node_ids(NODE_ID).1 == 0x201);
    assert!(NODE_ID >= 128);
};

/// A Katapult CAN UUID, in wire order.
pub type Uuid = [u8; 6];

/// The UUID as Katapult's tools show it: the wire bytes in hex, in order.
pub fn uuid_hex(u: &Uuid) -> String {
    u.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parse `--katapult-uuid`: exactly 12 hex digits, in wire order.
pub fn parse_uuid(s: &str) -> Result<Uuid, String> {
    let t = s.trim();
    if t.len() != 12 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "--katapult-uuid {s}: expected 12 hex digits in wire order (as Katapult's tools print it, e.g. 90a4ae022dfc)"
        ));
    }
    let mut u = [0u8; 6];
    for (i, b) in u.iter_mut().enumerate() {
        *b = u8::from_str_radix(&t[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(u)
}

/// Raw frame access to a CAN interface: every frame on the bus (a SocketCAN
/// raw socket, or an endpoint of an in-memory bus in tests).
pub trait CanPort {
    /// Send one frame.
    fn send(&mut self, f: &CanFrame) -> Result<(), String>;
    /// One frame that arrives within `wait`, if any.
    fn recv(&mut self, wait: Duration) -> Result<Option<CanFrame>, String>;
}

impl<P: CanPort + ?Sized> CanPort for Box<P> {
    fn send(&mut self, f: &CanFrame) -> Result<(), String> {
        (**self).send(f)
    }
    fn recv(&mut self, wait: Duration) -> Result<Option<CanFrame>, String> {
        (**self).recv(wait)
    }
}

/// A query reply from a Katapult node: its UUID. Anything else (another
/// length, first byte or last byte, e.g. another firmware's node) is not.
pub fn parse_query_reply(f: &CanFrame) -> Option<Uuid> {
    match f.bytes() {
        [REPLY_NEED_ID, u @ .., KATAPULT_SET_ID] if f.id == ADMIN_REPLY_ID && u.len() == 6 => {
            <Uuid>::try_from(u).ok()
        }
        _ => None,
    }
}

/// A query reply from another firmware's node (the same layout, a last
/// byte other than `0x11`): its UUID.
pub fn parse_other_reply(f: &CanFrame) -> Option<Uuid> {
    match f.bytes() {
        [REPLY_NEED_ID, u @ .., last]
            if f.id == ADMIN_REPLY_ID && u.len() == 6 && *last != KATAPULT_SET_ID =>
        {
            <Uuid>::try_from(u).ok()
        }
        _ => None,
    }
}

/// What one query showed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryResult {
    /// UUIDs of unassigned Katapult nodes, in the order they answered,
    /// each once.
    pub nodes: Vec<Uuid>,
    /// UUIDs of another firmware's nodes that answered (without a node id,
    /// so no host of theirs holds them), each once.
    pub others: Vec<Uuid>,
    /// Frames on the reply id that are not Katapult query replies (another
    /// firmware's nodes among them): ignored, counted.
    pub foreign: u32,
}

/// Query the unassigned Katapult nodes: send `[0x00]` on [`ADMIN_ID`],
/// collect replies for `wait`. Every other frame is ignored.
pub fn query(bus: &mut dyn CanPort, clock: &Clock, wait: Duration) -> Result<QueryResult, String> {
    let q = CanFrame::new(ADMIN_ID, &[CMD_QUERY]).ok_or("frame")?;
    bus.send(&q)?;
    let end = clock.now() + wait;
    let mut r = QueryResult::default();
    loop {
        let left = end.saturating_duration_since(clock.now());
        if left.is_zero() {
            return Ok(r);
        }
        match bus.recv(left)? {
            Some(f) if f.id == ADMIN_REPLY_ID => match parse_query_reply(&f) {
                Some(u) if !r.nodes.contains(&u) => r.nodes.push(u),
                Some(_) => {}
                None => {
                    r.foreign += 1;
                    if let Some(u) = parse_other_reply(&f)
                        && !r.others.contains(&u)
                    {
                        r.others.push(u);
                    }
                }
            },
            Some(_) | None => {}
        }
    }
}

/// Give the node with `uuid` the node id `node` (`[0x11, uuid, node]` on
/// [`ADMIN_ID`]; a node with another UUID holding `node` drops it). No
/// reply exists (open question 10).
pub fn set_node(bus: &mut dyn CanPort, uuid: &Uuid, node: u8) -> Result<(), String> {
    let mut d = [0u8; 8];
    d[0] = CMD_SET_ID;
    d[1..7].copy_from_slice(uuid);
    d[7] = node;
    bus.send(&CanFrame::new(ADMIN_ID, &d).ok_or("frame")?)
}

/// Ask another firmware's node with `uuid` to reboot into its bootloader
/// (`[0x02, uuid]` on [`ADMIN_ID`], K-925). No reply exists; Katapult
/// nodes ignore it.
pub fn reboot_other(bus: &mut dyn CanPort, uuid: &Uuid) -> Result<(), String> {
    let mut d = [0u8; 7];
    d[0] = CMD_OTHER_REBOOT;
    d[1..7].copy_from_slice(uuid);
    bus.send(&CanFrame::new(ADMIN_ID, &d).ok_or("frame")?)
}

/// The byte stream to one assigned Katapult node: bytes sent are cut into
/// CAN frames of up to 8 on the node's host-to-node id, [`assumed::CAN_FRAME_GAP`]
/// apart; bytes received are the data of frames on its node-to-host id, in
/// order. Frames on other ids (other nodes, other firmwares) are ignored,
/// never answered.
pub struct NodePort {
    bus: Box<dyn CanPort>,
    clock: Clock,
    tx: u32,
    rx: u32,
    gap: Duration,
    pending: VecDeque<u8>,
    /// Frames seen on other ids.
    pub ignored: u64,
}

impl NodePort {
    /// The stream to node `node` over `bus`.
    pub fn new(bus: Box<dyn CanPort>, clock: Clock, node: u8) -> Self {
        let (tx, rx) = node_ids(node);
        NodePort {
            bus,
            clock,
            tx,
            rx,
            gap: assumed::CAN_FRAME_GAP,
            pending: VecDeque::new(),
            ignored: 0,
        }
    }
}

impl Port for NodePort {
    /// `wait` is not used: on CAN a node busy erasing does not hold the
    /// host back (its controller still acknowledges frames; what it cannot
    /// buffer is lost and resent), and a transmit queue that stays full is
    /// already bounded by the CAN port's own send timeout.
    fn send(&mut self, bytes: &[u8], _wait: Duration) -> Result<(), SendError> {
        for (i, c) in bytes.chunks(8).enumerate() {
            if i > 0 && !self.gap.is_zero() {
                self.clock.sleep(self.gap);
            }
            let f = CanFrame::new(self.tx, c).ok_or(SendError::Link("frame".into()))?;
            self.bus.send(&f).map_err(SendError::Link)?;
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        let end = self.clock.now() + wait;
        while self.pending.is_empty() {
            let left = end.saturating_duration_since(self.clock.now());
            if left.is_zero() {
                return Ok(0);
            }
            match self.bus.recv(left)? {
                Some(f) if f.id == self.rx => self.pending.extend(f.bytes()),
                Some(_) => self.ignored += 1,
                None => {}
            }
        }
        let n = buf.len().min(self.pending.len());
        for (d, s) in buf.iter_mut().zip(self.pending.drain(..n)) {
            *d = s;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_parse_and_show() {
        let u = parse_uuid("90A4ae022dfc").unwrap();
        assert_eq!(u, [0x90, 0xa4, 0xae, 0x02, 0x2d, 0xfc]);
        assert_eq!(uuid_hex(&u), "90a4ae022dfc");
        assert!(parse_uuid("90a4ae022df").is_err());
        assert!(parse_uuid("90a4ae022dfg").is_err());
        assert!(parse_uuid("90:a4:ae:02:2d:fc").is_err());
        // The user's vector: the 12-byte STM32-style id 00..0b.
        let b: [u8; 12] = core::array::from_fn(|i| i as u8);
        let h = kiseki_proto::identity::uid_hash(&b);
        assert_eq!(
            uuid_hex(&kiseki_proto::identity::katapult_can_uuid(h)),
            "90a4ae022dfc"
        );
    }

    #[test]
    fn query_reply_filter() {
        let ok = CanFrame::new(ADMIN_REPLY_ID, &[0x20, 1, 2, 3, 4, 5, 6, 0x11]).unwrap();
        assert_eq!(parse_query_reply(&ok), Some([1, 2, 3, 4, 5, 6]));
        // Another firmware's node: same ids, another set-id command.
        let other = CanFrame::new(ADMIN_REPLY_ID, &[0x20, 1, 2, 3, 4, 5, 6, 0x15]).unwrap();
        assert_eq!(parse_query_reply(&other), None);
        assert_eq!(parse_other_reply(&other), Some([1, 2, 3, 4, 5, 6]));
        assert_eq!(parse_other_reply(&ok), None);
        let short_other = CanFrame::new(ADMIN_REPLY_ID, &[0x20, 1, 2, 3, 4, 5, 0x01]).unwrap();
        assert_eq!(parse_other_reply(&short_other), None);
        let short = CanFrame::new(ADMIN_REPLY_ID, &[0x20, 1, 2, 3, 4, 5, 0x11]).unwrap();
        assert_eq!(parse_query_reply(&short), None);
        let wrong_id = CanFrame::new(ADMIN_ID, &[0x20, 1, 2, 3, 4, 5, 6, 0x11]).unwrap();
        assert_eq!(parse_query_reply(&wrong_id), None);
    }

    /// Every id Kiseki's own CAN traffic uses is clear of Katapult's.
    #[test]
    fn kiseki_ids_clear_of_katapult() {
        let katapult =
            |id: u32| id == ADMIN_ID || id == ADMIN_REPLY_ID || (0x200..0x300).contains(&id);
        for n in 0..kd::NODES {
            let (a, b) = kd::node_ids(n);
            assert!(!katapult(a) && !katapult(b), "node {n}");
        }
        for id in 0..0x800u32 {
            if kd::is_discovery_id(id) || id == kd::STOP_BROADCAST_ID || id == kd::BOOTLOADER_ID {
                assert!(!katapult(id), "{id:#x}");
            }
        }
    }
}
