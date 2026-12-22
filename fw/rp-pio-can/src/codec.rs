// SPDX-License-Identifier: MIT OR Apache-2.0

//! Frames to raw bus bits and back: stuffing, CRC-15, field layout. *Raw*
//! bits are the bits on the wire, stuff bits included. A set bit is
//! recessive.

use crate::frame::Data;
use crate::{BusError, Frame};
use embedded_can::{ExtendedId, Id, StandardId};

const CRC_BITS: u16 = 15;
/// Frame bits before the data, without stuffing.
const HEADER_STD: u16 = 19;
const HEADER_EXT: u16 = 39;

/// CRC-15/CAN, one bit.
const fn crc_step(crc: u16, bit: bool) -> u16 {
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
    pub(crate) fn len(&self) -> u32 {
        self.len.into()
    }

    /// Raw bit `n`, counted from the start of frame.
    pub(crate) fn bit(&self, n: u32) -> bool {
        self.words
            .get((n / 32) as usize)
            .is_none_or(|w| w << (n % 32) >> 31 != 0)
    }

    /// The 8 raw bits from bit `n` on, in the highest bits.
    pub(crate) fn bits_from(&self, n: u32) -> u32 {
        let word = |i| self.words.get(i).copied().unwrap_or(u32::MAX);
        let i = (n / 32) as usize;
        let shift = n % 32;
        let mut bits = word(i) << shift;
        if shift > 24 {
            bits |= word(i + 1) >> (32 - shift);
        }
        bits
    }

    pub(crate) fn in_arbitration(&self, n: u32) -> bool {
        n < u32::from(self.arbitration)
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

/// Where the CRC delimiter of a frame will be, as a count of raw bits, and
/// the 32 raw bits up to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tail {
    pub(crate) delimiter: u32,
    pub(crate) window: u32,
}

/// Whether [`Decoder::take_plain`] has taken a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Plain {
    No,
    Yes,
    /// Yes, and the bits before the CRC are complete.
    CrcDue(Tail),
    /// The same, but the bits of the CRC in this word are wrong.
    BadCrc,
}

/// What a raw bit meant to the [`Decoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    None,
    /// The start of a frame.
    Start,
    /// The last bit before the CRC: [`Decoder::tail`] is known.
    CrcDue,
    /// Nobody acknowledged our frame.
    Unacknowledged,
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
    /// Start of frame to CRC, all of it stuffed.
    Stuffed(Part),
    CrcDelimiter,
    Ack,
    /// The acknowledge delimiter and the 7 bits of the end of frame: bits
    /// seen, and whether the frame counts already.
    Trailer(u32, bool),
    /// Intermission, bits seen.
    Intermission(u32),
}

/// The parts the stuffed bits of a frame are taken apart by. Each fits a
/// word, and ends where something has to be decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// From the start of frame: 11 bits of the identifier, RTR or SRR, IDE,
    /// and the FD format bit or the first of 18 more identifier bits.
    Head,
    /// The other 17 identifier bits, RTR and the FD format bit.
    ExtendedId,
    /// The length, behind the reserved bit of an extended frame.
    Length,
    /// A word of data, or what there is of the last one.
    Data(usize),
    Crc,
}

