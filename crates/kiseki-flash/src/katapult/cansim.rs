// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated Katapult node on CAN for tests: the admin rules of
//! [`super::can`] around slice 2's simulated bootloader ([`SimKatapult`]),
//! as a frame-in/frames-out machine ([`CanKatapult`]), and its attachment
//! to an in-memory virtual-time bus ([`attach`]).
//!
//! Behaviour, from the user's description (`docs/katapult-interface.md`
//! "CAN identifiers and node id assignment"; no Katapult code read): before
//! an id is assigned the node listens only on `0x3F0`; the query is
//! answered only while unassigned; set-id by UUID, a node with another UUID
//! that holds the id drops it; clear drops the id; an assigned node feeds
//! the frames on its host-to-node id to the framed protocol and sends the
//! replies in pieces of up to 8 bytes on its node-to-host id; a frame on
//! its own reply id that it did not send (another node with the same id)
//! makes it drop its id. GET_CANBUS_ID answers its UUID. After COMPLETE the
//! node is gone (the application starts).
//!
//! Erase stalls ([`SimKatapult::erase_stall`], with [`CanKatapult::clock`]
//! set): while the node erases it loses every stream frame sent to it (its
//! receive buffer is a few frames at most; losing all is the stricter
//! case) and holds the reply of the command that stalled. The hook only
//! runs when a frame arrives, so the held reply goes out with the node's
//! answer to the first stream frame after the stall (the client's next
//! resend), later than a real node would send it.

use super::can::{
    ADMIN_ID, ADMIN_REPLY_ID, CMD_CLEAR, CMD_OTHER_REBOOT, CMD_QUERY, CMD_SET_ID, KATAPULT_SET_ID,
    REPLY_NEED_ID, Uuid, node_ids,
};
use super::sim::SimKatapult;
use kiseki_link::can::{CanFrame, CanFrameIo};
use kiseki_link::membus::{MemBusEnd, MemCanBus};
use kiseki_link::vlink::VirtualIo;
use std::sync::{Arc, Mutex};

/// A fault on the node's stream, keyed by the index (0-based) of the CAN
/// frame on the node's host-to-node id, or of its own reply frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CanFault {
    /// The host's stream frame `n` is lost.
    DropHostFrame(u32),
    /// The host's stream frame `n` has its last byte flipped.
    CorruptHostFrame(u32),
    /// The node's reply frame `n` is lost.
    DropReplyFrame(u32),
    /// From the host's stream frame `n` on, the node hears nothing more
    /// (a cut bus).
    CutOff(u32),
}

/// One Katapult node on CAN.
pub struct CanKatapult {
    /// Its UUID.
    pub uuid: Uuid,
    /// The node id it holds.
    pub node: Option<u8>,
    /// The bootloader behind it.
    pub dev: SimKatapult,
    /// Stream faults.
    pub faults: Vec<CanFault>,
    /// Whether it is on the bus (false: not yet reset into Katapult, or
    /// gone into the application after COMPLETE).
    pub present: bool,
    /// Times it dropped its id because of foreign traffic on its reply id.
    pub dropped_for_foreign: u32,
    /// Queries answered.
    pub queries_answered: u32,
    /// Clear commands seen.
    pub clears_seen: u32,
    /// The bus's clock: needed for erase stalls (without it they are
    /// ignored).
    pub clock: Option<kiseki_time::Clock>,
    /// Stream frames lost while it was busy erasing.
    pub lost_while_busy: u32,
    busy_until: Option<std::time::Instant>,
    held: Vec<CanFrame>,
    host_frames: u32,
    reply_frames: u32,
    /// Frames it sent itself on its reply id (not foreign when they come
    /// back through a bus that echoes; the in-memory bus does not).
    own_sent: u32,
}

impl CanKatapult {
    /// A node with `uuid` in front of `dev`, present and unassigned.
    pub fn new(uuid: Uuid, mut dev: SimKatapult) -> Self {
        dev.canbus_id = Some(uuid);
        CanKatapult {
            uuid,
            node: None,
            dev,
            faults: Vec::new(),
            present: true,
            dropped_for_foreign: 0,
            queries_answered: 0,
            clears_seen: 0,
            clock: None,
            lost_while_busy: 0,
            busy_until: None,
            held: Vec::new(),
            host_frames: 0,
            reply_frames: 0,
            own_sent: 0,
        }
    }

