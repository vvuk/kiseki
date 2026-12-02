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
//! swallowed as that frame's tail and several resends can go unanswered;
//! [`Retry::attempts`] allows for that. A resend is never a second logical
//! write: blocks are addressed, writing a block twice writes the same bytes
//! to the same place. A stale reply (to an earlier resend) is recognised by
//! its command echo and, for blocks, its address, and skipped.

use super::proto::{self, ConnectInfo, Scan, Scanner};
use kiseki_time::Clock;
use std::time::Duration;

/// A byte link to the bootloader (a raw serial port, or a simulated one).
pub trait Port {
    /// Send bytes.
    fn send(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Bytes that arrive within `wait` (0: none arrived). Returns as soon as
    /// any arrive.
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String>;
}

impl<P: Port + ?Sized> Port for Box<P> {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        (**self).send(bytes)
    }
    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        (**self).recv(buf, wait)
    }
}

/// Retry limits (PROPOSED values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry {
    /// How long one attempt waits for its reply.
    pub reply_timeout: Duration,
    /// Sends of one frame before the command fails (the first and the
    /// resends). A swallowed resend after a corrupted length costs at most
    /// two attempts (a too-long length waits for at most 128 bytes, less
    /// than two of our block frames), so 8 leaves room for several faults.
    pub attempts: u32,
    /// Pause before resending after a busy reply.
    pub busy_pause: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Retry {
            reply_timeout: Duration::from_millis(500),
            attempts: 8,
            busy_pause: Duration::from_millis(50),
        }
    }
}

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
    /// The bootloader answered with its error reply.
    Refused {
        /// The command.
        command: u8,
    },
    /// The link failed.
    Link(String),
    /// A reply that cannot be right (short, wrong address).
    Bad(String),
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
                write!(f, "the bootloader refused {}", command_name(*command))
            }
            KError::Link(e) => write!(f, "link: {e}"),
            KError::Bad(e) => write!(f, "bad reply: {e}"),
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
        }
    }

    /// The port back.
    pub fn into_port(self) -> P {
        self.port
    }

    /// Send `cmd` with `payload` until it is acknowledged; the results
    /// (the ACK payload after the command echo). `addr`: for block
    /// commands, the address the reply must echo after the command.
    pub fn transact(
        &mut self,
        cmd: u8,
        payload: &[u8],
        addr: Option<u32>,
    ) -> Result<Vec<u8>, KError> {
        let frame = proto::encode(cmd, payload)
            .ok_or_else(|| KError::Bad(format!("{} payload too long", command_name(cmd))))?;
        let mut seen: Vec<&'static str> = Vec::new();
        let mut buf = [0u8; 256];
        for attempt in 0..self.retry.attempts {
            if attempt > 0 {
                self.stats.resends += 1;
            }
            self.port.send(&frame).map_err(KError::Link)?;
            self.stats.sent += 1;
            let end = self.clock.now() + self.retry.reply_timeout;
            let outcome = 'wait: loop {
                while let Some(s) = self.scanner.next_frame() {
                    let Scan::Frame(f) = s else { continue };
                    match f.kind {
                        proto::NACK => {
                            self.stats.nacks += 1;
                            break 'wait "NACK";
                        }
                        proto::BUSY => {
                            self.clock.sleep(self.retry.busy_pause);
                            break 'wait "busy";
                        }
                        proto::ERROR => return Err(KError::Refused { command: cmd }),
                        proto::ACK
                            if proto::word(&f.payload, 0) == Some(u32::from(cmd))
                                && addr.is_none_or(|a| proto::word(&f.payload, 1) == Some(a)) =>
                        {
                            return Ok(f.payload[4..].to_vec());
                        }
                        _ => self.stats.skipped += 1,
                    }
                }
                let left = end.saturating_duration_since(self.clock.now());
                if left.is_zero() {
                    self.stats.timeouts += 1;
                    break 'wait "timeout";
                }
                let n = self.port.recv(&mut buf, left).map_err(KError::Link)?;
                self.scanner.push(&buf[..n]);
            };
            seen.push(outcome);
        }
        Err(KError::NoReply {
            command: cmd,
            attempts: self.retry.attempts,
            seen: seen.join(", "),
        })
    }

    /// CONNECT: the bootloader's facts.
    pub fn connect(&mut self) -> Result<ConnectInfo, KError> {
        let r = self.transact(proto::CONNECT, &[], None)?;
        ConnectInfo::parse(&r).map_err(KError::Bad)
    }

    /// SEND_BLOCK of `data` (one block, padded by the caller) at `addr`.
    pub fn send_block(&mut self, addr: u32, data: &[u8]) -> Result<(), KError> {
        let mut p = addr.to_le_bytes().to_vec();
        p.extend_from_slice(data);
        self.transact(proto::SEND_BLOCK, &p, Some(addr))?;
        Ok(())
    }

    /// EOF: flush; the pages written.
    pub fn eof(&mut self) -> Result<u32, KError> {
        let r = self.transact(proto::EOF, &[], None)?;
        proto::word(&r, 0).ok_or_else(|| KError::Bad("EOF reply without a page count".into()))
    }

    /// REQUEST_BLOCK: `len` bytes at `addr`.
    pub fn request_block(&mut self, addr: u32, len: usize) -> Result<Vec<u8>, KError> {
        let r = self.transact(proto::REQUEST_BLOCK, &addr.to_le_bytes(), Some(addr))?;
        // r = address word, then the data
        r.get(4..4 + len)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| KError::Bad(format!("REQUEST_BLOCK {addr:#010x}: short reply")))
    }

    /// COMPLETE: the bootloader replies, then starts the application.
    pub fn complete(&mut self) -> Result<(), KError> {
        self.transact(proto::COMPLETE, &[], None).map(|_| ())
    }
}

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
}