/// `CRC[i]` is the checksum after the bits of `i`, for up to 8 bits. The
/// interrupt handler has no time to go bit by bit.
static CRC: [u16; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut crc, mut bit) = (0, 8);
        while bit > 0 {
            bit -= 1;
            crc = crc_step(crc, i >> bit & 1 != 0);
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// What raw bits do to a run of equal ones, `level << 3 | length`: the new
/// run in the highest 4 bits, then how many of them are no stuff bits, and
/// in the lowest 4 bits those.
const fn bit_step(run: u32, bit: u32) -> u16 {
    let length = run & 7;
    let (run, new) = if bit != run >> 3 {
        (bit << 3 | 1, length != 5)
    } else {
        // The sixth is an error, and no bit of the frame.
        (bit << 3 | (length + 1), length != 5)
    };
    (run << 12 | if new { 1 << 8 | bit } else { 0 }) as u16
}

/// Not a step: a run is never 0.
const NO_STEP: u16 = 0;

/// `STEPS[run << 4 | bits]` for the next 4 bits; [`NO_STEP`] when they break
/// the stuffing rule.
static STEPS: [u16; 256] = {
    let mut table = [NO_STEP; 256];
    let mut i = 0;
    while i < 256 {
        let (mut run, mut new, mut out) = (i >> 4, 0, 0);
        let mut bit = 4;
        while bit > 0 {
            bit -= 1;
            let length = run & 7;
            if length == 0 || length > 5 {
                run = 0;
                break;
            }
            let step = bit_step(run, i >> bit & 1) as u32;
            run = step >> 12;
            let n = step >> 8 & 7;
            new += n;
            out = out << n | step & 0xF;
        }
        if run & 7 != 0 && run & 7 != 6 {
            table[i as usize] = (run << 12 | new << 8 | out) as u16;
        }
        i += 1;
    }
    table
};

/// The other way round: `[run << 4 | bits]` for the next `n` bits of a
/// frame. The new run in the highest 4 bits, then the number of raw bits,
/// and those in the lowest 8.
const fn stuffed(n: u32) -> [u16; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut run, mut raw, mut out) = (i >> 4, 0, 0);
        let mut bit = n;
        while bit > 0 && run & 7 != 0 && run & 7 <= 5 {
            bit -= 1;
            if run & 7 == 5 {
                run = (run >> 3 ^ 1) << 3 | 1;
                out = out << 1 | run >> 3;
                raw += 1;
            }
            let b = i >> bit & 1;
            run = bit_step(run, b) as u32 >> 12;
            out = out << 1 | b;
            raw += 1;
        }
        table[i as usize] = (run << 12 | raw << 8 | out) as u16;
        i += 1;
    }
    table
}

static STUFFED1: [u16; 256] = stuffed(1);
static STUFFED4: [u16; 256] = stuffed(4);

/// A receiver's view of the bus. It takes the raw bits in groups as large
/// as they can be handled together. All numbers are words, which is what
/// the CPU is fast with.
#[repr(C)]
pub(crate) struct Decoder {
    state: State,
    /// Raw bits so far, and the last 32 of them.
    count: u32,
    history: u32,
    /// The last raw bit, 0 or 1, and how many equal ones there were up to
    /// it. The stuffing rule goes by them as well: before a start of frame
    /// the bus is recessive.
    level: u32,
    equal: u32,
    /// The bits of the present part, and how many of it are missing.
    bits: u32,
    missing: u32,
    crc: u32,
    /// Frame bits up to the end of the CRC, as far as known: the least there
    /// can be until the length has been read.
    left: u32,
    /// Data bits after the present part.
    data_left: u32,
    id: u32,
    extended: bool,
    remote: bool,
    dlc: u32,
    /// The bits of each word's part, the last in the lowest bit.
    data: [u32; 2],
}

/// How many of the first `max` bits of `w`, from the highest on, are set.
pub(crate) fn leading_ones(w: u32, max: u32) -> u32 {
    // The usual case first; and the CPU has no instruction for it.
    if !w >> (32 - max) == 0 {
        return max;
    }
    let mut n = 0;
    while w << n >> 31 != 0 {
        n += 1;
    }
    n
}

impl Decoder {
    pub(crate) const fn new() -> Self {
        Self {
            state: State::Wait,
            count: 0,
            history: 0,
            level: 1,
            equal: 0,
            bits: 0,
            missing: 0,
            crc: 0,
            left: 0,
            data_left: 0,
            id: 0,
            extended: false,
            remote: false,
            dlc: 0,
            data: [0; 2],
        }
    }

    pub(crate) fn is_waiting(&self) -> bool {
        self.state == State::Wait
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.state == State::Idle
    }

    /// Recessive bits since the last dominant one, up to 255.
    pub(crate) fn recessive_run(&self) -> u32 {
        if self.level != 0 {
            self.equal.min(255)
        } else {
            0
        }
    }

    /// Dominant bits since the last recessive one.
    pub(crate) fn dominant_run(&self) -> u32 {
        if self.level == 0 { self.equal } else { 0 }
    }

    /// Give up the frame and wait for a free bus.
    pub(crate) fn abort(&mut self) {
        self.state = State::Wait;
    }

    /// This many bits were lost: nothing is known about the bus.
    pub(crate) fn lost(&mut self, bits: u32) {
        self.abort();
        self.equal = 0;
        self.count = self.count.wrapping_add(bits);
    }

