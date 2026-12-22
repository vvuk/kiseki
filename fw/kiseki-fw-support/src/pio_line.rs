// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A TMC2209's single-wire UART on any RP2040 GPIO, by one PIO state
//! machine: the program, the frame words, the clock divider and the UART
//! ([`Line`]) the shared driver transaction
//! (`kiseki_fw_core::tmc_uart_bus::transact`) runs on. The register work is
//! `kiseki-fw-rp`'s `pio_line.rs`, behind [`Machine`].
//!
//! One state machine does both directions, so the turnaround is timed by
//! the program, not by the CPU: it drives the line for exactly the frame,
//! releases it at the end of the last stop bit, then receives. The chip
//! replies at least 8 bit times later (TMC2209 datasheet Rev. 1.09 p. 19,
//! SENDDELAY 0..1), so the end of a frame never meets its reply, however
//! late the CPU is. The start of the next frame is the CPU's: "Late task".
//!
//! A whole transaction also fits the FIFOs (4 words each way): the bit
//! count and at most 3 frame words out; at most 2 words of echo and 2 of
//! reply (a read) or 3 of echo (a write) back. The CPU loads the frame
//! before it starts the machine and only polls afterwards: no interrupt,
//! no DMA, and once the frame has started a late poll finds everything.
//!
//! **Late task.** `transact` takes its deadline and starts the frame in one
//! poll of the task ([`Line`]'s write never waits; the [`GAP_BITS`] are
//! waited before `transact`), so a task held up at any of its waits, for
//! any time, moves both together: a good transaction stays good, and one
//! that fails at its deadline fails at least the whole timeout after
//! its frame started, when the reply with the longest SENDDELAY is over.
//! Between the two only an interrupt can come. One of up to 1.4 ms (a
//! write; 2.7 ms a read) costs no transaction, and the [`QUIET_BITS`] after
//! a failure keep the next frame off a reply for up to 4.6 ms of it.
//!
//! **Frame words.** Line levels, one bit per bit time, least significant
//! bit first: idle highs, then each byte as 8N1. The idle fills the frame
//! up to whole words (24 bit times before a 4-byte request, 16 before an
//! 8-byte write), at least the 12 the chip wants after an error (p. 18):
//! they are driven, so a line that rests low is high for the recovery
//! time too. The machine samples its own pin at the middle of every bit
//! it sends, into the same layout: the echo is right when its words equal
//! the frame's.
//!
//! **Receive.** After the release the machine lets the line settle one bit
//! time, waits for it to be high (the pull-up's, or the chip's own idle
//! before its start bit) and then takes bytes, each timed from its own
//! start edge. A start bit that is high again at its middle is a glitch
//! and is skipped; a low stop bit ends the reception, so the transaction
//! ends as `NoReply` at its timeout. Four bytes make a word.

/// The state machine, on either block. PIO1's others: 0 the LED chain, 1
/// and up the analyser mirrors of a `precise-pio` image; its bench image
/// counts pulses with 3. PIO0's others: the step output's, one per motor
/// from 0 up. `crate::tables::rp2040_pio_check` refuses the clashes.
pub const SM: usize = 3;

/// Where the program is loaded on PIO1: 4 to 18, between the LED chain's
/// (0 to 3) and the mirrors' and the bench counter's (27, 28 to 30).
pub const ORIGIN: u8 = 4;

/// Where it is loaded on PIO0, in an image whose CAN link has PIO1: 17 to
/// 31, right after the step output's (0 to 16).
pub const ORIGIN_PIO0: u8 = 17;

/// Program length.
pub const LEN: usize = 15;

const _: () = assert!(ORIGIN as usize + LEN <= crate::pio_run::MIRROR_AT as usize);
const _: () = assert!(crate::pio_run::PROGRAM.len() <= ORIGIN_PIO0 as usize);
const _: () = assert!(ORIGIN_PIO0 as usize + LEN == 32);

/// Machine cycles per bit time.
pub const CYCLES_PER_BIT: u32 = 16;

/// Bytes of the longest datagram.
pub const MAX_BYTES: usize = 8;

