// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CAN identifier map and node discovery (no_std, no alloc).
//!
//! Devices boot with **no node id**. A host finds devices' 48-bit
//! *discovery keys* (a hash of the chip UID and device id,
//! `kiseki_proto::identity::discovery_key`) by a prefix search, can ask a
//! device by key for its node id ([`Msg::Probe`]) and its stable identity
//! ([`Msg::ReadId`], no node id needed), checks that no two devices share a
//! key ([`Msg::Twin`]), and at bring-up resets and assigns node ids. A node
//! then talks on its id pair with the normal CAN framing ([`crate::can`]).
//! See `docs/protocol.md`, "CAN discovery".
//!
//! # Identifier map (11-bit; a lower id wins arbitration)
//!
//! | ids | use |
//! |---|---|
//! | `0x000` | stop broadcast (reserved, bean blt-q5qq): highest priority |
//! | `0x001..=0x0FF` | reserved for future time-critical broadcasts |
//! | `0x100 + 2N` | host -> node `N` (`N` in `0..=63`) |
//! | `0x101 + 2N` | node `N` -> host |
//! | `0x180..=0x6FF` | unassigned (reserved) |
//! | `0x700 + N` | probe reply: the device holds node `N` |
//! | `0x740` | probe reply: the device holds no node id |
//! | `0x741..=0x7CF` | unassigned (reserved) |
//! | `0x7D0..=0x7DF` | search and twin-check replies, one id per nibble |
//! | `0x7E0` | discovery command (host) |
//! | `0x7E1` | assignment acknowledgement (device) |
//! | `0x7E2` | identity by key (device; CAN framing, multi-frame) |
//! | `0x7E3..=0x7EF` | reserved for discovery |
//! | `0x7F0` | reboot-to-bootloader request (reserved, bean blt-0fv4) |
//! | `0x7F1..=0x7FF` | reserved |
//!
//! # Frames
//!
//! Command (`0x7E0`, host), byte 0 the opcode, keys big-endian 6 bytes:
//!
//! * `RESET` `[01]`: every device drops its node id.
//! * `QUERY` `[02, flags, prefix(6)]`, flags = `scope << 7 | k`: devices
//!   in scope (scope 0: unassigned only, 1: all) whose key starts with the
//!   first `k` nibbles (`k` 0..=11, other bits 0) answer on
//!   `0x7D0 + nibble k` with `[82, flags, prefix(6)]`.
//! * `ASSIGN` `[03, N, key(6)]`: the device with this key takes node `N`
//!   and answers `[83, N, key(6)]` on `0x7E1`.
//! * `FORGET` `[04, N]`: the device on node `N` drops its node id.
//! * `PROBE` `[05, 00, key(6)]`: the device with this key answers
//!   `[85, 00, key(6)]` on `0x700 + N`, or `0x740` without a node id.
//! * `TWIN` `[06, r, key(6)]` (`r` 0..=7): the device(s) with this key
//!   answer `[86, r, key(6)]` on `0x7D0 + nibble r` of a per-boot random
//!   32-bit nonce.
//! * `READ_ID` `[07, 00, key(6)]`: the device with this key sends its
//!   stable identify reply datagram (header + `Identity`) on `0x7E2`.
//!
//! Every reply that several devices can send at once carries only an echo
//! of the command; what differs between devices (nibble, node id, nonce)
//! is in the CAN identifier, where it is resolved by arbitration. The only
//! per-device data (`ACK`, identity) is requested by full key after the
//! twin check showed exactly one device holds it.

use crate::can::CanFrame;

/// Stop broadcast (reserved, not implemented: bean blt-q5qq).
pub const STOP_BROADCAST_ID: u32 = 0x000;
/// First id of the node pairs.
pub const NODE_BASE_ID: u32 = 0x100;
/// Number of node ids (`0..NODES`).
pub const NODES: u8 = 64;
/// First id after the node pairs.
pub const NODE_END_ID: u32 = 0x180;
const _: () = assert!(NODE_END_ID == NODE_BASE_ID + 2 * NODES as u32);
/// Probe reply of a device on node `N`: `PROBE_BASE_ID + N`.
pub const PROBE_BASE_ID: u32 = 0x700;
/// Probe reply of a device without a node id.
pub const PROBE_NONE_ID: u32 = 0x740;
/// First search/twin reply id (`+ nibble`).
pub const REPLY_BASE_ID: u32 = 0x7D0;
/// Discovery command id (host).
pub const COMMAND_ID: u32 = 0x7E0;
/// Assignment acknowledgement id (device).
pub const ACK_ID: u32 = 0x7E1;
/// Identity-by-key reply id (device, CAN framing).
pub const IDENTITY_ID: u32 = 0x7E2;
/// Reboot-to-bootloader request (reserved, not implemented: blt-0fv4).
pub const BOOTLOADER_ID: u32 = 0x7F0;

