// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CAN identifier map and node discovery (no_std, no alloc).
//!
//! Devices boot with **no node id**. A host finds devices' 48-bit
//! *discovery keys* (a hash of the chip UID and device id,
//! `kiseki_proto::identity::discovery_key`) by a prefix search, asks a
//! device by key for the node id it holds ([`Msg::Probe`]) and for its
//! stable identity ([`Msg::ReadId`], no node id needed), and at bring-up
//! resets node ids ([`Msg::Reset`], refused by devices whose host is still
//! alive), checks that no two devices share a key ([`Msg::Twin`]) and
//! assigns node ids. A node then talks on its id pair with the normal CAN
//! framing ([`crate::can`]). See `docs/protocol.md`, "CAN discovery".
//!
//! # Identifier map (11-bit; a lower id wins arbitration)
//!
//! No id has its 7 most significant bits all recessive (`0x7F0..=0x7FF`
//! are not used: classic CAN 2.0A forbids them).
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
//! | `0x741..=0x7AF` | unassigned (reserved) |
//! | `0x7B0` | reboot-to-bootloader request (reserved, bean blt-0fv4) |
//! | `0x7B1..=0x7BF` | unassigned (reserved) |
//! | `0x7C0..=0x7CF` | twin-check replies, one id per nonce nibble |
//! | `0x7D0..=0x7DF` | search replies, one id per key nibble |
//! | `0x7E0` | discovery command (host) |
//! | `0x7E1` | assignment acknowledgement (device) |
//! | `0x7E2` | identity by key (device; CAN framing, multi-frame) |
//! | `0x7E3` | reset refused: busy (device) |
//! | `0x7E4..=0x7EF` | reserved for discovery |
//!
//! # Frames
//!
//! Command (`0x7E0`, host), byte 0 the opcode, keys big-endian 6 bytes:
//!
//! * `RESET` `[01, flags]`, flags bit 0 = force: every device drops its
//!   node id — except, without force, a device whose host is alive (heard
//!   on its node within its host-loss window), which answers `[81, 00]` on
//!   `0x7E3` and keeps its node.
//! * `QUERY` `[02, scope << 6 | k, prefix(6)]`, scope 0: unassigned
//!   devices, 1: all, 2: assigned devices: devices in scope whose key
//!   starts with the first `k` nibbles (`k` 0..=11, other bits 0) answer
//!   on `0x7D0 + nibble k` with `[82, same byte 1, prefix(6)]`.
//! * `ASSIGN` `[03, N, key(6)]`: the device with this key takes node `N`
//!   (restarting the node framing) and answers `[83, N, key(6)]` on
//!   `0x7E1`.
//! * `FORGET` `[04, N]`: the device on node `N` drops its node id.
//! * `PROBE` `[05, 00, key(6)]`: the device with this key answers
//!   `[85, 00, key(6)]` on `0x700 + N`, or `0x740` without a node id.
//! * `TWIN` `[06, r, key(6)]` (`r` 0..=7): the device(s) with this key
//!   answer `[86, r, key(6)]` on `0x7C0 + nibble r` of a per-boot random
//!   32-bit nonce.
//! * `READ_ID` `[07, 00, key(6)]`: the device with this key sends
//!   `key(6) ++ identify reply datagram` on `0x7E2`, CAN-fragmented with
//!   the framing restarted for every read (frame counter and message
//!   sequence 0), so the frames depend only on the device's key and
//!   identity: two identical clones send identical frames.
//!
//! Every reply that several devices can send at once carries only an echo
//! of the command; what differs between devices (nibble, node id, nonce)
//! is in the CAN identifier, resolved by arbitration. Each command type has
//! its own reply ids, so a late reply can never meet a different command's
//! reply on one id. The only other per-device data (`ACK`) is requested by
//! full key after the twin check showed exactly one device holds it.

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
/// Reboot-to-bootloader request (reserved, not implemented: blt-0fv4).
pub const BOOTLOADER_ID: u32 = 0x7B0;
/// First twin-check reply id (`+ nonce nibble`).
pub const TWIN_BASE_ID: u32 = 0x7C0;
/// First search reply id (`+ key nibble`).
pub const REPLY_BASE_ID: u32 = 0x7D0;
/// Discovery command id (host).
pub const COMMAND_ID: u32 = 0x7E0;
/// Assignment acknowledgement id (device).
pub const ACK_ID: u32 = 0x7E1;
/// Identity-by-key reply id (device, CAN framing).
pub const IDENTITY_ID: u32 = 0x7E2;
/// Reset refused: the device's host is alive.
pub const BUSY_ID: u32 = 0x7E3;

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
const OP_BUSY: u8 = 0x81;
const OP_REPLY: u8 = 0x82;
const OP_ACK: u8 = 0x83;
const OP_PROBED: u8 = 0x85;
const OP_TWIN_REPLY: u8 = 0x86;
const RESET_FORCE: u8 = 0x01;

