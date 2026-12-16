// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Golden bytes of the frozen surface (docs/protocol.md, "Identify: the
//! stable part"): what any Kiseki host and firmware, of any version, must
//! produce and accept to identify each other. If one of these changes,
//! old firmware can no longer be told to reflash: do not change them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_link::can::Fragmenter;
use kiseki_proto::*;

fn identity() -> Identity {
    Identity {
        protocol_version: 12,
        schema_hash: 0x0102_0304_0506_0708,
        build_hash: 0,
        device_id: DeviceId::new("q0eysk1s87ex").unwrap(),
        firmware: FirmwareVersion::new("0.1.0").unwrap(),
        image_id: ImageId::from_u32(0x1a2b_3c4d),
    }
}

/// Header byte 0: postcard-rpc `VarHeader` discriminant with a 1-byte key
/// and a 1-byte sequence number.
const HDR_KEY1_SEQ1: u8 = 0x00;

#[test]
fn identify_request_datagram() {
    let mut b = [0u8; 8];
    let n = encode(&mut b, Identify::REQ_ID, 0x2a, &()).unwrap();
    assert_eq!(&b[..n], &[HDR_KEY1_SEQ1, 0x01, 0x2a]);
    // Wider sequence numbers parse too (a device echoes the width).
    let h = Header {
        key: Identify::REQ_ID,
        seq_no: VarSeq::Seq2(0x1234),
    };
    let n = h.write_to_slice(&mut b).unwrap();
    assert_eq!(&b[..n], &[0x10, 0x01, 0x34, 0x12]);
    let h = Header {
        key: Identify::REQ_ID,
        seq_no: VarSeq::Seq4(0x1234_5678),
    };
    let n = h.write_to_slice(&mut b).unwrap();
    assert_eq!(&b[..n], &[0x20, 0x01, 0x78, 0x56, 0x34, 0x12]);
}

fn reply() -> Vec<u8> {
    let mut b = [0u8; 64];
    let n = encode(&mut b, Identify::RESP_ID, 0x2a, &identity()).unwrap();
    b[..n].to_vec()
}

/// The reply of a device from before the image id (K-475): the frozen
/// core only.
const CORE_REPLY: &[u8] = &[
    0x00, 0x01, 0x2a, // header: key 0x01, seq 0x2a
    0x0c, // protocol_version 12
    0x88, 0x8e, 0x98, 0xa8, 0xc0, 0xe0, 0x80, 0x81, 0x01, // schema_hash varint
    0x00, // build_hash 0
    0x0c, b'q', b'0', b'e', b'y', b's', b'k', b'1', b's', b'8', b'7', b'e', b'x', // device id
    0x05, b'0', b'.', b'1', b'.', b'0', // firmware
];

/// Today's reply: the frozen core, then the appended image id (4 fixed
/// bytes, little-endian).
const REPLY: &[u8] = &[
    0x00, 0x01, 0x2a, // header: key 0x01, seq 0x2a
    0x0c, // protocol_version 12
    0x88, 0x8e, 0x98, 0xa8, 0xc0, 0xe0, 0x80, 0x81, 0x01, // schema_hash varint
    0x00, // build_hash 0
    0x0c, b'q', b'0', b'e', b'y', b's', b'k', b'1', b's', b'8', b'7', b'e', b'x', // device id
    0x05, b'0', b'.', b'1', b'.', b'0', // firmware
    0x4d, 0x3c, 0x2b, 0x1a, // image id 0x1a2b3c4d (K-475)
];

#[test]
fn identify_reply_datagram() {
    assert_eq!(reply(), REPLY);
    assert_eq!(&REPLY[..CORE_REPLY.len()], CORE_REPLY);
    let (h, body) = split(REPLY).unwrap();
    assert_eq!(h.key, Identify::RESP_ID);
    assert_eq!(identity::decode_identity(body).unwrap(), identity());
    // A device from before the image id still decodes, with none.
    let (_, body) = split(CORE_REPLY).unwrap();
    let old = identity::decode_identity(body).unwrap();
    assert_eq!(old.image_id, ImageId::NONE);
    assert_eq!(
        Identity {
            image_id: identity().image_id,
            ..old
        },
        identity()
    );
}