/// Key width in bits.
pub const KEY_BITS: u32 = 48;
/// Nibbles in a key.
pub const KEY_NIBBLES: u8 = 12;
/// Twin-check rounds (nibbles of the 32-bit nonce).
pub const TWIN_ROUNDS: u8 = 8;
const KEY_MASK: u64 = (1 << KEY_BITS) - 1;

const OP_RESET: u8 = 0x01;
const OP_QUERY: u8 = 0x02;
const OP_ASSIGN: u8 = 0x03;
const OP_FORGET: u8 = 0x04;
const OP_PROBE: u8 = 0x05;
const OP_TWIN: u8 = 0x06;
const OP_READ_ID: u8 = 0x07;
const OP_REPLY: u8 = 0x82;
const OP_ACK: u8 = 0x83;
const OP_PROBED: u8 = 0x85;
const OP_TWIN_REPLY: u8 = 0x86;
const SCOPE_ALL: u8 = 0x80;

/// CAN ids of node `n`: (host sends, device sends).
pub const fn node_ids(n: u8) -> (u32, u32) {
    let base = NODE_BASE_ID.wrapping_add((n as u32).wrapping_mul(2));
    (base, base.wrapping_add(1))
}

/// Whether `id` is one of the node-pair ids.
pub const fn is_node_id(id: u32) -> bool {
    id >= NODE_BASE_ID && id < NODE_END_ID
}

/// The first `k` nibbles of `key` (the rest zero).
pub const fn prefix(key: u64, k: u8) -> u64 {
    if k == 0 {
        return 0;
    }
    if k >= KEY_NIBBLES {
        return key & KEY_MASK;
    }
    let keep = (k as u32).wrapping_mul(4);
    key & KEY_MASK & !(1u64 << KEY_BITS.wrapping_sub(keep)).wrapping_sub(1)
}

/// Nibble `k` (0 = most significant) of `key`.
pub const fn nibble(key: u64, k: u8) -> u8 {
    if k >= KEY_NIBBLES {
        return 0;
    }
    let shift = KEY_BITS
        .wrapping_sub(4)
        .wrapping_sub((k as u32).wrapping_mul(4));
    ((key >> shift) & 0xf) as u8
}

/// Nibble `r` (0 = least significant) of a twin-check nonce.
pub const fn nonce_nibble(nonce: u32, r: u8) -> u8 {
    ((nonce >> ((r as u32 & 7).wrapping_mul(4))) & 0xf) as u8
}

fn key_bytes(key: u64) -> [u8; 6] {
    let b = (key & KEY_MASK).to_be_bytes();
    [b[2], b[3], b[4], b[5], b[6], b[7]]
}

fn key_from(b: &[u8]) -> Option<u64> {
    let s: [u8; 6] = b.get(..6)?.try_into().ok()?;
    let mut w = [0u8; 8];
    w[2..].copy_from_slice(&s);
    Some(u64::from_be_bytes(w))
}

fn frame(id: u32, op: u8, a: u8, key: u64) -> CanFrame {
    let k = key_bytes(key);
    CanFrame {
        id,
        len: 8,
        data: [op, a, k[0], k[1], k[2], k[3], k[4], k[5]],
    }
}

/// Which devices a query addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Only devices without a node id (bring-up).
    Unassigned,
    /// Every device (passive scan; assigned devices answer too).
    All,
}

