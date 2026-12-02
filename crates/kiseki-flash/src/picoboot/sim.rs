// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated RP2040 ROM bootloader for tests: the PICOBOOT interface at
//! the bulk-transfer level ([`SimRom`] implements [`PicobootUsb`]) over an
//! in-memory NOR flash that fails the way real NOR does: programming
//! without an erase ANDs the bits, an erase is a whole aligned sector, a
//! misaligned or out-of-range command is refused with a stall and the
//! status table 187 gives. Fault injection: a stall on a chosen command, a
//! short read, the device vanishing after N commands, a wrong read-back,
//! a timeout. The mass-storage side is [`SimRom::write_uf2`] (the ROM's
//! UF2 rule of datasheet section 2.8.4.2: a sector is erased when its
//! first page arrives, the present pages are written, then it reboots).

use super::client::{PicobootUsb, UsbError};
use super::proto::{self, CmdStatus, Command, PAGE, SECTOR, Status};
use std::collections::BTreeSet;

/// What the UF2 path leaves in the pages of a written sector that the file
/// does not hold (undefined per the datasheet).
pub const UNDEFINED: u8 = 0xA5;

/// What the bulk pipe expects next.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Command,
    /// Host-to-device data of a WRITE.
    DataOut(Command),
    /// Device-to-host data waiting to be read.
    DataIn(Vec<u8>),
    /// The host's zero-length acknowledgement after IN data.
    AckOut,
    /// Our zero-length acknowledgement.
    AckIn,
}

/// The simulated ROM.
#[derive(Clone)]
pub struct SimRom {
    /// Flash from `0x1000_0000`.
    pub flash: Vec<u8>,
    phase: Phase,
    halted: bool,
    status: CmdStatus,
    /// Exclusive access was claimed.
    pub exclusive: bool,
    /// EXIT_XIP was sent.
    pub xip_exited: bool,
    /// Sectors erased (indices).
    pub erased: BTreeSet<u32>,
    /// Every command received well formed: (id, args).
    pub commands: Vec<(u8, Vec<u8>)>,
    /// REBOOT was acknowledged (the application starts).
    pub rebooted: bool,
    /// Fault: the n-th command (0-based) with this id stalls with
    /// UNKNOWN_ERROR.
    pub stall_on: Option<(u8, usize)>,
    /// Fault: READs at this address return one byte flipped.
    pub wrong_read_at: Option<u32>,
    /// Fault: a READ returns this many bytes fewer.
    pub short_read: usize,
    /// Fault: after this many commands every transfer fails as gone.
    pub vanish_after: Option<usize>,
    /// Fault: the n-th command of this id is never answered (timeout).
    pub timeout_on: Option<(u8, usize)>,
    /// INTERFACE_RESET requests received.
    pub resets: usize,
}

impl std::fmt::Debug for SimRom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SimRom {{ {} commands, erased {:?}, rebooted {} }}",
            self.commands.len(),
            self.erased,
            self.rebooted
        )
    }
}

impl SimRom {
    /// A ROM over `size` bytes of flash holding `old` from the start.
    pub fn new(size: usize, old: &[u8]) -> Self {
        let mut flash = vec![0xFF; size];
        flash[..old.len()].copy_from_slice(old);
        SimRom {
            flash,
            phase: Phase::Command,
            halted: false,
            status: CmdStatus {
                token: 0,
                status: Status::Ok,
                cmd: 0,
                in_progress: false,
            },
            exclusive: false,
            xip_exited: false,
            erased: BTreeSet::new(),
            commands: Vec::new(),
            rebooted: false,
            stall_on: None,
            wrong_read_at: None,
            short_read: 0,
            vanish_after: None,
            timeout_on: None,
            resets: 0,
        }
    }

    /// Flash bytes `[addr, addr + len)`.
    pub fn bytes(&self, addr: u32, len: usize) -> &[u8] {
        let o = (addr - proto::FLASH_BASE) as usize;
        &self.flash[o..o + len]
    }

    fn offset(&self, addr: u32, len: u32) -> Option<usize> {
        let o = addr.checked_sub(proto::FLASH_BASE)? as usize;
        (o + len as usize <= self.flash.len()).then_some(o)
    }

    fn erase(&mut self, o: usize) {
        self.flash[o..o + SECTOR as usize].fill(0xFF);
        self.erased.insert(o as u32 / SECTOR);
    }

