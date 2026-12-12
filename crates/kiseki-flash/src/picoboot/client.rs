// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The PICOBOOT client over a narrow USB trait ([`PicobootUsb`]): command,
//! data phase and the zero-length acknowledgement (datasheet section
//! 2.8.5.4 p. 144: "if dTransferLength is non-zero, then that many bytes
//! are transferred over the bulk pipe and the command is completed with an
//! empty packet in the opposite direction. If dTransferLength is zero then
//! command success is indicated by an empty IN packet"), a stalled pipe
//! read out with GET_COMMAND_STATUS and cleared with INTERFACE_RESET; and
//! [`write_image`]: erase only the sectors the image occupies, write its
//! pages, read every page back.

use super::proto::{self, CmdStatus, Command, PAGE, SECTOR, Status};
use crate::env::Phase;
use kiseki_uf2::Page;

/// What the USB layer reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbError {
    /// The endpoint stalled (the ROM refused the command).
    Stall,
    /// No answer within the backend's timeout.
    Timeout,
    /// The device is gone (unplugged, reset).
    Gone,
    /// Anything else.
    Other(String),
}

impl std::fmt::Display for UsbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UsbError::Stall => write!(f, "the endpoint stalled"),
            UsbError::Timeout => write!(f, "no answer (timeout)"),
            UsbError::Gone => write!(f, "the device disappeared"),
            UsbError::Other(e) => write!(f, "{e}"),
        }
    }
}

/// The USB operations PICOBOOT needs, on the claimed PICOBOOT interface.
/// The real one is `picoboot::usb` (nusb); tests use `picoboot::sim`.
/// Timeouts are the backend's.
pub trait PicobootUsb {
    /// Bulk OUT (an empty slice sends a zero-length packet).
    fn bulk_out(&mut self, data: &[u8]) -> Result<(), UsbError>;
    /// Bulk IN of at most `max` bytes (one transfer).
    fn bulk_in(&mut self, max: usize) -> Result<Vec<u8>, UsbError>;
    /// A vendor control request to the interface without data
    /// (INTERFACE_RESET).
    fn control_out(&mut self, request_type: u8, request: u8) -> Result<(), UsbError>;
    /// A vendor control request to the interface reading `len` bytes
    /// (GET_COMMAND_STATUS).
    fn control_in(
        &mut self,
        request_type: u8,
        request: u8,
        len: usize,
    ) -> Result<Vec<u8>, UsbError>;
}

impl<T: PicobootUsb + ?Sized> PicobootUsb for Box<T> {
    fn bulk_out(&mut self, data: &[u8]) -> Result<(), UsbError> {
        (**self).bulk_out(data)
    }
    fn bulk_in(&mut self, max: usize) -> Result<Vec<u8>, UsbError> {
        (**self).bulk_in(max)
    }
    fn control_out(&mut self, t: u8, r: u8) -> Result<(), UsbError> {
        (**self).control_out(t, r)
    }
    fn control_in(&mut self, t: u8, r: u8, len: usize) -> Result<Vec<u8>, UsbError> {
        (**self).control_in(t, r, len)
    }
}

/// A command that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PError {
    /// The ROM refused it (stalled), with the status it then reported
    /// (`None`: the status could not be read).
    Refused {
        /// `bCmdId`.
        cmd: u8,
        /// GET_COMMAND_STATUS.
        status: Option<Status>,
    },
    /// The data phase brought fewer bytes than asked for.
    Short {
        /// `bCmdId`.
        cmd: u8,
        /// Bytes received.
        got: usize,
        /// Bytes expected.
        want: usize,
    },
    /// The acknowledgement was not an empty packet.
    BadAck {
        /// `bCmdId`.
        cmd: u8,
    },
    /// No answer within the backend's timeout. The interface was reset
    /// (INTERFACE_RESET, datasheet table 185 p. 148: "the only way to
    /// kill a stuck flash transfer") before this was returned; `reset`
    /// says whether that request itself succeeded.
    TimedOut {
        /// `bCmdId`.
        cmd: u8,
        /// INTERFACE_RESET was accepted.
        reset: bool,
    },
    /// The USB layer failed.
    Usb {
        /// `bCmdId`.
        cmd: u8,
        /// What failed.
        err: UsbError,
    },
}

impl std::fmt::Display for PError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PError::Refused { cmd, status } => write!(
                f,
                "the ROM refused command {cmd:#04x} (status {})",
                status.map_or("unreadable".to_string(), |s| format!("{s:?}"))
            ),
            PError::Short { cmd, got, want } => {
                write!(f, "command {cmd:#04x}: {got} of {want} bytes")
            }
            PError::BadAck { cmd } => write!(f, "command {cmd:#04x}: no empty acknowledgement"),
            PError::TimedOut { cmd, reset } => write!(
                f,
                "command {cmd:#04x}: no answer (timeout); {}",
                if *reset {
                    "the interface was reset (INTERFACE_RESET) to stop whatever the ROM was doing"
                } else {
                    "the interface reset (INTERFACE_RESET) could not be sent either: the ROM may still be mid-command"
                }
            ),
            PError::Usb { cmd, err } => write!(f, "command {cmd:#04x}: {err}"),
        }
    }
}