/// CAN ids of node `n`: (host sends, device sends).
pub const fn node_ids(n: u8) -> (u32, u32) {
    let base = NODE_BASE_ID.wrapping_add((n as u32).wrapping_mul(2));
    (base, base.wrapping_add(1))
}

/// Whether `id` is one of the node-pair ids.
pub const fn is_node_id(id: u32) -> bool {
    id >= NODE_BASE_ID && id < NODE_END_ID
}

/// Whether `id` is a valid classic 11-bit id (`ID10..ID4` not all
/// recessive).
pub const fn is_valid_std_id(id: u32) -> bool {
    id < 0x7F0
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

/// The 6 big-endian key bytes.
pub fn key_bytes(key: u64) -> [u8; 6] {
    let b = (key & KEY_MASK).to_be_bytes();
    [b[2], b[3], b[4], b[5], b[6], b[7]]
}

/// A key from 6 big-endian bytes.
pub fn key_from(b: &[u8]) -> Option<u64> {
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
    /// Only devices without a node id (bring-up search).
    Unassigned,
    /// Every device (passive scan; assigned devices answer too).
    All,
    /// Only devices holding a node id (bring-up: did every device reset?).
    Assigned,
}

impl Scope {
    const fn bits(self) -> u8 {
        match self {
            Scope::Unassigned => 0,
            Scope::All => 1,
            Scope::Assigned => 2,
        }
    }
    const fn from_bits(b: u8) -> Option<Self> {
        match b {
            0 => Some(Scope::Unassigned),
            1 => Some(Scope::All),
            2 => Some(Scope::Assigned),
            _ => None,
        }
    }
    /// Whether a device with (`assigned`) or without a node id is in it.
    pub const fn includes(self, assigned: bool) -> bool {
        match self {
            Scope::Unassigned => !assigned,
            Scope::All => true,
            Scope::Assigned => assigned,
        }
    }
}

/// A discovery message (either direction).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    /// Host: drop node ids (`force`: even with a live host).
    Reset {
        /// Override the device's busy refusal.
        force: bool,
    },
    /// Device: reset refused, my host is alive.
    Busy,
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
    (k & 0x0f) | (scope.bits() << 6)
}

fn parse_flags(f: u8) -> Option<(Scope, u8)> {
    let k = f & 0x0f;
    if f & 0x30 != 0 || k >= KEY_NIBBLES {
        return None;
    }
    Some((Scope::from_bits(f >> 6)?, k))
}

