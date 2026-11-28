// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CAN framing codec (no_std, no alloc, non-blocking).
//!
//! # Frame layout (PROVISIONAL)
//!
//! Every classic CAN data frame on a Kiseki id starts with one header byte:
//!
//! ```text
//! bit 7   START  first frame of a message
//! bit 6   END    last frame of a message
//! bit 5-4 reserved, must be 0
//! bit 3-0 frame counter, +1 (mod 16) for every frame sent on this CAN id
//! ```
//!
//! Every START frame then carries a 1-byte *message sequence number*,
//! +1 (mod 256) per message sent on this CAN id:
//!
//! * `START|END` (single frame): `[hdr, mseq, data 0..=6]`, length from DLC.
//! * `START` only: `[hdr, mseq, total_len (7..=255), data 0..5]` (always 8 bytes).
//! * continuation / `END`: `[hdr, data 1..=7]`.
//!
//! # Loss and duplicate detection
//!
//! * Frame counter not `last + 1`: frames lost; the partial message is dropped
//!   and the receiver resyncs at the next START.
//! * Message sequence not `last + 1` on a START: whole messages were lost
//!   (this catches loss of any multiple of 16 frames between messages).
//! * Declared total length not matched at END: frames lost inside a message.
//! * Duplicate (dropped silently): a frame with the *same* frame counter as the
//!   previous one that is either a START with the same message sequence, or a
//!   continuation of the same message with identical bytes. A continuation
//!   that only looks like a duplicate after exactly 16 lost frames is still
//!   caught by the length check.
//! * Not detectable: loss of an exact multiple of 256 messages *and* of 16
//!   frames at the same time; upper-layer sequence numbers cover that.

/// Payload bytes per classic CAN frame.
pub const CAN_DATA: usize = 8;
/// Largest message the framing can carry.
pub const MAX_MESSAGE: usize = 255;
/// Largest message that fits a single frame.
pub const SINGLE_MAX: usize = 6;
const FIRST_DATA: usize = 5;
const CONT_DATA: usize = 7;

const START: u8 = 0x80;
const END: u8 = 0x40;
const RESERVED: u8 = 0x30;
const CTR: u8 = 0x0f;

/// A classic CAN data frame (11-bit or 29-bit id).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CanFrame {
    /// CAN identifier.
    pub id: u32,
    /// Data length (0..=8).
    pub len: u8,
    /// Data bytes (only `..len` meaningful).
    pub data: [u8; CAN_DATA],
}

impl CanFrame {
    /// Build a frame; `None` if `data` is longer than 8 bytes.
    pub fn new(id: u32, data: &[u8]) -> Option<Self> {
        let mut f = Self {
            id,
            len: u8::try_from(data.len()).ok()?,
            data: [0; CAN_DATA],
        };
        f.data.get_mut(..data.len())?.copy_from_slice(data);
        Some(f)
    }

    /// Valid data bytes.
    pub fn bytes(&self) -> &[u8] {
        let n = usize::from(self.len).min(CAN_DATA);
        self.data.get(..n).unwrap_or(&[])
    }
}

/// Error from a non-blocking frame transmit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrySendError<E> {
    /// Transmit queue full; retry later with the same frame.
    Full,
    /// Hard I/O error.
    Io(E),
}

/// Non-blocking raw CAN frame I/O (one bus endpoint), suitable for
/// interrupt/async firmware drivers. Blocking variants live in the std
/// host transports.
pub trait CanFrameIo {
    /// I/O error.
    type Error;
    /// Queue one frame for transmission without blocking.
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<Self::Error>>;
    /// Take one received frame if any is available, without blocking.
    fn try_recv_frame(&mut self) -> Result<Option<CanFrame>, Self::Error>;
}

/// Errors when splitting a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Message longer than [`MAX_MESSAGE`].
    TooLong,
}

/// Number of frames a message of `len` bytes needs.
pub const fn frames_for(len: usize) -> usize {
    if len <= SINGLE_MAX {
        1
    } else {
        // len >= 7 here, so no underflow; result <= 37.
        (len.saturating_sub(FIRST_DATA))
            .div_ceil(CONT_DATA)
            .saturating_add(1)
    }
}

/// Transmit side: owns the per-id frame counter and message sequence.
#[derive(Clone, Debug, Default)]
pub struct Fragmenter {
    id: u32,
    counter: u8,
    mseq: u8,
}

/// Iterator over the frames of one message (see [`Fragmenter::frames`]).
/// Counters were already reserved, so frames must all be sent, in order.
#[derive(Clone, Debug)]
pub struct Frames<'a> {
    id: u32,
    msg: &'a [u8],
    pos: usize,
    first: bool,
    ctr: u8,
    mseq: u8,
}

