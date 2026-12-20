// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A Katapult session over a byte link: CONNECT, the blocks with
//! SEND_BLOCK, EOF, every block read back with REQUEST_BLOCK and compared,
//! COMPLETE. Every wait goes through `kiseki-time`.
//!
//! Retry rule (user statement 2026-12-01, `docs/katapult-interface.md`
//! "NACK and resynchronisation"): a NACK, a busy reply and a missing reply
//! all mean "resend the same frame". After a corrupted length byte the
//! bootloader waits for the wrong number of bytes, so a resend can be
//! swallowed as that frame's tail; a resend after a timeout is therefore
//! preceded by a filler ([`assumed::FILLER`]) that completes any such frame,
//! whether the bootloader rescans or discards what it swallowed. A resend
//! is never a second logical write: blocks are addressed, writing a block
//! twice writes the same bytes to the same place (whether Katapult accepts
//! that is open question 5). A late reply to an earlier frame is recognised
//! by its command echo and, for blocks, its address, and skipped; an error
//! reply carries nothing to attribute it by, so one error reply is answered
//! by waiting for this frame's own reply and then one resend, and only an
//! error reply after that resend refuses the command.
//!
//! Every reply layout the client relies on beyond the command echo is an
//! unconfirmed assumption kept in [`assumed`]; a reply that contradicts one
//! is reported as [`KError::Layout`] naming it.

use super::assumed::{self, Assumption};
use super::proto::{self, ConnectInfo, Scan, Scanner};
use kiseki_time::Clock;
use std::collections::BTreeSet;
use std::time::Duration;

/// Why a send did not complete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Not every byte was taken within the wait: the bootloader is not
    /// reading (busy, as during a flash erase, or gone). Not a link
    /// failure by itself; some of the bytes may have gone out.
    Timeout,
    /// The link failed.
    Link(String),
}

/// A byte link to the bootloader (a raw serial port, or a simulated one).
pub trait Port {
    /// Send bytes, waiting at most `wait` for the link to take them all
    /// (a bootloader busy erasing flash stops reading, and a USB write
    /// then blocks: [`SendError::Timeout`]).
    fn send(&mut self, bytes: &[u8], wait: Duration) -> Result<(), SendError>;
    /// Bytes that arrive within `wait` (0: none arrived). Returns as soon as
    /// any arrive.
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String>;
}

impl<P: Port + ?Sized> Port for Box<P> {
    fn send(&mut self, bytes: &[u8], wait: Duration) -> Result<(), SendError> {
        (**self).send(bytes, wait)
    }
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        (**self).recv(buf, wait)
    }
}

/// Retry limits (PROPOSED values).
///
/// A command is given up only when nothing acceptable came back for
/// [`Retry::stall_bound`] since it was first sent (or when NACK, busy and
/// error replies used up [`Retry::attempts`]). Katapult on STM32 erases a
/// flash page or sector inside the SEND_BLOCK of its first block and does
/// not serve the link meanwhile: up to 4 s for a 128 KiB H723 sector
/// (`docs/katapult-interface.md` "Flash erase and resends"), so a missing
/// reply is resent but never ends the command before the bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry {
    /// How long the first attempt waits for its reply; each later wait
    /// after a timeout doubles, up to four times this.
    pub reply_timeout: Duration,
    /// Sends of one frame (the first and the resends) at most. A corrupted
    /// length costs one timeout: the filler before the resend completes
    /// the frame that waits, so the resend is read on its own. 8 leaves
    /// room for several faults.
    pub attempts: u32,
    /// Pause before resending after a busy reply.
    pub busy_pause: Duration,
    /// The longest a command may go without an acceptable reply, and the
    /// longest a send may block, before the bootloader counts as gone:
    /// covers the slowest flash erase of any supported chip (H723 128 KiB
    /// sector, 4 s max at x8 parallelism, DS13313 Rev 5 Table 44) with
    /// more than twice that as margin.
    pub stall_bound: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Retry {
            reply_timeout: Duration::from_millis(500),
            attempts: 8,
            busy_pause: Duration::from_millis(50),
            stall_bound: STALL_BOUND,
        }
    }
}

/// [`Retry::stall_bound`]'s default.
pub const STALL_BOUND: Duration = Duration::from_secs(10);