    /// The node after a reset: unassigned, a fresh session (flash kept).
    pub fn reset(&mut self) {
        self.node = None;
        self.present = true;
        let mut fresh = SimKatapult::new(
            self.dev.info.clone(),
            self.dev.flash.len(),
            self.dev.page,
            &[],
        );
        fresh.flash = std::mem::take(&mut self.dev.flash);
        fresh.canbus_id = Some(self.uuid);
        fresh.layout = self.dev.layout.clone();
        fresh.erase_stall = self.dev.erase_stall;
        self.dev = fresh;
        self.busy_until = None;
        self.held.clear();
    }

    /// One frame seen on the bus; the frames the node sends in answer.
    pub fn on_frame(&mut self, f: &CanFrame) -> Vec<CanFrame> {
        if !self.present {
            return Vec::new();
        }
        let d = f.bytes();
        if f.id == ADMIN_ID {
            match d.first().copied() {
                Some(CMD_QUERY) if self.node.is_none() => {
                    self.queries_answered += 1;
                    let mut r = [0u8; 8];
                    r[0] = REPLY_NEED_ID;
                    r[1..7].copy_from_slice(&self.uuid);
                    r[7] = KATAPULT_SET_ID;
                    return CanFrame::new(ADMIN_REPLY_ID, &r).into_iter().collect();
                }
                Some(CMD_SET_ID) if d.len() >= 8 => {
                    if d[1..7] == self.uuid {
                        self.node = Some(d[7]);
                    } else if self.node == Some(d[7]) {
                        self.node = None;
                    }
                }
                Some(CMD_CLEAR) => {
                    self.clears_seen += 1;
                    self.node = None;
                }
                _ => {}
            }
            return Vec::new();
        }
        let Some(n) = self.node else {
            // Unassigned: only 0x3F0 is heard.
            return Vec::new();
        };
        let (rx, tx) = node_ids(n);
        if f.id == tx {
            // Traffic it did not send on its own reply id: a duplicate id.
            self.dropped_for_foreign += 1;
            self.node = None;
            return Vec::new();
        }
        if f.id != rx {
            return Vec::new();
        }
        let now = self.clock.as_ref().map(kiseki_time::Clock::now);
        // Released replies of a stall that is over go out first.
        let mut frames = Vec::new();
        if let (Some(t), Some(free)) = (now, self.busy_until) {
            if t < free {
                self.lost_while_busy += 1;
                return Vec::new();
            }
            self.busy_until = None;
            frames = std::mem::take(&mut self.held);
        }
        let k = self.host_frames;
        self.host_frames += 1;
        let cut = self
            .faults
            .iter()
            .any(|x| matches!(x, CanFault::CutOff(c) if k >= *c));
        if cut || self.faults.contains(&CanFault::DropHostFrame(k)) {
            return frames;
        }
        let mut bytes = d.to_vec();
        if self.faults.contains(&CanFault::CorruptHostFrame(k))
            && let Some(b) = bytes.last_mut()
        {
            *b ^= 0xFF;
        }
        let out = self.dev.feed(&bytes);
        let stall = self.dev.take_stall();
        let mut replies = Vec::new();
        for c in out.chunks(8) {
            let r = self.reply_frames;
            self.reply_frames += 1;
            if self.faults.contains(&CanFault::DropReplyFrame(r)) {
                continue;
            }
            if let Some(fr) = CanFrame::new(tx, c) {
                self.own_sent += 1;
                replies.push(fr);
            }
        }
        match now {
            Some(t) if !stall.is_zero() => {
                self.busy_until = Some(t + stall);
                self.held = replies;
            }
            _ => frames.extend(replies),
        }
        if self.dev.completed {
            // The application starts: the node leaves the bus.
            self.present = false;
            self.node = None;
        }
        frames
    }
}

/// The set-id command of another firmware's nodes (K-925 excerpt): the
/// last byte of their query reply.
pub const OTHER_SET_ID: u8 = 0x01;