/// Frame words of the longest datagram.
pub const MAX_WORDS: usize = 3;

/// Idle bit times at least driven high before the first start bit.
pub const LEAD_BITS: u32 = crate::sw_uart::RECOVERY_BITS;

/// How long after a failed transaction the line is left alone, bit times:
/// the chip may still be replying ([`crate::sw_uart::REDRIVE_BITS`]).
pub const QUIET_BITS: u32 = crate::sw_uart::REDRIVE_BITS;

/// How much longer than the recovery idle of `transact` the line stays
/// released before a frame, bit times: waited by the caller before
/// `transact`, never inside its deadline (module doc, "Late task"). On a line that rests low the chip
/// takes the fall after its reply (4 bit times after the stop bit, p. 20)
/// for a start bit and finds no stop bit 9.5 bit times later; only then may
/// our idle high begin, or that byte would count as the frame's first.
pub const GAP_BITS: u32 = 6;

const fn at(origin: u8, offset: u8) -> u16 {
    origin.wrapping_add(offset) as u16
}

/// `delay` cycles after an instruction (no side-set: 5 bits).
const fn wait(cycles: u16) -> u16 {
    cycles << 8
}

/// The program, loaded at `origin` (16 cycles per bit; the pin is the OUT,
/// SET, IN and JMP pin):
///
/// ```text
///  0       out x, 32              ; bits - 1; stalls (released) without a frame
///  1       set pins, 1            ; the level first, then the driver
///  2       set pindirs, 1
///  3 tx:   out pins, 1     [7]
///  4       in pins, 1      [6]    ; our own bit, at its middle
///  5       jmp x--, tx
///  6       set pindirs, 0  [15]   ; the last stop bit ends: release, settle
///  7       wait 1 pin 0
///  8 rx:   wait 0 pin 0    [7]    ; the start edge
///  9       jmp pin, rx            ; high at the start bit's middle: a glitch
/// 10       set x, 7        [14]
/// 11 bit:  in pins, 1      [14]   ; 24 cycles after the edge, then every 16
/// 12       jmp x--, bit
/// 13       jmp pin, rx            ; the stop bit's middle: high, next byte
/// 14 stop: jmp stop               ; low: no more until the next frame
/// ```
///
/// Both jumps to `rx` follow a high just seen, so they skip the wait for
/// one: the chip's bytes come back to back, and with its bit time 4 % short
/// the next start edge is only half a bit time minus 0.4 away.
///
/// OUT and IN shift right with autopull and autopush at 32 bits.
/// Encodings: RP2040 datasheet 3.4, Table 373, printed p. 312, and
/// 3.4.2 to 3.4.10.
pub const fn program(origin: u8) -> [u16; LEN] {
    [
        0x6020,
        0xE001,
        EXEC_DRIVE,
        0x6001 | wait(7),
        0x4001 | wait(6),
        0x0040 | at(origin, 3),
        EXEC_RELEASE | wait(15),
        0x20A0,
        0x2020 | wait(7),
        0x00C0 | at(origin, 8),
        0xE027 | wait(14),
        0x4001 | wait(14),
        0x0040 | at(origin, 11),
        0x00C0 | at(origin, 8),
        at(origin, 14),
    ]
}

const EXEC_DRIVE: u16 = 0xE081;
/// `set pindirs, 0`, forced by the firmware: the line released.
pub const EXEC_RELEASE: u16 = 0xE080;
/// `set pins, 1`, forced at set-up: the level the pin has when driven.
pub const EXEC_HIGH: u16 = 0xE001;
/// `jmp` to the program's start, forced before a frame.
pub const fn exec_start(origin: u8) -> u16 {
    at(origin, 0)
}