/// Why a command failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KError {
    /// No acceptable reply after every attempt.
    NoReply {
        /// The command.
        command: u8,
        /// Attempts made.
        attempts: u32,
        /// What was seen (NACKs, timeouts).
        seen: String,
    },
    /// The bootloader answered with its error reply, twice: once, then
    /// again to the resend (a single error reply cannot be told from a
    /// late one to an earlier frame).
    Refused {
        /// The command.
        command: u8,
    },
    /// Nothing acceptable came back (and no send got through) for the
    /// whole [`Retry::stall_bound`]: longer than any flash erase.
    Silent {
        /// The command.
        command: u8,
        /// How long it went without a reply.
        waited: Duration,
        /// Sends made.
        sends: u32,
        /// What was seen (timeouts, a blocked send).
        seen: String,
    },
    /// The link failed.
    Link(String),
    /// A reply that cannot be right (short, wrong address).
    Bad(String),
    /// An acknowledgement of the command whose layout is not the assumed
    /// one: the assumption named is wrong (or the reply is corrupt in a
    /// way its CRC did not catch).
    Layout {
        /// The command.
        command: u8,
        /// The assumption the reply contradicts.
        assumption: Assumption,
        /// What arrived.
        detail: String,
    },
}

impl std::fmt::Display for KError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KError::NoReply {
                command,
                attempts,
                seen,
            } => write!(
                f,
                "no reply to {} after {attempts} attempts ({seen})",
                command_name(*command)
            ),
            KError::Refused { command } => {
                write!(
                    f,
                    "the bootloader refused {} (an error reply, again after the resend)",
                    command_name(*command)
                )
            }
            KError::Silent {
                command,
                waited,
                sends,
                seen,
            } => write!(
                f,
                "no reply from Katapult to {} for {:.1} s, longer than any flash erase \
                 ({sends} sends: {seen})",
                command_name(*command),
                waited.as_secs_f64()
            ),
            KError::Link(e) => write!(f, "link: {e}"),
            KError::Bad(e) => write!(f, "bad reply: {e}"),
            KError::Layout {
                command,
                assumption,
                detail,
            } => write!(
                f,
                "{} was acknowledged with a reply this client does not understand ({detail}): \
                 {assumption} does not hold for this bootloader",
                command_name(*command)
            ),
        }
    }
}

/// The command's name in messages.
pub fn command_name(c: u8) -> &'static str {
    match c {
        proto::CONNECT => "CONNECT",
        proto::SEND_BLOCK => "SEND_BLOCK",
        proto::EOF => "EOF",
        proto::REQUEST_BLOCK => "REQUEST_BLOCK",
        proto::COMPLETE => "COMPLETE",
        proto::GET_CANBUS_ID => "GET_CANBUS_ID",
        _ => "command",
    }
}

/// Counters of a session (tests and the summary line).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Frames sent, resends included.
    pub sent: u32,
    /// Resends.
    pub resends: u32,
    /// NACKs received.
    pub nacks: u32,
    /// Attempts that timed out.
    pub timeouts: u32,
    /// Stale or unexpected replies skipped.
    pub skipped: u32,
    /// Error replies seen (each answered by a resend at most once).
    pub errors: u32,
    /// Fillers sent before a resend after a timeout.
    pub fillers: u32,
    /// Sends still blocked when the stall bound ran out (the bootloader
    /// not reading).
    pub blocked_sends: u32,
}

/// A session with one bootloader.
pub struct Client<P: Port> {
    port: P,
    clock: Clock,
    scanner: Scanner,
    /// Retry limits.
    pub retry: Retry,
    /// Counters.
    pub stats: Stats,
    /// Addresses sent with each block command in this session: an
    /// acknowledgement carrying one of them is a late reply to an earlier
    /// frame (skipped); one carrying an address never sent means the reply
    /// layout is not the assumed one.
    sent_addrs: BTreeSet<(u8, u32)>,
}

impl<P: Port> Client<P> {
    /// A client on `port`.
    pub fn new(port: P, clock: Clock) -> Self {
        Client {
            port,
            clock,
            scanner: Scanner::new(),
            retry: Retry::default(),
            stats: Stats::default(),
            sent_addrs: BTreeSet::new(),
        }
    }

    /// The port back.
    pub fn into_port(self) -> P {
        self.port
    }

