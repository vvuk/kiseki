// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Katapult's flash protocol, frames only: no I/O, no time.
//!
//! Written from the interface facts in `docs/katapult-interface.md` ("Flash
//! protocol", the user-provided frame and CRC description, "NACK and
//! resynchronisation"); no Katapult code was read.
//!
//! A frame is `01 88`, a command (host to device) or reply type (device to
//! host), N = the number of 32-bit payload words, the payload (4N bytes,
//! words little endian), the CRC-16/MCRF4XX of command, N and payload (low
//! byte first), `99 03`. 8 + 4N bytes, 8..=128, so N <= 30. Both
//! directions use the same layout, so the same [`Scanner`] parses the
//! bootloader's replies here and the host's commands in the simulated
//! bootloader.

/// First start byte.
pub const START0: u8 = 0x01;
/// Second start byte.
pub const START1: u8 = 0x88;
/// First end byte.
pub const END0: u8 = 0x99;
/// Second end byte.
pub const END1: u8 = 0x03;
/// Shortest frame (no payload).
pub const MIN_FRAME: usize = 8;
/// Longest frame.
pub const MAX_FRAME: usize = 128;
/// Most payload words in a frame.
pub const MAX_WORDS: usize = (MAX_FRAME - MIN_FRAME) / 4;

/// CONNECT: start a session; the reply carries the bootloader's facts.
pub const CONNECT: u8 = 0x11;
/// SEND_BLOCK: address + one block.
pub const SEND_BLOCK: u8 = 0x12;
/// EOF: flush buffered data; the reply carries the pages written.
pub const EOF: u8 = 0x13;
/// REQUEST_BLOCK: read one block back.
pub const REQUEST_BLOCK: u8 = 0x14;
/// COMPLETE: reply, then reset into the application.
pub const COMPLETE: u8 = 0x15;
/// GET_CANBUS_ID: the node's 6-byte UUID (CAN; not used over USB).
pub const GET_CANBUS_ID: u8 = 0x16;
/// Reply: acknowledged (payload word 0 = the command, then its results).
pub const ACK: u8 = 0xA0;
/// Reply: the command was not received well formed; resend.
pub const NACK: u8 = 0xF1;
/// Reply: the command failed.
pub const ERROR: u8 = 0xF2;
/// Reply: busy, try again (in `protocol.md`, not in the user's list; D1).
pub const BUSY: u8 = 0xF3;

/// CRC-16/MCRF4XX: reflected polynomial 0x1021 (0x8408), init 0xFFFF, no
/// final xor.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x8408
            } else {
                crc >> 1
            };
        }
    }
    crc
}

/// A decoded frame: command or reply type, and the payload bytes (a
/// multiple of 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Command (host to device) or reply type (device to host).
    pub kind: u8,
    /// Payload, 4N bytes.
    pub payload: Vec<u8>,
}

/// Encode a frame. `None` when the payload is not whole words or longer
/// than [`MAX_WORDS`] words (the client never sends such a frame).
pub fn encode(kind: u8, payload: &[u8]) -> Option<Vec<u8>> {
    if !payload.len().is_multiple_of(4) || payload.len() / 4 > MAX_WORDS {
        return None;
    }
    let n = u8::try_from(payload.len() / 4).ok()?;
    let mut f = Vec::with_capacity(MIN_FRAME + payload.len());
    f.extend_from_slice(&[START0, START1, kind, n]);
    f.extend_from_slice(payload);
    let crc = crc16(&f[2..]);
    f.extend_from_slice(&crc.to_le_bytes());
    f.extend_from_slice(&[END0, END1]);
    Some(f)
}

/// What the scanner found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scan {
    /// A well-formed frame.
    Frame(Frame),
    /// A frame start whose frame was bad (start, length, CRC or end): the
    /// scanner dropped its first byte and resynchronises at the next `0x01`.
    Bad,
}

/// Byte-stream frame scanner with Katapult's resynchronisation: wait for
/// `0x01`; check `0x88`, the length (8..=128), the end bytes and the CRC;
/// on any failure drop the start byte and look again from the next `0x01`.
/// A frame whose (possibly corrupted) length asks for more bytes than have
/// arrived waits for them, as the bootloader does.
#[derive(Clone, Debug, Default)]
pub struct Scanner {
    buf: std::collections::VecDeque<u8>,
    discard: bool,
}