#[test]
fn identify_reply_cobs_frame() {
    let mut out = [0u8; 80];
    let n = kiseki_link::cobs::encode(REPLY, &mut out).unwrap();
    let crc = kiseki_link::cobs::crc16(REPLY);
    // 0x00 delimiter, COBS(msg ++ crc_le), 0x00 delimiter.
    let mut want = vec![0x00];
    let mut body = REPLY.to_vec();
    body.extend(crc.to_le_bytes());
    // COBS by hand: each zero becomes the distance to the next zero.
    let mut block = Vec::new();
    for &x in &body {
        if x == 0 {
            want.push(block.len() as u8 + 1);
            want.append(&mut block);
        } else {
            block.push(x);
        }
    }
    want.push(block.len() as u8 + 1);
    want.append(&mut block);
    want.push(0x00);
    assert_eq!(&out[..n], &want[..]);
    assert_eq!(crc, 0x76b3, "CRC-16/CCITT-FALSE of the golden reply");
    // The core-only reply of a device from before the image id.
    assert_eq!(kiseki_link::cobs::crc16(CORE_REPLY), 0xf38a);
}

#[test]
fn identify_reply_can_fragments() {
    let mut f = Fragmenter::new(0x101);
    let frames: Vec<Vec<u8>> = f
        .frames(REPLY)
        .unwrap()
        .map(|fr| fr.bytes().to_vec())
        .collect();
    let n = REPLY.len() as u8;
    let mut want = vec![[&[0x80, 0x00, n][..], &REPLY[..5]].concat()];
    for (ctr, (i, c)) in (1u8..).zip(REPLY[5..].chunks(7).enumerate()) {
        let last = 5 + 7 * (i + 1) >= REPLY.len();
        want.push([&[ctr | if last { 0x40 } else { 0 }][..], c].concat());
    }
    assert_eq!(frames, want);
    assert_eq!(frames.len(), 6);
    assert_eq!(frames[0], [0x80, 0x00, 37, 0x00, 0x01, 0x2a, 0x0c, 0x88]);
}

/// A device answers an identify whatever the sequence-number width the
/// request used, echoing it.
#[test]
fn device_echoes_the_sequence_width() {
    use kiseki_link::BlockingLink;
    let clock = kiseki_time::World::new(1);
    let (mut h, d) = kiseki_link::vlink::link_pair(&clock, 255, 1);
    let sim = kiseki_sim::spawn_virtual(d, kiseki_sim::SimConfig::default());
    for seq in [
        VarSeq::Seq1(7),
        VarSeq::Seq2(0x1234),
        VarSeq::Seq4(0x1234_5678),
    ] {
        let mut b = [0u8; 16];
        let n = Header {
            key: Identify::REQ_ID,
            seq_no: seq,
        }
        .write_to_slice(&mut b)
        .unwrap();
        kiseki_link::Link::send(&mut h, &b[..n]).unwrap();
        let mut r = [0u8; 255];
        let n = h
            .recv_timeout(&mut r, std::time::Duration::from_secs(1))
            .unwrap()
            .unwrap();
        let (hdr, body) = split(&r[..n]).unwrap();
        assert_eq!((hdr.key, hdr.seq_no), (Identify::RESP_ID, seq));
        assert!(identity::decode_identity(body).is_ok());
    }
    drop(h);
    let _ = sim.stop();
}