    /// Send `cmd` with `payload` until it is acknowledged; the results
    /// (the ACK payload after the command echo). `addr`: for block
    /// commands, the address the reply must carry
    /// ([`assumed::BLOCK_ADDR_WORD`]).
    ///
    /// Replies to an earlier frame can arrive late (a resend after a lost
    /// or slow reply makes the bootloader answer twice): an acknowledgement
    /// is matched on its command echo and, for blocks, its address, and an
    /// error reply (which carries nothing to attribute it by) only refuses
    /// the command when it comes again after the resend it caused.
    pub fn transact(
        &mut self,
        cmd: u8,
        payload: &[u8],
        addr: Option<u32>,
    ) -> Result<Vec<u8>, KError> {
        let frame = proto::encode(cmd, payload)
            .ok_or_else(|| KError::Bad(format!("{} payload too long", command_name(cmd))))?;
        if let Some(a) = addr {
            self.sent_addrs.insert((cmd, a));
        }
        let mut seen: Vec<&'static str> = Vec::new();
        let mut buf = [0u8; 256];
        // An error reply was seen (and a resend will follow): a second one
        // after that resend refuses the command.
        let mut error_seen = false;
        let mut resent_after_error = false;
        let mut filler = false;
        let first = self.clock.now();
        let deadline = first + self.retry.stall_bound;
        let mut sends = 0u32;
        let mut timeouts = 0u32;
        let silent = |c: &Self, sends: u32, seen: &[&str]| KError::Silent {
            command: cmd,
            waited: c.clock.now().saturating_duration_since(first),
            sends,
            seen: seen.join(", "),
        };
        loop {
            if sends < self.retry.attempts {
                if sends > 0 {
                    self.stats.resends += 1;
                    resent_after_error |= error_seen;
                }
                if filler {
                    // After a timeout: a frame of ours whose length byte was
                    // corrupted may still be waiting for its bytes in the
                    // bootloader; the filler completes it (assumed::FILLER).
                    if !self.send_by(&assumed::FILLER, deadline)? {
                        seen.push("send blocked");
                        return Err(silent(self, sends, &seen));
                    }
                    self.stats.fillers += 1;
                }
                // A send that blocks (the bootloader erasing, not reading)
                // waits up to the same bound as a missing reply.
                if !self.send_by(&frame, deadline)? {
                    seen.push("send blocked");
                    return Err(silent(self, sends, &seen));
                }
                sends += 1;
                self.stats.sent += 1;
            }
            // Resends are spaced out (0.5 s, 1 s, then 2 s): a bootloader
            // busy erasing gets few duplicates; once every send is used,
            // wait for the rest of the bound.
            let wait = if sends < self.retry.attempts {
                self.retry.reply_timeout * (1u32 << timeouts.min(2))
            } else {
                self.retry.stall_bound
            };
            let end = (self.clock.now() + wait).min(deadline);
            let outcome = 'wait: loop {
                while let Some(s) = self.scanner.next_frame() {
                    let Scan::Frame(f) = s else { continue };
                    match f.kind {
                        // The filler can draw the NACK of the frame it
                        // completed; the resend behind it is answered on
                        // its own.
                        proto::NACK if filler => self.stats.skipped += 1,
                        proto::NACK => {
                            self.stats.nacks += 1;
                            break 'wait "NACK";
                        }
                        proto::BUSY => {
                            self.clock.sleep(self.retry.busy_pause);
                            break 'wait "busy";
                        }
                        proto::ERROR => {
                            self.stats.errors += 1;
                            if resent_after_error {
                                return Err(KError::Refused { command: cmd });
                            }
                            // Possibly a late reply to an earlier frame:
                            // keep waiting for this frame's reply; without
                            // one, resend once.
                            error_seen = true;
                        }
                        proto::ACK if proto::word(&f.payload, 0) == Some(u32::from(cmd)) => {
                            let results = &f.payload[4..];
                            match self.match_ack(cmd, addr, results)? {
                                true => return Ok(results.to_vec()),
                                false => self.stats.skipped += 1,
                            }
                        }
                        _ => self.stats.skipped += 1,
                    }
                }
                let left = end.saturating_duration_since(self.clock.now());
                if left.is_zero() {
                    self.stats.timeouts += 1;
                    break 'wait if error_seen { "error reply" } else { "timeout" };
                }
                let n = self.port.recv(&mut buf, left).map_err(KError::Link)?;
                self.scanner.push(&buf[..n]);
            };
            seen.push(outcome);
            let timed_out = outcome == "timeout" || outcome == "error reply";
            filler = timed_out;
            if timed_out {
                timeouts += 1;
                if self.clock.now() >= deadline {
                    return Err(silent(self, sends, &seen));
                }
            } else if sends >= self.retry.attempts {
                return Err(KError::NoReply {
                    command: cmd,
                    attempts: sends,
                    seen: seen.join(", "),
                });
            }
        }
    }

    /// Send `bytes`, waiting until `deadline` at most for the link to take
    /// them (`Ok(false)`: still not all taken then). A blocked send is the
    /// bootloader not reading, not a link failure.
    fn send_by(&mut self, bytes: &[u8], deadline: std::time::Instant) -> Result<bool, KError> {
        let wait = deadline.saturating_duration_since(self.clock.now());
        match self.port.send(bytes, wait) {
            Ok(()) => Ok(true),
            Err(SendError::Link(e)) => Err(KError::Link(e)),
            Err(SendError::Timeout) => {
                self.stats.blocked_sends += 1;
                Ok(false)
            }
        }
    }

    /// Whether an acknowledgement of `cmd` with `results` answers the
    /// current frame (`Ok(false)`: a late one to an earlier frame); an
    /// error when its layout contradicts the assumed one.
    fn match_ack(&self, cmd: u8, addr: Option<u32>, results: &[u8]) -> Result<bool, KError> {
        let Some(want) = addr else { return Ok(true) };
        let assumption = if cmd == proto::REQUEST_BLOCK {
            Assumption::RequestBlockReply
        } else {
            Assumption::SendBlockReply
        };
        let layout = |detail: String| KError::Layout {
            command: cmd,
            assumption,
            detail,
        };
        let Some(got) = proto::word(results, assumed::BLOCK_ADDR_WORD) else {
            return Err(layout(format!(
                "{} bytes after the echo, no address word",
                results.len()
            )));
        };
        if got == want {
            Ok(true)
        } else if self.sent_addrs.contains(&(cmd, got)) {
            Ok(false)
        } else {
            Err(layout(format!(
                "address word {got:#010x}, never sent; {want:#010x} was expected"
            )))
        }
    }

    /// CONNECT: the bootloader's facts.
    pub fn connect(&mut self) -> Result<ConnectInfo, KError> {
        let r = self.transact(proto::CONNECT, assumed::CONNECT_PAYLOAD, None)?;
        ConnectInfo::parse(&r).map_err(|e| KError::Layout {
            command: proto::CONNECT,
            assumption: Assumption::ConnectLayout,
            detail: e,
        })
    }

    /// SEND_BLOCK of `data` (one block, padded by the caller) at `addr`.
    pub fn send_block(&mut self, addr: u32, data: &[u8]) -> Result<(), KError> {
        let mut p = addr.to_le_bytes().to_vec();
        p.extend_from_slice(data);
        self.transact(proto::SEND_BLOCK, &p, Some(addr))?;
        Ok(())
    }

    /// EOF: flush; the pages written, when the reply carries a count (it is
    /// informational only: a bare acknowledgement is accepted).
    pub fn eof(&mut self) -> Result<Option<u32>, KError> {
        let r = self.transact(proto::EOF, &[], None)?;
        Ok(proto::word(&r, assumed::EOF_PAGES_WORD))
    }

    /// REQUEST_BLOCK: the `len` bytes at `addr`. The reply must carry
    /// exactly one block after the address; anything else is a layout
    /// error.
    pub fn request_block(&mut self, addr: u32, len: usize) -> Result<Vec<u8>, KError> {
        let r = self.transact(proto::REQUEST_BLOCK, &addr.to_le_bytes(), Some(addr))?;
        match r.get(assumed::REQUEST_DATA_AT..) {
            Some(d) if d.len() == len => Ok(d.to_vec()),
            other => Err(KError::Layout {
                command: proto::REQUEST_BLOCK,
                assumption: Assumption::RequestBlockReply,
                detail: format!(
                    "{} data bytes for a {len}-byte block at {addr:#010x}",
                    other.map_or(0, <[u8]>::len)
                ),
            }),
        }
    }

    /// COMPLETE: the bootloader replies, then starts the application.
    pub fn complete(&mut self) -> Result<(), KError> {
        self.transact(proto::COMPLETE, &[], None).map(|_| ())
    }

    /// GET_CANBUS_ID (Katapult on CAN): the node's 6-byte UUID
    /// ([`assumed::CANBUS_ID_AT`], open question 8).
    pub fn get_canbus_id(&mut self) -> Result<[u8; 6], KError> {
        let r = self.transact(proto::GET_CANBUS_ID, &[], None)?;
        let at = assumed::CANBUS_ID_AT;
        match r.get(at..at + 6).and_then(|u| <[u8; 6]>::try_from(u).ok()) {
            Some(u) if r.len() == at + 8 && r[at + 6..] == [0, 0] => Ok(u),
            _ => Err(KError::Layout {
                command: proto::GET_CANBUS_ID,
                assumption: Assumption::CanbusIdReply,
                detail: format!("results {}", crate::flow::hex(&r)),
            }),
        }
    }

    /// The non-destructive check before anything is written: read back
    /// the block at `first` (the application start) and the block at
    /// `last` (the last one the image will occupy), and check every
    /// assumption about REQUEST_BLOCK's reply on them. Their contents
    /// (what the flash holds now: the old image, or erased). Late replies
    /// to a resent request are drained afterwards, so none can be taken
    /// for the read-back of the same address after the write.
    pub fn preflight(
        &mut self,
        first: u32,
        last: u32,
        block: usize,
    ) -> Result<(Vec<u8>, Vec<u8>), KError> {
        let resends = self.stats.resends;
        let a = self.request_block(first, block)?;
        let b = self.request_block(last, block)?;
        if self.stats.resends != resends {
            self.drain(self.retry.reply_timeout)?;
        }
        Ok((a, b))
    }

    /// Read and discard whatever arrives within `d`.
    pub fn drain(&mut self, d: std::time::Duration) -> Result<(), KError> {
        let end = self.clock.now() + d;
        let mut buf = [0u8; 256];
        loop {
            let left = end.saturating_duration_since(self.clock.now());
            if left.is_zero() {
                break;
            }
            self.port.recv(&mut buf, left).map_err(KError::Link)?;
        }
        self.scanner.clear();
        Ok(())
    }
}