/// Another firmware's (Klipper's) node on CAN (K-925): answers the query
/// with `[0x20, uuid, 0x01]` while it holds no node id (no host of its
/// own drives it); on `[0x02, uuid]` with its own UUID it reboots into
/// `katapult` (that node is reset: it appears unassigned) and leaves the
/// bus, or, without one, comes back as itself (no Katapult installed). Any
/// other UUID is ignored. While held with `host_talks`, its session with
/// its host answers every admin frame with one frame on its node's
/// node-to-host id (a busy session, as seen by a listener).
pub struct CanOther {
    /// Its UUID.
    pub uuid: Uuid,
    /// The node id its own host gave it: while set it answers no query.
    pub node: Option<u8>,
    /// The Katapult node it reboots into, if Katapult is installed.
    pub katapult: Option<SharedNode>,
    /// Whether it runs (false once rebooted into Katapult).
    pub present: bool,
    /// Every `[0x02, ...]` frame seen, matching or not.
    pub reboot_requests: Vec<Vec<u8>>,
    /// Every frame seen on the bus while present: `(id, data)`.
    pub frames: Vec<(u32, Vec<u8>)>,
    /// While held: talk on the node's id (see the type).
    pub host_talks: bool,
    /// Times it rebooted.
    pub rebooted: u32,
    /// It runs again once the Katapult it rebooted into got COMPLETE (the
    /// application starts): a board backed up and left as it was.
    pub returns: bool,
}

impl CanOther {
    /// A node with `uuid`, running, unassigned, rebooting into `katapult`.
    pub fn new(uuid: Uuid, katapult: Option<SharedNode>) -> Self {
        CanOther {
            uuid,
            node: None,
            katapult,
            present: true,
            reboot_requests: Vec::new(),
            frames: Vec::new(),
            host_talks: false,
            rebooted: 0,
            returns: false,
        }
    }

    /// One frame seen on the bus; the frames it sends in answer.
    pub fn on_frame(&mut self, f: &CanFrame) -> Vec<CanFrame> {
        if !self.present {
            let started = self.returns
                && self
                    .katapult
                    .as_ref()
                    .is_some_and(|k| k.lock().is_ok_and(|k| k.dev.completed));
            if !started {
                return Vec::new();
            }
            self.present = true;
        }
        let d = f.bytes();
        self.frames.push((f.id, d.to_vec()));
        if f.id != ADMIN_ID {
            return Vec::new();
        }
        let talk = match (self.node, self.host_talks) {
            (Some(n), true) => CanFrame::new(node_ids(n).1, &[0x0f, 0x10, 0x7e]),
            _ => None,
        };
        let mut out: Vec<CanFrame> = talk.into_iter().collect();
        out.extend(self.admin(d));
        out
    }

