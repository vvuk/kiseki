// SPDX-License-Identifier: MIT OR Apache-2.0

//! The CPU's part of the controller: everything between the PIO's FIFOs and
//! whole frames.

use crate::codec::{Decoder, Encoded, Event, Plain, Tail, leading_ones};
use crate::programs::{
    ACK_TOP, COUNTS_PER_BIT, IDLE_COUNT, RX_POLL, TX_BIT, TX_COUNT, TX_PARK, TX_STOP, exec,
    is_counting,
};
use crate::{Frame, Id};

/// One of the three state machines the controller uses.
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

/// The PIO block's registers, as far as the controller uses them.
///
/// The implementation sets the block up before [`Node::start`]: out of
/// reset, [`PROGRAM`](crate::programs::PROGRAM) loaded, the three state
/// machines configured by [`setup`](crate::programs::setup) with the same
/// divider, stopped. CAN TX needs a pull-up until then, because the PIO
/// drives a pin low after reset.
///
/// A call sees the effect of all calls before it: what `put` wrote counts in
/// `pending`. How long the calls take is free but for
/// [`exec_if_quiet`](Self::exec_if_quiet).
pub trait Block {
    /// Words waiting in the receiver's RX FIFO.
    fn received(&self) -> usize;
    /// The next word of the receiver's RX FIFO. There is one.
    fn receive(&mut self) -> u32;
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
}

/// Words of 8 bits that make [`Node::poll`] give up on what it missed. A
/// shorter backlog cannot hold the end of one frame and the start of our own
/// next one, so the state of the transmitter belongs to the frame at hand.
const OVERRUN: usize = 5;

/// An error flag that starts in the end of frame's last bit, or later, hits
/// the next frame. It is only sent with this many bits to spare: up to 7
/// bits of a word the receiver has not pushed yet, and what the forced start
/// takes.
const FLAG_MARGIN: u32 = 12;

/// After this many recessive bits the bus looks like the end of a frame. A
/// receiver that misread the length finds an error there and still believes
/// that much of the frame is to come. So its flag waits for a dominant bit,
/// which shows that the frame goes on; after [`FRAME_OVER`] it is too late
/// for one.
const FLAG_WAITS: u32 = 5;

/// Recessive bits at the end of a frame: the acknowledge delimiter and the
/// end of frame.
const FRAME_OVER: u32 = 8;

/// The receiver is parked after this many words of free bus: not where the
/// next frame starts on a busy one.
const FREE_WORDS: u8 = 3;

struct Slot {
    encoded: Encoded,
    token: u32,
    cancelled: bool,
}

/// The CAN protocol, with a transmit queue of `TX` frames.
///
/// [`poll`](Self::poll) is the interrupt handler's work, whenever the
/// receiver's RX FIFO is not empty. It has 8.8 bit times from the interrupt
/// request for an acknowledge to be in time. The other methods that take the
/// block must not be interrupted by it.
#[repr(C)] // The decoder first: the CPU reaches the first 128 bytes faster.
pub struct Node<const TX: usize> {
    decoder: Decoder,

    config: Config,
    counters: Counters,
    state: BusState,
    transmit_errors: u16,
    receive_errors: u16,
    /// Bus-off: sequences of 11 recessive bits still to see, once recovery
    /// was asked for, and the bits of the present one.
    recovery: Option<u8>,
    recovery_run: u8,

    /// Dominant bits in a row, for the rule on a bus that is held dominant.
    dominant: u32,
    /// The error the bus last showed was on a frame of ours.
    ours_failed: bool,
    /// An error flag is due, with this many bits left for it.
    flag: Option<u32>,
    /// The transmitter may still be driving the bus and has to stop. It
    /// does by itself only at a recessive bit that it reads dominant.
    halt: bool,
    /// Position of the CRC delimiter in the last acknowledge command.
    armed: Option<u32>,
    /// The bit count when the acknowledge machine's Y was last put out of
    /// the way of its X.
    apart_since: Option<u32>,
    /// The frame on the bus is for us, and there was room for it.
    deliver: bool,