impl Scanner {
    /// An empty scanner.
    pub fn new() -> Self {
        Self::default()
    }

    /// A scanner that, after a bad frame whose length's bytes have all
    /// arrived, discards all of them instead of rescanning them (the other
    /// reading of the user's "drop bytes up to the next 0x01"; which one
    /// Katapult does is not confirmed). For the simulated bootloader.
    pub fn discarding() -> Self {
        Scanner {
            buf: std::collections::VecDeque::new(),
            discard: true,
        }
    }

    /// Take in received bytes.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend(bytes);
    }

    /// Bytes held (an incomplete frame, or noise before a `0x01`).
    pub fn pending(&self) -> usize {
        self.buf.len()
    }

    /// Forget everything held.
    pub fn clear(&mut self) {
        self.buf.clear();
    }

    /// The next frame or bad frame, `None` when more bytes are needed.
    pub fn next_frame(&mut self) -> Option<Scan> {
        // Drop noise before a start byte.
        while self.buf.front().is_some_and(|&b| b != START0) {
            self.buf.pop_front();
        }
        if self.buf.len() < 2 {
            return None;
        }
        if self.buf[1] != START1 {
            self.buf.pop_front();
            return Some(Scan::Bad);
        }
        if self.buf.len() < 4 {
            return None;
        }
        let len = MIN_FRAME + 4 * usize::from(self.buf[3]);
        if len > MAX_FRAME {
            self.buf.pop_front();
            return Some(Scan::Bad);
        }
        if self.buf.len() < len {
            return None;
        }
        let f: Vec<u8> = self.buf.iter().take(len).copied().collect();
        let crc = u16::from_le_bytes([f[len - 4], f[len - 3]]);
        if f[len - 2] != END0 || f[len - 1] != END1 || crc16(&f[2..len - 4]) != crc {
            if self.discard {
                self.buf.drain(..len);
            } else {
                self.buf.pop_front();
            }
            return Some(Scan::Bad);
        }
        self.buf.drain(..len);
        Some(Scan::Frame(Frame {
            kind: f[2],
            payload: f[4..len - 4].to_vec(),
        }))
    }
}

