// SPDX-License-Identifier: MIT OR Apache-2.0

//! The CPU's part of the controller: everything between the received bits in
//! memory and whole frames.

use crate::codec::{Decoder, Encoded, Event, Stop, Tail, leading_ones, raw};
use crate::programs::{
    ACK_TOP, COUNTS_PER_BIT, IDLE_COUNT, RX_POLL, TX_BIT, TX_COUNT, TX_PARK, TX_STOP, WORD_BITS,
    exec, is_counting,
};
use crate::{Frame, Id};
use core::sync::atomic::{AtomicU8, Ordering};

/// One of the three state machines that run a program of the controller's. The
/// fourth is the timer behind [`Block::wake_after`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Sm {
    /// State machine 0: bit clock and sampler.
    Receive = 0,
    /// State machine 1: transmitter.
    Transmit = 1,
    /// State machine 2: acknowledge.
    Acknowledge = 2,
}

/// Words of received bits that a [`Block`] keeps.
pub const RING: usize = 256;

/// The PIO block's registers, as far as the controller uses them, and the
/// received bits.
///
/// Something other than the CPU, such as a DMA channel, moves each word of
/// [`WORD_BITS`] bits from the receiver's RX FIFO to the next place of a ring
/// of [`RING`] words, so that a late interrupt loses none.
///
/// The implementation sets the block up before [`Node::start`]: out of
/// reset, [`PROGRAM`](crate::programs::PROGRAM) loaded, the three state
/// machines configured by [`setup`](crate::programs::setup) with the same
/// divider, stopped, and the ring empty. CAN TX needs a pull-up until then,
/// because the PIO drives a pin low after reset.
///
/// A call sees the effect of all calls before it: what `put` wrote counts in
/// `pending`. How long the calls take is free but for
/// [`exec_if_quiet`](Self::exec_if_quiet).
pub trait Block {
    /// The bits written to the ring since the start, whole words of them. It
    /// wraps at 32 bits.
    fn received(&self) -> u32;
    /// The ring. Word `n` since the start is at `n % RING`: it has bits `4 * n`
    /// to `4 * n + 3`, the first of them highest, and nothing above them.
    fn ring(&self) -> &[AtomicU8; RING];
    /// Request the interrupt after this many bit times (1 to 160), in place of
    /// any request before.
    fn wake_after(&mut self, bits: u32);
    /// Request it as soon as there is another word, in place of any request
    /// before.
    ///
    /// The ring must go on filling meanwhile: this interrupt can be late, too.
    fn wake_on_word(&mut self);
    /// Write a word to a machine's TX FIFO. There is room.
    fn put(&mut self, sm: Sm, word: u32);
    /// Words in a machine's TX FIFO.
    fn pending(&self, sm: Sm) -> usize;
    /// Force an instruction (`SMx_INSTR`), and leave the machine a PIO cycle
    /// to take it before the next call.
    fn exec(&mut self, sm: Sm, instruction: u16);
    /// [`exec`](Self::exec) if CAN RX has not fallen since the edge was last
    /// taken; `false` if it has. The write must follow the look at the edge
    /// latch at once, with no interrupt between the two and no code from
    /// flash. After more than half a bit time a frame of ours could start
    /// inside another node's.
    fn exec_if_quiet(&mut self, sm: Sm, instruction: u16) -> bool;
    /// The address a machine is at (`SMx_ADDR`).
    fn address(&self, sm: Sm) -> u8;
    /// Empty a machine's FIFOs (a change of `FJOIN`), then restart it
    /// (`SM_RESTART`), which empties its shift registers' counters.
    fn clear(&mut self, sm: Sm);
    /// Enable the three machines together, their dividers restarted.
    fn enable(&mut self);
    /// Wait for at least four PIO cycles. That long a forced OUT can wait
    /// for its word, and another instruction would replace it.
    fn settle(&mut self);
    /// The level of CAN RX.
    fn rx_is_high(&self) -> bool;
    /// Whether CAN RX has fallen since the edge was last taken (the raw
    /// edge latch in `IO_BANK0_INTR`).
    fn rx_has_fallen(&self) -> bool;
    /// The same, and forget the edge. An edge that is not reported must not
    /// be forgotten.
    fn take_rx_fall(&mut self) -> bool;
}

/// The error a frame ended with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BusError {
    /// A bit read back differs from the bit sent.
    Bit,
    /// Six equal bits in a row.
    Stuff,
    /// A wrong checksum.
    Crc,
    /// A dominant bit where the format has a recessive one.
    Form,
    /// Nobody acknowledged our frame.
    Acknowledge,
}

/// How far the controller takes part in the bus, from its error counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BusState {
    /// Takes part and signals errors.
    Active,
    /// A counter reached 128: takes part, and no longer signals errors.
    Passive,
    /// The transmit error counter passed 255: off the bus until
    /// [`Node::recover`].
    Off,
}

/// Accepts the frames whose identifier equals `id` in the bits set in
/// `mask`. A standard filter never accepts an extended frame, nor the other
/// way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    /// The identifier.
    pub id: Id,
    /// The bits that count.
    pub mask: u32,
}

impl Filter {
    fn accepts(&self, id: Id) -> bool {
        let differs = match (self.id, id) {
            (Id::Standard(a), Id::Standard(b)) => u32::from(a.as_raw() ^ b.as_raw()),
            (Id::Extended(a), Id::Extended(b)) => a.as_raw() ^ b.as_raw(),
            _ => return false,
        };
        differs & self.mask == 0
    }
}

/// Settings of a [`Node`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Never drive the bus: no frames, no acknowledge, no error flags.
    pub listen_only: bool,
    /// Which frames to deliver; all when every entry is `None`. A frame no
    /// filter accepts is still acknowledged.
    pub filters: [Option<Filter>; 4],
}

/// Counts since [`Node::new`]; they wrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Counters {
    /// Frames delivered.
    pub received: u32,
    /// Frames sent and acknowledged.
    pub sent: u32,
    /// Frames of others that ended in an error.
    pub receive_errors: u32,
    /// Attempts to send that ended in an error.
    pub transmit_errors: u32,
    /// Attempts to send that lost the arbitration.
    pub arbitration_lost: u32,
    /// Frames that were neither acknowledged nor delivered, because the
    /// caller had no room for them.
    pub refused: u32,
    /// Acknowledges that came too late to be sent.
    pub late_acknowledges: u32,
    /// Times [`Node::poll`] came so late that received bits were dropped.
    pub overruns: u32,
}

/// Names a frame given to [`Node::enqueue`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TxToken(u32);

/// What became of a frame to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Outcome {
    /// Sent, and acknowledged by at least one node.
    Sent,
    /// Given up after [`Node::cancel`].
    Cancelled,
}

/// Why a frame was not queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EnqueueError {
    /// The transmit queue is full.
    Full,
    /// The node only listens.
    ListenOnly,
}

/// What one [`Node::poll`] brought.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// A received frame.
    pub frame: Option<Frame>,
    /// A frame that left the transmit queue.
    pub done: Option<(TxToken, Outcome)>,
    /// The last error seen on the bus.
    pub error: Option<BusError>,
    /// There is more to report: call [`Node::poll`] again at once. No
    /// interrupt has been requested.
    pub more: bool,
}

/// Received bits that make [`Node::poll`] give up on what it missed: the ring
/// without the 32 bits before the present ones, which are looked at again,
/// and as many that can come in the meantime.
const OVERRUN: u32 = RING as u32 * WORD_BITS - 64;