impl Msg {
    /// The frame for this message.
    pub fn to_frame(&self) -> CanFrame {
        match *self {
            Msg::Reset { force } => CanFrame {
                id: COMMAND_ID,
                len: 2,
                data: [
                    OP_RESET,
                    if force { RESET_FORCE } else { 0 },
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ],
            },
            Msg::Busy => CanFrame {
                id: BUSY_ID,
                len: 2,
                data: [OP_BUSY, 0, 0, 0, 0, 0, 0, 0],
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
                TWIN_BASE_ID.wrapping_add(u32::from(nibble & 0xf)),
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
            (COMMAND_ID, OP_RESET) if rest.len() == 1 && a? & !RESET_FORCE == 0 => {
                Some(Msg::Reset {
                    force: a? & RESET_FORCE != 0,
                })
            }
            (BUSY_ID, OP_BUSY) if rest == [0] => Some(Msg::Busy),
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
            (TWIN_BASE_ID..=0x7CF, OP_TWIN_REPLY) if full && a? < TWIN_ROUNDS => {
                Some(Msg::TwinReply {
                    round: a?,
                    key: key()?,
                    nibble: id.wrapping_sub(TWIN_BASE_ID) as u8,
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
            Msg::Reset { .. }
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
    (id >= TWIN_BASE_ID && id <= 0x7EF) || (id >= PROBE_BASE_ID && id <= PROBE_NONE_ID)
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
    /// Send the identity-by-key reply on [`IDENTITY_ID`].
    pub read_identity: bool,
}

/// Device side of discovery: key, twin-check nonce, node id if assigned.
/// Discovery frames never touch the device's session state (host-loss
/// timer, faults): board code must not feed them to `Device::handle`.
#[derive(Debug, Clone, Copy)]
pub struct DiscoveryNode {
    key: u64,
    nonce: u32,
    node: Option<u8>,
}

impl DiscoveryNode {
    /// A device with discovery key `key` (48 bits used) and a per-boot
    /// random `nonce` (twin check at assignment; two devices with the same
    /// key are told apart only by it, so it must come from real entropy),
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
    /// `host_alive`: a host was heard on this node within the device's
    /// host-loss window (with the host-loss timeout off: since a host first
    /// spoke after boot) — such a device refuses an unforced reset.
    pub fn on_frame(&mut self, f: &CanFrame, host_alive: bool) -> NodeEvent {
        let mut ev = NodeEvent::default();
        let Some(m) = (f.id == COMMAND_ID).then(|| Msg::from_frame(f)).flatten() else {
            return ev;
        };
        let mine = |k: u64| k == self.key;
        match m {
            Msg::Reset { force } => {
                if self.node.is_some() && host_alive && !force {
                    ev.reply = Some(Msg::Busy.to_frame());
                } else {
                    ev.forgotten = self.node.take().is_some();
                }
            }
            Msg::Forget { node } if self.node == Some(node) => {
                self.node = None;
                ev.forgotten = true;
            }
            Msg::Query {
                scope,
                k,
                prefix: p,
            } if scope.includes(self.node.is_some()) && prefix(self.key, k) == p => {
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
    fn prefixes_nibbles_and_id_map() {
        let k = 0x1234_5678_9abc;
        assert_eq!(prefix(k, 0), 0);
        assert_eq!(prefix(k, 3), 0x1230_0000_0000);
        assert_eq!(prefix(k, 12), k);
        assert_eq!(nibble(k, 0), 1);
        assert_eq!(nibble(k, 11), 0xc);
        assert_eq!(nonce_nibble(0x8765_4321, 0), 1);
        assert_eq!(nonce_nibble(0x8765_4321, 7), 8);
        assert_eq!(node_ids(0), (0x100, 0x101));
        assert_eq!(node_ids(63), (0x17e, 0x17f));
        assert!(is_node_id(0x17f) && !is_node_id(0x180) && !is_node_id(0xff));
        // Every id used is a valid 2.0A id.
        for id in [
            PROBE_NONE_ID,
            BOOTLOADER_ID,
            TWIN_BASE_ID + 15,
            REPLY_BASE_ID + 15,
            COMMAND_ID,
            ACK_ID,
            IDENTITY_ID,
            BUSY_ID,
            0x7EF,
        ] {
            assert!(is_valid_std_id(id), "{id:#x}");
        }
        assert!(!is_valid_std_id(0x7F0));
    }

    #[test]
    fn frames_roundtrip_and_reject_junk() {
        let msgs = [
            Msg::Reset { force: false },
            Msg::Reset { force: true },
            Msg::Busy,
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
            Msg::Query {
                scope: Scope::Assigned,
                k: 0,
                prefix: 0,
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
        f.data[1] = 0x10; // reserved bit
        assert_eq!(Msg::from_frame(&f), None);
        f.data[1] = 0xc0; // scope 3
        assert_eq!(Msg::from_frame(&f), None);
        assert_eq!(
            Msg::from_frame(&CanFrame::new(COMMAND_ID, &[1]).unwrap()),
            None
        );
        assert_eq!(
            Msg::from_frame(&CanFrame::new(COMMAND_ID, &[1, 2]).unwrap()),
            None
        );
        assert_eq!(
            Msg::from_frame(&CanFrame::new(0x100, &[1, 0]).unwrap()),
            None
        );
    }

    #[test]
    fn device_answers_in_scope_and_by_key() {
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
        let r = d.on_frame(&q(u, 0, 0), false).reply.unwrap();
        assert_eq!(r.id, REPLY_BASE_ID + 0xa);
        assert_eq!(d.on_frame(&q(Scope::Assigned, 0, 0), false).reply, None);
        assert_eq!(d.on_frame(&q(u, 1, 0xb000_0000_0000), false).reply, None);
        let p = d.on_frame(&Msg::Probe { key: d.key() }.to_frame(), false);
        assert_eq!(p.reply.unwrap().id, PROBE_NONE_ID);
        let t = d.on_frame(
            &Msg::Twin {
                round: 0,
                key: d.key(),
            }
            .to_frame(),
            false,
        );
        assert_eq!(t.reply.unwrap().id, TWIN_BASE_ID + 5);
        assert!(
            d.on_frame(&Msg::ReadId { key: d.key() }.to_frame(), false)
                .read_identity
        );
        let a = |n, k| Msg::Assign { node: n, key: k }.to_frame();
        assert_eq!(d.on_frame(&a(3, 1), false), NodeEvent::default());
        let ev = d.on_frame(&a(3, d.key()), false);
        assert_eq!(ev.assigned, Some(3));
        assert_eq!(d.on_frame(&q(u, 0, 0), false).reply, None);
        assert!(d.on_frame(&q(Scope::All, 0, 0), false).reply.is_some());
        assert!(d.on_frame(&q(Scope::Assigned, 0, 0), false).reply.is_some());
        let p = d.on_frame(&Msg::Probe { key: d.key() }.to_frame(), false);
        assert_eq!(p.reply.unwrap().id, PROBE_BASE_ID + 3);
        // Host alive: an unforced reset is refused with busy; forced works.
        let ev = d.on_frame(&Msg::Reset { force: false }.to_frame(), true);
        assert_eq!(ev.reply, Some(Msg::Busy.to_frame()));
        assert!(!ev.forgotten);
        assert_eq!(d.node(), Some(3));
        assert!(
            d.on_frame(&Msg::Reset { force: true }.to_frame(), true)
                .forgotten
        );
        d.on_frame(&a(9, d.key()), false);
        // Host lost: an unforced reset is accepted.
        let ev = d.on_frame(&Msg::Reset { force: false }.to_frame(), false);
        assert!(ev.forgotten && ev.reply.is_none());
        // Unassigned: nothing to refuse.
        let ev = d.on_frame(&Msg::Reset { force: false }.to_frame(), true);
        assert_eq!(ev, NodeEvent::default());
        d.on_frame(&a(4, d.key()), false);
        assert!(
            !d.on_frame(&Msg::Forget { node: 5 }.to_frame(), false)
                .forgotten
        );
        assert!(
            d.on_frame(&Msg::Forget { node: 4 }.to_frame(), false)
                .forgotten
        );
        assert_eq!(d.on_frame(&r, false), NodeEvent::default());
    }
}