    /// Raw bits received; it wraps.
    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    /// The least number of raw bits from here to the last but one bit of
    /// the end of frame, until which every receiver can still reject it.
    pub(crate) fn bits_left(&self) -> u32 {
        // CRC delimiter, acknowledge slot and delimiter, 6 of the end.
        self.left + 9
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
        let dlc = self.dlc.min(8);
        let mut data = Data::default();
        if !self.remote {
            let bits = [dlc.min(4) * 8, dlc.saturating_sub(4) * 8];
            for ((out, word), bits) in data.0.as_chunks_mut().0.iter_mut().zip(self.data).zip(bits)
            {
                // Without bits the shift is a whole word.
                let word = word.checked_shl(32 - bits).unwrap_or(0);
                *out = word.to_be_bytes();
            }
        }
        Frame::from_parts(self.id(), self.remote, dlc as u8, data)
    }

    /// What the bus shows from here to the CRC delimiter if the frame is
    /// intact, when `n` more bits before the CRC are `bits`.
    #[inline(never)]
    fn predict(&self, bits: u32, n: u32) -> Tail {
        // The delimiter goes through the stuffing with the rest: it takes
        // the stuff bit that can come before it, and cannot be the sixth
        // equal bit.
        let mut w = (bits << 16 | self.crc << 1 | 1) << (16 - n);
        let mut run = self.level << 3 | self.equal;
        let (mut window, mut delimiter) = (self.history, self.count);
        let mut step = |table: &[u16; 256], n: u32| {
            let i = run << 4 | w >> (32 - n);
            let step = table.get(i as usize).copied().map_or(0, u32::from);
            w <<= n;
            run = step >> 12;
            let raw = step >> 8 & 0xF;
            window = window << raw | step & 0xFF;
            delimiter = delimiter.wrapping_add(raw);
        };
        for _ in 0..n % 4 {
            step(&STUFFED1, 1);
        }
        for _ in 0..n / 4 + 4 {
            step(&STUFFED4, 4);
        }
        Tail { delimiter, window }
    }

    /// At [`Event::CrcDue`].
    pub(crate) fn tail(&self) -> Tail {
        self.predict(0, 0)
    }

    /// The 8 bits of a word (in its lowest 8), if all of them belong to the
    /// stuffed part of a good frame and the last bit of the CRC is not among
    /// them. Otherwise none is taken.
    ///
    /// Most words of a busy bus are like that. At 1 Mbit/s and 125 MHz one
    /// comes every 1000 clocks, so this is written for speed.
    #[inline(never)]
    pub(crate) fn take_plain(&mut self, word: u32) -> Plain {
        let State::Stuffed(part) = self.state else {
            return Plain::No;
        };
        let word = word & 0xFF;
        let step = |i: u32| STEPS.get(i as usize).copied().map_or(0, u32::from);
        let first = step((self.level << 3 | self.equal) << 4 | word >> 4);
        // Without a first step this is the entry of no run: none either.
        let second = step(first >> 12 << 4 | word & 0xF);
        if second == 0 {
            return Plain::No;
        }
        let new = second >> 8 & 7;
        let n = (first >> 8 & 7) + new;
        let bits = (first & 0xF) << new | second & 0xF;

        let mut plain = Plain::Yes;
        if part == Part::Crc {
            if n >= self.missing || !self.matches_crc(bits, n) {
                return Plain::No;
            }
            self.missing -= n;
            self.left -= n;
            self.bits = self.bits << n | bits;
        } else if n < self.missing {
            self.add(bits, n);
        } else {
            plain = self.across(part, bits, n);
        }
        self.level = second >> 15;
        self.equal = second >> 12 & 7;
        self.count = self.count.wrapping_add(8);
        self.history = self.history << 8 | word;
        plain
    }

    /// Whether `n` more bits of the CRC are as they should be.
    fn matches_crc(&self, bits: u32, n: u32) -> bool {
        self.crc >> (self.missing - n) == self.bits << n | bits
    }

    /// The bits of a word that go beyond a part before the CRC. The run and
    /// the counts are still those before the word.
    #[inline(never)]
    fn across(&mut self, mut part: Part, bits: u32, mut n: u32) -> Plain {
        let all = n;
        loop {
            // No part is so short that its bits do not fit a step.
            let now = n.min(self.missing);
            n -= now;
            self.add(bits >> n & 0xFF >> (8 - now), now);
            if self.missing > 0 {
                return Plain::Yes;
            }
            if self.end_of(part) == Event::CrcDue {
                break;
            }
            match self.state {
                State::Stuffed(next) if n > 0 => part = next,
                _ => return Plain::Yes,
            }
        }
        let rest = bits & 0xFF >> (8 - n);
        if !self.matches_crc(rest, n) {
            self.left -= n;
            return Plain::BadCrc;
        }
        let tail = self.predict(bits >> n, all - n);
        self.missing -= n;
        self.left -= n;
        self.bits = rest;
        Plain::CrcDue(tail)
    }