/// An error flag that starts in the end of frame's last bit, or later, hits
/// the next frame. It is only sent with this many bits to spare: up to 3
/// bits of a word the receiver has not pushed yet, and what the handler and
/// the forced start take.
const FLAG_MARGIN: u32 = 8;

/// After this many recessive bits the bus looks like the end of a frame. A
/// receiver that misread the length finds an error there and still believes
/// that much of the frame is to come. So its flag waits for a dominant bit,
/// which shows that the frame goes on; after [`FRAME_OVER`] it is too late
/// for one. A flag has to start before the last bit of the end of frame, and
/// up to 3 bits are not pushed yet, and one or two pass until it starts.
const FLAG_WAITS: u32 = 3;

/// Recessive bits at the end of a frame: the acknowledge delimiter and the
/// end of frame.
const FRAME_OVER: u32 = 8;

/// The receiver is parked after this many bits of free bus: not where the
/// next frame starts on a busy one.
const FREE_BITS: u32 = 24;

/// Bits after the CRC delimiter that make a frame count: the acknowledge slot
/// and delimiter and, for a receiver, all but one of the end of frame. Its
/// transmitter waits for the last one.
const END: u32 = 8;
const OUR_END: u32 = 9;

/// [`Node::poll`] goes on with what has come in the meantime until so many bits
/// have. The interrupt has to end even if the bus is faster than the CPU.
const LONGEST: u32 = 240;

/// The same for all polls of one interrupt: more than it takes to catch up
/// after one that was nearly too late.
const CATCH_UP: u32 = 1_500;

/// Bits that may come while fewer were looked at. More are no delay: then the
/// bus is too fast.
const GROWTH: u32 = 100;

/// The acknowledge machine's X and Y stay so many bits apart. That is longer than
/// any interrupt is held up, and rules out one frame in 30 000.
const APART: u32 = 1 << 17;

/// How often to look at a bus on which a frame can start. In the worst case
/// one without data started right after the last look: then there are 10 bits
/// left to prepare its acknowledge.
const LOOK: u32 = 24;

/// How long before the last data bit most of a frame is looked at, so that this
/// is over when the bit comes.
const EARLY: u32 = 14;

/// Bits to the first look at a frame that ended a sleep: its length is known
/// then, but for stuff bits.
const HEADER: u32 = 20;

/// The transmitter believes it is sending, and the bus has been free for this
/// many bits.
const UNHEARD: u32 = 32;

/// The frame on the bus is not the one the transmitter holds. What that means
/// for ours goes by where the transmitter is once all received bits are
/// looked at: with some delay in the look, ours can be a later one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Doubt {
    /// Ours was recessive in the arbitration field, and the bus dominant.
    Outranked,
    /// The other way round: the transmitter has no part in this frame, or it
    /// does not reach the bus.
    Unseen,
    /// A bit that differs elsewhere, or what became of the frame after it.
    Error(BusError),
}

struct Slot {
    encoded: Encoded,
    token: u32,
    cancelled: bool,
}

/// The CAN protocol, with a transmit queue of `TX` frames.
///
/// [`poll`](Self::poll) is the interrupt handler's work. It has 11 bit times
/// from the interrupt request for an acknowledge to be in time, and most often
/// more. The other methods that take the block must not be interrupted by it.
// What every look needs comes first, the smallest at the very start: the CPU
// reaches 32 bytes there with one instruction, and 128 bytes by words.
#[repr(C)]
pub struct Node<const TX: usize> {
    state: BusState,
    /// Every bit of the frame on the bus is as we sent it.
    ours: bool,
    /// The rest of the frame was as expected at the first look.
    tail_checked: bool,
    /// CAN RX had not fallen since the poll before, at the last one.
    quiet: bool,
    /// The receiver waits for the next falling edge and pushes nothing.
    parked: bool,
    /// The bus was too fast: the bits up to the next look are left out.
    gave_up: bool,
    /// The transmitter may still be driving the bus and has to stop. It
    /// does by itself only at a recessive bit that it reads dominant.
    halt: bool,
    /// The frame on the bus is for us, and there was room for it.
    deliver: bool,
    /// The last acknowledge command was in time.
    answered: bool,
    /// The next look is at the middle of a frame of another node, and there is
    /// nothing else to do.
    simple: bool,
    /// Frames in the slots.
    queued: u32,
    /// The bits received when that was last looked at. The decoder is behind
    /// while there is nothing to decide.
    received: u32,
    /// The frame on the bus is ours up to this bit, and not decoded.
    matched: Option<u32>,
    /// The rest of the frame on the bus, once it is known, for a frame of
    /// another node.
    tail: Option<Tail>,
    /// An error flag is due, with this many bits left for it.
    flag: Option<u32>,
    /// Position of the CRC delimiter in the last acknowledge command.
    armed: Option<u32>,
    decoder: Decoder,

    /// What this poll has brought.
    report: Report,
    /// The bit count when the acknowledge machine's Y was last put out of
    /// the way of its X.
    apart_since: Option<u32>,
    /// The slot the transmitter holds.
    loaded: Option<usize>,
    /// The frame on the bus is not ours, although the transmitter holds one.
    doubt: Option<Doubt>,
    /// The bit count before the start of the frame on the bus.
    start: u32,
    /// The bit count when the transmitter was first seen sending on a free
    /// bus.
    unheard: Option<u32>,
    /// Dominant bits in a row, for the rule on a bus that is held dominant.
    dominant: u32,
    transmit_errors: u16,
    receive_errors: u16,
    /// Bus-off: sequences of 11 recessive bits still to see, once recovery
    /// was asked for, and the bits of the present one.
    recovery: Option<u8>,
    recovery_run: u8,
    /// The error the bus last showed was on a frame of ours.
    ours_failed: bool,
    /// An error-passive node leaves the bus to others after a frame.
    suspend: bool,

    /// The bits received at the first poll of this interrupt.
    since: u32,
    /// From this bit count on the acknowledge machine has all the bits it
    /// compares, after it was cleared.
    complete: Option<u32>,
    counters: Counters,
    next_token: u32,
    config: Config,
    slots: [Option<Slot>; TX],
}

