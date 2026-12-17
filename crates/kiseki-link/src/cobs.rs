// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Datagram framing over a byte stream (USB CDC-ACM, UART, pty): COBS with a
//! zero delimiter and a CRC-16. Pure `no_std`, no allocation.
//!
//! A frame on the wire is
//!
//! ```text
//! 0x00  COBS(message ++ crc16_le(message))  0x00
//! ```
//!
//! * **COBS** (consistent overhead byte stuffing) removes every zero from the
//!   body, so `0x00` only ever means "frame boundary". Overhead is one byte
//!   per 254 bytes plus one.
//! * **Leading and trailing delimiter.** A receiver that joins mid-stream, or
//!   loses the tail of a frame (port reopened, buffer overrun), resynchronises
//!   at the next zero. The leading zero ends any partial frame before the next
//!   real one starts, so a truncated frame costs only itself. Empty frames
//!   (consecutive zeros) are ignored.
//! * **CRC-16/CCITT-FALSE** (poly 0x1021, init 0xFFFF) over the message,
//!   little-endian. USB already checks its packets; the CRC catches what the
//!   stream layer can break: a truncated frame glued to garbage still decodes
//!   as valid COBS, and must not reach the device as a datagram.
//!
//! The decoder buffers one encoded frame of at most `N` bytes; longer frames
//! are dropped whole and reported once as [`FrameError::Overflow`].

/// CRC length appended to every message.
pub const CRC_LEN: usize = 2;

/// Encoded size of a frame carrying a `len`-byte message, both delimiters
/// included (worst case).
pub const fn max_frame_len(len: usize) -> usize {
    decoder_capacity(len).saturating_add(2)
}

/// Decoder buffer size (`N` of [`Decoder`]) needed for messages of up to
/// `max_message` bytes: the COBS body of message + CRC, without delimiters.
pub const fn decoder_capacity(max_message: usize) -> usize {
    let body = max_message.saturating_add(CRC_LEN);
    body.saturating_add(body / 254).saturating_add(1)
}

/// CRC-16/CCITT-FALSE.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Output buffer too small for the encoded frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferTooSmall;

/// Streaming COBS encoder state writing into a slice.
struct Writer<'a> {
    out: &'a mut [u8],
    /// Next write position.
    pos: usize,
    /// Position of the pending code byte.
    code_at: usize,
    /// Current code value (1 + bytes since the code byte).
    code: u8,
}

impl Writer<'_> {
    fn put_raw(&mut self, b: u8) -> Result<(), BufferTooSmall> {
        let slot = self.out.get_mut(self.pos).ok_or(BufferTooSmall)?;
        *slot = b;
        // `pos` indexed a slice element, so it is below `usize::MAX`.
        self.pos = self.pos.saturating_add(1);
        Ok(())
    }

    fn start_block(&mut self) -> Result<(), BufferTooSmall> {
        self.code_at = self.pos;
        self.code = 1;
        self.put_raw(0)
    }

    fn end_block(&mut self) {
        if let Some(c) = self.out.get_mut(self.code_at) {
            *c = self.code;
        }
    }

    fn push(&mut self, b: u8) -> Result<(), BufferTooSmall> {
        if b == 0 {
            self.end_block();
            return self.start_block();
        }
        self.put_raw(b)?;
        // `code` is reset to 1 whenever it reaches 0xFF, so this never
        // saturates.
        self.code = self.code.saturating_add(1);
        if self.code == 0xFF {
            self.end_block();
            self.start_block()?;
        }
        Ok(())
    }
}

/// Encode `msg` as one complete frame (delimiters included) into `out`;
/// returns the frame length. `out` needs [`max_frame_len`]`(msg.len())`
/// bytes in the worst case.
pub fn encode(msg: &[u8], out: &mut [u8]) -> Result<usize, BufferTooSmall> {
    let crc = crc16(msg).to_le_bytes();
    let mut w = Writer {
        out,
        pos: 0,
        code_at: 0,
        code: 1,
    };
    w.put_raw(0)?;
    w.start_block()?;
    for &b in msg.iter().chain(crc.iter()) {
        w.push(b)?;
    }
    // A block that a full 254-byte run just opened needs no trailing code
    // byte when nothing follows, but keeping it is valid COBS (it decodes
    // as an empty final block) and keeps the encoder simple.
    w.end_block();
    w.put_raw(0)?;
    Ok(w.pos)
}