use crate::env::Phase;

/// Where a transfer stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Before the first SEND_BLOCK: the old image is intact.
    BeforeWrite,
    /// During the writes (the first block was sent): a partial image.
    Writing {
        /// Blocks acknowledged.
        done: usize,
        /// Blocks in the image.
        total: usize,
    },
    /// At EOF or the read-back: every block was sent, not all checked.
    Verifying,
    /// The read-back found a block that differs.
    Mismatch {
        /// Its address.
        addr: u32,
    },
    /// COMPLETE was not acknowledged (the image was written and verified).
    Completing,
}

/// A failed transfer: where it stopped and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferError {
    /// Where.
    pub stage: Stage,
    /// Why.
    pub why: String,
    /// The command's error, when a command failed (not for an interrupt
    /// or a read-back that differs).
    pub error: Option<KError>,
}

impl TransferError {
    /// The assumption a reply contradicted, if that is why it stopped.
    pub fn assumption(&self) -> Option<Assumption> {
        match &self.error {
            Some(KError::Layout { assumption, .. }) => Some(*assumption),
            _ => None,
        }
    }
}

/// Why a window read ([`read_window`]) ended before the window's end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadStop {
    /// `stop` said so (an interrupt).
    Interrupted,
    /// A REQUEST_BLOCK failed (no reply within the stall bound, the link,
    /// a reply of another layout).
    Failed(KError),
}

