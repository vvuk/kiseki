// SPDX-License-Identifier: MIT OR Apache-2.0

//! Frames as bit lists, written apart from the crate's own coding so that
//! each checks the other. Bits are 0 (dominant) and 1.

use super::Rng;
use rp_pio_can::{ExtendedId, Frame, Id, StandardId};

pub fn standard(id: u16, data: &[u8]) -> Frame {
    Frame::new_data(StandardId::new(id).unwrap(), data).unwrap()
}

pub fn extended(id: u32, data: &[u8]) -> Frame {
    Frame::new_data(ExtendedId::new(id).unwrap(), data).unwrap()
}

/// The remainder of the frame times x^15 by the CAN polynomial, by long
/// division.
fn crc(bits: &[u8]) -> Vec<u8> {
    const POLY: [u8; 16] = [1, 1, 0, 0, 0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1];
    let mut v = bits.to_vec();
    v.extend([0; 15]);
    for i in 0..bits.len() {
        if v[i] == 1 {
            for (a, p) in v[i..].iter_mut().zip(POLY) {
                *a ^= p;
            }
        }
    }
    v.split_off(bits.len())
}

fn number(out: &mut Vec<u8>, v: u32, n: u32) {
    out.extend((0..n).rev().map(|i| (v >> i & 1) as u8));
}

fn stuffed(bits: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for b in bits {
        out.push(*b);
        if let [.., a, b, c, d, e] = out[..]
            && a == b
            && b == c
            && c == d
            && d == e
        {
            out.push(1 - e);
        }
    }
    out
}

/// The arbitration field and all: the frame's bits before the CRC, and how
/// many of them arbitrate.
fn body(f: &Frame) -> (Vec<u8>, usize) {
    let mut b = vec![0];
    let rtr = u32::from(f.is_remote());
    match f.id() {
        Id::Standard(id) => {
            number(&mut b, id.as_raw().into(), 11);
            number(&mut b, rtr, 1);
        }
        Id::Extended(id) => {
            number(&mut b, id.as_raw() >> 18, 11);
            number(&mut b, 0b11, 2);
            number(&mut b, id.as_raw() & 0x3_FFFF, 18);
            number(&mut b, rtr, 1);
        }
    }
    let arbitration = b.len();
    number(&mut b, 0, 2);
    number(&mut b, f.dlc() as u32, 4);
    for d in f.data() {
        number(&mut b, u32::from(*d), 8);
    }
    (b, arbitration)
}

/// The raw bits up to the last of the CRC and its stuff bit, and the number
/// of those that arbitrate.
pub fn raw(f: &Frame) -> (Vec<u8>, usize) {
    let (mut b, arbitration) = body(f);
    // A stuff bit after the last of them does not arbitrate.
    let a = stuffed(&b[..arbitration - 1]).len() + 1;
    b.extend(crc(&b));
    (stuffed(&b), a)
}

pub enum Parsed {
    More,
    /// All of the frame up to its CRC, and whether the CRC is right.
    Whole(Frame, bool),
    StuffError,
}

/// Read raw bits from a start of frame on.
pub fn parse(raw: &[u8]) -> Parsed {
    let mut b: Vec<u8> = Vec::new();
    let mut run = 0;
    let mut last = 2;
    let mut owed = false;
    for r in raw {
        if run == 5 {
            if *r == last {
                return Parsed::StuffError;
            }
            (run, last, owed) = (1, *r, false);
            continue;
        }
        run = if *r == last { run + 1 } else { 1 };
        last = *r;
        owed = run == 5;
        b.push(*r);
    }
    let field = |from: usize, n: usize| {
        b.get(from..from + n)
            .map(|s| s.iter().fold(0u32, |v, x| v << 1 | u32::from(*x)))
    };
    let whole = || {
        let ext = field(13, 1)? == 1;
        let (id, rtr, dlc_at) = if ext {
            let id = field(1, 11)? << 18 | field(14, 18)?;
            (Id::from(ExtendedId::new(id).unwrap()), field(32, 1)?, 35)
        } else {
            let id = field(1, 11)? as u16;
            (Id::from(StandardId::new(id).unwrap()), field(12, 1)?, 15)
        };
        let dlc = field(dlc_at, 4)?.min(8) as usize;
        let n = if rtr == 1 { 0 } else { dlc };
        let data: Option<Vec<u8>> = (0..n)
            .map(|i| field(dlc_at + 4 + 8 * i, 8).map(|v| v as u8))
            .collect();
        let end = dlc_at + 4 + 8 * n;
        let sum = b.get(end..end + 15)?;
        if owed {
            return None;
        }
        let f = if rtr == 1 {
            Frame::new_remote(id, dlc)
        } else {
            Frame::new_data(id, &data?)
        };
        Some((f.unwrap(), crc(&b[..end]) == sum))
    };
    match whole() {
        Some((f, good)) => Parsed::Whole(f, good),
        None => Parsed::More,
    }
}

/// Any frame, long runs of equal bits more often than chance has them.
/// `node` is the last bit of the identifier, so that two nodes never send
/// the same one.
pub fn random(r: &mut Rng, node: u32) -> Frame {
    let fill = [0x00, 0xFF, 0x55, 0x0F, 0xF8][r.range(0, 4) as usize];
    let plain = r.range(0, 1) == 0;
    let data: Vec<u8> = (0..r.range(0, 8))
        .map(|_| if plain { fill } else { r.next() as u8 })
        .collect();
    let mask = [0, u32::MAX, r.next() as u32, r.next() as u32][r.range(0, 3) as usize];
    let id: Id = if r.range(0, 2) == 0 {
        ExtendedId::new((mask & 0x1FFF_FFFE) | node).unwrap().into()
    } else {
        // The lowest and highest seven bits all recessive is not allowed.
        let id = (mask as u16 & 0x7FE).min(0x7EE) | node as u16;
        StandardId::new(id).unwrap().into()
    };
    if r.range(0, 9) == 0 {
        Frame::new_remote(id, data.len()).unwrap()
    } else {
        Frame::new_data(id, &data).unwrap()
    }
}