/// The clock divider for `baud` at a system clock of `sys_hz`, as the
/// integer and the 1/256ths (datasheet 3.5.5), rounded to the nearest.
/// `None` when it does not fit.
///
/// At 125 MHz and 115 200 Bd: 67 + 209/256, 115 200.7 Bd.
pub const fn clkdiv(sys_hz: u32, baud: u32) -> Option<(u16, u8)> {
    let per = (baud as u64).saturating_mul(CYCLES_PER_BIT as u64);
    let num = (sys_hz as u64).saturating_mul(256).saturating_add(per / 2);
    let Some(d) = num.checked_div(per) else {
        return None;
    };
    let int = d / 256;
    if int == 0 || int > u16::MAX as u64 {
        return None;
    }
    Some((int as u16, (d % 256) as u8))
}

/// `bits` bit times at `baud` in microseconds, rounded up.
pub const fn bits_us(bits: u32, baud: u32) -> u64 {
    crate::driven_uart::bits_us_up(bits, baud)
}

/// One datagram as the machine sends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    words: [u32; MAX_WORDS],
    len: usize,
}

impl Frame {
    /// The frame of `bytes` (1 to [`MAX_BYTES`], else `None`).
    pub fn new(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return None;
        }
        let bits = (bytes.len() as u32).wrapping_mul(10);
        let len = bits.wrapping_add(LEAD_BITS).div_ceil(32);
        let mut words = [u32::MAX; MAX_WORDS];
        let mut at = len.wrapping_mul(32).wrapping_sub(bits);
        for &b in bytes {
            // Start bit 0, data least significant bit first, stop bit 1.
            let levels = 0x200 | (u32::from(b) << 1);
            for i in 0..10 {
                if levels & (1 << i) == 0
                    && let Some(w) = words.get_mut((at / 32) as usize)
                {
                    *w &= !(1 << (at % 32));
                }
                at = at.wrapping_add(1);
            }
        }
        Some(Self {
            words,
            len: len as usize,
        })
    }

    /// The line levels, 32 bit times a word.
    pub fn words(&self) -> &[u32] {
        self.words.get(..self.len).unwrap_or(&[])
    }

    /// The first word for the machine: the bit count less one.
    pub fn count(&self) -> u32 {
        (self.len as u32).wrapping_mul(32).wrapping_sub(1)
    }
}

/// The state machine's registers.
pub trait Machine {
    /// Stop the machine, release the line, empty both FIFOs, load
    /// [`Frame::count`] and [`Frame::words`] and start the program from
    /// its top. `false`, with the line released and the machine stopped,
    /// when a FIFO did not empty.
    fn start(&mut self, frame: &Frame) -> bool;
    /// The next received word, if any.
    fn rx(&mut self) -> Option<u32>;
}

/// The machine did not take a frame, or the frame is not 1 to
/// [`MAX_BYTES`] bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LineError;

/// What the words received since a frame started mean: its echo first,
/// then the reply's bytes.
#[derive(Clone, Copy, Debug)]
pub struct Received {
    sent: Option<Frame>,
    bytes_sent: [u8; MAX_BYTES],
    n_sent: usize,
    /// Echo words that matched.
    echoed: usize,
    /// An echo word differed: nothing after it counts.
    bad: bool,
    buf: [u8; 2 * MAX_BYTES],
    len: usize,
    read: usize,
}

impl Received {
    /// Nothing sent yet.
    pub const fn new() -> Self {
        Self {
            sent: None,
            bytes_sent: [0; MAX_BYTES],
            n_sent: 0,
            echoed: 0,
            bad: false,
            buf: [0; 2 * MAX_BYTES],
            len: 0,
            read: 0,
        }
    }

    /// `frame`, of `bytes`, starts.
    fn begin(&mut self, frame: Frame, bytes: &[u8]) {
        *self = Self::new();
        for (d, s) in self.bytes_sent.iter_mut().zip(bytes) {
            *d = *s;
            self.n_sent = self.n_sent.wrapping_add(1);
        }
        self.sent = Some(frame);
    }

    fn put(&mut self, b: u8) {
        if let Some(d) = self.buf.get_mut(self.len) {
            *d = b;
            self.len = self.len.wrapping_add(1);
        }
    }