impl<const TX: usize> Node<TX> {
    /// A node that has not started.
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            counters: Counters {
                received: 0,
                sent: 0,
                receive_errors: 0,
                transmit_errors: 0,
                arbitration_lost: 0,
                refused: 0,
                late_acknowledges: 0,
                overruns: 0,
            },
            state: BusState::Active,
            transmit_errors: 0,
            receive_errors: 0,
            recovery: None,
            recovery_run: 0,
            decoder: Decoder::new(),
            received: 0,
            tail: None,
            tail_checked: false,
            matched: None,
            dominant: 0,
            ours_failed: false,
            flag: None,
            halt: false,
            armed: None,
            complete: None,
            apart_since: None,
            answered: false,
            simple: false,
            deliver: false,
            slots: [const { None }; TX],
            queued: 0,
            since: 0,
            next_token: 0,
            loaded: None,
            ours: false,
            doubt: None,
            start: 0,
            unheard: None,
            suspend: false,
            quiet: false,
            parked: false,
            gave_up: false,
            report: Report {
                frame: None,
                done: None,
                error: None,
                more: false,
            },
        }
    }

    /// Start the state machines of a block that has just been set up. The
    /// node joins the bus at its next free moment.
    pub fn start(&mut self, b: &mut impl Block) {
        b.exec(Sm::Transmit, exec::PIN_HIGH);
        b.exec(Sm::Transmit, exec::PIN_OUTPUT);
        b.exec(Sm::Transmit, exec::jmp(TX_PARK));
        b.exec(Sm::Receive, exec::Y_ONES);
        b.exec(Sm::Receive, exec::jmp(RX_POLL));
        b.exec(Sm::Acknowledge, exec::X_ONES);
        b.exec(Sm::Acknowledge, exec::Y_ZERO);
        self.apart_since = Some(self.received);
        b.exec(Sm::Acknowledge, exec::jmp(ACK_TOP));
        b.enable();
        b.wake_after(LOOK);
    }

    /// The counts so far.
    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Choose which frames to deliver, from the next one on
    /// ([`Config::filters`]).
    pub fn set_filters(&mut self, filters: [Option<Filter>; 4]) {
        self.config.filters = filters;
    }

    /// The state of the node.
    pub fn state(&self) -> BusState {
        self.state
    }

    /// The transmit and the receive error counter.
    pub fn error_counters(&self) -> (u16, u16) {
        (self.transmit_errors, self.receive_errors)
    }

    /// Queue a frame. The lowest identifier goes first, and frames with
    /// equal identifiers in the order they came. A frame is repeated until
    /// it is acknowledged or cancelled.
    pub fn enqueue(
        &mut self,
        b: &mut impl Block,
        encoded: Encoded,
    ) -> Result<TxToken, EnqueueError> {
        if self.config.listen_only {
            return Err(EnqueueError::ListenOnly);
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(EnqueueError::Full)?;
        let token = self.next_token;
        self.next_token = token.wrapping_add(1);
        *slot = Some(Slot {
            encoded,
            token,
            cancelled: false,
        });
        self.queued += 1;
        self.simple = false;
        self.load(b);
        Ok(TxToken(token))
    }

    /// Take a frame back. `true`: it is gone, and there will be no report.
    /// `false`: it is on its way or was sent already; a report follows, or
    /// has been given. After an overrun a frame that is gone may still be on
    /// its way.
    pub fn cancel(&mut self, b: &mut impl Block, token: TxToken) -> bool {
        let found = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.token == token.0));
        let Some(i) = found else { return false };
        if self.loaded == Some(i) && !self.take_back(b) {
            if let Some(Some(s)) = self.slots.get_mut(i) {
                s.cancelled = true;
            }
            return false;
        }
        self.remove(i);
        self.load(b);
        true
    }

    /// Leave the bus-off state: after 128 times 11 recessive bits the node
    /// is active again, with its queue as it was. Nothing in another state.
    pub fn recover(&mut self, b: &mut impl Block) {
        if self.state == BusState::Off && self.recovery.is_none() {
            self.recovery = Some(128);
            self.recovery_run = 0;
            self.unpark(b, LOOK);
        }
    }

    /// Process what has been received. `room` is how many more frames the
    /// caller can take: a frame there is no room for is not acknowledged.
    ///
    /// Call it again as long as the report says that there is
    /// [`more`](Report::more).
    #[inline(never)]
    pub fn poll(&mut self, b: &mut impl Block, room: usize) -> &Report {
        let first = !self.report.more;
        let r = &mut self.report;
        (r.frame, r.done, r.error, r.more) = (None, None, None, false);
        if core::mem::take(&mut self.simple) && self.look_inside(b, room) {
            return &self.report;
        }
        if self.parked {
            // A frame has started, and for now there is nothing else to know.
            // If the word was a late one from before the sleep, wake up.
            self.unpark(b, HEADER);
            self.quiet = false;
            return &self.report;
        }
        let fell = b.take_rx_fall();
        let mut now = b.received();
        // With an edge taken by the poll before, the bits after it are in
        // the words that have come since.
        self.quiet = !fell && (self.quiet || now != self.received);
        let started = now;
        if first {
            self.since = now;
        }
        loop {
            self.received = now;
            let bits = now.wrapping_sub(self.decoder.count());
            if bits > OVERRUN || core::mem::take(&mut self.gave_up) {
                self.overrun(b);
            }
            // In this order: a transmitter that still counts has no part in
            // any of the frames received.
            let at = b.address(Sm::Transmit);
            self.process(b, at, room);
            let full = self.has_report();
            let too_slow = now.wrapping_sub(self.since) > CATCH_UP;
            if full && now.wrapping_sub(self.decoder.count()) >= WORD_BITS {
                if too_slow {
                    self.give_up(b);
                } else {
                    self.report.more = true;
                }
                break;
            }
            now = b.received();
            let more = now.wrapping_sub(self.received);
            let too_long = now.wrapping_sub(started) > LONGEST;
            if self.queued != 0 || self.halt || self.flag.is_some() {
                if more != 0 && self.needs_all_bits() && !too_long {
                    if full {
                        self.report.more = true;
                        break;
                    }
                    continue;
                }
                self.act(b);
            } else {
                self.tidy(b);
            }
            if self.park(b) {
                break;
            }
            // Not one round for each word that has come in the meantime: that
            // would follow the bus instead of waiting.
            let next = self.next_look();
            now = b.received();
            if !Self::has_come(next, now) {
                self.wake_at(b, next, now);
                break;
            }
            if full && !too_slow {
                self.report.more = true;
                break;
            }
            if full || too_long || more > bits.max(GROWTH) {
                self.give_up(b);
                break;
            }
        }
        &self.report
    }

    /// A short [`poll`](Self::poll) for most of the looks on a busy bus: more
    /// of a frame, up to the one that prepares its acknowledge. `false` when
    /// there is more to do.
    fn look_inside(&mut self, b: &mut impl Block, room: usize) -> bool {
        let now = b.received();
        let bits = now.wrapping_sub(self.decoder.count());
        if bits > OVERRUN {
            return false;
        }
        self.received = now;
        self.quiet = false;
        let next = match self.decoder.run(b, bits / WORD_BITS) {
            Stop::No if self.decoder.count() == now => match self.decoder.bits_to_decide() {
                Some(bits) => now.wrapping_add(bits),
                None => return false,
            },
            Stop::CrcDue(tail) => {
                self.acknowledge(b, tail, room);
                Self::first_look(tail.delimiter)
            }
            _ => return false,
        };
        let now = b.received();
        if Self::has_come(next, now) {
            return false;
        }
        self.wake_at(b, next, now);
        true
    }

    /// Whether what is to be done can depend on bits that have come since the
    /// last look: what became of our frame does, and whether there is time for
    /// an error flag.
    fn needs_all_bits(&self) -> bool {
        self.flag.is_some() || self.halt || self.loaded.is_some() && !self.ours
    }

    /// There is no place for another frame in the report.
    fn has_report(&self) -> bool {
        self.report.frame.is_some() || self.report.done.is_some()
    }

    /// Go through the bits received, up to the end of a frame or until more
    /// are needed. `at` is where the transmitter was after the last of them.
    #[inline(never)]
    fn process(&mut self, b: &mut impl Block, at: u8, room: usize) {
        while !self.has_report() {
            let count = self.decoder.count();
            let bits = self.received.wrapping_sub(count);
            if bits == 0 {
                return;
            }
            if let Some(matched) = self.matched {
                if !self.compare(b, matched) {
                    return;
                }
                continue;
            }
            if let Some(tail) = self.tail {
                if !self.compare_tail(b, tail) {
                    return;
                }
                continue;
            }
            // While a flag waits, every bit counts.
            let fast = self.state != BusState::Off && self.flag.is_none();
            if fast && count.is_multiple_of(WORD_BITS) {
                match self.decoder.run(b, bits / WORD_BITS) {
                    Stop::Start(start) => {
                        self.begin(start, at);
                        continue;
                    }
                    Stop::CrcDue(tail) => {
                        self.acknowledge(b, tail, room);
                        continue;
                    }
                    Stop::No if self.decoder.count() != count => continue,
                    Stop::No => {}
                }
                let held = self.decoder.run_held(b, bits / WORD_BITS);
                if held != 0 {
                    self.held_dominant(held);
                    continue;
                }
            }
            self.word(b, at, room);
        }
    }

    /// The bus shows something, such as noise, that takes longer to look at than
    /// to come. The interrupt has to end, and everything else gets its turn:
    /// what comes in the next while is not looked at.
    #[inline(never)]
    fn give_up(&mut self, b: &mut impl Block) {
        self.gave_up = true;
        b.wake_after(160);
    }

    /// Keep the acknowledge machine in order.
    fn tidy(&mut self, b: &mut impl Block) {
        self.finish_acknowledge(b);
        self.keep_apart(b);
    }

    /// What has to be done on the bus, for a frame of ours or an error flag.
    #[inline(never)]
    fn act(&mut self, b: &mut impl Block) {
        self.tidy(b);
        self.settle(b);
        self.retire_cancelled(b);
        if !self.stop_or_flag(b) {
            self.load(b);
        }
    }

    /// The bit count at which there will be something to decide.
    #[inline(never)]
    fn next_look(&self) -> u32 {
        let after = |bits| self.received.wrapping_add(bits);
        if self.matched.is_some() {
            let (arbitration, delimiter) = self.our_marks();
            let header = self.start.wrapping_add(HEADER);
            if self.is_before(header) && self.is_before(arbitration) {
                // An extended frame can lose against a standard one, which can
                // be over soon after the arbitration field of ours.
                if (arbitration.wrapping_sub(header) as i32) < 0 {
                    arbitration
                } else {
                    header
                }
            } else if self.is_before(arbitration) {
                // From here on it is known whether we have to acknowledge.
                arbitration
            } else if self.is_before(delimiter.wrapping_add(2)) {
                // After the edge of the acknowledge there are no more until
                // the next frame, so that ours can follow without a break.
                delimiter.wrapping_add(2)
            } else {
                delimiter.wrapping_add(OUR_END)
            }
        } else if let Some(Tail { delimiter, .. }) = self.tail {
            if self.tail_checked {
                delimiter.wrapping_add(END)
            } else {
                Self::first_look(delimiter)
            }
        } else if let Some(bits) = self.decoder.bits_to_decide() {
            self.decoder.count().wrapping_add(bits)
        } else if self.state == BusState::Off {
            after(32)
        } else if self.decoder.is_between_frames() || self.decoder.dominant_run() > 14 {
            after(LOOK)
        } else if self.decoder.is_waiting() && self.flag.is_none() {
            after(8)
        } else {
            after(WORD_BITS)
        }
    }

    /// Whether of `now` bits bit `count` is one.
    fn has_come(count: u32, now: u32) -> bool {
        now.wrapping_sub(count) as i32 >= 0
    }

    /// Ask for the interrupt when bit `count` has come, `now` bits have.
    fn wake_at(&mut self, b: &mut impl Block, count: u32, now: u32) {
        // Its word is complete at a multiple of the length, and the last look
        // up to a word ago.
        let bits = (count.wrapping_sub(now) as i32).clamp(1, 157) as u32;
        let bits = bits.next_multiple_of(WORD_BITS);
        let to_decide = self.matched.is_none() && self.decoder.bits_to_decide().is_some();
        self.simple = to_decide && self.queued == 0 && self.flag.is_none();
        let bits = if !to_decide {
            bits
        } else if bits > EARLY + WORD_BITS {
            // This one has to be in time for an acknowledge, but not with all
            // of these bits still to be looked at.
            bits - EARLY
        } else {
            bits - WORD_BITS / 2
        };
        b.wake_after(bits);
    }

    /// Up to where the rest of a frame is looked at first. That leaves out some
    /// bits of the CRC, so that an error flag is in time. With one frame in a
    /// hundred or fewer of those that are wrong it is not noticed yet.
    fn first_look(delimiter: u32) -> u32 {
        delimiter.wrapping_sub(6) & !(WORD_BITS - 1)
    }

    /// Whether bit `count` has not been received.
    fn is_before(&self, count: u32) -> bool {
        !Self::has_come(count, self.received)
    }

    /// The ring went round, or nearly.
    #[inline(never)]
    fn overrun(&mut self, b: &mut impl Block) {
        self.counters.overruns = self.counters.overruns.wrapping_add(1);
        let bits = self.received.wrapping_sub(self.decoder.count());
        self.decoder.lost(bits);
        self.recovery_run = 0;
        self.ours = false;
        self.matched = None;
        self.tail = None;
        self.doubt = None;
        self.unheard = None;
        self.flag = None;
        self.quiet = false;
        // Whether our frame went through is unknown: it is sent again.
        if !is_counting(b.address(Sm::Transmit)) {
            self.unload();
        }
    }

    /// A frame has started after `start` bits.
    fn begin(&mut self, start: u32, at: u8) {
        self.start = start;
        // A transmitter that still counts has no part in this frame.
        self.ours = self.loaded.is_some() && !is_counting(at);
        self.matched = self.ours.then_some(start);
        self.doubt = None;
        self.unheard = None;
        // The frame a flag was meant for is over.
        self.flag = None;
        self.ours_failed = false;
        self.suspend = false;
        self.deliver = false;
    }

    /// The rest of a word, bit by bit where it matters.
    #[inline(never)]
    fn word(&mut self, b: &mut impl Block, at: u8, room: usize) {
        let count = self.decoder.count();
        let taken = count % WORD_BITS;
        let word = b.ring().get((count / WORD_BITS) as usize % RING);
        let word = u32::from(word.map_or(0, |w| w.load(Ordering::Relaxed)));
        let mut w = word << (32 - WORD_BITS + taken);
        let mut left = WORD_BITS - taken;
        while left > 0 && !self.has_report() {
            let first = w >> 31 != 0;
            if self.state == BusState::Off {
                self.decoder.skip(first);
                self.recovery_bit(first);
                w <<= 1;
                left -= 1;
                continue;
            }
            let waiting = self.decoder.is_waiting();
            let (taken, event) = self.decoder.take(w, left, self.ours);
            w <<= taken;
            left -= taken;
            if waiting && !first {
                self.held_dominant(1);
            } else {
                self.dominant = self.decoder.dominant_run();
            }
            if let Some(flag) = self.flag {
                // From the sixth on others signal the error already.
                self.flag = flag
                    .checked_sub(taken)
                    .filter(|_| self.decoder.dominant_run() < 6);
            }
            match event {
                Event::None => {}
                Event::Start => {
                    self.begin(self.decoder.count().wrapping_sub(1), at);
                    return;
                }
                Event::CrcDue => {
                    let tail = self.decoder.tail(b);
                    self.acknowledge(b, tail, room);
                    return;
                }
                Event::Unacknowledged => {
                    // The transmitter sends the error flag by itself.
                    self.failed_to_send(BusError::Acknowledge);
                }
                Event::End => self.end(b),
                Event::Error(e) if self.ours => {
                    self.halt = true;
                    self.want_flag();
                    self.failed_to_send(e);
                }
                Event::Error(e) if matches!(self.doubt, Some(Doubt::Error(_))) => {
                    self.doubt = Some(Doubt::Error(e));
                    self.want_flag();
                }
                Event::Error(e) => self.failed_to_receive(e),
            }
        }
    }

    /// The bit counts after the arbitration field and after the CRC delimiter
    /// of our frame on the bus.
    fn our_marks(&self) -> (u32, u32) {
        let after = |bits| self.start.wrapping_add(bits);
        match self.loaded_slot() {
            Some(slot) => (after(slot.encoded.arbitration()), after(slot.encoded.len())),
            None => (self.start, self.start),
        }
    }

    fn loaded_slot(&self) -> Option<&Slot> {
        self.slots.get(self.loaded?)?.as_ref()
    }

    /// Compare the bus with the frame we send, from bit `matched` on. `false`
    /// when there is nothing more to do before other bits have come.
    fn compare(&mut self, b: &mut impl Block, mut matched: u32) -> bool {
        let Some(slot) = self.loaded_slot() else {
            // Cannot be: it stays loaded as long as it matches.
            self.matched = None;
            return true;
        };
        let delimiter = self.start.wrapping_add(slot.encoded.len());
        let to = if self.is_before(delimiter) {
            self.received
        } else {
            delimiter
        };
        while matched != to {
            let bits = to.wrapping_sub(matched).min(32);
            matched = matched.wrapping_add(bits);
            let sent = matched.wrapping_sub(self.start);
            let differ = (raw(b, matched) ^ slot.encoded.window(sent)) << (32 - bits);
            if differ != 0 {
                let same = leading_ones(!differ, bits);
                self.differs(sent - bits + same);
                return true;
            }
        }
        self.matched = Some(matched);
        if self.is_before(delimiter.wrapping_add(OUR_END)) {
            return false;
        }
        self.matched = None;
        if !self.trailer(b, delimiter, OUR_END, None) {
            self.decoder.whole(delimiter);
        }
        true
    }

    /// Raw bit `n` of the frame on the bus is not as we sent it. So for now
    /// it is another node's.
    #[inline(never)]
    fn differs(&mut self, n: u32) {
        self.ours = false;
        self.matched = None;
        let Some(slot) = self.loaded_slot() else {
            return;
        };
        let sent = slot.encoded.bit(n);
        // After five equal bits their opposite was a stuff bit.
        let before = slot.encoded.window(n) & 0x1F;
        let stuff = n >= 5 && before == if sent { 0 } else { 0x1F };
        self.doubt = Some(if stuff {
            Doubt::Error(BusError::Stuff)
        } else if n >= slot.encoded.arbitration() {
            Doubt::Error(BusError::Bit)
        } else if sent {
            Doubt::Outranked
        } else {
            Doubt::Unseen
        });
    }

    /// Compare the bus with the rest of a frame whose bits up to the CRC are
    /// known. `false` when there is nothing more to do before other bits have
    /// come.
    fn compare_tail(&mut self, b: &mut impl Block, tail: Tail) -> bool {
        let Tail { delimiter, window } = tail;
        if !self.tail_checked {
            let to = if self.is_before(delimiter) {
                Self::first_look(delimiter)
            } else {
                delimiter
            };
            if self.is_before(to) {
                return false;
            }
            if !self.is_as_expected(b, tail, to) {
                return true;
            }
            self.tail_checked = true;
        }
        if self.is_before(delimiter.wrapping_add(END)) {
            return false;
        }
        self.tail = None;
        if !self.trailer(b, delimiter, END, Some(window)) && raw(b, delimiter) == window {
            self.decoder.whole(delimiter);
        }
        // Else bit by bit, to find what is wrong.
        true
    }

    /// The first look at the rest of a frame.
    fn is_as_expected(&mut self, b: &impl Block, tail: Tail, to: u32) -> bool {
        let ahead = tail.delimiter.wrapping_sub(to);
        let good = raw(b, to) << ahead == tail.window & u32::MAX << ahead;
        if !good {
            self.tail = None;
        }
        good
    }

    /// If the bus showed `window` up to the CRC delimiter, then an acknowledge
    /// and the recessive bits up to the one `bits` after the delimiter, the
    /// frame counts. Without a window it is known to be right that far.
    fn trailer(
        &mut self,
        b: &mut impl Block,
        delimiter: u32,
        bits: u32,
        window: Option<u32>,
    ) -> bool {
        let end = delimiter.wrapping_add(bits);
        // To the end of the word, for the way that takes whole ones.
        let more = end.wrapping_neg() % WORD_BITS;
        let end = end.wrapping_add(more);
        let recessive = bits - 1 + more;
        let good = (1 << recessive) - 1;
        let is_good = match window {
            Some(window) => raw(b, end) == window << (recessive + 1) | good,
            None => raw(b, end) & ((2 << recessive) - 1) == good,
        };
        if is_good {
            self.decoder.over(end, recessive);
            self.end(b);
        }
        is_good
    }

    /// The frame on the bus counts.
    fn end(&mut self, b: &mut impl Block) {
        if self.ours {
            self.sent();
            return;
        }
        self.finish_acknowledge(b);
        self.doubt = None;
        self.receive_errors = match self.receive_errors {
            128.. => 119,
            n => n.saturating_sub(1),
        };
        self.update_state();
        // Without an acknowledge, ours or another one, it is sent again.
        let acknowledged = self.answered || self.decoder.acknowledged();
        if self.deliver && (acknowledged || self.config.listen_only) {
            self.counters.received = self.counters.received.wrapping_add(1);
            self.report.frame = Some(self.decoder.frame());
        }
    }

    /// What became of our frame, if the bus did not show it as we sent it.
    fn settle(&mut self, b: &mut impl Block) {
        if self.loaded.is_none() || self.ours {
            return;
        }
        let at = b.address(Sm::Transmit);
        if is_counting(at) {
            self.doubt = None;
            self.unheard = None;
            return;
        }
        let parked = at == TX_PARK;
        match self.doubt.take() {
            Some(Doubt::Error(e)) => {
                self.halt = !parked;
                self.failed_to_send(e);
            }
            _ if parked => self.lost_arbitration(),
            Some(Doubt::Unseen) => {
                self.halt = true;
                self.failed_to_send(BusError::Bit);
            }
            // It is about to stop.
            Some(Doubt::Outranked) => self.doubt = Some(Doubt::Outranked),
            None if !self.decoder.is_idle() => self.unheard = None,
            // The transceiver is dead or its power is off, unless the start of
            // the frame just has not been received yet.
            None => {
                let since = *self.unheard.get_or_insert(self.received);
                if self.received.wrapping_sub(since) >= UNHEARD {
                    self.halt = true;
                    self.failed_to_send(BusError::Bit);
                    self.flag = None;
                }
            }
        }
    }

    fn lost_arbitration(&mut self) {
        self.counters.arbitration_lost = self.counters.arbitration_lost.wrapping_add(1);
        self.unload();
    }

    fn sent(&mut self) {
        self.ours = false;
        self.suspend = self.state == BusState::Passive;
        self.transmit_errors = self.transmit_errors.saturating_sub(1);
        self.update_state();
        self.counters.sent = self.counters.sent.wrapping_add(1);
        if let Some(i) = self.loaded.take()
            && let Some(slot) = self.remove(i)
        {
            self.report.done = Some((TxToken(slot.token), Outcome::Sent));
        }
    }

    /// `halt` says whether the transmitter still has to stop: it does by
    /// itself only at a recessive bit that it reads dominant.
    fn failed_to_send(&mut self, e: BusError) {
        self.report.error = Some(e);
        self.counters.transmit_errors = self.counters.transmit_errors.wrapping_add(1);
        self.ours = false;
        self.ours_failed = true;
        self.suspend = self.state == BusState::Passive;
        // A passive node alone on a bus stays passive.
        if !(e == BusError::Acknowledge && self.state == BusState::Passive) {
            self.transmit_errors += 8;
        }
        if !self.decoder.is_waiting() {
            // Without an acknowledge the transmitter sends the flag by itself.
            if e != BusError::Acknowledge {
                self.want_flag();
            }
            self.dominant = self.decoder.dominant_run();
            self.decoder.abort();
        }
        self.tail = None;
        self.unheard = None;
        self.unload();
        self.update_state();
    }

    fn failed_to_receive(&mut self, e: BusError) {
        self.report.error = Some(e);
        self.counters.receive_errors = self.counters.receive_errors.wrapping_add(1);
        self.receive_errors = (self.receive_errors + 1).min(255);
        self.want_flag();
        self.update_state();
    }

    /// Signal an error in the frame on the bus, unless others already do.
    fn want_flag(&mut self) {
        if self.state == BusState::Active
            && !self.config.listen_only
            && self.decoder.dominant_run() < 6
        {
            self.flag = Some(self.decoder.bits_left());
        }
    }

    /// So many more dominant bits after an error: every 8 of them count as a
    /// further error, the first time after 14.
    fn held_dominant(&mut self, bits: u32) {
        if self.decoder.dominant_run() == bits {
            self.dominant = 0;
        }
        self.dominant += bits;
        if self.dominant < 14 {
            return;
        }
        while self.dominant >= 14 {
            self.dominant -= 8;
            if self.ours_failed {
                self.transmit_errors += 8;
            } else {
                self.receive_errors = (self.receive_errors + 8).min(255);
            }
        }
        self.update_state();
    }

    fn update_state(&mut self) {
        self.state = if self.transmit_errors > 255 {
            self.recovery = None;
            self.decoder.abort();
            BusState::Off
        } else if self.transmit_errors.max(self.receive_errors) > 127 {
            BusState::Passive
        } else {
            BusState::Active
        };
    }

    fn recovery_bit(&mut self, bit: bool) {
        self.recovery_run = if bit { self.recovery_run + 1 } else { 0 };
        if self.recovery_run < 11 {
            return;
        }
        self.recovery_run = 0;
        self.recovery = self.recovery.map(|n| n.saturating_sub(1));
        if self.recovery == Some(0) {
            self.recovery = None;
            self.transmit_errors = 0;
            self.receive_errors = 0;
            self.dominant = 0;
            self.decoder.lost(0);
            self.update_state();
        }
    }

    /// The whole of the frame but its CRC has been received, so every bit
    /// up to the delimiter is known. The acknowledge machine gets its
    /// position and the 32 bits that must have come before.
    #[inline(never)]
    fn acknowledge(&mut self, b: &mut impl Block, tail: Tail, room: usize) {
        self.tail = Some(tail);
        self.tail_checked = false;
        if self.wanted() {
            if room == 0 {
                self.counters.refused = self.counters.refused.wrapping_add(1);
                return;
            }
            self.deliver = true;
        }
        if self.config.listen_only {
            return;
        }
        self.finish_acknowledge(b);
        self.answered = false;
        let Tail { delimiter, window } = tail;
        // The machine puts the bits before the delimiter into Y, and until that
        // is put out of the way X, counting down, must not meet it: the machine
        // would take that for a command, and its count would be wrong from
        // then on. Such a frame is left for others to acknowledge, or for its
        // sender to repeat at another count.
        let meets = (!delimiter).wrapping_sub(window) < APART;
        // Without all its bits the machine takes a command and refuses it,
        // which would look like an acknowledge.
        let complete = self.complete.take();
        let incomplete = complete.is_some_and(|c| (delimiter.wrapping_sub(c) as i32) < 0);
        if !self.is_before(delimiter) || meets || incomplete {
            self.counters.late_acknowledges = self.counters.late_acknowledges.wrapping_add(1);
            return;
        }
        b.put(Sm::Acknowledge, !delimiter);
        b.put(Sm::Acknowledge, window);
        b.put(Sm::Acknowledge, !delimiter);
        b.exec(Sm::Acknowledge, exec::Y_FROM_FIFO);
        self.armed = Some(delimiter);
    }

    fn wanted(&self) -> bool {
        let id = self.decoder.id();
        let mut filters = self.config.filters.iter().flatten().peekable();
        filters.peek().is_none() || filters.any(|f| f.accepts(id))
    }

    /// Clean up after an acknowledge command whose position has passed.
    fn finish_acknowledge(&mut self, b: &mut impl Block) {
        let Some(delimiter) = self.armed else { return };
        // Two bits later the machine is certainly done with it.
        if self.is_before(delimiter.wrapping_add(2)) {
            return;
        }
        self.armed = None;
        self.answered = b.pending(Sm::Acknowledge) == 0;
        if !self.answered {
            // It came too late: the window and the position are still there.
            self.counters.late_acknowledges = self.counters.late_acknowledges.wrapping_add(1);
            self.clear_acknowledge(b);
        }
        // Y holds received bits now.
        self.apart_since = None;
    }

    /// Take the last acknowledge command back. At its position the machine lets
    /// go of the pin if the frame is not the one expected, in the middle of an
    /// error flag: the sender would take the bit before that for an
    /// acknowledge.
    fn disarm(&mut self, b: &mut impl Block) {
        if self.armed.take().is_none() {
            return;
        }
        // Any position but this one. A jump could skip a bit tick, and X
        // would be wrong from then on. If the machine has just reached the old
        // position, it is done with the pin 12 cycles later.
        b.exec(Sm::Acknowledge, exec::Y_ZERO);
        (0..3).for_each(|_| b.settle());
        self.clear_acknowledge(b);
        self.answered = false;
        self.apart_since = None;
        self.keep_apart(b);
    }

    /// Empty the acknowledge machine's FIFO. That also makes it forget the last
    /// 32 bits.
    fn clear_acknowledge(&mut self, b: &mut impl Block) {
        b.clear(Sm::Acknowledge);
        // Up to a word of the bits so far is not counted yet.
        self.complete = Some(b.received().wrapping_add(WORD_BITS + 32));
    }

    /// Between commands the acknowledge machine's X, counting down, must not
    /// meet its Y, or the machine would wait for a command in the wrong
    /// place. Y is put half of X's range away, and again long before X has
    /// come that far.
    fn keep_apart(&mut self, b: &mut impl Block) {
        let near = |since| self.received.wrapping_sub(since) >= 1 << 30;
        if self.armed.is_none() && self.apart_since.is_none_or(near) {
            self.apart_since = Some(self.received);
            b.put(Sm::Acknowledge, !self.received ^ 1 << 31);
            b.exec(Sm::Acknowledge, exec::Y_FROM_FIFO);
        }
    }

    /// `true` when the transmitter now sends an error flag.
    fn stop_or_flag(&mut self, b: &mut impl Block) -> bool {
        let mut halt = core::mem::take(&mut self.halt);
        let mut flag = self.flag.take();
        if flag.is_some() {
            self.disarm(b);
        }
        // The bits that have come in the meantime count as well.
        let since = b.received().wrapping_sub(self.received);
        if !self.ours_failed {
            match self.decoder.recessive_run() + since {
                0..FLAG_WAITS => {}
                FLAG_WAITS..=FRAME_OVER => self.flag = flag.take(),
                _ => flag = None,
            }
        }
        if self.state == BusState::Off && self.loaded.is_some() {
            self.unload();
            halt = true;
        }
        if flag.is_some_and(|left| left >= FLAG_MARGIN + since) && self.state != BusState::Off {
            self.ours = false;
            self.unload();
            Self::stop_transmitter(b);
            b.put(Sm::Transmit, u32::MAX >> 6);
            b.exec(Sm::Transmit, exec::jmp(TX_BIT));
            b.settle();
            return true;
        }
        if halt {
            Self::stop_transmitter(b);
        }
        false
    }

    /// Whatever the transmitter was doing, the bus is not held dominant
    /// after the first of these writes.
    fn stop_transmitter(b: &mut impl Block) {
        b.exec(Sm::Transmit, exec::jmp(TX_STOP));
        b.clear(Sm::Transmit);
        b.settle();
    }

    /// The transmitter no longer holds a frame. The frame stays queued,
    /// unless it was cancelled.
    fn unload(&mut self) {
        if let Some(i) = self.loaded.take()
            && let Some(Some(slot)) = self.slots.get(i)
            && slot.cancelled
        {
            self.report.done = Some((TxToken(slot.token), Outcome::Cancelled));
            self.remove(i);
        }
    }

    fn remove(&mut self, i: usize) -> Option<Slot> {
        let slot = self.slots.get_mut(i)?.take()?;
        self.queued -= 1;
        Some(slot)
    }

    /// Unload a frame that has certainly not started: a transmitter that
    /// still counts when the bus has been dominant for a few cycles is 11
    /// bits away from starting. Not while the acknowledge machine may be
    /// driving the pin.
    fn take_back(&mut self, b: &mut impl Block) -> bool {
        if self.armed.is_some() || b.rx_is_high() {
            return false;
        }
        b.settle();
        if !is_counting(b.address(Sm::Transmit)) {
            return false;
        }
        Self::stop_transmitter(b);
        self.loaded = None;
        true
    }

    fn retire_cancelled(&mut self, b: &mut impl Block) {
        let Some(i) = self.loaded else { return };
        if let Some(Some(slot)) = self.slots.get(i)
            && slot.cancelled
        {
            let token = TxToken(slot.token);
            if self.take_back(b) {
                self.remove(i);
                self.report.done = Some((token, Outcome::Cancelled));
            }
        }
    }

    /// Give the transmitter the next frame, if it has none.
    fn load(&mut self, b: &mut impl Block) {
        if self.loaded.is_some() {
            return;
        }
        if self.state == BusState::Off {
            return;
        }
        // It may still be sending an error flag, or the recessive bits after
        // a frame.
        let parked = b.address(Sm::Transmit) == TX_PARK;
        if !parked && self.decoder.recessive_run() < 8 {
            return;
        }
        let next = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|s| (i, s)))
            .min_by_key(|(_, s)| (s.encoded.key(), s.token.wrapping_sub(self.next_token)));
        let Some((i, slot)) = next else { return };

        let mut count = IDLE_COUNT;
        if self.suspend {
            count += 8 * COUNTS_PER_BIT;
        }
        let mut quiet = false;
        if self.quiet && b.rx_is_high() && !b.rx_has_fallen() {
            // The bus has been free since the last dominant bit we know of:
            // for this many bits, less the quarter before the first sample.
            // But while a frame is held against what it should be, its bits
            // are not in that run.
            let held = self.matched.is_some() || self.tail.is_some();
            let run = if held {
                0
            } else {
                self.decoder.recessive_run()
            };
            let free = run * COUNTS_PER_BIT;
            count = count.saturating_sub(free.saturating_sub(COUNTS_PER_BIT / 4));
            quiet = true;
        }

        if parked {
            // The pin may be the acknowledge machine's now.
            b.clear(Sm::Transmit);
        } else {
            Self::stop_transmitter(b);
        }
        b.put(Sm::Transmit, IDLE_COUNT);
        b.settle();
        b.exec(Sm::Transmit, exec::ISR_FROM_FIFO);
        b.put(Sm::Transmit, count);
        b.settle();
        b.exec(Sm::Transmit, exec::Y_FROM_FIFO);
        for w in slot.encoded.words(self.state == BusState::Active) {
            b.put(Sm::Transmit, w);
        }
        b.settle();
        self.loaded = Some(i);
        self.unheard = None;
        self.doubt = None;
        self.unpark(b, LOOK);
        // The short count holds only if the bus is still free. A start of
        // frame that comes after this look is still there when the
        // transmitter begins to count.
        if quiet {
            if b.exec_if_quiet(Sm::Transmit, exec::jmp(TX_COUNT)) {
                return;
            }
            b.exec(Sm::Transmit, exec::Y_FROM_ISR);
        }
        b.exec(Sm::Transmit, exec::jmp(TX_COUNT));
    }

    /// Let the receiver sleep until the next start of frame, so that a free
    /// bus costs no interrupts, and tell whether it does. Not while we send: a
    /// frame that never shows on the bus must be noticed.
    fn park(&mut self, b: &mut impl Block) -> bool {
        // In a frame a forced instruction may cut a delay short, which moves
        // the sample until the next edge.
        if !self.quiet || self.decoder.recessive_run() < FREE_BITS {
            return false;
        }
        let free = match self.state {
            BusState::Off => self.recovery.is_none(),
            _ => self.decoder.is_idle() && self.loaded.is_none(),
        };
        self.parked = free && b.exec_if_quiet(Sm::Receive, exec::WAIT_LOW);
        if self.parked {
            b.wake_on_word();
        }
        self.parked
    }

    /// Wake the receiver, unless a falling edge has, and look at the bus after
    /// `bits`.
    fn unpark(&mut self, b: &mut impl Block, bits: u32) {
        // It goes on where it was: a jump could skip a bit tick, and the
        // acknowledge machine would count wrong from then on.
        if core::mem::take(&mut self.parked) {
            b.exec_if_quiet(Sm::Receive, exec::NOP);
            b.wake_after(bits);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Rng;
    use crate::common::frames::{random, raw as raw_bits, standard};
    use crate::common::world::{Place, US, World};
    use crate::programs::PROGRAM;

    /// A controller and a reference node, after `start` bits.
    fn world_after(start: u32) -> (World, usize, usize) {
        let mut w = World::new();
        let a = w.add_pio(Place::default());
        let b = w.add_reference(Place::default());
        w.run(5 * US);
        w.pio(a).pio.add_bits(start);
        w.with(a, |node, b| {
            node.decoder.lost(start);
            node.received = node.received.wrapping_add(start);
            node.keep_apart(b);
        });
        w.run(60 * US);
        (w, a, b)
    }

    /// The acknowledge machine keeps the end of a frame in Y until the next look,
    /// and must not come to that count before.
    #[test]
    fn x_does_not_meet_an_old_window() {
        let window = |f: &Frame| {
            let mut bits = raw_bits(f).0;
            bits.push(1);
            let end = bits[bits.len() - 32..].iter();
            let window = end.fold(0u32, |v, b| v << 1 | u32::from(*b));
            (window, bits.len() as u32)
        };
        let f = standard(0x123, &[1, 2, 3]);
        let (mut w, a, b) = world_after(0);
        w.send(b, f);
        while w.pio(a).node.armed.is_none() {
            w.run(US);
        }
        let first = w.pio(a).node.armed.unwrap() - window(&f).1;
        let mut rng = Rng(99);
        for after in [1, 6, 10, 14, 200] {
            let mut hits = 0;
            while hits < 3 {
                let f = random(&mut rng, 1);
                let (window, len) = window(&f);
                let start = (!window.wrapping_add(after)).wrapping_sub(first + len);
                if !start.is_multiple_of(RING as u32 * WORD_BITS) {
                    continue;
                }
                hits += 1;
                let (mut w, a, b) = world_after(start);
                if after == 200 {
                    // Later than that.
                    w.pio(a).latency = (300 * US, 300 * US);
                }
                w.send(b, f);
                w.run(150 * US);
                w.pio(a).latency = (2 * US, 2 * US);
                (0..10).for_each(|_| w.send(b, random(&mut rng, 1)));
                w.run_to(6_000 * US, |w| w.reference(b).outbox.is_empty());
                w.run(50 * US);
                assert_eq!(w.received(a).len(), 11, "{after} {}", w.story(a));
            }
        }
    }

    /// The bit count wraps, after 71 minutes at 1 Mbit/s, without a missed
    /// acknowledge: also when all frames before that were our own.
    #[test]
    fn the_bit_count_wraps() {
        for (start, own) in [
            (0x7FFF_FC00, 0),
            (0xFFFF_FC00, 0),
            (0x7FFF_FC00, 10),
            (0xFFFF_FC00, 10),
        ] {
            let (mut w, a, b) = world_after(start);
            let mut rng = Rng(3);
            (0..own).for_each(|_| w.send(a, random(&mut rng, 0)));
            w.run_to(6_000 * US, |w| w.pio(a).done.len() == own);
            (0..20).for_each(|_| w.send(b, random(&mut rng, 1)));
            w.run_to(6_000 * US, |w| w.reference(b).outbox.is_empty());
            assert!(w.pio(a).node.received.wrapping_sub(start) > 0x400);
            assert_eq!(w.received(a).len(), 20);
            assert!(w.reference(b).errors.is_empty(), "{}", w.story(b));
        }
    }

    /// The registers of a bus on which we only receive.
    struct Words {
        ring: [AtomicU8; RING],
        come: usize,
        acknowledges: usize,
    }

    impl Words {
        fn new() -> Self {
            Self {
                ring: [const { AtomicU8::new(0) }; RING],
                come: 0,
                acknowledges: 0,
            }
        }

        fn comes(&mut self, words: impl IntoIterator<Item = u32>) {
            for word in words {
                self.ring[self.come % RING] = AtomicU8::new(word as u8);
                self.come += 1;
            }
        }
    }

    impl Block for Words {
        fn received(&self) -> u32 {
            self.come as u32 * WORD_BITS
        }

        fn ring(&self) -> &[AtomicU8; RING] {
            &self.ring
        }

        fn wake_after(&mut self, bits: u32) {
            assert!((1..=160).contains(&bits));
        }

        fn wake_on_word(&mut self) {}

        fn put(&mut self, sm: Sm, _: u32) {
            self.acknowledges += usize::from(sm == Sm::Acknowledge);
        }
        fn pending(&self, _: Sm) -> usize {
            // As if it never came in time: the slot decides.
            1
        }
        fn exec(&mut self, _: Sm, _: u16) {}
        fn exec_if_quiet(&mut self, _: Sm, _: u16) -> bool {
            true
        }
        fn address(&self, _: Sm) -> u8 {
            TX_PARK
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
            true
        }
    }

    /// What has been received does not depend on when it is looked at.
    #[test]
    fn late_or_not() {
        let mut rng = Rng(6);
        let mut bits = vec![1; 16];
        for _ in 0..20_000 {
            let mut frame = crate::common::frames::raw(&random(&mut rng, 0)).0;
            // The slot is recessive now and then.
            let slot = u8::from(rng.range(0, 9) == 0);
            frame.extend([1, slot, 1, 1, 1, 1, 1, 1, 1, 1]);
            if rng.range(0, 3) == 0 {
                // A disturbance, and at times the error flags after it.
                let at = rng.range(0, frame.len() as i64 - 1) as usize;
                frame[at] ^= 1;
                if rng.range(0, 1) == 0 {
                    frame.truncate(at + 6);
                    frame.extend(vec![0; rng.range(6, 30) as usize]);
                    frame.extend([1; 8]);
                }
            }
            frame.extend(vec![1; rng.range(2, 20) as usize]);
            bits.append(&mut frame);
        }
        let word = |bits: &[u8]| bits.iter().fold(0, |w, b| w << 1 | u32::from(*b));
        let words: Vec<u32> = bits.chunks_exact(4).map(word).collect();
        let seen = [1, 2, 30, 200].map(|most| {
            let mut node = Node::<1>::new(Config::default());
            let mut b = Words::new();
            let (mut frames, mut errors) = (Vec::new(), Vec::new());
            while b.come < words.len() {
                let more = rng.range(1, most) as usize;
                b.comes(words[b.come..].iter().copied().take(more));
                // It would sleep on a free bus.
                node.quiet = false;
                loop {
                    let r = node.poll(&mut b, 1);
                    frames.extend(r.frame);
                    errors.extend(r.error);
                    if !r.more {
                        break;
                    }
                }
            }
            let c = node.counters();
            assert_eq!((c.overruns, c.refused), (0, 0));
            assert!(c.received > 10_000 && c.receive_errors > 1_000, "{c:?}");
            assert_eq!(b.acknowledges > 50_000, most <= 2, "{}", b.acknowledges);
            (frames, c.receive_errors, node.error_counters())
        });
        for other in &seen[1..] {
            assert_eq!(seen[0].0.len(), other.0.len());
            assert!(seen[0] == *other);
        }
    }

    /// A block that answers anything.
    struct Noise(Rng, Words);

    impl Block for Noise {
        fn received(&self) -> u32 {
            self.1.received()
        }

        fn ring(&self) -> &[AtomicU8; RING] {
            &self.1.ring
        }

        fn wake_after(&mut self, _: u32) {}

        fn wake_on_word(&mut self) {}

        fn put(&mut self, _: Sm, _: u32) {}
        fn pending(&self, _: Sm) -> usize {
            self.0.0 as usize % 3
        }
        fn exec(&mut self, _: Sm, _: u16) {
            self.0.next();
        }
        fn exec_if_quiet(&mut self, _: Sm, _: u16) -> bool {
            self.0.next() & 1 != 0
        }
        fn address(&self, _: Sm) -> u8 {
            (self.0.0 >> 11) as u8 % PROGRAM.len() as u8
        }
        fn clear(&mut self, _: Sm) {}
        fn enable(&mut self) {}
        fn settle(&mut self) {}
        fn rx_is_high(&self) -> bool {
            self.0.0 & 1 != 0
        }
        fn rx_has_fallen(&self) -> bool {
            self.0.0 & 2 != 0
        }
        fn take_rx_fall(&mut self) -> bool {
            self.0.next() & 1 != 0
        }
    }

    /// Nothing the bus or the block does makes the node panic.
    #[test]
    fn noise_never_panics() {
        // Often a level that lasts, so that every state is reached.
        let word = |at: usize| match Rng(at as u64 / 6 + 1).next() >> 20 & 7 {
            0..=3 => 0xF,
            4 => 0,
            _ => Rng(at as u64).next() as u32 >> 7 & 0xF,
        };
        let mut b = Noise(Rng(4), Words::new());
        let mut rng = Rng(5);
        let mut node = Node::<3>::new(Config::default());
        node.start(&mut b);
        let mut off = 0;
        let mut last = None;
        for _ in 0..1_000_000 {
            match rng.range(0, 40) {
                0 => {
                    if let Ok(t) = node.enqueue(&mut b, Encoded::new(&random(&mut rng, 0))) {
                        last = Some(t);
                    }
                }
                1 => _ = last.take().map(|t| node.cancel(&mut b, t)),
                2 if node.state() == BusState::Off => {
                    off += 1;
                    node.recover(&mut b);
                }
                n => {
                    let more = match n {
                        3 => 300,
                        4 => 100,
                        n => n as usize % 9,
                    };
                    let from = b.1.come;
                    b.1.comes((from..from + more).map(word));
                    while node.poll(&mut b, n as usize % 3).more {}
                }
            }
        }
        // The noise got everywhere.
        let c = node.counters();
        assert!(off > 10 && c.overruns > 0 && c.receive_errors > 0, "{c:?}");
        assert!(c.transmit_errors > 0 && c.arbitration_lost > 0, "{c:?}");
    }
}