/// The client: a token counter over the USB interface.
pub struct Picoboot<U: PicobootUsb> {
    usb: U,
    token: u32,
    /// Commands sent (count).
    pub sent: u32,
}

impl<U: PicobootUsb> Picoboot<U> {
    /// Over `usb`.
    pub fn new(usb: U) -> Self {
        Picoboot {
            usb,
            token: 1,
            sent: 0,
        }
    }

    /// The USB interface back.
    pub fn into_inner(self) -> U {
        self.usb
    }

    /// After a stall: read the status, then INTERFACE_RESET (clears the
    /// halt on both endpoints).
    fn stalled(&mut self, cmd: u8) -> PError {
        let (t, r) = proto::GET_STATUS;
        let status = self
            .usb
            .control_in(t, r, proto::STATUS_LEN)
            .ok()
            .and_then(|b| CmdStatus::parse(&b))
            .map(|s| s.status);
        let (t, r) = proto::IF_RESET;
        let _ = self.usb.control_out(t, r);
        PError::Refused { cmd, status }
    }

    fn usb_err(&mut self, cmd: u8, err: UsbError) -> PError {
        match err {
            UsbError::Stall => self.stalled(cmd),
            UsbError::Timeout => {
                // The ROM may still be mid-command (a flash transfer):
                // INTERFACE_RESET aborts it and clears the halt and the
                // exclusive access, so nothing is left running behind us.
                let (t, r) = proto::IF_RESET;
                let reset = self.usb.control_out(t, r).is_ok();
                PError::TimedOut { cmd, reset }
            }
            err => PError::Usb { cmd, err },
        }
    }

    /// One command with its data phase (`out` for a host-to-device
    /// command) and acknowledgement; the IN data for a READ.
    pub fn transact(&mut self, c: &Command, out: Option<&[u8]>) -> Result<Vec<u8>, PError> {
        let id = c.id;
        let tok = self.token;
        self.token = self.token.wrapping_add(1);
        self.sent += 1;
        if let Err(e) = self.usb.bulk_out(&c.encode(tok)) {
            return Err(self.usb_err(id, e));
        }
        let want = c.transfer as usize;
        let mut data = Vec::new();
        if want > 0 {
            if c.is_in() {
                while data.len() < want {
                    match self.usb.bulk_in(want - data.len()) {
                        Ok(b) if b.is_empty() => break,
                        Ok(b) => data.extend_from_slice(&b),
                        Err(e) => return Err(self.usb_err(id, e)),
                    }
                }
                if data.len() != want {
                    return Err(PError::Short {
                        cmd: id,
                        got: data.len(),
                        want,
                    });
                }
                if let Err(e) = self.usb.bulk_out(&[]) {
                    return Err(self.usb_err(id, e));
                }
                return Ok(data);
            }
            let out = out.unwrap_or(&[]);
            if out.len() != want {
                return Err(PError::Short {
                    cmd: id,
                    got: out.len(),
                    want,
                });
            }
            if let Err(e) = self.usb.bulk_out(out) {
                return Err(self.usb_err(id, e));
            }
        }
        match self.usb.bulk_in(64) {
            Ok(b) if b.is_empty() => Ok(data),
            Ok(_) => Err(PError::BadAck { cmd: id }),
            Err(e) => Err(self.usb_err(id, e)),
        }
    }

    /// EXCLUSIVE_ACCESS (mass-storage writes refused while we write).
    pub fn exclusive(&mut self) -> Result<(), PError> {
        self.transact(&Command::exclusive(proto::EXCLUSIVE), None)
            .map(drop)
    }

    /// EXIT_XIP (the flash answers serial commands).
    pub fn exit_xip(&mut self) -> Result<(), PError> {
        self.transact(&Command::exit_xip(), None).map(drop)
    }

    /// FLASH_ERASE of one sector.
    pub fn erase_sector(&mut self, addr: u32) -> Result<(), PError> {
        self.transact(&Command::erase(addr, SECTOR), None).map(drop)
    }

    /// WRITE of whole pages from `addr`.
    pub fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), PError> {
        self.transact(&Command::write(addr, data.len() as u32), Some(data))
            .map(drop)
    }

    /// READ of `len` bytes from `addr`.
    pub fn read(&mut self, addr: u32, len: u32) -> Result<Vec<u8>, PError> {
        self.transact(&Command::read(addr, len), None)
    }

    /// REBOOT through the normal flash boot after `delay_ms` (`pc` 0,
    /// table 177). A missing acknowledgement is not an error by itself:
    /// the come-back check decides.
    pub fn reboot(&mut self, delay_ms: u32) -> Result<(), PError> {
        self.transact(&Command::reboot(0, 0, delay_ms), None)
            .map(drop)
    }
}