    /// One received word. The echo's bytes are readable once every bit of
    /// the frame, idle and stop bits included, came back as sent; after a
    /// wrong echo nothing is (the transaction then ends as `BadEcho`).
    fn word(&mut self, w: u32) {
        let Some(f) = self.sent.filter(|_| !self.bad) else {
            return;
        };
        if let Some(want) = f.words().get(self.echoed) {
            if *want != w {
                self.bad = true;
                return;
            }
            self.echoed = self.echoed.wrapping_add(1);
            if self.echoed == f.words().len() {
                let sent = self.bytes_sent;
                for b in sent.iter().take(self.n_sent) {
                    self.put(*b);
                }
            }
        } else {
            for b in w.to_le_bytes() {
                self.put(b);
            }
        }
    }

    fn take(&mut self, dst: &mut [u8]) -> usize {
        let mut n = 0usize;
        while self.read < self.len
            && let (Some(d), Some(s)) = (dst.get_mut(n), self.buf.get(self.read))
        {
            *d = *s;
            n = n.wrapping_add(1);
            self.read = self.read.wrapping_add(1);
        }
        n
    }
}

impl Default for Received {
    fn default() -> Self {
        Self::new()
    }
}

/// The line as a UART that hears itself, like a full-duplex UART on a
/// `single-wire-resistor` bus.
pub struct Line<M> {
    machine: M,
    rx: Received,
}

impl<M: Machine> Line<M> {
    /// The line of `machine` (set up, stopped, the line released).
    pub const fn new(machine: M) -> Self {
        Self {
            machine,
            rx: Received::new(),
        }
    }

    /// Take in what the machine received (its FIFO holds 4 words).
    fn poll(&mut self) {
        for _ in 0..4 {
            let Some(w) = self.machine.rx() else {
                break;
            };
            self.rx.word(w);
        }
    }

    /// Bytes are waiting to be read.
    pub fn ready(&mut self) -> bool {
        self.poll();
        self.rx.read < self.rx.len
    }

    /// Start sending `bytes` as one frame (dropping what was received).
    pub fn send(&mut self, bytes: &[u8]) -> Result<(), LineError> {
        let f = Frame::new(bytes).ok_or(LineError)?;
        self.rx = Received::new();
        if !self.machine.start(&f) {
            return Err(LineError);
        }
        self.rx.begin(f, bytes);
        Ok(())
    }

    /// The bytes received so far, into `dst`; their count.
    pub fn take(&mut self, dst: &mut [u8]) -> usize {
        self.poll();
        self.rx.take(dst)
    }
}

/// `embedded-io-async` for `tmc_uart_bus::transact`.
#[cfg(any(feature = "pio-line", test))]
mod io {
    use super::{Line, LineError, Machine};
    use embassy_time::Timer;

    /// How often a pending read looks at the FIFO.
    const POLL_US: u64 = 100;

    impl core::fmt::Display for LineError {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("PIO driver line")
        }
    }
    impl core::error::Error for LineError {}
    impl embedded_io_async::Error for LineError {
        fn kind(&self) -> embedded_io_async::ErrorKind {
            embedded_io_async::ErrorKind::Other
        }
    }
    impl<M> embedded_io_async::ErrorType for Line<M> {
        type Error = LineError;
    }
    impl<M: Machine> embedded_io_async::ReadReady for Line<M> {
        fn read_ready(&mut self) -> Result<bool, LineError> {
            Ok(self.ready())
        }
    }
    impl<M: Machine> embedded_io_async::Read for Line<M> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, LineError> {
            loop {
                let n = self.take(buf);
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                Timer::after_micros(POLL_US).await;
            }
        }
    }
    impl<M: Machine> embedded_io_async::Write for Line<M> {
        /// One call, one frame, started at once: `transact`'s deadline
        /// runs already, so nothing may be awaited here.
        async fn write(&mut self, buf: &[u8]) -> Result<usize, LineError> {
            self.send(buf)?;
            Ok(buf.len())
        }
        /// Nothing to push: the machine has the whole frame. Its end shows
        /// as the echo.
        async fn flush(&mut self) -> Result<(), LineError> {
            Ok(())
        }
    }
}

#[cfg(test)]
#[path = "pio_line_tests.rs"]
mod tests;