/// The frozen CAN discovery subset a future host needs to find and
/// identify an old device: QUERY (scope all), PROBE, READ_ID and their
/// replies, byte for byte.
#[test]
fn frozen_can_discovery_subset() {
    use kiseki_link::can_discovery::{Msg, Scope};
    let key = 0x0102_0304_0506u64;
    let f = Msg::Query {
        scope: Scope::All,
        k: 2,
        prefix: 0x3a00_0000_0000,
    }
    .to_frame();
    assert_eq!(
        (f.id, f.bytes()),
        (0x7e0, &[0x02, 0x42, 0x3a, 0, 0, 0, 0, 0][..])
    );
    let f = Msg::Reply {
        scope: Scope::All,
        k: 2,
        prefix: 0x3a00_0000_0000,
        nibble: 7,
    }
    .to_frame();
    assert_eq!(
        (f.id, f.bytes()),
        (0x7d7, &[0x82, 0x42, 0x3a, 0, 0, 0, 0, 0][..])
    );
    let f = Msg::Probe { key }.to_frame();
    assert_eq!((f.id, f.bytes()), (0x7e0, &[0x05, 0, 1, 2, 3, 4, 5, 6][..]));
    let f = Msg::Probed { key, node: Some(3) }.to_frame();
    assert_eq!((f.id, f.bytes()), (0x703, &[0x85, 0, 1, 2, 3, 4, 5, 6][..]));
    let f = Msg::Probed { key, node: None }.to_frame();
    assert_eq!((f.id, f.bytes()), (0x740, &[0x85, 0, 1, 2, 3, 4, 5, 6][..]));
    let f = Msg::Probed {
        key,
        node: Some(63),
    }
    .to_frame();
    assert_eq!((f.id, f.bytes()), (0x73f, &[0x85, 0, 1, 2, 3, 4, 5, 6][..]));
    for (scope, b1) in [(Scope::Unassigned, 0x02), (Scope::Assigned, 0x82)] {
        let f = Msg::Query {
            scope,
            k: 2,
            prefix: 0x3a00_0000_0000,
        }
        .to_frame();
        assert_eq!(
            (f.id, f.bytes()),
            (0x7e0, &[0x02, b1, 0x3a, 0, 0, 0, 0, 0][..])
        );
    }
    let f = Msg::ReadId { key }.to_frame();
    assert_eq!((f.id, f.bytes()), (0x7e0, &[0x07, 0, 1, 2, 3, 4, 5, 6][..]));
    // The reply: key ++ identify datagram (seq 0), fragmented from counter
    // 0 / message sequence 0 on 0x7E2, identical on every read.
    let mut node = kiseki_fw_core::can_node::CanNode::new(key, 0);
    let mut b = [0u8; 64];
    let n = kiseki_fw_core::can_node::identity_reply(&identity(), &mut b);
    node.set_identity(&b[..n]);
    let frames: Vec<(u32, Vec<u8>)> = node
        .identity_frames()
        .unwrap()
        .map(|f| (f.id, f.bytes().to_vec()))
        .collect();
    let mut msg = vec![1, 2, 3, 4, 5, 6];
    let mut reply = REPLY.to_vec();
    reply[2] = 0; // sequence 0
    msg.extend(&reply);
    assert_eq!(
        frames[0],
        (0x7e2, vec![0x80, 0x00, msg.len() as u8, 1, 2, 3, 4, 5])
    );
    let again: Vec<(u32, Vec<u8>)> = node
        .identity_frames()
        .unwrap()
        .map(|f| (f.id, f.bytes().to_vec()))
        .collect();
    assert_eq!(frames, again);
    let mut ra = kiseki_link::can::Reassembler::new();
    let mut got = None;
    for (id, d) in &frames {
        got = ra
            .push(&kiseki_link::can::CanFrame::new(*id, d).unwrap())
            .complete
            .or(got);
    }
    assert_eq!(&ra.message()[..got.unwrap()], &msg[..]);
}