/// A discovery message (either direction).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    /// Host: every device drops its node id.
    Reset,
    /// Host: devices in `scope` matching the first `k` nibbles answer.
    Query {
        /// Who answers.
        scope: Scope,
        /// Known nibbles.
        k: u8,
        /// The prefix (unused bits zero).
        prefix: u64,
    },
    /// Host: the device with `key` takes node `node`.
    Assign {
        /// Node id.
        node: u8,
        /// Discovery key.
        key: u64,
    },
    /// Host: the device on `node` drops its node id.
    Forget {
        /// Node id.
        node: u8,
    },
    /// Host: the device with `key`, which node id do you hold?
    Probe {
        /// Discovery key.
        key: u64,
    },
    /// Host: devices with `key`, answer on nibble `round` of your nonce.
    Twin {
        /// Round (nonce nibble) 0..=7.
        round: u8,
        /// Discovery key.
        key: u64,
    },
    /// Host: the device with `key`, send your stable identity.
    ReadId {
        /// Discovery key.
        key: u64,
    },
    /// Device: some device(s) match the query and have `nibble` next.
    Reply {
        /// Query's scope.
        scope: Scope,
        /// Query's `k`.
        k: u8,
        /// Query's prefix.
        prefix: u64,
        /// The answering devices' nibble `k`.
        nibble: u8,
    },
    /// Device: took `node`.
    Ack {
        /// Node id.
        node: u8,
        /// Its key.
        key: u64,
    },
    /// Device: the device with `key` holds `node` (`None`: no node id).
    Probed {
        /// Key echoed.
        key: u64,
        /// Node id held.
        node: Option<u8>,
    },
    /// Device: a device with `key` has `nibble` as nonce nibble `round`.
    TwinReply {
        /// Round.
        round: u8,
        /// Key echoed.
        key: u64,
        /// Nonce nibble.
        nibble: u8,
    },
}

fn scope_flags(scope: Scope, k: u8) -> u8 {
    (k & 0x0f) | if scope == Scope::All { SCOPE_ALL } else { 0 }
}

fn parse_flags(f: u8) -> Option<(Scope, u8)> {
    let k = f & 0x0f;
    if f & 0x70 != 0 || k >= KEY_NIBBLES {
        return None;
    }
    let scope = if f & SCOPE_ALL != 0 {
        Scope::All
    } else {
        Scope::Unassigned
    };
    Some((scope, k))
}

impl Msg {
    /// The frame for this message.
    pub fn to_frame(&self) -> CanFrame {
        match *self {
            Msg::Reset => CanFrame {
                id: COMMAND_ID,
                len: 1,
                data: [OP_RESET, 0, 0, 0, 0, 0, 0, 0],
            },
            Msg::Query {
                scope,
                k,
                prefix: p,
            } => frame(COMMAND_ID, OP_QUERY, scope_flags(scope, k), prefix(p, k)),
            Msg::Assign { node, key } => frame(COMMAND_ID, OP_ASSIGN, node, key),
            Msg::Forget { node } => CanFrame {
                id: COMMAND_ID,
                len: 2,
                data: [OP_FORGET, node, 0, 0, 0, 0, 0, 0],
            },
            Msg::Probe { key } => frame(COMMAND_ID, OP_PROBE, 0, key),
            Msg::Twin { round, key } => frame(COMMAND_ID, OP_TWIN, round & 7, key),
            Msg::ReadId { key } => frame(COMMAND_ID, OP_READ_ID, 0, key),
            Msg::Reply {
                scope,
                k,
                prefix: p,
                nibble,
            } => frame(
                REPLY_BASE_ID.wrapping_add(u32::from(nibble & 0xf)),
                OP_REPLY,
                scope_flags(scope, k),
                prefix(p, k),
            ),
            Msg::Ack { node, key } => frame(ACK_ID, OP_ACK, node, key),
            Msg::Probed { key, node } => frame(
                match node {
                    Some(n) => PROBE_BASE_ID.wrapping_add(u32::from(n & 0x3f)),
                    None => PROBE_NONE_ID,
                },
                OP_PROBED,
                0,
                key,
            ),
            Msg::TwinReply { round, key, nibble } => frame(
                REPLY_BASE_ID.wrapping_add(u32::from(nibble & 0xf)),
                OP_TWIN_REPLY,
                round & 7,
                key,
            ),
        }
    }