    slots: [Option<Slot>; TX],
    next_token: u32,
    /// The slot the transmitter holds.
    loaded: Option<usize>,
    /// Its frame was cancelled while it could not be taken back.
    cancelling: bool,
    /// Every bit of the frame on the bus is as we sent it.
    ours: bool,
    /// The transmitter had stopped when the start of that frame was looked
    /// at. It lost the arbitration, or the frame is over already, or it
    /// never showed on the bus and this is another node's.
    stopped: bool,
    /// The bit count before the start of the frame on the bus.
    start: u32,
    /// Words of free bus while the transmitter believes it is sending, from
    /// the one received when that was first seen.
    unheard: u8,
    /// An error-passive node leaves the bus to others after a frame.
    suspend: bool,

    /// Words of free bus in a row.
    free: u8,
    /// CAN RX had not fallen since the poll before, at the last one.
    quiet: bool,
    /// The receiver waits for the next falling edge and pushes nothing.
    parked: bool,

    /// What this poll has brought, and whether it is not empty.
    report: Report,
    reported: bool,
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
            dominant: 0,
            ours_failed: false,
            flag: None,
            halt: false,
            armed: None,
            apart_since: None,
            deliver: false,
            slots: [const { None }; TX],
            next_token: 0,
            loaded: None,
            cancelling: false,
            ours: false,
            stopped: false,
            start: 0,
            unheard: 0,
            suspend: false,
            free: 0,
            quiet: false,
            parked: false,
            report: Report {
                frame: None,
                done: None,
                error: None,
            },
            reported: false,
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
        self.apart_since = Some(self.bits());
        b.exec(Sm::Acknowledge, exec::jmp(ACK_TOP));
        b.enable();
    }

    /// Raw bits received. The acknowledge machine counts the same bits: its
    /// X is `!bits`.
    fn bits(&self) -> u32 {
        self.decoder.count()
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
                self.cancelling = true;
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
            if core::mem::take(&mut self.parked) {
                b.exec(Sm::Receive, exec::NOP);
            }
        }
    }

    /// Process what the receiver has pushed. `room` is how many more frames
    /// the caller can take, now or in later reports: a frame there is no
    /// room for is not acknowledged. `None` when there is nothing to report.
    pub fn poll(&mut self, b: &mut impl Block, room: usize) -> Option<&Report> {
        let fell = b.take_rx_fall();
        let waiting = b.received();
        let mut first = None;
        if waiting == 1 && !self.cancelling {
            let at = b.address(Sm::Transmit);
            let word = b.receive();
            let expected = !self.ours || self.as_sent(word << 24, 8) == 8;
            if expected {
                // Up to the end of the CRC there is nothing else to do.
                match self.decoder.take_plain(word) {
                    Plain::No => {}
                    Plain::Yes => {
                        self.quiet = !fell;
                        if self.decoder.is_waiting() {
                            self.dominant = self.decoder.dominant_run();
                        }
                        return None;
                    }
                    Plain::CrcDue(tail) => {
                        self.quiet = !fell;
                        self.acknowledge(b, tail, room > 0);
                        return None;
                    }
                    Plain::BadCrc => {
                        self.quiet = !fell;
                        self.begin_report();
                        self.dominant = self.decoder.dominant_run();
                        let error = self.decoder.error(BusError::Crc);
                        self.happened(b, error, room);
                        return self.act_and_report(b);
                    }
                }
            }
            first = Some((at, word));
        }
        self.poll_all(b, room, fell, waiting, first)
    }

    /// [`poll`](Self::poll) for whatever may come. `first` is the first word,
    /// if it has been read, and the place of the transmitter before that.
    #[inline(never)]
    fn poll_all(
        &mut self,
        b: &mut impl Block,
        room: usize,
        fell: bool,
        waiting: usize,
        mut first: Option<(u8, u32)>,
    ) -> Option<&Report> {
        self.begin_report();
        // With an edge taken by the poll before, the bits after it are in
        // these words.
        self.quiet = !fell && (self.quiet || waiting > 0);
        self.parked &= waiting == 0;
        if waiting >= OVERRUN {
            self.overrun(b, waiting);
        } else {
            for left in (0..waiting).rev() {
                let (at, word) = first.take().unwrap_or_else(|| {
                    // In this order, so that the place is the later one.
                    let at = b.address(Sm::Transmit);
                    (at, b.receive())
                });
                self.word(b, word, at, room);
                self.free_word(word & 0xFF == 0xFF, left == 0, at);
            }
        }
        self.act_and_report(b)
    }

    fn begin_report(&mut self) {
        if core::mem::take(&mut self.reported) {
            self.report = Report::default();
        }
    }

    fn act_and_report(&mut self, b: &mut impl Block) -> Option<&Report> {
        self.act(b);
        let r = &self.report;
        self.reported = r.frame.is_some() || r.done.is_some() || r.error.is_some();
        self.reported.then_some(r)
    }

    /// What has to be done on the bus, once the bits are known.
    #[inline(never)]
    fn act(&mut self, b: &mut impl Block) {
        self.finish_acknowledge(b);
        self.keep_apart(b);
        self.retire_cancelled(b);
        if !self.stop_or_flag(b) {
            self.load(b);
        }
        if self.free >= FREE_WORDS {
            self.park(b);
        }
    }

    #[inline(never)]
    fn overrun(&mut self, b: &mut impl Block, waiting: usize) {
        for _ in 0..waiting {
            b.receive();
        }
        self.counters.overruns = self.counters.overruns.wrapping_add(1);
        self.decoder.lost(8 * waiting as u32);
        self.recovery_run = 0;
        self.ours = false;
        self.flag = None;
        self.free = 0;
        self.quiet = false;
        // Whether our frame went through is unknown: it is sent again.
        if !is_counting(b.address(Sm::Transmit)) {
            self.unload();
        }
    }

    fn word(&mut self, b: &mut impl Block, word: u32, at: u8, room: usize) {
        let mut w = word << 24;
        let mut left = 8;
        while left > 0 {
            let first = w >> 31 != 0;
            if self.state == BusState::Off {
                self.decoder.skip(w);
                self.recovery_bit(first);
                w <<= 1;
                left -= 1;
                continue;
            }
            // A bit that is not as we sent it is looked at by itself.
            let same = if self.ours {
                self.as_sent(w, left)
            } else {
                left
            };
            let waiting = self.decoder.is_waiting();
            let (taken, event) = self.decoder.take(w, same.max(1), self.ours);
            w <<= taken;
            left -= taken;

            if waiting && !first {
                self.held_dominant();
            } else {
                self.dominant = self.decoder.dominant_run();
            }
            if let Some(flag) = self.flag {
                // From the sixth on others signal the error already.
                self.flag = flag
                    .checked_sub(taken)
                    .filter(|_| self.decoder.dominant_run() < 6);
            }
            if event == Event::Start {
                // A transmitter that still counts has no part in this frame.
                self.ours = self.loaded.is_some() && !is_counting(at);
                self.stopped = at == TX_PARK;
                // The frame a flag was meant for is over.
                self.flag = None;
                self.start = self.bits().wrapping_sub(1);
                self.ours_failed = false;
                self.suspend = false;
                self.deliver = false;
                continue;
            }
            if same == 0 && self.differs(first, event) {
                continue;
            }
            if event != Event::None {
                self.happened(b, event, room);
            }
        }
    }

    /// Raw bits of the frame on the bus so far.
    fn raw(&self) -> u32 {
        self.bits().wrapping_sub(self.start)
    }

    /// How many of the first `max` bits of `w` are as we sent them.
    fn as_sent(&self, w: u32, max: u32) -> u32 {
        let raw = self.raw();
        match self.loaded.and_then(|i| self.slots.get(i)) {
            Some(Some(slot)) if raw < slot.encoded.len() => {
                leading_ones(!(w ^ slot.encoded.bits_from(raw)), max)
            }
            _ => max,
        }
    }

    fn happened(&mut self, b: &mut impl Block, event: Event, room: usize) {
        match event {
            Event::None | Event::Start => {}
            Event::CrcDue => {
                // The frame before may have come in this same poll.
                let taken = usize::from(self.report.frame.is_some());
                self.acknowledge(b, self.decoder.tail(), room > taken);
            }
            Event::Unacknowledged => {
                // The transmitter sends the error flag by itself.
                self.decoder.abort();
                self.failed_to_send(BusError::Acknowledge);
            }
            Event::End => {
                if self.ours {
                    self.sent();
                } else {
                    self.receive_errors = match self.receive_errors {
                        128.. => 119,
                        n => n.saturating_sub(1),
                    };
                    self.update_state();
                    if self.deliver {
                        self.counters.received = self.counters.received.wrapping_add(1);
                        self.report.frame = Some(self.decoder.frame());
                    }
                }
            }
            Event::Error(e) => {
                if self.ours {
                    self.failed_to_send(e);
                } else {
                    self.failed_to_receive(e);
                }
            }
        }
    }

    /// Compare a bit of the frame we send with what we sent. `true` when
    /// that ends the frame; a lost arbitration makes it another node's.
    fn differs(&mut self, bit: bool, event: Event) -> bool {
        let n = self.raw() - 1;
        let Some(Some(slot)) = self.loaded.and_then(|i| self.slots.get(i)) else {
            return false;
        };
        let sent = slot.encoded.bit(n);
        if sent == bit || n >= slot.encoded.len() {
            return false;
        }
        let arbitrating = slot.encoded.in_arbitration(n);
        let stuff = event == Event::Error(BusError::Stuff);
        if self.stopped || (arbitrating && sent && !stuff) {
            self.lost_arbitration();
            return false;
        }
        self.decoder.abort();
        let e = if stuff {
            BusError::Stuff
        } else {
            BusError::Bit
        };
        self.failed_to_send(e);
        true
    }

    fn lost_arbitration(&mut self) {
        self.counters.arbitration_lost = self.counters.arbitration_lost.wrapping_add(1);
        self.ours = false;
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
        // Without an acknowledge the transmitter sends the flag by itself.
        if e != BusError::Acknowledge {
            self.halt = true;
            self.want_flag();
        }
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

    /// One more dominant bit after an error: every 8 of them count as a
    /// further error, the first time after 14.
    fn held_dominant(&mut self) {
        self.dominant += 1;
        if self.dominant == 14 {
            self.dominant = 6;
            if self.ours_failed {
                self.transmit_errors += 8;
            } else {
                self.receive_errors = (self.receive_errors + 8).min(255);
            }
            self.update_state();
        }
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
    fn acknowledge(&mut self, b: &mut impl Block, tail: Tail, room: bool) {
        if self.ours {
            return;
        }
        if self.wanted() {
            if !room {
                self.counters.refused = self.counters.refused.wrapping_add(1);
                return;
            }
            self.deliver = true;
        }
        if self.config.listen_only {
            return;
        }
        self.finish_acknowledge(b);
        let Tail { delimiter, window } = tail;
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
        if (self.bits().wrapping_sub(delimiter) as i32) < 2 {
            return;
        }
        self.armed = None;
        if b.pending(Sm::Acknowledge) != 0 {
            // It came too late: the window and the position are still there.
            // This also forgets the last bits, which matters only for a
            // frame that has begun already.
            self.counters.late_acknowledges = self.counters.late_acknowledges.wrapping_add(1);
            b.clear(Sm::Acknowledge);
        }
        // Y holds received bits now.
        self.apart_since = None;
    }

    /// Between commands the acknowledge machine's X, counting down, must not
    /// meet its Y, or the machine would wait for a command in the wrong
    /// place. Y is put half of X's range away, and again long before X has
    /// come that far.
    fn keep_apart(&mut self, b: &mut impl Block) {
        let near = |since| self.bits().wrapping_sub(since) >= 1 << 30;
        if self.armed.is_none() && self.apart_since.is_none_or(near) {
            self.apart_since = Some(self.bits());
            b.put(Sm::Acknowledge, !self.bits() ^ 1 << 31);
            b.exec(Sm::Acknowledge, exec::Y_FROM_FIFO);
        }
    }

    /// A transmitter that has started without the receiver hearing a frame:
    /// the transceiver is dead or its power is off.
    fn free_word(&mut self, free: bool, last: bool, at: u8) {
        self.free = if free { self.free.saturating_add(1) } else { 0 };
        if self.loaded.is_none() || is_counting(at) || !free || !self.decoder.is_idle() {
            self.unheard = 0;
            return;
        }
        // Words that had been waiting can be older than the start.
        if self.unheard > 0 || last {
            self.unheard += 1;
        }
        if self.unheard == 4 {
            self.unheard = 0;
            self.failed_to_send(BusError::Bit);
            self.flag = None;
        }
    }

    /// `true` when the transmitter now sends an error flag.
    fn stop_or_flag(&mut self, b: &mut impl Block) -> bool {
        let mut halt = core::mem::take(&mut self.halt);
        let mut flag = self.flag.take();
        if !self.ours_failed {
            match self.decoder.recessive_run() {
                0..FLAG_WAITS => {}
                FLAG_WAITS..=FRAME_OVER => self.flag = flag.take(),
                _ => flag = None,
            }
        }
        if self.state == BusState::Off && self.loaded.is_some() {
            self.unload();
            halt = true;
        }
        // The words that have come in the meantime count as well.
        let late = |left| left < FLAG_MARGIN + 8 * b.received() as u32;
        if flag.is_some_and(|left| !late(left)) && self.state != BusState::Off {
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
        self.slots.get_mut(i)?.take()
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
        self.cancelling = false;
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
            let free = self.decoder.recessive_run() * COUNTS_PER_BIT;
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
        self.unheard = 0;
        self.unpark(b);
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
    /// bus costs no interrupts. Not while we send: a frame that never shows
    /// on the bus must be noticed.
    fn park(&mut self, b: &mut impl Block) {
        let free = match self.state {
            BusState::Off => self.recovery.is_none(),
            _ => self.decoder.is_idle() && self.loaded.is_none(),
        };
        // In a frame a forced instruction may cut a delay short, which moves
        // the sample until the next edge.
        if free && !self.parked && self.quiet {
            self.parked = b.exec_if_quiet(Sm::Receive, exec::WAIT_LOW);
        }
    }

    /// Wake the receiver, unless a falling edge has.
    fn unpark(&mut self, b: &mut impl Block) {
        // It goes on where it was: a jump could skip a bit tick, and the
        // acknowledge machine would count wrong from then on.
        if core::mem::take(&mut self.parked) {
            b.exec_if_quiet(Sm::Receive, exec::NOP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Rng;
    use crate::common::frames::random;
    use crate::common::world::{Place, US, World};
    use crate::programs::PROGRAM;

    /// The bit count wraps, after 71 minutes at 1 Mbit/s, without a missed
    /// acknowledge: also when all frames before that were our own.
    #[test]
    fn the_bit_count_wraps() {
        for (start, own) in [
            (0x7FFF_FF00, 0),
            (0xFFFF_FF00, 0),
            (0x7FFF_FF00, 10),
            (0xFFFF_FF00, 10),
        ] {
            let mut w = World::new();
            let a = w.add_pio(Place::default());
            let b = w.add_reference(Place::default());
            w.run(5 * US);
            let c = w.pio(a);
            c.pio.add_bits(start);
            w.with(a, |node, b| {
                node.decoder.lost(start);
                node.keep_apart(b);
            });
            let mut rng = Rng(3);
            (0..own).for_each(|_| w.send(a, random(&mut rng, 0)));
            w.run_to(6_000 * US, |w| w.pio(a).done.len() == own);
            (0..20).for_each(|_| w.send(b, random(&mut rng, 1)));
            w.run_to(6_000 * US, |w| w.reference(b).outbox.is_empty());
            assert!(w.pio(a).node.bits().wrapping_sub(start) > 0x100);
            assert_eq!(w.received(a).len(), 20);
            assert!(w.reference(b).errors.is_empty(), "{}", w.story(b));
        }
    }

    /// The registers of a bus on which we only receive.
    #[derive(Default)]
    struct Words {
        waiting: Vec<u32>,
        acknowledges: Vec<u32>,
        flags: usize,
    }

    impl Block for Words {
        fn received(&self) -> usize {
            self.waiting.len()
        }
        fn receive(&mut self) -> u32 {
            self.waiting.remove(0)
        }
        fn put(&mut self, sm: Sm, word: u32) {
            if sm == Sm::Acknowledge {
                self.acknowledges.push(word);
            }
        }
        fn pending(&self, _: Sm) -> usize {
            0
        }
        fn exec(&mut self, sm: Sm, instruction: u16) {
            self.flags += usize::from(sm == Sm::Transmit && instruction == exec::jmp(TX_BIT));
        }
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

    /// The short way for the most frequent words leaves the node as the
    /// long way does.
    #[test]
    fn the_short_way() {
        let mut rng = Rng(6);
        let mut nodes = [
            Node::<1>::new(Config::default()),
            Node::new(Config::default()),
        ];
        let mut blocks = [Words::default(), Words::default()];
        let mut bits = vec![1; 16];
        for _ in 0..20_000 {
            let mut frame = crate::common::frames::raw(&random(&mut rng, 0)).0;
            frame.extend([1, 0, 1, 1, 1, 1, 1, 1, 1, 1]);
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
            frame.extend(vec![1; rng.range(3, 20) as usize]);
            bits.append(&mut frame);
            let words = bits.len() / 8;
            for word in bits.drain(..8 * words).collect::<Vec<_>>().chunks(8) {
                let word = word.iter().fold(0, |w, b| w << 1 | u32::from(*b));
                blocks.iter_mut().for_each(|b| b.waiting.push(word));
                let [short, long] = &mut nodes;
                let a = short.poll(&mut blocks[0], 1).copied();
                let b = long.poll_all(&mut blocks[1], 1, true, 1, None).copied();
                assert_eq!(a, b);
                assert_eq!(short.flag.is_some(), long.flag.is_some());
                assert_eq!(short.error_counters(), long.error_counters());
            }
            // A CRC that is wrong at once needs no acknowledge.
            assert!(blocks[0].acknowledges.len() <= blocks[1].acknowledges.len());
        }
        let [short, long] = nodes.map(|n| n.counters());
        assert_eq!(
            (short.received, short.receive_errors),
            (long.received, long.receive_errors)
        );
        assert_eq!(blocks[0].flags, blocks[1].flags);
        assert!(
            short.received > 1_000 && blocks[0].flags > 1_000,
            "{short:?}"
        );
    }

    /// A block that answers anything.
    struct Noise(Rng);

    impl Block for Noise {
        fn received(&self) -> usize {
            (self.0.0 >> 7) as usize % 9
        }
        fn receive(&mut self) -> u32 {
            let r = self.0.next();
            // Often a level that lasts, so that every state is reached.
            match r % 8 {
                1 | 2 => 0xFF,
                3 => 0,
                _ => (r >> 32) as u32,
            }
        }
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
        let mut b = Noise(Rng(4));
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
                n => _ = node.poll(&mut b, n as usize % 3),
            }
        }
        // The noise got everywhere.
        let c = node.counters();
        assert!(off > 10 && c.overruns > 0 && c.receive_errors > 0, "{c:?}");
        assert!(c.transmit_errors > 0 && c.arbitration_lost > 0, "{c:?}");
    }
}