impl Iterator for Frames<'_> {
    type Item = CanFrame;
    fn next(&mut self) -> Option<CanFrame> {
        let mut f = CanFrame {
            id: self.id,
            len: 0,
            data: [0; CAN_DATA],
        };
        let ctr = self.ctr;
        let total = self.msg.len();
        let n;
        if self.first {
            self.first = false;
            if total <= SINGLE_MAX {
                f.data[0] = START | END | ctr;
                f.data[1] = self.mseq;
                n = total.saturating_add(2);
                f.data.get_mut(2..n)?.copy_from_slice(self.msg);
                self.pos = total;
            } else {
                f.data[0] = START | ctr;
                f.data[1] = self.mseq;
                f.data[2] = u8::try_from(total).ok()?;
                f.data
                    .get_mut(3..)?
                    .copy_from_slice(self.msg.get(..FIRST_DATA)?);
                n = CAN_DATA;
                self.pos = FIRST_DATA;
            }
        } else {
            let rest = self.msg.get(self.pos..)?;
            if rest.is_empty() {
                return None;
            }
            let k = rest.len().min(CONT_DATA);
            let last = k == rest.len();
            f.data[0] = ctr | if last { END } else { 0 };
            f.data.get_mut(1..=k)?.copy_from_slice(rest.get(..k)?);
            n = k.saturating_add(1);
            self.pos = self.pos.saturating_add(k);
        }
        f.len = n as u8; // n <= 8
        self.ctr = ctr.wrapping_add(1) & CTR;
        Some(f)
    }
}

impl Fragmenter {
    /// New fragmenter for CAN id `id`.
    pub const fn new(id: u32) -> Self {
        Self {
            id,
            counter: 0,
            mseq: 0,
        }
    }

    /// Frames for `msg`, reserving their counters. Use this from
    /// non-blocking code: hold the iterator (or the pending frame) and retry
    /// on [`TrySendError::Full`].
    pub fn frames<'a>(&mut self, msg: &'a [u8]) -> Result<Frames<'a>, FrameError> {
        if msg.len() > MAX_MESSAGE {
            return Err(FrameError::TooLong);
        }
        let it = Frames {
            id: self.id,
            msg,
            pos: 0,
            first: true,
            ctr: self.counter,
            mseq: self.mseq,
        };
        // frames_for <= 37, fits u8.
        let nf = frames_for(msg.len()) as u8;
        self.counter = self.counter.wrapping_add(nf) & CTR;
        self.mseq = self.mseq.wrapping_add(1);
        Ok(it)
    }

    /// Convenience: split `msg` and hand each frame to `emit`, stopping at
    /// the first error.
    pub fn split<E>(
        &mut self,
        msg: &[u8],
        mut emit: impl FnMut(&CanFrame) -> Result<(), E>,
    ) -> Result<Result<(), E>, FrameError> {
        for f in self.frames(msg)? {
            if let Err(e) = emit(&f) {
                return Ok(Err(e));
            }
        }
        Ok(Ok(()))
    }
}

/// What happened when a frame was pushed into the [`Reassembler`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Pushed {
    /// A message of this length is now complete in [`Reassembler::message`].
    pub complete: Option<usize>,
    /// Loss was detected before this frame was taken.
    pub lost: bool,
    /// The frame was a duplicate and was ignored.
    pub duplicate: bool,
    /// The frame was malformed and ignored.
    pub malformed: bool,
}

#[derive(Clone, Copy, Debug)]
struct Last {
    ctr: u8,
    start: bool,
    mseq: u8,
    frame: CanFrame,
}

/// Receive side.
#[derive(Clone, Debug)]
pub struct Reassembler {
    buf: [u8; MAX_MESSAGE],
    fill: usize,
    expect_len: usize,
    in_msg: bool,
    cur_mseq: u8,
    next_mseq: Option<u8>,
    last: Option<Last>,
    done_len: usize,
    resyncing: bool,
}