    /// Up to 8 bits of the present part, which is not the CRC.
    #[inline(always)]
    fn add(&mut self, bits: u32, n: u32) {
        self.missing -= n;
        self.left -= n;
        self.bits = self.bits << n | bits;
        let i = (self.crc >> (15 - n) ^ bits) as usize;
        let step = CRC.get(i).copied().map_or(0, u32::from);
        self.crc = self.crc << n & 0x7FFF ^ step;
    }

    /// Take raw bits from the highest of `w` on, `max` of them (1 to 8) or up
    /// to the first that means something, and tell how many. While waiting
    /// for a free bus each dominant bit comes alone: how many there are in a
    /// row means something to others. `ours` when we transmit this frame.
    #[inline(never)]
    pub(crate) fn take(&mut self, w: u32, max: u32, ours: bool) -> (u32, Event) {
        let mut rest = w;
        let mut left = max;
        let mut event;
        loop {
            let taken;
            (taken, event) = match self.state {
                State::Stuffed(part) => self.stuffed_bits(part, rest, left),
                _ => match leading_ones(rest, left) {
                    0 => (1, self.dominant_bit(ours)),
                    ones => self.recessive_bits(ones, ours),
                },
            };
            rest <<= taken;
            left -= taken;
            let alone = self.is_waiting() && self.level == 0;
            if left == 0 || event != Event::None || alone {
                break;
            }
        }
        let taken = max - left;
        self.count = self.count.wrapping_add(taken);
        self.history = self.history << taken | w >> (32 - taken);
        (taken, event)
    }

    /// Count a bit, the highest of `w`, and nothing else.
    pub(crate) fn skip(&mut self, w: u32) {
        self.count = self.count.wrapping_add(1);
        self.history = self.history << 1 | w >> 31;
    }

    fn run_on(&mut self, level: u32, n: u32) {
        self.equal = if self.level == level {
            self.equal.saturating_add(n)
        } else {
            n
        };
        self.level = level;
    }

    fn dominant_bit(&mut self, ours: bool) -> Event {
        let free = self.recessive_run();
        self.run_on(0, 1);
        match self.state {
            State::Idle => self.start(),
            // A dominant bit where the last bit of the intermission would
            // be is a start of frame.
            State::Wait if free >= 10 => self.start(),
            State::Intermission(2) => self.start(),
            // In an intermission, an overload flag; those who can answer it
            // do.
            State::Wait | State::Intermission(_) | State::Stuffed(_) => {
                self.state = State::Wait;
                Event::None
            }
            State::CrcDelimiter => self.error(BusError::Form),
            State::Ack => {
                self.state = State::Trailer(0, false);
                Event::None
            }
            State::Trailer(n, counts) => self.trailer_bit(false, n, counts, ours),
        }
    }

