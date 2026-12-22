// SPDX-License-Identifier: MIT OR Apache-2.0

//! Frames to raw bus bits and back: stuffing, CRC-15, field layout. *Raw*
//! bits are the bits on the wire, stuff bits included. A set bit is
//! recessive.

use crate::{BusError, Frame};
use embedded_can::{ExtendedId, Id, StandardId};

const CRC_BITS: u16 = 15;
/// Frame bits before the data, without stuffing.
const HEADER_STD: u16 = 19;
const HEADER_EXT: u16 = 39;

/// CRC-15/CAN, one bit.
fn crc_step(crc: u16, bit: bool) -> u16 {
    let feedback = (crc >> 14 & 1 != 0) != bit;
    let shifted = crc << 1 & 0x7FFF;
    if feedback { shifted ^ 0x4599 } else { shifted }
}

/// The stuffing rule: after five equal bits comes their opposite.
#[derive(Clone, Copy)]
struct Stuff {
    last: bool,
    run: u8,
}

impl Stuff {
    /// Before a start of frame.
    const START: Self = Self { last: true, run: 0 };

    /// The stuff bit due now, before any other bit.
    fn due(self) -> Option<bool> {
        (self.run == 5).then_some(!self.last)
    }

    fn push(&mut self, bit: bool) {
        if bit == self.last {
            self.run += 1;
        } else {
            *self = Self { last: bit, run: 1 };
        }
    }
}

/// A frame as the transmitter's words: the raw bits from the start of frame
/// to the CRC delimiter, first bit in the highest bit of the first word,
/// recessive after that.
///
/// Encoding takes some thousands of cycles, so it is done before a frame is
/// handed to [`Node::enqueue`](crate::Node::enqueue), outside any critical
/// section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoded {
    words: [u32; Self::WORDS],
    /// Raw bits up to and including the CRC delimiter.
    len: u8,
    /// Raw bits up to and including the last bit of the arbitration field.
    arbitration: u8,
    /// The arbitration field as a number: the lower wins on the bus.
    key: u32,
}

impl Encoded {
    /// The longest frame is 148 raw bits; its acknowledge slot, an error flag
    /// and a recessive bit are 8 more.
    pub(crate) const WORDS: usize = 5;

    /// Encode a frame.
    pub fn new(frame: &Frame) -> Self {
        let mut w = Writer {
            out: Self {
                words: [u32::MAX; Self::WORDS],
                len: 0,
                arbitration: 0,
                key: 0,
            },
            crc: 0,
            stuff: Stuff::START,
        };
        let rtr = u32::from(frame.is_remote());
        w.bits(0, 1);
        let key = match frame.id() {
            Id::Standard(id) => u32::from(id.as_raw()) << 21 | rtr << 20,
            Id::Extended(id) => {
                let id = id.as_raw();
                (id >> 18) << 21 | 0b11 << 19 | (id & 0x3_FFFF) << 1 | rtr
            }
        };
        w.out.key = key;
        match frame.id() {
            Id::Standard(_) => w.bits(key >> 20, 12),
            Id::Extended(_) => w.bits(key, 32),
        }
        w.out.arbitration = w.out.len;
        // Dominant: IDE and r0 of a standard frame, r1 and r0 of an extended.
        w.bits(0, 2);
        w.bits(frame.dlc() as u32, 4);
        for b in frame.data() {
            w.bits(u32::from(*b), 8);
        }
        w.bits(u32::from(w.crc), u32::from(CRC_BITS));
        if let Some(b) = w.stuff.due() {
            w.raw(b);
        }
        // The CRC delimiter.
        w.raw(true);
        w.out
    }

    pub(crate) fn key(&self) -> u32 {
        self.key
    }

    /// Raw bits up to and including the CRC delimiter.
    pub(crate) fn len(&self) -> u8 {
        self.len
    }

    /// Raw bit `n`, counted from the start of frame.
    pub(crate) fn bit(&self, n: u8) -> bool {
        self.words
            .get(usize::from(n / 32))
            .is_none_or(|w| w << (n % 32) >> 31 != 0)
    }

    pub(crate) fn in_arbitration(&self, n: u8) -> bool {
        n < self.arbitration
    }