    /// NOR programming: bits only go from 1 to 0.
    fn program(&mut self, o: usize, data: &[u8]) {
        for (f, d) in self.flash[o..o + data.len()].iter_mut().zip(data) {
            *f &= *d;
        }
    }

    fn count(&self, id: u8) -> usize {
        self.commands.iter().filter(|c| c.0 == id).count()
    }

    fn refuse(&mut self, s: Status) -> Result<(), UsbError> {
        self.status.status = s;
        self.halted = true;
        self.phase = Phase::Command;
        Err(UsbError::Stall)
    }

    fn gone(&self) -> bool {
        self.rebooted || self.vanish_after.is_some_and(|n| self.commands.len() >= n)
    }

    fn command(&mut self, b: &[u8]) -> Result<(), UsbError> {
        let Some((token, c)) = Command::decode(b) else {
            return self.refuse(Status::InvalidCmdLength);
        };
        let nth = self.count(c.id);
        self.commands.push((c.id, c.args.clone()));
        self.status = CmdStatus {
            token,
            status: Status::Ok,
            cmd: c.id,
            in_progress: false,
        };
        if self.stall_on == Some((c.id, nth)) {
            return self.refuse(Status::Unknown(8));
        }
        if self.timeout_on == Some((c.id, nth)) {
            self.phase = Phase::Command;
            return Ok(());
        }
        let w = |i: usize| proto::word(&c.args, i * 4).unwrap_or(0);
        let need_args = match c.id {
            proto::EXCLUSIVE_ACCESS => 1,
            proto::EXIT_XIP => 0,
            proto::FLASH_ERASE | proto::READ | proto::WRITE => 8,
            proto::REBOOT => 12,
            _ => return self.refuse(Status::UnknownCmd),
        };
        if c.args.len() != need_args {
            return self.refuse(Status::InvalidCmdLength);
        }
        let want_transfer = match c.id {
            proto::READ | proto::WRITE => w(1),
            _ => 0,
        };
        if c.transfer != want_transfer {
            return self.refuse(Status::InvalidTransferLength);
        }
        match c.id {
            proto::EXCLUSIVE_ACCESS => {
                self.exclusive = c.args[0] != 0;
                self.phase = Phase::AckIn;
            }
            proto::EXIT_XIP => {
                self.xip_exited = true;
                self.phase = Phase::AckIn;
            }
            proto::FLASH_ERASE => {
                let (a, n) = (w(0), w(1));
                if !a.is_multiple_of(SECTOR) || !n.is_multiple_of(SECTOR) {
                    return self.refuse(Status::BadAlignment);
                }
                let Some(o) = self.offset(a, n) else {
                    return self.refuse(Status::InvalidAddress);
                };
                for k in (0..n as usize).step_by(SECTOR as usize) {
                    self.erase(o + k);
                }
                self.phase = Phase::AckIn;
            }
            proto::WRITE => {
                let (a, n) = (w(0), w(1));
                if !a.is_multiple_of(PAGE) {
                    return self.refuse(Status::BadAlignment);
                }
                if self.offset(a, n.div_ceil(PAGE) * PAGE).is_none() {
                    return self.refuse(Status::InvalidAddress);
                }
                self.phase = Phase::DataOut(c);
            }
            proto::READ => {
                let (a, n) = (w(0), w(1));
                let Some(o) = self.offset(a, n) else {
                    return self.refuse(Status::InvalidAddress);
                };
                let mut d = self.flash[o..o + n as usize].to_vec();
                if let Some(x) = self.wrong_read_at
                    && (a..a + n).contains(&x)
                {
                    d[(x - a) as usize] ^= 0x5A;
                }
                d.truncate(d.len().saturating_sub(self.short_read));
                self.phase = Phase::DataIn(d);
            }
            proto::REBOOT => {
                self.phase = Phase::AckIn;
            }
            _ => {}
        }
        Ok(())
    }

    /// The mass-storage side: a UF2 file copied to the drive. Each sector
    /// is erased when its first page arrives (a sector's pages that the
    /// file does not hold are left erased), the pages are programmed, and
    /// the ROM reboots after the last block. `Err`: the file is not a
    /// valid RP2040 UF2 (nothing written).
    pub fn write_uf2(&mut self, uf2: &[u8]) -> Result<(), String> {
        let n = uf2.len() / 512;
        self.write_uf2_blocks(uf2, n)
    }