/// What [`read_window`] read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRead {
    /// The blocks read, in order from the window's start.
    pub data: Vec<u8>,
    /// Where the read ended early (the address of the block not read) and
    /// why; `None` when every block was read.
    pub stopped: Option<(u32, ReadStop)>,
}

/// Read every whole block of `[start, end)` with REQUEST_BLOCK, in order,
/// stop-and-wait like every command. No address outside the window is ever
/// sent: Katapult checks none and hangs on an address the chip does not map
/// (`docs/katapult-interface.md` "REQUEST_BLOCK addresses", assumption 11),
/// so the caller's `end` is the only bound. A tail shorter than a block is
/// not read (the caller refuses a window that is not a whole number of
/// blocks). `stop` is asked before each block.
pub fn read_window<P: Port>(
    c: &mut Client<P>,
    start: u32,
    end: u32,
    block: usize,
    stop: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(Phase, usize, usize),
) -> WindowRead {
    let total = (end.saturating_sub(start) as usize)
        .checked_div(block)
        .unwrap_or(0);
    let mut data = Vec::with_capacity(total * block);
    for i in 0..total {
        let addr = start + (i * block) as u32;
        if stop() {
            return WindowRead {
                data,
                stopped: Some((addr, ReadStop::Interrupted)),
            };
        }
        match c.request_block(addr, block) {
            Ok(b) => data.extend_from_slice(&b),
            Err(e) => {
                return WindowRead {
                    data,
                    stopped: Some((addr, ReadStop::Failed(e))),
                };
            }
        }
        progress(Phase::Reading, i + 1, total);
    }
    WindowRead {
        data,
        stopped: None,
    }
}