/// Little-endian word `i` of a payload.
pub fn word(p: &[u8], i: usize) -> Option<u32> {
    let s = p.get(i * 4..i * 4 + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The bootloader's facts from CONNECT's reply (after the command echo):
/// protocol version (the low 3 bytes), application start address, block
/// size, then the MCU type string, a NUL, the software version string. The
/// layout is an unconfirmed assumption (open question 2): its positions are
/// in [`super::assumed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectInfo {
    /// Protocol version (low 3 bytes of the word).
    pub protocol: u32,
    /// Where the application starts.
    pub app_start: u32,
    /// Block size in bytes.
    pub block_size: u32,
    /// The MCU type string.
    pub mcu: String,
    /// The software version string.
    pub version: String,
}

impl ConnectInfo {
    /// Parse CONNECT's results (the ACK payload after the echo word).
    pub fn parse(r: &[u8]) -> Result<ConnectInfo, String> {
        use super::assumed as a;
        let short = || "CONNECT reply shorter than three words".to_string();
        let protocol = word(r, a::CONNECT_PROTOCOL_WORD).ok_or_else(short)? & 0x00FF_FFFF;
        let app_start = word(r, a::CONNECT_APP_START_WORD).ok_or_else(short)?;
        let block_size = word(r, a::CONNECT_BLOCK_SIZE_WORD).ok_or_else(short)?;
        let rest = r.get(a::CONNECT_STRINGS_AT..).unwrap_or_default();
        let text = |b: &[u8]| {
            String::from_utf8_lossy(b)
                .trim_end_matches('\0')
                .to_string()
        };
        let (mcu, version) = match rest.iter().position(|&b| b == 0) {
            Some(i) => (text(&rest[..i]), text(&rest[i + 1..])),
            None => (text(rest), String::new()),
        };
        Ok(ConnectInfo {
            protocol,
            app_start,
            block_size,
            mcu,
            version,
        })
    }

    /// Encode (the simulated bootloader's reply results), padded to words.
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&(self.protocol & 0x00FF_FFFF).to_le_bytes());
        v.extend_from_slice(&self.app_start.to_le_bytes());
        v.extend_from_slice(&self.block_size.to_le_bytes());
        v.extend_from_slice(self.mcu.as_bytes());
        v.push(0);
        v.extend_from_slice(self.version.as_bytes());
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    #[test]
    fn crc_check_value_and_not_the_wrong_variants() {
        let c = crc16(b"123456789");
        assert_eq!(c, 0x6F91);
        assert_ne!(c, 0x29B1, "CCITT-FALSE");
        assert_ne!(c, 0x906E, "X.25");
        assert_eq!(crc16(&[0x15, 0x00]), 0x1B91);
    }

    #[test]
    fn example_frames() {
        assert_eq!(
            encode(COMPLETE, &[]).unwrap(),
            hex("01 88 15 00 91 1B 99 03")
        );
        assert_eq!(encode(NACK, &[]).unwrap(), hex("01 88 f1 00 68 95 99 03"));
        assert_eq!(encode(ERROR, &[]).unwrap(), hex("01 88 f2 00 00 bf 99 03"));
        for f in ["01 88 15 00 91 1B 99 03", "01 88 f1 00 68 95 99 03"] {
            let mut s = Scanner::new();
            s.push(&hex(f));
            assert!(matches!(s.next_frame(), Some(Scan::Frame(_))));
            assert_eq!(s.pending(), 0);
        }
    }

    #[test]
    fn encode_limits() {
        assert!(encode(SEND_BLOCK, &[0; 3]).is_none());
        assert_eq!(encode(SEND_BLOCK, &[0; 120]).unwrap().len(), MAX_FRAME);
        assert!(encode(SEND_BLOCK, &[0; 124]).is_none());
    }

    #[test]
    fn scanner_resynchronises_after_noise_and_bad_frames() {
        let good = encode(ACK, &[0x12, 0, 0, 0, 0, 0x20, 0, 8]).unwrap();
        let mut bad_crc = good.clone();
        bad_crc[5] ^= 1;
        let mut bad_end = good.clone();
        *bad_end.last_mut().unwrap() = 0;
        let mut s = Scanner::new();
        s.push(&[0xAA, 0x01, 0x02]);
        s.push(&bad_crc);
        s.push(&bad_end);
        s.push(&good);
        let mut frames = 0;
        let mut bad = 0;
        while let Some(x) = s.next_frame() {
            match x {
                Scan::Frame(f) => {
                    assert_eq!(f.kind, ACK);
                    assert_eq!(word(&f.payload, 0), Some(0x12));
                    frames += 1;
                }
                Scan::Bad => bad += 1,
            }
        }
        assert_eq!(frames, 1);
        assert!(bad >= 3);
        assert_eq!(s.pending(), 0);
    }

    #[test]
    fn a_too_long_length_waits_then_finds_the_frame_inside() {
        let good = encode(COMPLETE, &[]).unwrap();
        let mut s = Scanner::new();
        // corrupted length: 30 words = 128 bytes awaited
        s.push(&[0x01, 0x88, 0x15, 30]);
        s.push(&good);
        assert_eq!(s.next_frame(), None, "waits for 128 bytes");
        s.push(&[0u8; 120]);
        assert_eq!(s.next_frame(), Some(Scan::Bad));
        assert!(matches!(s.next_frame(), Some(Scan::Frame(f)) if f.kind == COMPLETE));
        // length over the limit: bad at once
        let mut s = Scanner::new();
        s.push(&[0x01, 0x88, 0x15, 31]);
        assert_eq!(s.next_frame(), Some(Scan::Bad));
    }

    #[test]
    fn connect_info_round_trip() {
        let c = ConnectInfo {
            protocol: 0x0001_0000,
            app_start: 0x0800_2000,
            block_size: 64,
            mcu: "stm32g0b1xx".into(),
            version: "v0.0.1".into(),
        };
        assert_eq!(ConnectInfo::parse(&c.encode()).unwrap(), c);
        assert!(ConnectInfo::parse(&[0; 8]).is_err());
    }
}