    fn recessive_bits(&mut self, ones: u32, ours: bool) -> (u32, Event) {
        let mut taken = 1;
        let mut event = Event::None;
        match self.state {
            State::Wait | State::Idle | State::Stuffed(_) => taken = ones,
            State::CrcDelimiter => self.state = State::Ack,
            State::Ack => {
                self.state = State::Trailer(0, false);
                if ours {
                    event = Event::Unacknowledged;
                }
            }
            State::Trailer(n, false) if n < trailer(ours) => {
                taken = ones.min(trailer(ours) - n);
                self.state = State::Trailer(n + taken, false);
            }
            State::Trailer(n, counts) => event = self.trailer_bit(true, n, counts, ours),
            State::Intermission(n) => {
                taken = ones.min(3 - n);
                self.state = match n + taken {
                    3 => State::Idle,
                    n => State::Intermission(n),
                };
            }
        }
        self.run_on(1, taken);
        if self.state == State::Wait && self.equal >= 11 {
            self.state = State::Idle;
        }
        (taken, event)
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
    fn trailer_bit(&mut self, bit: bool, n: u32, counts: bool, ours: bool) -> Event {
        if !bit && self.equal >= 6 {
            return self.error(BusError::Form);
        }
        let now = bit && n >= trailer(ours) && !counts;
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

    pub(crate) fn error(&mut self, e: BusError) -> Event {
        self.abort();
        Event::Error(e)
    }

    /// The start of frame has been read.
    fn start(&mut self) -> Event {
        self.state = State::Stuffed(Part::Head);
        self.bits = 0;
        self.missing = 14;
        self.crc = 0;
        self.left = u32::from(HEADER_STD + CRC_BITS - 1);
        Event::Start
    }

    /// Up to the end of the part.
    #[inline(never)]
    fn stuffed_bits(&mut self, part: Part, mut w: u32, max: u32) -> (u32, Event) {
        let mut run = self.level << 3 | self.equal;
        let (mut bits, mut missing, mut left) = (0, self.missing, max);
        loop {
            let mut n = 4;
            let mut step = NO_STEP;
            if left >= 4 && missing >= 4 {
                let i = run << 4 | w >> 28;
                step = STEPS.get(i as usize).copied().unwrap_or(NO_STEP);
            }
            if step == NO_STEP {
                n = 1;
                step = bit_step(run, w >> 31);
            }
            w <<= n;
            left -= n;
            let step = u32::from(step);
            let new = step >> 8 & 7;
            run = step >> 12;
            bits = bits << new | step & 0xF;
            missing -= new;
            // After the last bit of the CRC a stuff bit can be missing still:
            // then no bit is, and this ends with it.
            if left == 0 || missing == 0 || run & 7 == 6 {
                break;
            }
        }
        let n = self.missing - missing;
        self.level = run >> 3;
        self.equal = run & 7;
        if part == Part::Crc {
            self.missing = missing;
            self.left -= n;
            self.bits = self.bits << n | bits;
            // Compared as far as it is known, so that a bad frame is noticed
            // early.
            if self.bits != self.crc >> self.missing {
                return (max - left, self.error(BusError::Crc));
            }
        } else {
            self.add(bits, n);
        }
        let event = if self.equal == 6 {
            self.error(BusError::Stuff)
        } else if self.missing == 0 {
            self.end_of(part)
        } else {
            Event::None
        };
        (max - left, event)
    }

    fn end_of(&mut self, part: Part) -> Event {
        let v = core::mem::take(&mut self.bits);
        let next = match part {
            Part::Head => {
                self.id = v >> 3;
                self.extended = v & 2 != 0;
                if self.extended {
                    self.id = self.id << 1 | v & 1;
                    self.left += u32::from(HEADER_EXT - HEADER_STD);
                    self.missing = 19;
                    Part::ExtendedId
                } else {
                    self.remote = v & 4 != 0;
                    return self.length_is_next(v & 1 != 0, 4);
                }
            }
            Part::ExtendedId => {
                self.id = self.id << 17 | v >> 2;
                self.remote = v & 2 != 0;
                return self.length_is_next(v & 1 != 0, 5);
            }
            Part::Length => {
                self.dlc = v & 0xF;
                self.data_left = if self.remote { 0 } else { self.dlc.min(8) * 8 };
                self.left += self.data_left;
                self.data_is_next(0)
            }
            Part::Data(i) => {
                if let Some(d) = self.data.get_mut(i) {
                    *d = v;
                }
                self.data_is_next(i + 1)
            }
            Part::Crc => {
                if self.equal == 5 {
                    // One more stuff bit; the CRC is checked again with it.
                    self.bits = v;
                } else {
                    self.state = State::CrcDelimiter;
                }
                return Event::None;
            }
        };
        self.state = State::Stuffed(next);
        if next == Part::Crc {
            Event::CrcDue
        } else {
            Event::None
        }
    }

    fn length_is_next(&mut self, fd: bool, bits: u32) -> Event {
        self.missing = bits;
        self.state = if fd {
            // A frame this controller cannot read, and no error.
            State::Wait
        } else {
            State::Stuffed(Part::Length)
        };
        Event::None
    }

    fn data_is_next(&mut self, i: usize) -> Part {
        if self.data_left == 0 {
            self.missing = u32::from(CRC_BITS);
            return Part::Crc;
        }
        self.missing = self.data_left.min(32);
        self.data_left -= self.missing;
        Part::Data(i)
    }
}

/// The bit of the trailer that makes the frame count: the last but one of
/// the end of frame, for its transmitter the last. Bit 0 is the delimiter.
fn trailer(ours: bool) -> u32 {
    if ours { 7 } else { 6 }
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

    impl Decoder {
        fn feed(&mut self, bit: bool, ours: bool) -> Event {
            let (taken, event) = self.take(u32::from(bit) << 31, 1, ours);
            assert_eq!(taken, 1);
            event
        }
    }

    fn bits(f: &Frame) -> Vec<bool> {
        let e = Encoded::new(f);
        (0..e.len()).map(|n| e.bit(n)).collect()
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
            let mut tail = None;
            for b in &raw {
                let e = d.feed(*b, false);
                if e == Event::CrcDue {
                    tail = Some(d.tail());
                }
                seen.push(e);
            }
            let (delimiter, window) = (d.count, d.history);
            assert_eq!(tail, Some(Tail { delimiter, window }), "{f:?}");
            seen.extend([false, true].map(|b| d.feed(b, false)));
            seen.extend((0..7).map(|_| d.feed(true, false)));
            seen.retain(|e| *e != Event::None);
            let whole = [Event::Start, Event::CrcDue, Event::End];
            assert_eq!(seen, whole, "{f:?}");
            assert_eq!(d.frame(), f);
        }
    }

    /// Groups of bits mean what the single bits do, on a good bus and on a
    /// bad one.
    #[test]
    fn groups_of_bits() {
        let mut rng = Rng(5);
        let (mut one, mut many) = (Decoder::new(), Decoder::new());
        let mut seen = [0; 3];
        let mut plain = 0;
        let mut bad = 0;
        for _ in 0..50_000 {
            let mut raw = bits(&random(&mut rng, 0));
            raw.push(rng.range(0, 9) == 0);
            let recessive = rng.range(1, 30);
            raw.extend((0..recessive).map(|_| true));
            if rng.range(0, 1) == 0 {
                let from = rng.range(0, raw.len() as i64 - 1) as usize;
                let n = rng.range(1, 8) as usize;
                let v = rng.range(0, 1) == 0;
                raw.iter_mut().skip(from).take(n).for_each(|b| *b = v);
            }
            let ours = rng.range(0, 1) == 0;
            for group in raw.chunks(rng.range(1, 8) as usize) {
                let mut w = 0;
                for (i, b) in group.iter().enumerate() {
                    w |= u32::from(*b) << (31 - i);
                }
                let mut left = group.len() as u32;
                let mut events = Vec::new();
                let mut bad_crc = None;
                if left == 8 {
                    match many.take_plain(w >> 24) {
                        Plain::No => {}
                        Plain::Yes => (left, plain) = (0, plain + 1),
                        Plain::CrcDue(tail) => {
                            left = 0;
                            events.push((Event::CrcDue, Some(tail)));
                        }
                        Plain::BadCrc => {
                            left = 0;
                            bad_crc = Some(many.left);
                            events.push((many.error(BusError::Crc), None));
                        }
                    }
                }
                while left > 0 {
                    let (taken, e) = many.take(w, left, ours);
                    assert!((1..=left).contains(&taken));
                    w <<= taken;
                    left -= taken;
                    if e == Event::CrcDue {
                        events.push((e, Some(many.tail())));
                    } else if e != Event::None {
                        events.push((e, None));
                    }
                }
                let mut single = Vec::new();
                let mut left_at_error = 0;
                for b in group {
                    let e = one.feed(*b, ours);
                    left_at_error = match e {
                        Event::Error(_) => one.left,
                        _ => left_at_error.saturating_sub(1),
                    };
                    if e == Event::CrcDue {
                        single.push((e, Some(one.tail())));
                    } else if e != Event::None {
                        single.push((e, None));
                    }
                }
                if events.len() == 1 && events[0].0 == Event::Error(BusError::Crc) {
                    // Not worth an acknowledge.
                    single.retain(|e| e.0 != Event::CrcDue);
                }
                // An error in the CRC is noticed at the end of the group.
                assert_eq!(events, single);
                if let Some(left) = bad_crc {
                    // Two stuff bits at most, which are no frame bits.
                    let stuff = left.checked_sub(left_at_error);
                    assert!(stuff.is_some_and(|n| n <= 2), "{left} {left_at_error}");
                    bad += 1;
                }
                assert_eq!(many.state, one.state);
                assert_eq!((many.level, many.equal), (one.level, one.equal));
                assert_eq!((many.count, many.history), (one.count, one.history));
                if let State::Stuffed(_) = one.state {
                    assert_eq!((many.left, many.bits), (one.left, one.bits));
                }
                for (e, ..) in events {
                    seen[0] += usize::from(e == Event::End);
                    seen[1] += usize::from(matches!(e, Event::Error(_)));
                    if e == Event::End {
                        assert_eq!(one.frame(), many.frame());
                        seen[2] += usize::from(one.frame().is_remote());
                    }
                }
            }
        }
        assert!(seen.iter().all(|n| *n > 1_000), "{seen:?}");
        assert!(plain > 10_000 && bad > 100, "{plain} {bad}");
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