/// Errors reported by [`Decoder::push`] for a dropped frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FrameError {
    /// Frame longer than the decoder buffer, or message longer than the
    /// decoder's maximum.
    Overflow,
    /// Not valid COBS, or shorter than the CRC.
    Malformed,
    /// CRC mismatch.
    Crc,
}

/// Decode a COBS body (no delimiters, no zeros) in place; returns the
/// decoded length.
fn cobs_decode_in_place(buf: &mut [u8]) -> Result<usize, FrameError> {
    let mut r = 0usize;
    let mut w = 0usize;
    let len = buf.len();
    while r < len {
        let code = *buf.get(r).ok_or(FrameError::Malformed)?;
        // A zero code byte is not COBS (zeros only delimit).
        let run = usize::from(code)
            .checked_sub(1)
            .ok_or(FrameError::Malformed)?;
        let start = r.checked_add(1).ok_or(FrameError::Malformed)?;
        let end = start
            .checked_add(run)
            .filter(|&e| e <= len)
            .ok_or(FrameError::Malformed)?;
        // w < start always, so the copy moves bytes left and stays in bounds.
        buf.copy_within(start..end, w);
        r = end;
        w = w.checked_add(run).ok_or(FrameError::Malformed)?;
        if code != 0xFF && r < len {
            *buf.get_mut(w).ok_or(FrameError::Malformed)? = 0;
            w = w.checked_add(1).ok_or(FrameError::Malformed)?;
        }
    }
    Ok(w)
}

/// Streaming frame decoder with an `N`-byte buffer (at least
/// [`decoder_capacity`]`(max)`). Delivers only messages of at most `max`
/// bytes; the buffer's worst-case slack never lets a longer one through.
#[derive(Debug)]
pub struct Decoder<const N: usize> {
    buf: [u8; N],
    len: usize,
    overflow: bool,
    /// Dropping bytes up to the next delimiter
    /// ([`Decoder::skip_to_delimiter`]).
    skip: bool,
    max: usize,
}

impl<const N: usize> Decoder<N> {
    /// New decoder delivering messages of at most `max` bytes, waiting for
    /// the first delimiter-terminated frame.
    pub const fn new(max: usize) -> Self {
        Self {
            buf: [0; N],
            len: 0,
            overflow: false,
            skip: false,
            max,
        }
    }

    /// Largest message delivered.
    pub const fn max_message(&self) -> usize {
        self.max
    }

    /// A partial frame is buffered (bytes since the last delimiter).
    pub const fn partial(&self) -> bool {
        self.len != 0 || self.overflow || self.skip
    }

    /// Drop any partial frame.
    pub fn reset(&mut self) {
        self.len = 0;
        self.overflow = false;
        self.skip = false;
    }

    /// Drop any partial frame and every byte up to the next delimiter,
    /// reporting nothing: the stream lost bytes here (a receive ring that
    /// overran), so what follows until then is the tail of a frame whose
    /// start is gone.
    pub fn skip_to_delimiter(&mut self) {
        self.len = 0;
        self.overflow = false;
        self.skip = true;
    }

    /// Feed one byte. At a delimiter that ends a non-empty frame, returns the
    /// decoded message (CRC stripped) or why the frame was dropped. The
    /// message borrows the decoder until the next call.
    pub fn push(&mut self, byte: u8) -> Option<Result<&[u8], FrameError>> {
        if self.skip {
            self.skip = byte != 0;
            return None;
        }
        if byte != 0 {
            if self.overflow {
                return None;
            }
            match self.buf.get_mut(self.len) {
                Some(slot) => {
                    *slot = byte;
                    // `len` indexed the buffer, so it is below `usize::MAX`.
                    self.len = self.len.saturating_add(1);
                }
                None => {
                    self.overflow = true;
                    self.len = 0;
                }
            }
            return None;
        }
        if self.overflow {
            self.overflow = false;
            return Some(Err(FrameError::Overflow));
        }
        let len = core::mem::take(&mut self.len);
        if len == 0 {
            return None;
        }
        let max = self.max;
        let body = self.buf.get_mut(..len)?;
        Some(Self::finish(body, max))
    }