/// Where [`write_image`] stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Before the first erase: flash unchanged.
    Before,
    /// After `done` of `total` sectors were erased and written.
    Writing {
        /// Sectors done.
        done: usize,
        /// Sectors in the image.
        total: usize,
    },
    /// While reading back (everything written).
    Verifying,
}

/// Why [`write_image`] stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The image breaks the flash rules: refused before any command.
    Layout(String),
    /// A command failed.
    Command(Stage, PError),
    /// Interrupted between sectors.
    Interrupted(Stage),
    /// A page read back differs.
    Mismatch {
        /// The page's address.
        addr: u32,
    },
}

/// The image's pages grouped by sector, checked against the flash rules:
/// every page 256-byte aligned, ascending, inside [`proto::FLASH_BASE`],
/// `flash_end`).
pub fn sectors(pages: &[Page], flash_end: u32) -> Result<Vec<(u32, Vec<&Page>)>, String> {
    let mut out: Vec<(u32, Vec<&Page>)> = Vec::new();
    let mut prev: Option<u32> = None;
    for p in pages {
        let a = p.0;
        if !a.is_multiple_of(PAGE) {
            return Err(format!("page {a:#010x} is not 256-byte aligned"));
        }
        if a < proto::FLASH_BASE || u64::from(a) + u64::from(PAGE) > u64::from(flash_end) {
            return Err(format!(
                "page {a:#010x} is outside the flash {:#010x}..{flash_end:#010x} (the RP2040 wraps writes past the end)",
                proto::FLASH_BASE
            ));
        }
        if prev.is_some_and(|q| a <= q) {
            return Err(format!("page {a:#010x} is not in ascending order"));
        }
        prev = Some(a);
        let s = a & !(SECTOR - 1);
        match out.last_mut() {
            Some((t, v)) if *t == s => v.push(p),
            _ => out.push((s, vec![p])),
        }
    }
    if out.is_empty() {
        return Err("the image has no pages".into());
    }
    Ok(out)
}

/// Runs of consecutive pages, joined (one WRITE or READ each).
fn runs(pages: &[&Page]) -> Vec<(u32, Vec<u8>)> {
    let mut out: Vec<(u32, Vec<u8>)> = Vec::new();
    for p in pages {
        match out.last_mut() {
            Some((a, d)) if *a + d.len() as u32 == p.0 => d.extend_from_slice(&p.1),
            _ => out.push((p.0, p.1.to_vec())),
        }
    }
    out
}

/// Exclusive access, EXIT_XIP, then per sector: erase it, write its pages;
/// then read every page back and compare. Only the sectors holding a page
/// are erased; flash past the image's last sector is not touched (an
/// older, longer image's tail stays there, unused). Pages of a written
/// sector that the image does not hold are left erased. `interrupted` is
/// asked before every sector, written or read. No REBOOT: the caller
/// reboots after success, and leaves the ROM waiting otherwise.
pub fn write_image<U: PicobootUsb>(
    c: &mut Picoboot<U>,
    pages: &[Page],
    flash_end: u32,
    interrupted: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(Phase, usize, usize),
) -> Result<(), WriteError> {
    let secs = sectors(pages, flash_end).map_err(WriteError::Layout)?;
    let total = secs.len();
    let at = |done: usize| {
        if done == 0 {
            Stage::Before
        } else {
            Stage::Writing { done, total }
        }
    };
    c.exclusive()
        .map_err(|e| WriteError::Command(Stage::Before, e))?;
    c.exit_xip()
        .map_err(|e| WriteError::Command(Stage::Before, e))?;
    for (done, (s, ps)) in secs.iter().enumerate() {
        if interrupted() {
            return Err(WriteError::Interrupted(at(done)));
        }
        // From the erase on, this sector is changed.
        c.erase_sector(*s)
            .map_err(|e| WriteError::Command(Stage::Writing { done, total }, e))?;
        for (a, d) in runs(ps) {
            c.write(a, &d)
                .map_err(|e| WriteError::Command(Stage::Writing { done, total }, e))?;
        }
        progress(Phase::Writing, done + 1, total);
    }
    for (done, (_, ps)) in secs.iter().enumerate() {
        if interrupted() {
            return Err(WriteError::Interrupted(Stage::Verifying));
        }
        for (a, d) in runs(ps) {
            let got = c
                .read(a, d.len() as u32)
                .map_err(|e| WriteError::Command(Stage::Verifying, e))?;
            if got != d {
                let k = got.iter().zip(&d).position(|(x, y)| x != y).unwrap_or(0);
                return Err(WriteError::Mismatch {
                    addr: (a + k as u32) & !(PAGE - 1),
                });
            }
        }
        progress(Phase::Verifying, done + 1, total);
    }
    Ok(())
}
