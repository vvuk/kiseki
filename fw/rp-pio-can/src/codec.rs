// SPDX-License-Identifier: MIT OR Apache-2.0

//! Frames to raw bus bits and back: stuffing, CRC-15, field layout. *Raw*
//! bits are the bits on the wire, stuff bits included. A set bit is
//! recessive.

use crate::frame::Data;
use crate::programs::WORD_BITS;
use crate::{Block, BusError, Frame, RING};
use core::sync::atomic::{AtomicU8, Ordering};
use embedded_can::{ExtendedId, Id, StandardId};

const CRC_BITS: u16 = 15;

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

    /// The 32 raw bits before bit `n`, the last in the lowest bit. The bus is
    /// recessive before the start of frame.
    pub(crate) fn window(&self, n: u32) -> u32 {
        let word = |i: u32| self.words.get(i as usize).copied().unwrap_or(u32::MAX);
        let (i, shift) = (n / 32, n % 32);
        let before = word(i.wrapping_sub(1));
        if shift == 0 {
            before
        } else {
            before << shift | word(i) >> (32 - shift)
        }
    }

    /// Raw bits up to and including the last bit of the arbitration field.
    pub(crate) fn arbitration(&self) -> u32 {
        self.arbitration.into()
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

/// Why [`Decoder::run`] stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// There are no more words, or the next one needs [`Decoder::take`].
    No,
    /// A frame started, after this many raw bits.
    Start(u32),
    /// The bits before the CRC are complete.
    CrcDue(Tail),
}

/// The words of the ring from word `at` on: `words` of them, or up to where the
/// ring begins again.
#[inline(always)]
fn from(b: &impl Block, at: u32, words: u32) -> &[AtomicU8] {
    let at = at as usize % RING;
    let words = (words as usize).min(RING - at);
    b.ring().get(at..at + words).unwrap_or(&[])
}

#[inline(always)]
fn load(word: &AtomicU8) -> u32 {
    word.load(Ordering::Relaxed).into()
}