    fn finish(body: &mut [u8], max: usize) -> Result<&[u8], FrameError> {
        let n = cobs_decode_in_place(body)?;
        let msg_len = n.checked_sub(CRC_LEN).ok_or(FrameError::Malformed)?;
        let (msg, crc) = body
            .get(..n)
            .ok_or(FrameError::Malformed)?
            .split_at(msg_len);
        let want = u16::from_le_bytes([
            *crc.first().ok_or(FrameError::Malformed)?,
            *crc.get(1).ok_or(FrameError::Malformed)?,
        ]);
        if crc16(msg) != want {
            return Err(FrameError::Crc);
        }
        if msg.len() > max {
            return Err(FrameError::Overflow);
        }
        Ok(msg)
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    extern crate std;
    use std::vec;
    use std::vec::Vec;

    const MAX: usize = 600;
    type Dec = Decoder<{ decoder_capacity(MAX) }>;

    fn enc(msg: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; max_frame_len(msg.len())];
        let n = encode(msg, &mut out).unwrap();
        out.truncate(n);
        out
    }

    /// Feed bytes; collect decoded messages and errors.
    fn feed(d: &mut Dec, bytes: &[u8]) -> (Vec<Vec<u8>>, Vec<FrameError>) {
        let (mut ok, mut err) = (Vec::new(), Vec::new());
        for &b in bytes {
            match d.push(b) {
                Some(Ok(m)) => ok.push(m.to_vec()),
                Some(Err(e)) => err.push(e),
                None => {}
            }
        }
        (ok, err)
    }

    #[test]
    fn crc_check_value() {
        assert_eq!(crc16(b"123456789"), 0x29B1);
    }

    #[test]
    fn known_vectors() {
        // Body of the empty message is just its CRC (0xFFFF for no data).
        assert_eq!(enc(&[]), [0, 3, 0xFF, 0xFF, 0]);
        let f = enc(&[0]);
        assert_eq!(f.first(), Some(&0));
        assert_eq!(f.last(), Some(&0));
        assert!(!f[1..f.len() - 1].contains(&0));
    }

    /// After lost bytes the tail of a frame up to its delimiter is dropped
    /// silently, the frame in progress too, and the next frame decodes.
    #[test]
    fn skip_to_delimiter_drops_the_tail_silently() {
        let mut d = Dec::new(MAX);
        let a = enc(b"first");
        // Half of a frame, then bytes lost: skip.
        let _ = feed(&mut d, &a[..4]);
        d.skip_to_delimiter();
        assert!(d.partial());
        // The tail of another frame (no leading delimiter), then a whole one.
        let b = enc(b"second");
        let mut s = b[3..].to_vec();
        s.extend_from_slice(&enc(b"third"));
        let (ok, err) = feed(&mut d, &s);
        assert_eq!(ok, vec![b"third".to_vec()]);
        assert!(err.is_empty());
        // Skipping when the next byte is a delimiter costs nothing.
        d.skip_to_delimiter();
        assert_eq!(feed(&mut d, &enc(b"x")).0, vec![b"x".to_vec()]);
        d.reset();
        assert!(!d.partial());
    }

    #[test]
    fn empty_frames_ignored_and_empty_message_ok() {
        let mut d = Dec::new(MAX);
        let (ok, err) = feed(&mut d, &[0, 0, 0]);
        assert!(ok.is_empty() && err.is_empty());
        let (ok, _) = feed(&mut d, &enc(&[]));
        assert_eq!(ok, vec![Vec::<u8>::new()]);
    }