    /// The words to send. With `flag`, six dominant bits follow the
    /// acknowledge slot: the transmitter stops at an acknowledge, so they
    /// go out only when there was none, as the error flag at the place the
    /// standard gives it.
    pub(crate) fn words(&self, flag: bool) -> impl Iterator<Item = u32> {
        let end = self.len + 7;
        let mut words = self.words;
        if flag {
            for n in self.len + 1..end {
                clear(&mut words, n);
            }
        }
        // At least one recessive bit after the flag: when the words run out
        // the transmitter stalls, and the bus stays as the last bit left it.
        words.into_iter().take(usize::from((end + 1).div_ceil(32)))
    }
}

fn clear(words: &mut [u32; Encoded::WORDS], n: u8) {
    if let Some(w) = words.get_mut(usize::from(n / 32)) {
        *w &= !(1 << (31 - n % 32));
    }
}

struct Writer {
    out: Encoded,
    crc: u16,
    stuff: Stuff,
}

impl Writer {
    fn raw(&mut self, bit: bool) {
        if !bit {
            clear(&mut self.out.words, self.out.len);
        }
        self.out.len += 1;
        self.stuff.push(bit);
    }

    /// The lowest `n` bits of `v`, highest first, stuffed.
    fn bits(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            if let Some(b) = self.stuff.due() {
                self.raw(b);
            }
            let bit = v >> i & 1 != 0;
            self.crc = crc_step(self.crc, bit);
            self.raw(bit);
        }
    }
}

/// What a raw bit meant to the [`Decoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    None,
    /// The start of a frame.
    Start,
    /// The last bit before the CRC: [`Decoder::tail`] is known.
    CrcDue,
    /// The acknowledge slot, `true` when nobody acknowledged.
    Ack(bool),
    /// The frame counts: for a receiver from the last bit but one of the end
    /// of frame, for its transmitter from the last.
    End,
    Error(BusError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Until the bus is free: after start-up, an error or an overload.
    Wait,
    Idle,
    /// Start of frame to CRC.
    Body,
    CrcDelimiter,
    Ack,
    /// The acknowledge delimiter and the 7 bits of the end of frame: bits
    /// seen, and whether the frame counts already.
    Trailer(u8, bool),
    /// Intermission, bits seen.
    Intermission(u8),
}

/// A receiver's view of the bus, one raw bit at a time.
pub(crate) struct Decoder {
    state: State,
    /// Equal bits up to now, of each level; one of them is 0.
    recessive: u8,
    dominant: u8,
    stuff: Stuff,
    crc: u16,
    /// Frame bits so far, stuff bits not counted.
    n: u16,
    /// Frame bits before the CRC, as far as known: the least there can be
    /// until the length field has been read.
    body: u16,
    id: u32,
    extended: bool,
    remote: bool,
    dlc: u8,
    data: [u8; 8],
}

