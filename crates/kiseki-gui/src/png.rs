// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PNG of an RGB frame (the preview's picture and the golden images),
//! and the reading back of the PNGs written here (8-bit RGB, no
//! interlace, filter 0 on every row).
#![forbid(unsafe_code)]

use std::io::{Read, Write};

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// Encode 8-bit RGB rows as a PNG. `fast` trades size for time (the
/// preview); otherwise the best compression (stored golden images).
pub fn encode(width: u32, height: u32, rgb: &[u8], fast: bool) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgb.len() + height as usize);
    let row = width as usize * 3;
    for y in 0..height as usize {
        raw.push(0);
        raw.extend_from_slice(&rgb[y * row..(y + 1) * row]);
    }
    let level = if fast {
        flate2::Compression::fast()
    } else {
        flate2::Compression::best()
    };
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), level);
    // Writing to a Vec cannot fail.
    let _ = z.write_all(&raw);
    let data = z.finish().unwrap_or_default();

    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(&SIGNATURE);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &data);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut c = Crc::new();
    c.update(kind);
    c.update(data);
    out.extend_from_slice(&c.finish().to_be_bytes());
}

/// Read a PNG written by [`encode`]: `(width, height, rgb)`.
pub fn decode(png: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if png.len() < 8 || png[..8] != SIGNATURE {
        return Err("not a PNG".into());
    }
    let mut at = 8;
    let (mut w, mut h) = (0u32, 0u32);
    let mut idat = Vec::new();
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) as usize;
        let kind = &png[at + 4..at + 8];
        let end = at + 8 + len;
        if end + 4 > png.len() {
            return Err("truncated chunk".into());
        }
        let data = &png[at + 8..end];
        match kind {
            b"IHDR" => {
                if data.len() != 13 || data[8..13] != [8, 2, 0, 0, 0] {
                    return Err("only 8-bit RGB without interlace is read".into());
                }
                w = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                h = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        at = end + 4;
    }
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&idat[..])
        .read_to_end(&mut raw)
        .map_err(|e| format!("inflate: {e}"))?;
    let row = w as usize * 3;
    if raw.len() != h as usize * (row + 1) {
        return Err("wrong data length".into());
    }
    let mut rgb = Vec::with_capacity(h as usize * row);
    for y in 0..h as usize {
        let r = &raw[y * (row + 1)..(y + 1) * (row + 1)];
        if r[0] != 0 {
            return Err("only filter 0 is read".into());
        }
        rgb.extend_from_slice(&r[1..]);
    }
    Ok((w, h, rgb))
}

/// CRC-32 (ISO-HDLC) of the PNG chunks.
struct Crc(u32);

impl Crc {
    fn new() -> Crc {
        Crc(0xffff_ffff)
    }
    fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u32;
            for _ in 0..8 {
                let mask = (self.0 & 1).wrapping_neg();
                self.0 = (self.0 >> 1) ^ (0xedb8_8320 & mask);
            }
        }
    }
    fn finish(&self) -> u32 {
        !self.0
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn crc_of_iend_is_the_known_one() {
        let mut c = Crc::new();
        c.update(b"IEND");
        assert_eq!(c.finish(), 0xae42_6082);
    }

    #[test]
    fn round_trip() {
        let rgb: Vec<u8> = (0..3 * 5 * 4).map(|i| (i * 7) as u8).collect();
        for fast in [true, false] {
            let png = encode(5, 4, &rgb, fast);
            assert_eq!(decode(&png).unwrap(), (5, 4, rgb.clone()));
        }
    }
}