    /// An admin frame's data `d`: the frames sent in answer.
    fn admin(&mut self, d: &[u8]) -> Vec<CanFrame> {
        match d.first().copied() {
            Some(CMD_QUERY) if self.node.is_none() => {
                let mut r = [0u8; 8];
                r[0] = REPLY_NEED_ID;
                r[1..7].copy_from_slice(&self.uuid);
                r[7] = OTHER_SET_ID;
                CanFrame::new(ADMIN_REPLY_ID, &r).into_iter().collect()
            }
            Some(CMD_OTHER_REBOOT) => {
                self.reboot_requests.push(d.to_vec());
                if d.len() == 7 && d[1..7] == self.uuid {
                    self.rebooted += 1;
                    // Its own host's id is lost with the reset.
                    self.node = None;
                    if let Some(k) = &self.katapult
                        && let Ok(mut k) = k.lock()
                    {
                        self.present = false;
                        k.reset();
                    }
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// A [`CanOther`] shared with the bus hook.
pub type SharedOther = Arc<Mutex<CanOther>>;

/// Put another firmware's `node` on `bus` (as [`attach`]).
pub fn attach_other(bus: &MemCanBus, node: SharedOther) -> Arc<Mutex<MemBusEnd>> {
    let end = Arc::new(Mutex::new(bus.endpoint()));
    let e2 = end.clone();
    let hook = Arc::new(move || {
        let Ok(mut e) = e2.lock() else { return };
        while let Ok(Some(f)) = e.try_recv_frame() {
            let out = {
                let Ok(mut n) = node.lock() else { return };
                n.on_frame(&f)
            };
            for o in out {
                let _ = e.try_send_frame(&o);
            }
        }
    });
    if let Ok(e) = end.lock() {
        e.set_delivery_hook(hook);
    }
    end
}

/// A [`CanKatapult`] shared with the bus hook.
pub type SharedNode = Arc<Mutex<CanKatapult>>;

/// Something to run when a frame reaches a node before the node sees it
/// (the test's "the board reset into Katapult" switch).
pub type BeforeFrame = Arc<dyn Fn(&mut CanKatapult) + Send + Sync>;

/// Put `node` on `bus`: every frame delivered to it is handled at its
/// delivery time and the answers sent at once. `before` runs first, with
/// the node locked (e.g. to make it appear once the Kiseki device left).
/// The returned endpoint must be kept alive (dropping it leaves the bus).
pub fn attach(
    bus: &MemCanBus,
    node: SharedNode,
    before: Option<BeforeFrame>,
) -> Arc<Mutex<MemBusEnd>> {
    let end = Arc::new(Mutex::new(bus.endpoint()));
    let e2 = end.clone();
    let hook = Arc::new(move || {
        let Ok(mut e) = e2.lock() else { return };
        while let Ok(Some(f)) = e.try_recv_frame() {
            let out = {
                let Ok(mut n) = node.lock() else { return };
                if let Some(b) = &before {
                    b(&mut n);
                }
                n.on_frame(&f)
            };
            for o in out {
                let _ = e.try_send_frame(&o);
            }
        }
    });
    if let Ok(e) = end.lock() {
        e.set_delivery_hook(hook);
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::katapult::can::{self, NODE_ID, NodePort, query, set_node};
    use crate::katapult::client::Client;
    use kiseki_time::World;
    use std::time::Duration;

    struct BusPort(MemBusEnd);
    impl can::CanPort for BusPort {
        fn send(&mut self, f: &CanFrame) -> Result<(), String> {
            self.0.try_send_frame(f).map_err(|e| format!("{e:?}"))
        }
        fn recv(&mut self, wait: Duration) -> Result<Option<CanFrame>, String> {
            kiseki_link::mem::BlockingCanIo::recv_frame_timeout(&mut self.0, wait)
                .map_err(|e| format!("{e:?}"))
        }
    }

    fn uuid(b: u8) -> Uuid {
        [b, 2, 3, 4, 5, 6]
    }

    #[test]
    fn admin_rules() {
        let mut a = CanKatapult::new(uuid(1), SimKatapult::skr(&[]));
        let mut b = CanKatapult::new(uuid(2), SimKatapult::skr(&[]));
        let q = CanFrame::new(ADMIN_ID, &[0]).unwrap();
        assert_eq!(a.on_frame(&q).len(), 1);
        // set-id for a: a takes 128.
        let mut d = [0x11, 1, 2, 3, 4, 5, 6, 128];
        a.on_frame(&CanFrame::new(ADMIN_ID, &d).unwrap());
        assert_eq!(a.node, Some(128));
        assert!(
            a.on_frame(&q).is_empty(),
            "an assigned node does not answer the query"
        );
        // set-id for b with the same id: a drops it.
        d[1] = 2;
        let f = CanFrame::new(ADMIN_ID, &d).unwrap();
        a.on_frame(&f);
        b.on_frame(&f);
        assert_eq!((a.node, b.node), (None, Some(128)));
        // Foreign traffic on b's reply id: b drops its id.
        b.on_frame(&CanFrame::new(0x201, &[1]).unwrap());
        assert_eq!(b.node, None);
        assert_eq!(b.dropped_for_foreign, 1);
        // Short set-id ignored; clear drops.
        b.on_frame(&CanFrame::new(ADMIN_ID, &d[..7]).unwrap());
        assert_eq!(b.node, None);
        b.on_frame(&f);
        b.on_frame(&CanFrame::new(ADMIN_ID, &[0x12]).unwrap());
        assert_eq!(b.node, None);
        // Unassigned: stream traffic is not heard.
        assert!(
            b.on_frame(&CanFrame::new(0x200, &[1, 0x88]).unwrap())
                .is_empty()
        );
    }

    /// Another firmware's node: answers the query only without an id,
    /// reboots only on `[0x02, its uuid]` (7 bytes); Katapult ignores it.
    #[test]
    fn other_firmware_rules() {
        let k: SharedNode = Arc::new(Mutex::new(CanKatapult::new(uuid(1), SimKatapult::skr(&[]))));
        k.lock().unwrap().present = false;
        let mut o = CanOther::new(uuid(1), Some(k.clone()));
        let q = CanFrame::new(ADMIN_ID, &[0]).unwrap();
        let r = o.on_frame(&q);
        assert_eq!(r[0].bytes(), [0x20, 1, 2, 3, 4, 5, 6, OTHER_SET_ID]);
        assert_eq!(can::parse_other_reply(&r[0]), Some(uuid(1)));
        o.node = Some(4);
        assert!(o.on_frame(&q).is_empty(), "held by its host: silent");
        o.node = None;
        o.on_frame(&CanFrame::new(ADMIN_ID, &[0x02, 9, 2, 3, 4, 5, 6]).unwrap());
        o.on_frame(&CanFrame::new(ADMIN_ID, &[0x02, 1, 2, 3, 4, 5]).unwrap());
        assert_eq!((o.rebooted, o.present), (0, true));
        assert!(!k.lock().unwrap().present);
        // Katapult itself ignores the request.
        let mut kk = CanKatapult::new(uuid(1), SimKatapult::skr(&[]));
        assert!(
            kk.on_frame(&CanFrame::new(ADMIN_ID, &[0x02, 1, 2, 3, 4, 5, 6]).unwrap())
                .is_empty()
        );
        assert_eq!(kk.node, None);
        o.on_frame(&CanFrame::new(ADMIN_ID, &[0x02, 1, 2, 3, 4, 5, 6]).unwrap());
        assert_eq!((o.rebooted, o.present), (1, false));
        assert!(k.lock().unwrap().present, "reset into Katapult");
        assert_eq!(o.reboot_requests.len(), 3);
        assert_eq!(o.frames.len(), 5, "every frame seen while present");
        // Held with a busy host: one frame on its node-to-host id per
        // admin frame, logged frames on any id.
        let mut h = CanOther::new(uuid(2), None);
        h.node = Some(128);
        h.host_talks = true;
        let r = h.on_frame(&q);
        assert_eq!((r.len(), r[0].id), (1, 0x201));
        assert!(h.on_frame(&CanFrame::new(0x123, &[1]).unwrap()).is_empty());
        assert_eq!(h.frames, vec![(ADMIN_ID, vec![0]), (0x123, vec![1])]);
    }

    /// Two Katapult nodes and another firmware's node on one bus: the
    /// query lists both Katapult nodes, the foreign reply is ignored; the
    /// stream reaches only the node given the id.
    #[test]
    fn two_nodes_and_a_stranger() {
        let clock = World::new(3);
        let bus = MemCanBus::new(&clock, 3);
        bus.set_latency(Duration::from_micros(150), Duration::from_micros(50));
        let a: SharedNode = Arc::new(Mutex::new(CanKatapult::new(
            uuid(1),
            SimKatapult::skr(&[0x11; 64]),
        )));
        let b: SharedNode = Arc::new(Mutex::new(CanKatapult::new(
            uuid(2),
            SimKatapult::skr(&[0x22; 64]),
        )));
        let _ea = attach(&bus, a.clone(), None);
        let _eb = attach(&bus, b.clone(), None);
        // A stranger answering every query with another last byte.
        let stranger = Arc::new(Mutex::new(bus.endpoint()));
        let s2 = stranger.clone();
        if let Ok(e) = stranger.lock() {
            e.set_delivery_hook(Arc::new(move || {
                let Ok(mut e) = s2.lock() else { return };
                while let Ok(Some(f)) = e.try_recv_frame() {
                    if f.id == ADMIN_ID && f.bytes() == [0] {
                        let r =
                            CanFrame::new(ADMIN_REPLY_ID, &[0x20, 9, 9, 9, 9, 9, 9, 0x15]).unwrap();
                        let _ = e.try_send_frame(&r);
                    }
                }
            }));
        }
        let mut host = BusPort(bus.endpoint());
        let r = query(&mut host, &clock, Duration::from_millis(20)).unwrap();
        assert_eq!(r.nodes.len(), 2);
        assert_eq!(r.foreign, 1);
        set_node(&mut host, &uuid(2), NODE_ID).unwrap();
        let mut c = Client::new(
            NodePort::new(Box::new(host), clock.clone(), NODE_ID),
            clock.clone(),
        );
        assert_eq!(c.get_canbus_id().unwrap(), uuid(2));
        let info = c.connect().unwrap();
        assert_eq!(info.app_start, 0x0800_2000);
        let blk = c.request_block(0x0800_2000, 64).unwrap();
        assert_eq!(blk, vec![0x22; 64]);
        assert_eq!(a.lock().unwrap().node, None);
        assert!(
            a.lock().unwrap().dev.commands.is_empty(),
            "the other node heard nothing"
        );
    }
}