    /// Parse a discovery frame; `None` for any other or malformed frame.
    pub fn from_frame(f: &CanFrame) -> Option<Msg> {
        let d = f.bytes();
        let (&op, rest) = d.split_first()?;
        let full = rest.len() == 7;
        let a = rest.first().copied();
        let key = || key_from(rest.get(1..)?);
        let id = f.id;
        match (id, op) {
            (COMMAND_ID, OP_RESET) if rest.is_empty() => Some(Msg::Reset),
            (COMMAND_ID, OP_FORGET) if rest.len() == 1 => Some(Msg::Forget { node: a? }),
            (COMMAND_ID, OP_QUERY) if full => {
                let (scope, k) = parse_flags(a?)?;
                let p = key()?;
                (prefix(p, k) == p).then_some(Msg::Query {
                    scope,
                    k,
                    prefix: p,
                })
            }
            (COMMAND_ID, OP_ASSIGN) if full => Some(Msg::Assign {
                node: a?,
                key: key()?,
            }),
            (COMMAND_ID, OP_PROBE) if full && a == Some(0) => Some(Msg::Probe { key: key()? }),
            (COMMAND_ID, OP_TWIN) if full && a? < TWIN_ROUNDS => Some(Msg::Twin {
                round: a?,
                key: key()?,
            }),
            (COMMAND_ID, OP_READ_ID) if full && a == Some(0) => Some(Msg::ReadId { key: key()? }),
            (REPLY_BASE_ID..=0x7DF, OP_REPLY) if full => {
                let (scope, k) = parse_flags(a?)?;
                let p = key()?;
                (prefix(p, k) == p).then_some(Msg::Reply {
                    scope,
                    k,
                    prefix: p,
                    nibble: id.wrapping_sub(REPLY_BASE_ID) as u8,
                })
            }
            (REPLY_BASE_ID..=0x7DF, OP_TWIN_REPLY) if full && a? < TWIN_ROUNDS => {
                Some(Msg::TwinReply {
                    round: a?,
                    key: key()?,
                    nibble: id.wrapping_sub(REPLY_BASE_ID) as u8,
                })
            }
            (ACK_ID, OP_ACK) if full => Some(Msg::Ack {
                node: a?,
                key: key()?,
            }),
            (PROBE_BASE_ID..=PROBE_NONE_ID, OP_PROBED) if full && a == Some(0) => {
                Some(Msg::Probed {
                    key: key()?,
                    node: (id != PROBE_NONE_ID).then(|| id.wrapping_sub(PROBE_BASE_ID) as u8),
                })
            }
            _ => None,
        }
    }

    /// Whether this is a host command.
    pub fn is_command(&self) -> bool {
        matches!(
            self,
            Msg::Reset
                | Msg::Query { .. }
                | Msg::Assign { .. }
                | Msg::Forget { .. }
                | Msg::Probe { .. }
                | Msg::Twin { .. }
                | Msg::ReadId { .. }
        )
    }
}

/// Whether `id` carries discovery traffic.
pub const fn is_discovery_id(id: u32) -> bool {
    (id >= REPLY_BASE_ID && id <= 0x7DF)
        || (id >= PROBE_BASE_ID && id <= PROBE_NONE_ID)
        || id == COMMAND_ID
        || id == ACK_ID
        || id == IDENTITY_ID
}

/// What a device-side frame produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NodeEvent {
    /// Send this frame.
    pub reply: Option<CanFrame>,
    /// The node was assigned (again): restart the node framing.
    pub assigned: Option<u8>,
    /// The node id was dropped (reset / forget): the session ended.
    pub forgotten: bool,
    /// Send the stable identify reply on [`IDENTITY_ID`].
    pub read_identity: bool,
}

/// Device side of discovery: key, twin-check nonce, node id if assigned.
#[derive(Debug, Clone, Copy)]
pub struct DiscoveryNode {
    key: u64,
    nonce: u32,
    node: Option<u8>,
}

impl DiscoveryNode {
    /// A device with discovery key `key` (48 bits used) and a per-boot
    /// random `nonce` (twin check; two devices with the same key are told
    /// apart only by it, so it must come from real entropy on hardware),
    /// unassigned.
    pub const fn new(key: u64, nonce: u32) -> Self {
        Self {
            key: key & KEY_MASK,
            nonce,
            node: None,
        }
    }

    /// The key.
    pub const fn key(&self) -> u64 {
        self.key
    }

    /// Current node id.
    pub const fn node(&self) -> Option<u8> {
        self.node
    }