    #[test]
    fn max_size_fits_and_one_more_overflows() {
        let msg = vec![0x55u8; MAX];
        let f = enc(&msg);
        assert!(f.len() <= max_frame_len(MAX));
        let mut d = Dec::new(MAX);
        assert_eq!(feed(&mut d, &f).0, vec![msg]);
        // Non-zero bytes make COBS grow by one byte per 254: a message just
        // above MAX overflows the buffer, is reported once, and the decoder
        // recovers.
        let big = enc(&vec![0x55u8; MAX + 254]);
        let (ok, err) = feed(&mut d, &big);
        assert!(ok.is_empty());
        assert_eq!(err, vec![FrameError::Overflow]);
        assert_eq!(feed(&mut d, &enc(b"ok")).0, vec![b"ok".to_vec()]);
    }

    #[test]
    fn exact_max_is_enforced_despite_buffer_slack() {
        // decoder_capacity leaves room for COBS worst-case overhead; with a
        // zero at least every 254 bytes the overhead is one byte, so MAX + 1
        // bytes still fit the buffer.
        let mut d = Dec::new(MAX);
        let over: Vec<u8> = (0..MAX + 1)
            .map(|i| if i % 100 == 0 { 0 } else { 0x55 })
            .collect();
        assert!(enc(&over).len() - 2 <= decoder_capacity(MAX));
        let (ok, err) = feed(&mut d, &enc(&over));
        assert!(ok.is_empty());
        assert_eq!(err, vec![FrameError::Overflow]);
        assert_eq!(d.max_message(), MAX);
    }

    #[test]
    fn encode_reports_small_buffer() {
        let mut out = [0u8; 4];
        assert_eq!(encode(&[1, 2, 3], &mut out), Err(BufferTooSmall));
    }

    #[test]
    fn corrupted_byte_is_crc_error() {
        let mut f = enc(b"hello world");
        f[4] ^= 0x01;
        let mut d = Dec::new(MAX);
        let (ok, err) = feed(&mut d, &f);
        assert!(ok.is_empty());
        assert_eq!(err.len(), 1);
    }

    proptest! {
        #[test]
        fn round_trip(msgs in proptest::collection::vec(
            proptest::collection::vec(any::<u8>(), 0..=MAX), 1..5)) {
            let mut stream = Vec::new();
            for m in &msgs {
                let f = enc(m);
                prop_assert!(f.len() <= max_frame_len(m.len()));
                prop_assert!(!f[1..f.len() - 1].contains(&0));
                stream.extend(f);
            }
            let mut d = Dec::new(MAX);
            let (ok, err) = feed(&mut d, &stream);
            prop_assert!(err.is_empty());
            prop_assert_eq!(ok, msgs);
        }

        #[test]
        fn resync_after_garbage(garbage in proptest::collection::vec(any::<u8>(), 0..300),
                                msg in proptest::collection::vec(any::<u8>(), 0..200)) {
            let mut stream = garbage;
            stream.extend(enc(&msg));
            let mut d = Dec::new(MAX);
            let (ok, _) = feed(&mut d, &stream);
            // Garbage may by chance form a valid frame (CRC-16 makes that
            // rare); the real message is always the last one decoded.
            prop_assert_eq!(ok.last(), Some(&msg));
        }

        #[test]
        fn truncated_frame_costs_only_itself(
            a in proptest::collection::vec(any::<u8>(), 1..200),
            b in proptest::collection::vec(any::<u8>(), 0..200),
            cut in any::<prop::sample::Index>()) {
            let fa = enc(&a);
            // Drop the tail of frame a (at least its closing delimiter).
            let keep = cut.index(fa.len() - 1);
            let mut stream = fa[..keep].to_vec();
            stream.extend(enc(&b));
            let mut d = Dec::new(MAX);
            let (ok, _) = feed(&mut d, &stream);
            prop_assert_eq!(ok.last(), Some(&b));
            prop_assert!(!ok.contains(&a) || a == b);
        }

        #[test]
        fn decoder_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..2000)) {
            let mut d = Decoder::<64>::new(64);
            let _ = feed_any(&mut d, &bytes);
        }
    }

    fn feed_any<const N: usize>(d: &mut Decoder<N>, bytes: &[u8]) -> usize {
        bytes
            .iter()
            .filter(|&&b| matches!(d.push(b), Some(Ok(_))))
            .count()
    }
}