/// The 32 raw bits received before bit `end`, the last in the lowest bit.
#[inline(never)]
pub(crate) fn raw(b: &impl Block, end: u32) -> u32 {
    const WORDS: usize = 32 / WORD_BITS as usize;
    let at = end / WORD_BITS;
    let first = at.wrapping_sub(WORDS as u32) as usize % RING;
    let add = |bits, word| bits << WORD_BITS | load(word);
    let ring = b.ring();
    let bits = if let Some(words) = ring.get(first..).and_then(|w| w.first_chunk::<WORDS>()) {
        words.iter().fold(0, add)
    } else {
        ring.iter().cycle().skip(first).take(WORDS).fold(0, add)
    };
    match end % WORD_BITS {
        0 => bits,
        more => {
            let next = from(b, at, 1).first().map_or(0, load);
            bits << more | next >> (WORD_BITS - more)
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
    /// and the FD format bit and the length or 5 of 18 more identifier bits.
    Head,
    /// The other 13 identifier bits, RTR, the FD format bit, a reserved one
    /// and the length.
    ExtendedHead,
    /// A word of data, or what there is of the last one.
    Data(usize),
    Crc,
}

impl Part {
    /// Whether the bits of this part say that the frame is an FD one, which
    /// this controller cannot read. Those that have not come are 0.
    fn is_fd(self, bits: u32) -> bool {
        match self {
            Self::Head => bits & 0b11 << 4 == 0b01 << 4,
            Self::ExtendedHead => bits & 1 << 5 != 0,
            _ => false,
        }
    }
}

/// `CRC[i]` is the checksum after the bits of `i`, for up to 8 bits.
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

/// The checksum after `n` more bits (up to 32), those of `bits`.
fn checksum(mut crc: u32, bits: u32, mut n: u32) -> u32 {
    let table = |i: u32| CRC.get(i as usize).copied().map_or(0, u32::from);
    let odd = n % 8;
    if odd != 0 {
        n -= odd;
        let i = (crc >> (15 - odd) ^ bits >> n) & 0xFF >> (8 - odd);
        crc = crc << odd & 0x7FFF ^ table(i);
    }
    while n > 0 {
        n -= 8;
        let i = (crc >> 7 ^ bits >> n) & 0xFF;
        crc = crc << 8 & 0x7FFF ^ table(i);
    }
    crc
}

/// What a raw bit does to a run of equal ones, `level << 3 | length`: how many
/// of the bits are no stuff bits, from bit 8 on, the new run in the 4 bits
/// below, and in the lowest 4 bits those bits.
const fn bit_step(run: u32, bit: u32) -> u16 {
    let length = run & 7;
    // The sixth equal bit is an error, and no bit of the frame.
    let new = length != 5;
    let run = if bit != run >> 3 {
        bit << 3 | 1
    } else {
        bit << 3 | (length + 1)
    };
    (run << 4 | if new { 1 << 8 | bit } else { 0 }) as u16
}

/// Not a step: more bits than any part of a frame has.
const NO_STEP: u16 = 0xFF00;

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
            run = step >> 4 & 0xF;
            let n = step >> 8;
            new += n;
            out = out << n | step & 0xF;
        }
        if run & 7 != 0 && run & 7 != 6 {
            table[i as usize] = (new << 8 | run << 4 | out) as u16;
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
            run = bit_step(run, b) as u32 >> 4 & 0xF;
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

/// A word of a free bus.
const FREE: u32 = (1 << WORD_BITS) - 1;

/// For a word in which a frame starts: the recessive bits before the start,
/// and in the lowest 4 bits the run, as in [`bit_step`], after the word.
static STARTS: [u8; FREE as usize] = {
    let mut table = [0; FREE as usize];
    let mut i = 0;
    while i < FREE {
        let mut free = 0;
        while i << free & 1 << (WORD_BITS - 1) != 0 {
            free += 1;
        }
        let level = i & 1;
        let mut equal = 1;
        while equal < WORD_BITS - free && i >> equal & 1 == level {
            equal += 1;
        }
        table[i as usize] = (free << 4 | level << 3 | equal) as u8;
        i += 1;
    }
    table
};

/// A receiver's view of the bus. It takes the raw bits in groups as large
/// as they can be handled together. All numbers are 32 bits wide, which is
/// what the CPU is fast with.
#[repr(C)]
pub(crate) struct Decoder {
    state: State,
    /// Raw bits so far.
    count: u32,
    /// The last raw bit, 0 or 1, and how many equal ones there were up to
    /// it. The stuffing rule goes by them as well: before a start of frame
    /// the bus is recessive.
    level: u32,
    equal: u32,
    /// The bits of the present part, how many of it are missing, and how
    /// many it has.
    bits: u32,
    missing: u32,
    size: u32,
    /// The checksum up to the present part.
    crc: u32,
    /// Data bits after the present part.
    data_left: u32,
    /// [`bits_left`](Self::bits_left) when the frame was given up.
    left: u32,
    id: u32,
    extended: bool,
    remote: bool,
    /// The acknowledge slot was dominant.
    acknowledged: bool,
    dlc: u32,
    /// The bits of each data part, the last in the lowest bit.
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
            level: 1,
            equal: 0,
            bits: 0,
            missing: 0,
            size: 0,
            crc: 0,
            data_left: 0,
            left: 0,
            id: 0,
            extended: false,
            remote: false,
            acknowledged: false,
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

    /// The bus is free, or a frame has just ended.
    pub(crate) fn is_between_frames(&self) -> bool {
        matches!(
            self.state,
            State::Idle | State::Intermission(_) | State::Trailer(7, true)
        )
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
        self.left = self.bits_left();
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
    /// After an error, from there.
    pub(crate) fn bits_left(&self) -> u32 {
        let frame = match self.state {
            State::Stuffed(part) => match part {
                Part::Crc => self.missing,
                _ => self.missing + self.data_left + u32::from(CRC_BITS),
            },
            State::Wait => return self.left,
            _ => return 8,
        };
        // CRC delimiter, acknowledge slot and delimiter, 6 of the end.
        frame + 9
    }

    /// The least number of bits to the next thing that has to be decided, for
    /// a frame whose bits before the CRC are not complete.
    pub(crate) fn bits_to_decide(&self) -> Option<u32> {
        match self.state {
            State::Stuffed(Part::Crc) => None,
            State::Stuffed(_) => Some(self.missing + self.data_left),
            _ => None,
        }
    }

    /// The frame on the bus is as it should be up to and including the CRC
    /// delimiter, which was the bit before `count`.
    pub(crate) fn whole(&mut self, count: u32) {
        self.count = count;
        self.state = State::Ack;
        (self.level, self.equal) = (1, 1);
    }

    /// The same, and it was acknowledged and has ended: `seen` bits after the
    /// acknowledge slot, 7 to 11, were recessive, the last before `count`.
    pub(crate) fn over(&mut self, count: u32, seen: u32) {
        self.count = count;
        self.acknowledged = true;
        self.state = match seen {
            ..8 => State::Trailer(seen, true),
            8..11 => State::Intermission(seen - 8),
            _ => State::Idle,
        };
        (self.level, self.equal) = (1, seen);
    }

    /// Whether the acknowledge slot of the frame was dominant.
    pub(crate) fn acknowledged(&self) -> bool {
        self.acknowledged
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
    /// intact, when `n` more bits before the CRC are `bits` and the raw bits
    /// up to here are `history`.
    #[inline(never)]
    fn predict(&self, bits: u32, n: u32, history: u32) -> Tail {
        // The delimiter goes through the stuffing with the rest: it takes
        // the stuff bit that can come before it, and cannot be the sixth
        // equal bit.
        let mut w = (bits << 16 | self.crc << 1 | 1) << (16 - n);
        let mut run = self.level << 3 | self.equal;
        let (mut window, mut delimiter) = (history, self.count);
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
    pub(crate) fn tail(&self, b: &impl Block) -> Tail {
        self.predict(0, 0, raw(b, self.count))
    }

    /// Take whole words while they are what a good bus shows: nothing, and
    /// then a frame up to its CRC. It stops before a word with anything else
    /// in it, which is for [`take`](Self::take), and where the ring begins
    /// again.
    ///
    /// The count is at the start of a word, and `words` of them have come.
    /// Nearly every bit received goes through here, so this is written for
    /// speed.
    #[inline(never)]
    pub(crate) fn run(&mut self, b: &impl Block, words: u32) -> Stop {
        let part = match self.state {
            State::Stuffed(Part::Crc) => return Stop::No,
            State::Stuffed(part) => part,
            _ => return self.run_free(b, words),
        };
        let words = from(b, self.count / WORD_BITS, words);
        let mut rest = words.iter();
        let mut part = part;
        let mut run = (self.level << 3 | self.equal) << 4;
        let (mut bits, mut missing) = (self.bits, self.missing);
        let mut stop = Stop::No;
        while let Some(word) = rest.next() {
            let i = (run | load(word)) as u8;
            let step = STEPS.get(usize::from(i)).copied().map_or(0, u32::from);
            let new = step >> 8;
            if new < missing {
                missing -= new;
                bits = bits << new | step & 0xF;
                run = step & 0xF0;
                continue;
            }
            // How far this word is behind the start.
            let before = (words.len() - rest.len() - 1) as u32 * WORD_BITS;
            // The part ends in this word. The rest is the next one's: no part
            // is so short that it could end here as well.
            let taken = step & 0xF;
            let ends = (step != u32::from(NO_STEP)).then(|| {
                let over = new - missing;
                (over, bits << missing | taken >> over)
            });
            let Some((over, whole)) = ends.filter(|(_, whole)| !part.is_fd(*whole)) else {
                // The word is still to be taken.
                self.count = self.count.wrapping_add(before);
                self.set_run(run);
                (self.bits, self.missing) = (bits, missing);
                return Stop::No;
            };
            self.bits = whole;
            if self.end_of(part) == Event::CrcDue {
                self.set_run(run);
                self.count = self.count.wrapping_add(before);
                let history = raw(b, self.count);
                stop = Stop::CrcDue(self.predict(taken >> over, missing, history));
                self.count = self.count.wrapping_add(WORD_BITS);
            }
            bits = taken & FREE >> (WORD_BITS - over);
            missing = self.missing - over;
            run = step & 0xF0;
            if stop != Stop::No {
                break;
            }
            if let State::Stuffed(next) = self.state {
                part = next;
            }
        }
        if stop == Stop::No {
            self.count = self.count.wrapping_add(words.len() as u32 * WORD_BITS);
        }
        self.set_run(run);
        (self.bits, self.missing) = (bits, missing);
        stop
    }

    /// The run, 4 bits higher than in [`bit_step`].
    fn set_run(&mut self, run: u32) {
        (self.level, self.equal) = (run >> 7, run >> 4 & 7);
    }

    /// [`run`](Self::run) between two frames.
    fn run_free(&mut self, b: &impl Block, words: u32) -> Stop {
        // Recessive bits that have to come before a start of frame: a
        // dominant bit where the last bit of the intermission would be is one.
        let mut due = match self.state {
            State::Idle => 0,
            State::Intermission(seen) => 2 - seen.min(2),
            State::Trailer(7, true) => 3,
            State::Wait => return self.run_waiting(b, words),
            _ => return Stop::No,
        };
        let mut count = self.count;
        for word in from(b, count / WORD_BITS, words) {
            let word = load(word);
            if word < FREE {
                let start = STARTS.get(word as usize).copied().map_or(0, u32::from);
                let free = start >> 4;
                if free < due {
                    break;
                }
                self.count = count.wrapping_add(WORD_BITS);
                self.start();
                let more = WORD_BITS - 1 - free;
                self.bits = word & FREE >> (WORD_BITS - more);
                self.missing -= more;
                (self.level, self.equal) = (start >> 3 & 1, start & 7);
                return Stop::Start(count.wrapping_add(free));
            }
            self.equal = self.equal.saturating_add(WORD_BITS);
            self.state = State::Idle;
            due = 0;
            count = count.wrapping_add(WORD_BITS);
        }
        self.count = count;
        Stop::No
    }

    /// [`run`](Self::run) while waiting for a free bus: up to a word with a
    /// dominant bit, or to the end of the wait.
    #[inline(never)]
    fn run_waiting(&mut self, b: &impl Block, words: u32) -> Stop {
        for word in from(b, self.count / WORD_BITS, words) {
            if load(word) < FREE {
                break;
            }
            self.count = self.count.wrapping_add(WORD_BITS);
            self.run_on(1, WORD_BITS);
            if self.equal >= 11 {
                self.state = State::Idle;
                break;
            }
        }
        Stop::No
    }

    /// The same on a bus that has been dominant for so long that it is too
    /// late for an error flag, perhaps for good: take the words without a
    /// recessive bit, and tell how many bits that were.
    #[inline(never)]
    pub(crate) fn run_held(&mut self, b: &impl Block, words: u32) -> u32 {
        if !self.is_waiting() || self.dominant_run() < 6 {
            return 0;
        }
        let words = from(b, self.count / WORD_BITS, words);
        let held = words.iter().take_while(|w| load(w) == 0).count() as u32 * WORD_BITS;
        self.count = self.count.wrapping_add(held);
        self.run_on(0, held);
        held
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
        (taken, event)
    }

    /// Count a bit, and nothing else.
    pub(crate) fn skip(&mut self, bit: bool) {
        self.count = self.count.wrapping_add(1);
        self.run_on(bit.into(), 1);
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
                self.acknowledged = true;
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
                self.acknowledged = false;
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

    fn error(&mut self, e: BusError) -> Event {
        self.abort();
        Event::Error(e)
    }

    /// The start of frame has been read.
    fn start(&mut self) -> Event {
        self.state = State::Stuffed(Part::Head);
        self.bits = 0;
        self.crc = 0;
        self.data_left = 0;
        self.expect(18);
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
            let new = step >> 8;
            run = step >> 4 & 0xF;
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
        self.missing = missing;
        self.bits = self.bits << n | bits;
        if part == Part::Crc {
            // Compared as far as it is known, so that a bad frame is noticed
            // early.
            if self.bits != self.crc >> self.missing {
                return (max - left, self.error(BusError::Crc));
            }
        }
        let over = missing == 0 || self.equal == 6;
        // Those that have not come are at most the length and a reserved bit.
        let known = if missing <= 5 {
            self.bits << missing
        } else {
            0
        };
        let event = if over && part.is_fd(known) {
            // It can go on with bits that are too short for the stuffing rule.
            // No error: the frame is not for this controller.
            self.state = State::Wait;
            Event::None
        } else if self.equal == 6 {
            self.error(BusError::Stuff)
        } else if self.missing == 0 {
            self.end_of(part)
        } else {
            Event::None
        };
        (max - left, event)
    }

    /// The next part has this many bits.
    fn expect(&mut self, bits: u32) {
        self.missing = bits;
        self.size = bits;
    }

    #[inline(never)]
    fn end_of(&mut self, part: Part) -> Event {
        let v = core::mem::take(&mut self.bits);
        if part != Part::Crc {
            self.crc = checksum(self.crc, v, self.size);
        }
        let next = match part {
            Part::Head => {
                self.id = v >> 7;
                self.extended = v & 1 << 5 != 0;
                if self.extended {
                    self.id = self.id << 5 | v & 0x1F;
                    self.expect(20);
                    Part::ExtendedHead
                } else {
                    self.length(v)
                }
            }
            Part::ExtendedHead => {
                self.id = self.id << 13 | v >> 7;
                self.length(v)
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

    /// The end of both headers is alike.
    fn length(&mut self, v: u32) -> Part {
        self.remote = v & 1 << 6 != 0;
        self.dlc = v & 0xF;
        self.data_left = if self.remote { 0 } else { self.dlc.min(8) * 8 };
        self.data_is_next(0)
    }

    fn data_is_next(&mut self, i: usize) -> Part {
        if self.data_left == 0 {
            self.expect(CRC_BITS.into());
            return Part::Crc;
        }
        self.expect(self.data_left.min(32));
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
    use crate::Sm;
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

    /// These bits, and a ring with some of them.
    struct Bits(Vec<bool>, [AtomicU8; RING]);

    impl Bits {
        fn new(bits: Vec<bool>) -> Self {
            Self(bits, [const { AtomicU8::new(0) }; RING])
        }

        /// The ring around this bit. Beyond the last the bus is recessive.
        fn at(&self, count: u32) -> &Self {
            let word = count / WORD_BITS;
            for at in word.saturating_sub(9)..word + 60 {
                let bit = |i| self.0.get((at * WORD_BITS + i) as usize).copied();
                let word = (0..WORD_BITS).fold(0, |w, i| w << 1 | u8::from(bit(i) != Some(false)));
                self.1[at as usize % RING].store(word, Ordering::Relaxed);
            }
            self
        }

        /// The tail as the bits show it, when the last is the delimiter.
        fn tail(&self, d: &Decoder) -> Tail {
            assert_eq!(self.0.len() as u32, d.count);
            let last = &self.0[self.0.len() - 32..];
            Tail {
                delimiter: d.count,
                window: last.iter().fold(0, |w, b| w << 1 | u32::from(*b)),
            }
        }
    }

    impl Block for Bits {
        fn ring(&self) -> &[AtomicU8; RING] {
            &self.1
        }
        fn received(&self) -> u32 {
            unreachable!()
        }
        fn wake_after(&mut self, _: u32) {}
        fn wake_on_word(&mut self) {}
        fn put(&mut self, _: Sm, _: u32) {}
        fn pending(&self, _: Sm) -> usize {
            0
        }
        fn exec(&mut self, _: Sm, _: u16) {}
        fn exec_if_quiet(&mut self, _: Sm, _: u16) -> bool {
            false
        }
        fn address(&self, _: Sm) -> u8 {
            0
        }
        fn clear(&mut self, _: Sm) {}
        fn enable(&mut self) {}
        fn settle(&mut self) {}
        fn rx_is_high(&self) -> bool {
            true
        }
        fn rx_has_fallen(&self) -> bool {
            false
        }
        fn take_rx_fall(&mut self) -> bool {
            false
        }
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
            let mut ring = Bits::new(vec![true; 11]);
            for b in &raw {
                let e = d.feed(*b, false);
                ring.0.push(*b);
                if e == Event::CrcDue {
                    tail = Some(d.tail(ring.at(d.count)));
                }
                seen.push(e);
            }
            assert_eq!(tail, Some(ring.tail(&d)), "{f:?}");
            seen.extend([false, true].map(|b| d.feed(b, false)));
            seen.extend((0..7).map(|_| d.feed(true, false)));
            seen.retain(|e| *e != Event::None);
            let whole = [Event::Start, Event::CrcDue, Event::End];
            assert_eq!(seen, whole, "{f:?}");
            assert_eq!(d.frame(), f);
        }
    }

    /// Groups of bits, and whole words of a good bus, mean what the single
    /// bits do, on a good bus and on a bad one.
    #[test]
    fn groups_of_bits() {
        let mut rng = Rng(5);
        let (mut one, mut many) = (Decoder::new(), Decoder::new());
        let mut bus = Bits::new(Vec::new());
        let (mut ends, mut errors, mut remote, mut fast) = (0, 0, 0, 0);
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
            bus.0.append(&mut raw);
        }
        let ours = |count: u32| count / 512 % 2 == 0;
        while many.count as usize + 200 < bus.0.len() {
            let from = many.count;
            let mut left = rng.range(1, 60) as u32;
            let mut events = Vec::new();
            loop {
                if left == 0 {
                    // The CRC bits in the last word taken are not looked at
                    // before the next ones.
                    if many.state != State::Stuffed(Part::Crc) {
                        break;
                    }
                    left = 1;
                }
                let before = many.count;
                if left >= 4 && before % 4 == 0 {
                    match many.run(bus.at(before), left / 4) {
                        Stop::No => {}
                        Stop::Start(at) => {
                            assert!(before <= at && at < many.count);
                            events.push((at + 1, Event::Start, None));
                        }
                        Stop::CrcDue(tail) => events.push((0, Event::CrcDue, Some(tail))),
                    }
                    left -= many.count - before;
                    fast += many.count - before;
                    if many.count != before {
                        continue;
                    }
                }
                let n = left.min(rng.range(1, 8) as u32);
                let w = raw(bus.at(before), before + n) << (32 - n);
                let (taken, e) = many.take(w, n, ours(from));
                assert!((1..=n).contains(&taken));
                left -= taken;
                match e {
                    Event::None => {}
                    Event::CrcDue => events.push((0, e, Some(many.tail(bus.at(many.count))))),
                    e => events.push((many.count, e, None)),
                }
            }
            let mut single = Vec::new();
            while one.count != many.count {
                match one.feed(bus.0[one.count as usize], ours(from)) {
                    Event::None => {}
                    // The place of this one differs, but not what it says.
                    Event::CrcDue => {
                        single.push((0, Event::CrcDue, Some(one.tail(bus.at(one.count)))))
                    }
                    e => single.push((one.count, e, None)),
                }
            }
            assert_eq!(events.len(), single.len(), "{events:?} {single:?}");
            for (many, one) in events.iter().zip(&single) {
                // An error in the CRC is noticed at the end of the group.
                assert_eq!((many.1, many.2), (one.1, one.2));
                assert!(many.0.abs_diff(one.0) < 12, "{many:?} {one:?}");
            }
            assert_eq!(many.state, one.state);
            assert_eq!((many.level, many.equal), (one.level, one.equal));
            if let State::Stuffed(_) = one.state {
                assert_eq!((many.missing, many.bits), (one.missing, one.bits));
                assert_eq!((many.crc, many.bits_left()), (one.crc, one.bits_left()));
            }
            for (_, e, _) in events {
                errors += usize::from(matches!(e, Event::Error(_)));
                if e == Event::End {
                    assert_eq!(one.frame(), many.frame());
                    assert_eq!(one.acknowledged(), many.acknowledged());
                    ends += 1;
                    remote += usize::from(one.frame().is_remote());
                }
            }
        }
        assert!(ends > 10_000 && errors > 5_000 && remote > 1_000);
        assert!(fast as usize > bus.0.len() / 4, "{fast} of {}", bus.0.len());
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
        let bits = 39 + 64 + CRC_BITS;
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