    /// Handle one frame (any id; only discovery commands act).
    pub fn on_frame(&mut self, f: &CanFrame) -> NodeEvent {
        let mut ev = NodeEvent::default();
        let Some(m) = (f.id == COMMAND_ID).then(|| Msg::from_frame(f)).flatten() else {
            return ev;
        };
        let mine = |k: u64| k == self.key;
        match m {
            Msg::Reset => {
                ev.forgotten = self.node.take().is_some();
            }
            Msg::Forget { node } if self.node == Some(node) => {
                self.node = None;
                ev.forgotten = true;
            }
            Msg::Query {
                scope,
                k,
                prefix: p,
            } if (scope == Scope::All || self.node.is_none()) && prefix(self.key, k) == p => {
                ev.reply = Some(
                    Msg::Reply {
                        scope,
                        k,
                        prefix: p,
                        nibble: nibble(self.key, k),
                    }
                    .to_frame(),
                );
            }
            Msg::Assign { node, key } if mine(key) && node < NODES => {
                ev.assigned = Some(node);
                self.node = Some(node);
                ev.reply = Some(Msg::Ack { node, key }.to_frame());
            }
            Msg::Probe { key } if mine(key) => {
                ev.reply = Some(
                    Msg::Probed {
                        key,
                        node: self.node,
                    }
                    .to_frame(),
                );
            }
            Msg::Twin { round, key } if mine(key) => {
                ev.reply = Some(
                    Msg::TwinReply {
                        round,
                        key,
                        nibble: nonce_nibble(self.nonce, round),
                    }
                    .to_frame(),
                );
            }
            Msg::ReadId { key } if mine(key) => ev.read_identity = true,
            _ => {}
        }
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_and_nibbles() {
        let k = 0x1234_5678_9abc;
        assert_eq!(prefix(k, 0), 0);
        assert_eq!(prefix(k, 1), 0x1000_0000_0000);
        assert_eq!(prefix(k, 3), 0x1230_0000_0000);
        assert_eq!(prefix(k, 12), k);
        assert_eq!(nibble(k, 0), 1);
        assert_eq!(nibble(k, 11), 0xc);
        assert_eq!(nonce_nibble(0x8765_4321, 0), 1);
        assert_eq!(nonce_nibble(0x8765_4321, 7), 8);
        assert_eq!(node_ids(0), (0x100, 0x101));
        assert_eq!(node_ids(63), (0x17e, 0x17f));
        assert!(is_node_id(0x17f) && !is_node_id(0x180) && !is_node_id(0xff));
    }

    #[test]
    fn frames_roundtrip_and_reject_junk() {
        let msgs = [
            Msg::Reset,
            Msg::Forget { node: 5 },
            Msg::Query {
                scope: Scope::Unassigned,
                k: 3,
                prefix: 0xabc0_0000_0000,
            },
            Msg::Query {
                scope: Scope::All,
                k: 11,
                prefix: 0xabcd_ef01_2340,
            },
            Msg::Assign {
                node: 7,
                key: 0xffff_ffff_ffff,
            },
            Msg::Probe { key: 9 },
            Msg::Twin { round: 7, key: 9 },
            Msg::ReadId { key: 9 },
            Msg::Reply {
                scope: Scope::All,
                k: 0,
                prefix: 0,
                nibble: 0xf,
            },
            Msg::Ack { node: 1, key: 42 },
            Msg::Probed {
                key: 42,
                node: Some(63),
            },
            Msg::Probed {
                key: 42,
                node: None,
            },
            Msg::TwinReply {
                round: 2,
                key: 3,
                nibble: 0xe,
            },
        ];
        for m in msgs {
            assert_eq!(Msg::from_frame(&m.to_frame()), Some(m), "{m:?}");
        }
        // Golden bytes: frozen layouts.
        let q = Msg::Query {
            scope: Scope::All,
            k: 2,
            prefix: 0x3a00_0000_0000,
        }
        .to_frame();
        assert_eq!(
            (q.id, q.bytes()),
            (0x7e0, &[2, 0x82, 0x3a, 0, 0, 0, 0, 0][..])
        );
        let p = Msg::Probed {
            key: 0x0102_0304_0506,
            node: Some(3),
        }
        .to_frame();
        assert_eq!((p.id, p.bytes()), (0x703, &[0x85, 0, 1, 2, 3, 4, 5, 6][..]));
        // A query whose prefix has bits beyond k, a bad k, bad flag bits.
        let mut f = Msg::Query {
            scope: Scope::Unassigned,
            k: 1,
            prefix: 0,
        }
        .to_frame();
        f.data[7] = 1;
        assert_eq!(Msg::from_frame(&f), None);
        f.data[7] = 0;
        f.data[1] = 12;
        assert_eq!(Msg::from_frame(&f), None);
        f.data[1] = 0x41;
        assert_eq!(Msg::from_frame(&f), None);
        assert_eq!(
            Msg::from_frame(&CanFrame::new(COMMAND_ID, &[2, 0]).unwrap()),
            None
        );
        assert_eq!(Msg::from_frame(&CanFrame::new(0x100, &[1]).unwrap()), None);
        assert_eq!(
            Msg::from_frame(&CanFrame::new(COMMAND_ID, &[6, 8, 0, 0, 0, 0, 0, 9]).unwrap()),
            None
        );
    }

    #[test]
    fn device_answers_only_in_scope_and_by_key() {
        let mut d = DiscoveryNode::new(0xabc1_2345_6789, 0x0000_00f5);
        let q = |scope, k, p| {
            Msg::Query {
                scope,
                k,
                prefix: p,
            }
            .to_frame()
        };
        let u = Scope::Unassigned;
        let r = d.on_frame(&q(u, 0, 0)).reply.unwrap();
        assert_eq!(r.id, REPLY_BASE_ID + 0xa);
        assert_eq!(d.on_frame(&q(u, 1, 0xb000_0000_0000)).reply, None);
        let r = d.on_frame(&q(u, 2, 0xab00_0000_0000)).reply.unwrap();
        assert_eq!(r.id, REPLY_BASE_ID + 0xc);
        // Probe while unassigned.
        let p = d.on_frame(&Msg::Probe { key: d.key() }.to_frame());
        assert_eq!(p.reply.unwrap().id, PROBE_NONE_ID);
        assert_eq!(d.on_frame(&Msg::Probe { key: 1 }.to_frame()).reply, None);
        // Twin rounds answer on the nonce nibbles.
        let t = d.on_frame(
            &Msg::Twin {
                round: 0,
                key: d.key(),
            }
            .to_frame(),
        );
        assert_eq!(t.reply.unwrap().id, REPLY_BASE_ID + 5);
        let t = d.on_frame(
            &Msg::Twin {
                round: 1,
                key: d.key(),
            }
            .to_frame(),
        );
        assert_eq!(t.reply.unwrap().id, REPLY_BASE_ID + 0xf);
        // Read id by key.
        assert!(
            d.on_frame(&Msg::ReadId { key: d.key() }.to_frame())
                .read_identity
        );
        assert!(!d.on_frame(&Msg::ReadId { key: 2 }.to_frame()).read_identity);
        // Assign: wrong key ignored, right key acked.
        let a = |n, k| Msg::Assign { node: n, key: k }.to_frame();
        assert_eq!(d.on_frame(&a(3, 1)), NodeEvent::default());
        let ev = d.on_frame(&a(3, d.key()));
        assert_eq!(ev.assigned, Some(3));
        assert_eq!(
            Msg::from_frame(&ev.reply.unwrap()),
            Some(Msg::Ack {
                node: 3,
                key: d.key()
            })
        );
        let ev = d.on_frame(&a(3, d.key()));
        assert_eq!(ev.assigned, Some(3));
        assert_eq!(d.on_frame(&a(64, d.key())).reply, None);
        // Assigned: silent on unassigned-scope queries, answers scope All;
        // the probe reports the node.
        assert_eq!(d.on_frame(&q(u, 0, 0)).reply, None);
        assert!(d.on_frame(&q(Scope::All, 0, 0)).reply.is_some());
        let p = d.on_frame(&Msg::Probe { key: d.key() }.to_frame());
        assert_eq!(p.reply.unwrap().id, PROBE_BASE_ID + 3);
        // Forget of another node: nothing; of ours: dropped.
        assert!(!d.on_frame(&Msg::Forget { node: 4 }.to_frame()).forgotten);
        assert!(d.on_frame(&Msg::Forget { node: 3 }.to_frame()).forgotten);
        assert_eq!(d.node(), None);
        d.on_frame(&a(9, d.key()));
        assert!(d.on_frame(&Msg::Reset.to_frame()).forgotten);
        assert!(!d.on_frame(&Msg::Reset.to_frame()).forgotten);
        // Device-sent frames do nothing.
        assert_eq!(d.on_frame(&r), NodeEvent::default());
    }
}