/// The frozen bootloader request (user decision 2026-12-16, K-924): key
/// 0x1e, `BootloaderEnter { magic }` with the magic as a varint; its
/// replies, the ack and each refusal. The schema keys of request and
/// response are the ones of the images since 2026-12-03 (taken from the
/// schema file of 0xf6348b29eae09b93, an image of 2026-12-14): same path,
/// same types, byte for byte.
#[test]
fn frozen_bootloader_request() {
    let mut b = [0u8; 16];
    let n = encode(
        &mut b,
        BootloaderEnterEp::REQ_ID,
        0x2a,
        &BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        },
    )
    .unwrap();
    assert_eq!(
        &b[..n],
        &[HDR_KEY1_SEQ1, 0x1e, 0x2a, 0xcc, 0x84, 0xcd, 0xda, 0x04]
    );
    let ack: BootloaderResult = Ok(BootloaderAck {
        kind: BootloaderKind::Katapult,
        reboot_after_ms: 100,
    });
    let n = encode(&mut b, BootloaderEnterEp::RESP_ID, 0x2a, &ack).unwrap();
    // Ok = 0, kind Katapult = 2, 100 ms.
    assert_eq!(&b[..n], &[HDR_KEY1_SEQ1, 0x1e, 0x2a, 0x00, 0x02, 0x64]);
    for (kind, v) in [
        (BootloaderKind::None, 0u8),
        (BootloaderKind::SdCard, 1),
        (BootloaderKind::Katapult, 2),
        (BootloaderKind::Other, 3),
        (BootloaderKind::Simulated, 4),
        (BootloaderKind::RomUsb, 5),
    ] {
        let r: BootloaderResult = Ok(BootloaderAck {
            kind,
            reboot_after_ms: 0,
        });
        let n = encode(&mut b, BootloaderEnterEp::RESP_ID, 1, &r).unwrap();
        assert_eq!(&b[3..n], &[0x00, v, 0x00], "{kind:?}");
    }
    for (e, v) in [
        (BootloaderError::NotSupported, 0u8),
        (BootloaderError::MotorsMoving, 1),
        (BootloaderError::BadMagic, 2),
    ] {
        let r: BootloaderResult = Err(e);
        let n = encode(&mut b, BootloaderEnterEp::RESP_ID, 1, &r).unwrap();
        assert_eq!(&b[3..n], &[0x01, v], "{e:?}");
    }
    assert_eq!(
        <BootloaderEnterEp as Endpoint>::REQ_KEY.to_bytes(),
        [0x6d, 0xdb, 0x82, 0x14, 0xf2, 0x85, 0xbb, 0x77],
        "the request's path or type changed"
    );
    assert_eq!(
        <BootloaderEnterEp as Endpoint>::RESP_KEY.to_bytes(),
        [0x36, 0xcb, 0x4b, 0x2e, 0x11, 0x05, 0x4a, 0xce],
        "the response's path or type changed (a variant inserted?)"
    );
}

/// The frozen chip-id message (K-924): key 0x1d, empty request, reply
/// `ChipId { uid_hash }` as one varint; appended fields are skipped.
#[test]
fn frozen_chip_id() {
    let mut b = [0u8; 32];
    let n = encode(&mut b, ChipIdEp::REQ_ID, 0x2a, &()).unwrap();
    assert_eq!(&b[..n], &[HDR_KEY1_SEQ1, 0x1d, 0x2a]);
    let c = ChipId {
        uid_hash: 0x0102_0304_0506_0708,
    };
    let n = encode(&mut b, ChipIdEp::RESP_ID, 0x2a, &c).unwrap();
    assert_eq!(
        &b[..n],
        &[
            HDR_KEY1_SEQ1,
            0x1d,
            0x2a,
            0x88,
            0x8e,
            0x98,
            0xa8,
            0xc0,
            0xe0,
            0x80,
            0x81,
            0x01
        ]
    );
    let (_, body) = split(&b[..n]).unwrap();
    assert_eq!(identity::decode_chip_id(body).unwrap(), (c, &[][..]));
}

/// The header's discriminant low nibble (postcard-rpc header version) is
/// zero: frozen.
#[test]
fn header_version_bits_are_zero() {
    for seq in [VarSeq::Seq1(1), VarSeq::Seq2(1), VarSeq::Seq4(1)] {
        let mut b = [0u8; 8];
        Header {
            key: Identify::REQ_ID,
            seq_no: seq,
        }
        .write_to_slice(&mut b)
        .unwrap();
        assert_eq!(b[0] & 0x0f, 0);
    }
}