impl Decoder {
    pub(crate) const fn new() -> Self {
        Self {
            state: State::Wait,
            recessive: 0,
            dominant: 0,
            stuff: Stuff::START,
            crc: 0,
            n: 0,
            body: HEADER_STD,
            id: 0,
            extended: false,
            remote: false,
            dlc: 0,
            data: [0; 8],
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.state == State::Idle
    }

    /// Recessive bits since the last dominant one, up to 255.
    pub(crate) fn recessive_run(&self) -> u8 {
        self.recessive
    }

    /// Dominant bits since the last recessive one, up to 255.
    pub(crate) fn dominant_run(&self) -> u8 {
        self.dominant
    }

    /// Give up the frame and wait for a free bus.
    pub(crate) fn abort(&mut self) {
        self.state = State::Wait;
    }

    /// Bits were lost: nothing is known about the bus.
    pub(crate) fn lost(&mut self) {
        self.abort();
        self.recessive = 0;
        self.dominant = 0;
    }

    /// The least number of raw bits from here to the last but one bit of
    /// the end of frame, until which every receiver can still reject it.
    pub(crate) fn bits_left(&self) -> u16 {
        // CRC delimiter, acknowledge slot and delimiter, 6 of the end.
        (self.body + CRC_BITS + 9).saturating_sub(self.n)
    }

    /// The identifier; whole from [`Event::CrcDue`] on.
    pub(crate) fn id(&self) -> Id {
        if self.extended {
            Id::Extended(ExtendedId::new(self.id & 0x1FFF_FFFF).unwrap_or(ExtendedId::ZERO))
        } else {
            Id::Standard(StandardId::new(self.id as u16 & 0x7FF).unwrap_or(StandardId::ZERO))
        }
    }

    /// The frame; whole at [`Event::End`].
    pub(crate) fn frame(&self) -> Frame {
        Frame::from_parts(self.id(), self.remote, self.dlc.min(8), self.data)
    }

    /// At [`Event::CrcDue`]: the raw bits still to come up to and including
    /// the CRC delimiter if the frame is intact, as their number and the
    /// 32 last raw bits then seen, `history` being those seen now.
    pub(crate) fn tail(&self, history: u32) -> (u32, u32) {
        let (mut h, mut n, mut stuff) = (history, 0, self.stuff);
        let mut push = |bit: bool, stuff: &mut Stuff| {
            h = h << 1 | u32::from(bit);
            n += 1;
            stuff.push(bit);
        };
        for i in (0..CRC_BITS).rev() {
            if let Some(b) = stuff.due() {
                push(b, &mut stuff);
            }
            push(self.crc >> i & 1 != 0, &mut stuff);
        }
        if let Some(b) = stuff.due() {
            push(b, &mut stuff);
        }
        push(true, &mut stuff);
        (n, h)
    }

    /// The next raw bit; `ours` when we transmit this frame.
    pub(crate) fn feed(&mut self, bit: bool, ours: bool) -> Event {
        let free = self.recessive;
        if bit {
            self.recessive = self.recessive.saturating_add(1);
            self.dominant = 0;
        } else {
            self.dominant = self.dominant.saturating_add(1);
            self.recessive = 0;
        }
        match self.state {
            // A dominant bit where the last bit of the intermission would
            // be is a start of frame.
            State::Wait | State::Idle if !bit && (free >= 10 || self.is_idle()) => self.start(),
            State::Wait if self.recessive >= 11 => {
                self.state = State::Idle;
                Event::None
            }
            State::Wait | State::Idle => Event::None,
            State::Body => self.body_bit(bit),
            State::CrcDelimiter if !bit => self.error(BusError::Form),
            State::CrcDelimiter => {
                self.state = State::Ack;
                Event::None
            }
            State::Ack => {
                self.state = State::Trailer(0, false);
                Event::Ack(bit)
            }
            State::Trailer(n, counts) => self.trailer_bit(bit, n, counts, ours),
            State::Intermission(2) if !bit => self.start(),
            State::Intermission(n) => {
                self.state = match (bit, n) {
                    // An overload flag; those who can answer it do.
                    (false, _) => State::Wait,
                    (true, 2) => State::Idle,
                    (true, _) => State::Intermission(n + 1),
                };
                Event::None
            }
        }
    }

    /// The acknowledge delimiter or a bit of the end of frame, all of them
    /// recessive.
    ///
    /// The standard has a node that reads one of them dominant answer with
    /// an error flag. Ours could not reach the bus before the frame is over,
    /// so it would drop a frame everybody else keeps. Instead a frame ends
    /// in an error when the bus shows a whole error flag: then its
    /// transmitter has seen it as well and will repeat it. A shorter pulse
    /// is noise, and the frame counts as soon as it has passed.
    fn trailer_bit(&mut self, bit: bool, n: u8, counts: bool, ours: bool) -> Event {
        if self.dominant >= 6 {
            return self.error(BusError::Form);
        }
        // Bit 0 is the delimiter.
        let last = if ours { 7 } else { 6 };
        let now = bit && n >= last && !counts;
        let counts = counts || now;
        self.state = match n {
            // Dominant in the last bit is an overload flag to a receiver.
            7.. if counts && !bit => State::Wait,
            7.. if counts && n >= 10 => State::Idle,
            7.. if counts => State::Intermission(n - 7),
            _ => State::Trailer(n + 1, counts),
        };
        if now { Event::End } else { Event::None }
    }

    fn error(&mut self, e: BusError) -> Event {
        self.abort();
        Event::Error(e)
    }

    /// The start of frame has been read.
    fn start(&mut self) -> Event {
        *self = Self {
            state: State::Body,
            recessive: self.recessive,
            dominant: self.dominant,
            n: 1,
            stuff: Stuff {
                last: false,
                run: 1,
            },
            ..Self::new()
        };
        Event::Start
    }

    fn body_bit(&mut self, bit: bool) -> Event {
        let whole = self.body + CRC_BITS;
        if let Some(due) = self.stuff.due() {
            if bit != due {
                return self.error(BusError::Stuff);
            }
            self.stuff.push(bit);
            if self.n == whole {
                self.state = State::CrcDelimiter;
            }
            return Event::None;
        }
        self.stuff.push(bit);
        let n = self.n;
        self.n += 1;
        if n < self.body {
            self.crc = crc_step(self.crc, bit);
            if !self.field(n, bit) {
                // The FD format bit: a frame this controller cannot read,
                // and no error.
                self.abort();
            } else if self.n == self.body {
                return Event::CrcDue;
            }
        } else {
            // Checked bit by bit, so that a bad frame is noticed early.
            if bit != (self.crc >> (whole - 1 - n) & 1 != 0) {
                return self.error(BusError::Crc);
            }
            if self.n == whole && self.stuff.due().is_none() {
                self.state = State::CrcDelimiter;
            }
        }
        Event::None
    }

    /// Frame bit `n` (the start of frame is 0); `false` for the FD format
    /// bit.
    fn field(&mut self, n: u16, bit: bool) -> bool {
        let b = u32::from(bit);
        let header = if self.extended {
            HEADER_EXT
        } else {
            HEADER_STD
        };
        match n {
            1..=11 => self.id = self.id << 1 | b,
            12 => self.remote = bit,
            13 if bit => {
                self.extended = true;
                self.body = HEADER_EXT;
            }
            13 => {}
            14..=31 if self.extended => self.id = self.id << 1 | b,
            14 => return !bit,
            32 if self.extended => self.remote = bit,
            33 if self.extended => return !bit,
            34 if self.extended => {}
            _ if n < header => {
                self.dlc = self.dlc << 1 | b as u8;
                if n + 1 == header && !self.remote {
                    self.body += 8 * u16::from(self.dlc.min(8));
                }
            }
            _ => {
                let i = n - header;
                if let Some(d) = self.data.get_mut(usize::from(i / 8)) {
                    *d = *d << 1 | b as u8;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Rng;
    use crate::common::frames::{self, random};

    /// The published check value of CRC-15/CAN.
    #[test]
    fn crc_check_value() {
        let crc = b"123456789"
            .iter()
            .flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 != 0))
            .fold(0, crc_step);
        assert_eq!(crc, 0x059E);
    }

    fn bits(f: &Frame) -> Vec<bool> {
        let e = Encoded::new(f);
        (0..e.len).map(|n| e.bit(n)).collect()
    }

    /// Against the bench's own coding, and back.
    #[test]
    fn frames_there_and_back() {
        let mut rng = Rng(1);
        for _ in 0..20_000 {
            let f = random(&mut rng, 0);
            let (mut raw, arbitration) = frames::raw(&f);
            raw.push(1);
            let raw: Vec<bool> = raw.iter().map(|b| *b == 1).collect();
            assert_eq!(bits(&f), raw, "{f:?}");
            assert_eq!(usize::from(Encoded::new(&f).arbitration), arbitration);

            let mut d = Decoder::new();
            (0..11).for_each(|_| assert_eq!(d.feed(true, false), Event::None));
            let mut seen = Vec::new();
            let mut history = u32::MAX;
            let mut tail = None;
            for (i, b) in raw.iter().enumerate() {
                let e = d.feed(*b, false);
                history = history << 1 | u32::from(*b);
                if e == Event::CrcDue {
                    let (n, window) = d.tail(history);
                    tail = Some((i + n as usize, window));
                }
                seen.push(e);
            }
            assert_eq!(tail, Some((raw.len() - 1, history)), "{f:?}");
            seen.extend([false, true].map(|b| d.feed(b, false)));
            seen.extend((0..7).map(|_| d.feed(true, false)));
            seen.retain(|e| *e != Event::None);
            let whole = [Event::Start, Event::CrcDue, Event::Ack(false), Event::End];
            assert_eq!(seen, whole, "{f:?}");
            assert_eq!(d.frame(), f);
        }
    }

    /// One wrong bit anywhere before the acknowledge is an error.
    #[test]
    fn every_wrong_bit_is_noticed() {
        let mut rng = Rng(2);
        for _ in 0..200 {
            let raw = bits(&random(&mut rng, 0));
            for wrong in 1..raw.len() {
                let mut d = Decoder::new();
                (0..11).for_each(|_| _ = d.feed(true, false));
                let mut valid = false;
                for (i, b) in raw.iter().enumerate() {
                    valid |= d.feed(*b != (i == wrong), false) == Event::End;
                }
                for b in [false, true, true, true, true, true, true, true, true] {
                    valid |= d.feed(b, false) == Event::End;
                }
                assert!(!valid, "bit {wrong}");
            }
        }
    }

    /// After the acknowledge slot a pulse is noise and an error flag is an
    /// error, wherever they start. The next frame is not missed.
    #[test]
    fn pulses_and_flags_at_the_end() {
        let raw = bits(&random(&mut Rng(3), 0));
        for ours in [false, true] {
            let last = if ours { 6 } else { 5 };
            for at in 0..=last {
                // The end of frame and the intermission.
                for length in 1..=(9 - at).min(6) {
                    let mut d = Decoder::new();
                    (0..11).for_each(|_| _ = d.feed(true, false));
                    raw.iter().for_each(|b| _ = d.feed(*b, ours));
                    d.feed(false, ours);
                    d.feed(true, ours);
                    let mut trailer = [true; 10];
                    trailer[at..]
                        .iter_mut()
                        .take(length)
                        .for_each(|b| *b = false);
                    let events = trailer.map(|b| d.feed(b, ours));
                    let ends = events.iter().filter(|e| **e == Event::End).count();
                    let story = format!("ours {ours}, {length} from {at}: {events:?}");
                    if length == 6 {
                        assert!(events.contains(&Event::Error(BusError::Form)), "{story}");
                        assert_eq!(ends, 0, "{story}");
                    } else {
                        assert_eq!(ends, 1, "{story}");
                        assert_eq!(d.feed(false, false), Event::Start, "{story}");
                    }
                }
            }
        }
    }

    /// An FD frame is left alone: no error, no frame.
    #[test]
    fn an_fd_frame_is_no_error() {
        for (id, ext) in [(0x2AA, false), (0x2AA, true)] {
            let mut d = Decoder::new();
            (0..11).for_each(|_| _ = d.feed(true, false));
            let mut frame: Vec<bool> = vec![false];
            frame.extend((0..11).rev().map(|i| id >> i & 1 != 0));
            if ext {
                frame.extend([true, true]);
                frame.extend((0..18).map(|i| i % 2 == 0));
                frame.extend([false, true]);
            } else {
                frame.extend([false, false, true]);
            }
            // What follows breaks the rules of a classic frame.
            frame.extend([false; 9]);
            let events: Vec<Event> = frame.iter().map(|b| d.feed(*b, false)).collect();
            assert_eq!(events[0], Event::Start);
            assert!(events[1..].iter().all(|e| *e == Event::None), "{events:?}");
        }
    }

    /// The longest raw frame leaves room for the slot and the flag.
    #[test]
    fn the_longest_frame_fits() {
        // The bound: 118 stuffed bits, a stuff bit after the first five and
        // then after every four, and the delimiter.
        let bits = HEADER_EXT + 64 + CRC_BITS;
        assert!(usize::from(bits + (bits - 1) / 4 + 1 + 8) <= 32 * Encoded::WORDS);
    }

    #[test]
    fn the_flag_follows_the_acknowledge_slot() {
        let f = Frame::new_data(StandardId::new(0x123).unwrap(), &[1, 2, 3]).unwrap();
        let e = Encoded::new(&f);
        let bits = |flag| -> [bool; 160] {
            let mut out = [true; 160];
            for (i, w) in e.words(flag).enumerate() {
                for b in 0..32 {
                    out[i * 32 + b] = w << b >> 31 != 0;
                }
            }
            out
        };
        let len = usize::from(e.len);
        assert_eq!(bits(true)[..=len], bits(false)[..=len]);
        assert!(bits(true)[len + 1..len + 7].iter().all(|b| !b));
        assert!(bits(true)[len + 7..].iter().all(|b| *b));
        assert!(bits(false)[len - 1..].iter().all(|b| *b));
    }

    /// The bus is free when the transmitter runs out of words.
    #[test]
    fn the_last_bit_sent_is_recessive() {
        let mut rng = Rng(4);
        let mut ends = [false; 32];
        for _ in 0..2_000 {
            let e = Encoded::new(&random(&mut rng, 0));
            ends[usize::from(e.len % 32)] = true;
            for flag in [false, true] {
                assert_eq!(e.words(flag).last().unwrap() & 1, 1, "{e:?}");
            }
        }
        assert_eq!(ends, [true; 32]);
    }
}