impl Default for Reassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Reassembler {
    /// New reassembler; the first START received syncs the sequence numbers.
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_MESSAGE],
            fill: 0,
            expect_len: 0,
            in_msg: false,
            cur_mseq: 0,
            next_mseq: None,
            last: None,
            done_len: 0,
            // A fresh receiver that sees a continuation first reports it as
            // (possible) loss: conservative, both ends normally start together.
            resyncing: false,
        }
    }

    /// The last completed message.
    pub fn message(&self) -> &[u8] {
        self.buf.get(..self.done_len).unwrap_or(&[])
    }

    /// Forget all state (e.g. after a link reset).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn abort(&mut self) {
        self.in_msg = false;
        self.fill = 0;
        self.resyncing = true;
    }

    /// Feed one frame.
    pub fn push(&mut self, f: &CanFrame) -> Pushed {
        let mut out = Pushed::default();
        let data = f.bytes();
        let Some((&hdr, payload)) = data.split_first() else {
            out.malformed = true;
            return out;
        };
        if hdr & RESERVED != 0 {
            out.malformed = true;
            return out;
        }
        let start = hdr & START != 0;
        let end = hdr & END != 0;
        let ctr = hdr & CTR;
        // START frames must carry the message sequence; multi-frame STARTs
        // must be full and declare a length that needs more than one frame.
        let (mseq, body) = if start {
            let Some((&ms, rest)) = payload.split_first() else {
                out.malformed = true;
                return out;
            };
            if !end {
                match rest.split_first() {
                    Some((&len, first))
                        if usize::from(len) > SINGLE_MAX && first.len() == FIRST_DATA => {}
                    _ => {
                        out.malformed = true;
                        return out;
                    }
                }
            }
            (ms, rest)
        } else {
            (self.cur_mseq, payload)
        };

        if let Some(l) = self.last {
            if l.ctr == ctr {
                let dup = if start {
                    l.start && l.mseq == mseq
                } else {
                    !l.start && l.mseq == mseq && l.frame == *f
                };
                if dup {
                    out.duplicate = true;
                    return out;
                }
                out.lost = true;
                self.abort();
            } else if (l.ctr.wrapping_add(1) & CTR) != ctr {
                out.lost = true;
                self.abort();
            }
        }
        self.last = Some(Last {
            ctr,
            start,
            mseq,
            frame: *f,
        });

        if start {
            self.resyncing = false;
            if self.in_msg {
                out.lost = true;
                self.abort();
                self.resyncing = false;
            }
            if let Some(exp) = self.next_mseq
                && exp != mseq
            {
                out.lost = true;
            }
            self.next_mseq = Some(mseq.wrapping_add(1));
            self.cur_mseq = mseq;
            if end {
                if let Some(dst) = self.buf.get_mut(..body.len()) {
                    dst.copy_from_slice(body);
                }
                self.done_len = body.len();
                out.complete = Some(body.len());
                return out;
            }
            // Validated above: body = [len, 5 data bytes].
            let Some((&len, first)) = body.split_first() else {
                out.malformed = true;
                return out;
            };
            if let Some(dst) = self.buf.get_mut(..first.len()) {
                dst.copy_from_slice(first);
            }
            self.fill = first.len();
            self.expect_len = usize::from(len);
            self.in_msg = true;
            return out;
        }
        if !self.in_msg {
            if !self.resyncing {
                out.lost = true;
                self.resyncing = true;
            }
            return out;
        }
        let new_fill = self.fill.saturating_add(body.len());
        let Some(dst) = self
            .buf
            .get_mut(self.fill..new_fill)
            .filter(|_| new_fill <= self.expect_len)
        else {
            out.lost = true;
            self.abort();
            return out;
        };
        dst.copy_from_slice(body);
        self.fill = new_fill;
        if end {
            self.in_msg = false;
            let ok = self.fill == self.expect_len;
            self.done_len = if ok { self.fill } else { self.done_len };
            self.fill = 0;
            if ok {
                out.complete = Some(self.done_len);
            } else {
                out.lost = true;
                self.resyncing = true;
            }
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn frames(fr: &mut Fragmenter, msg: &[u8]) -> Vec<CanFrame> {
        fr.frames(msg).unwrap().collect()
    }

    #[test]
    fn frame_counts() {
        assert_eq!(frames_for(0), 1);
        assert_eq!(frames_for(6), 1);
        assert_eq!(frames_for(7), 2);
        assert_eq!(frames_for(12), 2);
        assert_eq!(frames_for(13), 3);
        assert_eq!(frames_for(255), 37);
        let mut fr = Fragmenter::new(1);
        let msg = [0xA5u8; 255];
        for len in 0..=255usize {
            assert_eq!(frames(&mut fr, &msg[..len]).len(), frames_for(len));
        }
    }

    #[test]
    fn roundtrip_lengths() {
        let mut fr = Fragmenter::new(0x10);
        let mut ra = Reassembler::new();
        for len in 0..=255usize {
            let msg: [u8; 255] = core::array::from_fn(|i| (i * 7 + len) as u8);
            let mut done = None;
            for f in &frames(&mut fr, &msg[..len]) {
                let p = ra.push(f);
                assert!(!p.lost && !p.duplicate && !p.malformed, "{len} {p:?}");
                done = done.or(p.complete);
            }
            assert_eq!(done, Some(len));
            assert_eq!(ra.message(), &msg[..len]);
        }
    }

    #[test]
    fn too_long() {
        let mut fr = Fragmenter::new(0);
        assert_eq!(
            fr.split(&[0u8; 256], |_| Ok::<(), ()>(())),
            Err(FrameError::TooLong)
        );
    }

    #[test]
    fn drop_middle_then_resync() {
        let mut fr = Fragmenter::new(0);
        let mut ra = Reassembler::new();
        let a = frames(&mut fr, &[1u8; 30]);
        let b = frames(&mut fr, &[2u8; 20]);
        let mut lost = false;
        for (i, f) in a.iter().enumerate() {
            if i == 2 {
                continue;
            }
            let p = ra.push(f);
            assert!(p.complete.is_none());
            lost |= p.lost;
        }
        assert!(lost);
        let got = b.iter().fold(None, |g, f| g.or(ra.push(f).complete));
        assert_eq!(got, Some(20));
        assert_eq!(ra.message(), &[2u8; 20]);
    }

    /// A receive-FIFO overrun on a CAN controller discards the newest
    /// frames: here the END of one message and the whole single-frame
    /// message after it. The receiver reports the loss, never delivers the
    /// truncated message, and delivers the next one intact.
    #[test]
    fn fifo_overrun_loss_detected_then_resync() {
        let mut fr = Fragmenter::new(0x100);
        let mut ra = Reassembler::new();
        let a = frames(&mut fr, &[1u8; 20]);
        let b = frames(&mut fr, &[2u8; 3]);
        let c = frames(&mut fr, &[3u8; 12]);
        let mut lost = false;
        for f in &a[..a.len() - 1] {
            let p = ra.push(f);
            assert!(p.complete.is_none());
            lost |= p.lost;
        }
        assert!(!lost);
        let _ = b; // lost in the overrun
        let mut got = None;
        for f in &c {
            let p = ra.push(f);
            lost |= p.lost;
            got = got.or(p.complete);
        }
        assert!(lost);
        assert_eq!(got, Some(12));
        assert_eq!(ra.message(), &[3u8; 12]);
    }

    #[test]
    fn duplicate_ignored() {
        let mut fr = Fragmenter::new(0);
        let mut ra = Reassembler::new();
        let mut got = None;
        for f in &frames(&mut fr, &[9u8; 20]) {
            got = got.or(ra.push(f).complete);
            let p = ra.push(f);
            assert!(p.duplicate && !p.lost);
        }
        assert_eq!(got, Some(20));
    }

    /// Review finding 1a: 17 identical single-frame messages, frames 1..=15
    /// dropped. Frame 16 has the same frame counter and (before the fix) the
    /// same bytes as frame 0, and was swallowed as a duplicate.
    #[test]
    fn fifteen_lost_identical_frames_detected() {
        let mut fr = Fragmenter::new(0);
        let mut ra = Reassembler::new();
        let fs: Vec<CanFrame> = (0..17).flat_map(|_| frames(&mut fr, &[0x42])).collect();
        assert_eq!(fs[0].data[0] & CTR, fs[16].data[0] & CTR);
        let p0 = ra.push(&fs[0]);
        assert_eq!(p0.complete, Some(1));
        let p = ra.push(&fs[16]);
        assert!(p.lost, "{p:?}");
        assert!(!p.duplicate);
        assert_eq!(p.complete, Some(1)); // the surviving message is still delivered
    }

    /// Review finding 1b: 16 distinct single-frame messages lost (a multiple
    /// of 16 frames, so the frame counter looks continuous).
    #[test]
    fn sixteen_lost_messages_detected() {
        let mut fr = Fragmenter::new(0);
        let mut ra = Reassembler::new();
        let fs: Vec<CanFrame> = (0..18u8).flat_map(|i| frames(&mut fr, &[i])).collect();
        assert!(ra.push(&fs[0]).complete.is_some());
        let p = ra.push(&fs[17]);
        assert!(p.lost, "{p:?}");
        assert_eq!(ra.message(), &[17]);
    }

    /// Review finding 2: START-only frame declaring a single-frame length.
    #[test]
    fn short_declared_length_rejected() {
        let mut ra = Reassembler::new();
        for len in 0..=6u8 {
            let f = CanFrame::new(0, &[START, 0, len, 1, 2, 3, 4, 5]).unwrap();
            assert!(ra.push(&f).malformed, "len {len}");
        }
        // Short START-only frame (fewer than 5 data bytes).
        assert!(
            ra.push(&CanFrame::new(0, &[START, 0, 20, 1]).unwrap())
                .malformed
        );
        // START with no message sequence byte.
        assert!(
            ra.push(&CanFrame::new(0, &[START | END]).unwrap())
                .malformed
        );
    }

    #[test]
    fn reserved_bits_rejected() {
        let mut ra = Reassembler::new();
        assert!(ra.push(&CanFrame::new(0, &[0xF0, 1]).unwrap()).malformed);
        assert!(ra.push(&CanFrame::new(0, &[]).unwrap()).malformed);
    }
}