/// Write `image` (bytes from `start`) block by block, flush, read every
/// block back and compare, then COMPLETE. `stop` is asked between blocks
/// (an interrupt): when it says so, the transfer ends there, without
/// COMPLETE, the bootloader left waiting. The caller runs
/// [`Client::preflight`] first.
///
/// The read-back is an early diagnostic: it catches a block that did not
/// take while the bootloader still waits, and it exercises REQUEST_BLOCK
/// at every address. It cannot prove the write by itself, since whether
/// REQUEST_BLOCK reads the flash is unconfirmed (open question 4); what
/// proves the write is the come-back check after COMPLETE (the new image
/// boots and reports the build hash just built).
pub fn transfer<P: Port>(
    c: &mut Client<P>,
    start: u32,
    block: usize,
    image: &[u8],
    stop: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(Phase, usize, usize),
) -> Result<(), TransferError> {
    transfer_verified(c, start, block, image, None, stop, progress)
}

/// [`transfer`], and with `digest` (lower-case hex) the sha256 of the bytes
/// read back, over the image's length, must equal it before COMPLETE
/// (a restore: the backup record's); otherwise [`Stage::Mismatch`] at the
/// first block, nothing completed. Every block of the image is sent, an
/// all-0xFF one too: Katapult erases a page only when the block at its
/// start arrives.
pub fn transfer_verified<P: Port>(
    c: &mut Client<P>,
    start: u32,
    block: usize,
    image: &[u8],
    digest: Option<&str>,
    stop: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(Phase, usize, usize),
) -> Result<(), TransferError> {
    let total = image.len().div_ceil(block);
    let padded = |i: usize| {
        let mut b = image[i * block..((i + 1) * block).min(image.len())].to_vec();
        b.resize(block, 0xFF);
        b
    };
    let addr_of = |i: usize| start + (i * block) as u32;
    let fail = |stage: Stage, e: KError| TransferError {
        stage,
        why: e.to_string(),
        error: Some(e),
    };
    let interrupted = |stage: Stage| TransferError {
        stage,
        why: "interrupted".into(),
        error: None,
    };
    for i in 0..total {
        if stop() {
            return Err(interrupted(if i == 0 {
                Stage::BeforeWrite
            } else {
                Stage::Writing { done: i, total }
            }));
        }
        // On the first block's failure the first page may have been
        // erased (and written) before its reply was lost: count it as a
        // partial image.
        c.send_block(addr_of(i), &padded(i))
            .map_err(|e| fail(Stage::Writing { done: i, total }, e))?;
        progress(Phase::Writing, i + 1, total);
    }
    c.eof().map_err(|e| fail(Stage::Verifying, e))?;
    let mut back: Vec<u8> = Vec::new();
    for i in 0..total {
        if stop() {
            return Err(interrupted(Stage::Verifying));
        }
        let got = c
            .request_block(addr_of(i), block)
            .map_err(|e| fail(Stage::Verifying, e))?;
        if got != padded(i) {
            return Err(TransferError {
                stage: Stage::Mismatch { addr: addr_of(i) },
                why: format!(
                    "the block at {:#010x} reads back different from the image",
                    addr_of(i)
                ),
                error: None,
            });
        }
        if digest.is_some() {
            back.extend_from_slice(&got);
        }
        progress(Phase::Verifying, i + 1, total);
    }
    if let Some(want) = digest {
        back.truncate(image.len());
        let got = crate::backup::sha256_hex(&back);
        if got != want {
            return Err(TransferError {
                stage: Stage::Mismatch { addr: start },
                why: format!("the read-back has sha256 {got}, the record {want}"),
                error: None,
            });
        }
    }
    c.complete().map_err(|e| fail(Stage::Completing, e))
}