    /// Like [`SimRom::write_uf2`], but only the first `blocks` blocks of the
    /// (valid) file reach the ROM and it does not reboot: a copy cut off
    /// part-way.
    pub fn write_uf2_blocks(&mut self, uf2: &[u8], blocks: usize) -> Result<(), String> {
        let pages = kiseki_uf2::uf2_pages(uf2, kiseki_uf2::FAMILY_RP2040)?;
        let mut seen = BTreeSet::new();
        for (a, d) in pages.iter().take(blocks) {
            let Some(o) = self.offset(*a, PAGE) else {
                return Err(format!("page {a:#010x} past the flash"));
            };
            let s = o / SECTOR as usize * SECTOR as usize;
            if seen.insert(s) {
                self.erase(s);
                // Datasheet 2.8.4.2 p. 143: the pages of a sector that the
                // file does not hold are "erased but undefined": modelled
                // as a pattern, so a test cannot lean on them being 0xFF.
                self.flash[s..s + SECTOR as usize].fill(UNDEFINED);
            }
            self.flash[o..o + d.len()].copy_from_slice(d);
        }
        if blocks >= pages.len() {
            self.rebooted = true;
        }
        Ok(())
    }
}

impl PicobootUsb for SimRom {
    fn bulk_out(&mut self, data: &[u8]) -> Result<(), UsbError> {
        if self.gone() {
            return Err(UsbError::Gone);
        }
        if self.halted {
            return Err(UsbError::Stall);
        }
        match std::mem::replace(&mut self.phase, Phase::Command) {
            Phase::Command => self.command(data),
            Phase::DataOut(c) => {
                let (a, n) = (
                    proto::word(&c.args, 0).unwrap_or(0),
                    proto::word(&c.args, 4).unwrap_or(0),
                );
                if data.len() != n as usize {
                    return self.refuse(Status::InvalidTransferLength);
                }
                let mut d = data.to_vec();
                // "the last page is zero-filled to the end" (table 180)
                d.resize(n.div_ceil(PAGE) as usize * PAGE as usize, 0);
                let o = (a - proto::FLASH_BASE) as usize;
                self.program(o, &d);
                self.phase = Phase::AckIn;
                Ok(())
            }
            Phase::AckOut if data.is_empty() => Ok(()),
            p => {
                self.phase = p;
                self.refuse(Status::Unknown(8))
            }
        }
    }

    fn bulk_in(&mut self, max: usize) -> Result<Vec<u8>, UsbError> {
        if self.gone() {
            return Err(UsbError::Gone);
        }
        if self.halted {
            return Err(UsbError::Stall);
        }
        match std::mem::replace(&mut self.phase, Phase::Command) {
            Phase::DataIn(mut d) => {
                if d.len() > max {
                    let rest = d.split_off(max);
                    self.phase = Phase::DataIn(rest);
                } else {
                    self.phase = Phase::AckOut;
                }
                Ok(d)
            }
            Phase::AckIn => {
                if self.status.cmd == proto::REBOOT {
                    self.rebooted = true;
                }
                Ok(Vec::new())
            }
            Phase::Command => Err(UsbError::Timeout),
            p => {
                self.phase = p;
                Err(UsbError::Timeout)
            }
        }
    }

    fn control_out(&mut self, request_type: u8, request: u8) -> Result<(), UsbError> {
        if self.gone() {
            return Err(UsbError::Gone);
        }
        if (request_type, request) == proto::IF_RESET {
            self.resets += 1;
            self.halted = false;
            self.exclusive = false;
            self.phase = Phase::Command;
            self.status.status = Status::Ok;
            Ok(())
        } else {
            Err(UsbError::Stall)
        }
    }

    fn control_in(
        &mut self,
        request_type: u8,
        request: u8,
        len: usize,
    ) -> Result<Vec<u8>, UsbError> {
        if self.gone() {
            return Err(UsbError::Gone);
        }
        if (request_type, request) == proto::GET_STATUS {
            let mut v = self.status.encode().to_vec();
            v.truncate(len);
            Ok(v)
        } else {
            Err(UsbError::Stall)
        }
    }
}