/// Write `image` (bytes from `start`) block by block, flush, read every
/// block back and compare, then COMPLETE. `stop` is asked between blocks
/// (an interrupt): when it says so, the transfer ends there, without
/// COMPLETE, the bootloader left waiting.
pub fn transfer<P: Port>(
    c: &mut Client<P>,
    start: u32,
    block: usize,
    image: &[u8],
    stop: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), TransferError> {
    let total = image.len().div_ceil(block);
    let padded = |i: usize| {
        let mut b = image[i * block..((i + 1) * block).min(image.len())].to_vec();
        b.resize(block, 0xFF);
        b
    };
    let addr_of = |i: usize| start + (i * block) as u32;
    for i in 0..total {
        if stop() {
            return Err(TransferError {
                stage: if i == 0 {
                    Stage::BeforeWrite
                } else {
                    Stage::Writing { done: i, total }
                },
                why: "interrupted".into(),
            });
        }
        c.send_block(addr_of(i), &padded(i))
            .map_err(|e| TransferError {
                stage: if i == 0 {
                    // The first block may have been written before its
                    // reply was lost: count it as a partial image.
                    Stage::Writing { done: 0, total }
                } else {
                    Stage::Writing { done: i, total }
                },
                why: e.to_string(),
            })?;
        progress(i + 1, total);
    }
    let verr = |e: KError| TransferError {
        stage: Stage::Verifying,
        why: e.to_string(),
    };
    c.eof().map_err(verr)?;
    for i in 0..total {
        if stop() {
            return Err(TransferError {
                stage: Stage::Verifying,
                why: "interrupted".into(),
            });
        }
        let got = c.request_block(addr_of(i), block).map_err(verr)?;
        if got != padded(i) {
            return Err(TransferError {
                stage: Stage::Mismatch { addr: addr_of(i) },
                why: format!("block at {:#010x} reads back different", addr_of(i)),
            });
        }
    }
    c.complete().map_err(|e| TransferError {
        stage: Stage::Completing,
        why: e.to_string(),
    })
}
