// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PICOBOOT command encoding (pure). Every value is from the RP2040
//! datasheet, build 4c5ccacb2c2f (`~/proj/kiseki-docs/rp2040_datasheet_build-4c5ccacb2c2f.pdf`),
//! section 2.8.5 "USB PICOBOOT Interface", pp. 143-148: tables 175 (the
//! 32-byte command), 176-181 (the commands used here), 185-187 (the two
//! control requests and the status reply). The pico-sdk header
//! `boot/picoboot.h` the datasheet points to defines the same structures;
//! nothing is taken from it that the tables do not state.

/// `dMagic` (table 175).
pub const MAGIC: u32 = 0x431f_d10b;
/// Command length (table 175).
pub const CMD_LEN: usize = 32;
/// The top bit of `bCmdId`: data flows device to host (table 175).
pub const DIR_IN: u8 = 0x80;

/// EXCLUSIVE_ACCESS (table 176).
pub const EXCLUSIVE_ACCESS: u8 = 0x01;
/// REBOOT (table 177).
pub const REBOOT: u8 = 0x02;
/// FLASH_ERASE (table 178).
pub const FLASH_ERASE: u8 = 0x03;
/// READ (table 179).
pub const READ: u8 = 0x84;
/// WRITE (table 180).
pub const WRITE: u8 = 0x05;
/// EXIT_XIP (table 181).
pub const EXIT_XIP: u8 = 0x06;

/// `bExclusive` EXCLUSIVE: mass-storage writes are refused and a UF2
/// download in progress is aborted (table 176). The drive stays mounted.
pub const EXCLUSIVE: u8 = 1;

/// INTERFACE_RESET: `bmRequestType` 01000001b, `bRequest` 01000001b, no
/// data (table 185): clears a halt on both bulk endpoints, aborts a
/// transfer, drops exclusive access.
pub const IF_RESET: (u8, u8) = (0x41, 0x41);
/// GET_COMMAND_STATUS: `bmRequestType` 11000001b, `bRequest` 01000010b
/// (table 186); the reply is 16 bytes (table 187; the table's `wLength`
/// column says 0, the reply is read with a length of 16).
pub const GET_STATUS: (u8, u8) = (0xC1, 0x42);
/// Length of the status reply (table 187).
pub const STATUS_LEN: usize = 16;

/// Flash erase unit (table 178: "sector (4kB)").
pub const SECTOR: u32 = 4096;
/// Flash write unit (table 180: "page (256 byte) aligned if in Flash").
pub const PAGE: u32 = 256;
/// Start of the flash window (XIP, datasheet section 2.8.4.2 p. 143).
pub const FLASH_BASE: u32 = 0x1000_0000;

/// One command: id, args (at most 16 bytes) and the bulk data length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// `bCmdId`.
    pub id: u8,
    /// The command-specific arguments (`bCmdSize` bytes).
    pub args: Vec<u8>,
    /// `dTransferLength`.
    pub transfer: u32,
}

impl Command {
    /// EXCLUSIVE_ACCESS with `mode` (table 176).
    pub fn exclusive(mode: u8) -> Self {
        Command {
            id: EXCLUSIVE_ACCESS,
            args: vec![mode],
            transfer: 0,
        }
    }

    /// EXIT_XIP (table 181).
    pub fn exit_xip() -> Self {
        Command {
            id: EXIT_XIP,
            args: Vec::new(),
            transfer: 0,
        }
    }

    fn range(id: u8, addr: u32, size: u32, transfer: u32) -> Self {
        let mut args = addr.to_le_bytes().to_vec();
        args.extend_from_slice(&size.to_le_bytes());
        Command { id, args, transfer }
    }

    /// FLASH_ERASE of `size` bytes from `addr`, both whole sectors
    /// (table 178).
    pub fn erase(addr: u32, size: u32) -> Self {
        Self::range(FLASH_ERASE, addr, size, 0)
    }

    /// READ of `size` bytes from `addr` (table 179).
    pub fn read(addr: u32, size: u32) -> Self {
        Self::range(READ, addr, size, size)
    }

    /// WRITE of `size` bytes to `addr`, page aligned in flash (table 180).
    pub fn write(addr: u32, size: u32) -> Self {
        Self::range(WRITE, addr, size, size)
    }

    /// REBOOT: `pc` 0 is the normal flash boot (`sp` then unused), after
    /// `delay_ms` (table 177).
    pub fn reboot(pc: u32, sp: u32, delay_ms: u32) -> Self {
        let mut args = pc.to_le_bytes().to_vec();
        args.extend_from_slice(&sp.to_le_bytes());
        args.extend_from_slice(&delay_ms.to_le_bytes());
        Command {
            id: REBOOT,
            args,
            transfer: 0,
        }
    }

    /// Whether the data phase flows device to host.
    pub fn is_in(&self) -> bool {
        self.id & DIR_IN != 0
    }

    /// The 32 bytes on the bulk OUT endpoint, with `token`.
    pub fn encode(&self, token: u32) -> [u8; CMD_LEN] {
        let mut b = [0u8; CMD_LEN];
        b[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        b[4..8].copy_from_slice(&token.to_le_bytes());
        b[8] = self.id;
        let n = self.args.len().min(16);
        b[9] = n as u8;
        b[12..16].copy_from_slice(&self.transfer.to_le_bytes());
        b[16..16 + n].copy_from_slice(&self.args[..n]);
        b
    }

    /// The command in 32 bytes, read back (the simulated ROM's side).
    pub fn decode(b: &[u8]) -> Option<(u32, Command)> {
        if b.len() != CMD_LEN || word(b, 0)? != MAGIC || b[9] > 16 || b[10] != 0 || b[11] != 0 {
            return None;
        }
        let n = usize::from(b[9]);
        Some((
            word(b, 4)?,
            Command {
                id: b[8],
                args: b[16..16 + n].to_vec(),
                transfer: word(b, 12)?,
            },
        ))
    }
}

/// Little-endian word at byte `at`.
pub fn word(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// `dStatusCode` values (table 187).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// 0.
    Ok,
    /// 1.
    UnknownCmd,
    /// 2.
    InvalidCmdLength,
    /// 3.
    InvalidTransferLength,
    /// 4.
    InvalidAddress,
    /// 5.
    BadAlignment,
    /// 6.
    InterleavedWrite,
    /// 7.
    Rebooting,
    /// 8, or a code the table does not list.
    Unknown(u32),
}

impl Status {
    /// From `dStatusCode`.
    pub fn from_code(c: u32) -> Self {
        match c {
            0 => Status::Ok,
            1 => Status::UnknownCmd,
            2 => Status::InvalidCmdLength,
            3 => Status::InvalidTransferLength,
            4 => Status::InvalidAddress,
            5 => Status::BadAlignment,
            6 => Status::InterleavedWrite,
            7 => Status::Rebooting,
            c => Status::Unknown(c),
        }
    }

    /// The code.
    pub fn code(self) -> u32 {
        match self {
            Status::Ok => 0,
            Status::UnknownCmd => 1,
            Status::InvalidCmdLength => 2,
            Status::InvalidTransferLength => 3,
            Status::InvalidAddress => 4,
            Status::BadAlignment => 5,
            Status::InterleavedWrite => 6,
            Status::Rebooting => 7,
            Status::Unknown(c) => c,
        }
    }
}

/// The 16-byte status reply (table 187): token, status, command id, in
/// progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdStatus {
    /// `dToken`.
    pub token: u32,
    /// `dStatusCode`.
    pub status: Status,
    /// `bCmdId`.
    pub cmd: u8,
    /// `bInProgress`.
    pub in_progress: bool,
}

impl CmdStatus {
    /// Parsed from the reply; `None` if it is short.
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < STATUS_LEN {
            return None;
        }
        Some(CmdStatus {
            token: word(b, 0)?,
            status: Status::from_code(word(b, 4)?),
            cmd: b[8],
            in_progress: b[9] != 0,
        })
    }

    /// The reply's 16 bytes (the simulated ROM's side).
    pub fn encode(&self) -> [u8; STATUS_LEN] {
        let mut b = [0u8; STATUS_LEN];
        b[0..4].copy_from_slice(&self.token.to_le_bytes());
        b[4..8].copy_from_slice(&self.status.code().to_le_bytes());
        b[8] = self.cmd;
        b[9] = u8::from(self.in_progress);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectors written out byte by byte from tables 175, 176, 177, 178,
    /// 179, 180 and 181 (little endian; the reserved half-word zero).
    #[test]
    fn command_vectors() {
        let magic = [0x0b, 0xd1, 0x1f, 0x43];
        let head = |tok: [u8; 4], id: u8, n: u8, len: [u8; 4]| {
            let mut v = magic.to_vec();
            v.extend_from_slice(&tok);
            v.extend_from_slice(&[id, n, 0, 0]);
            v.extend_from_slice(&len);
            v
        };
        let pad = |mut v: Vec<u8>| {
            v.resize(32, 0);
            v
        };
        let mut want = head([1, 0, 0, 0], 0x01, 1, [0; 4]);
        want.push(1);
        assert_eq!(Command::exclusive(EXCLUSIVE).encode(1).to_vec(), pad(want));

        let want = head([2, 0, 0, 0], 0x06, 0, [0; 4]);
        assert_eq!(Command::exit_xip().encode(2).to_vec(), pad(want));

        let mut want = head([3, 0, 0, 0], 0x03, 8, [0; 4]);
        want.extend_from_slice(&[0x00, 0x10, 0x00, 0x10, 0x00, 0x20, 0x00, 0x00]);
        assert_eq!(
            Command::erase(0x1000_1000, 0x2000).encode(3).to_vec(),
            pad(want)
        );

        let mut want = head([0x04, 0x03, 0x02, 0x01], 0x84, 8, [0x00, 0x01, 0, 0]);
        want.extend_from_slice(&[0x00, 0x01, 0x00, 0x10, 0x00, 0x01, 0x00, 0x00]);
        let c = Command::read(0x1000_0100, 256);
        assert!(c.is_in());
        assert_eq!(c.encode(0x0102_0304).to_vec(), pad(want));

        let mut want = head([5, 0, 0, 0], 0x05, 8, [0x00, 0x10, 0, 0]);
        want.extend_from_slice(&[0x00, 0x00, 0x00, 0x10, 0x00, 0x10, 0x00, 0x00]);
        let c = Command::write(0x1000_0000, 4096);
        assert!(!c.is_in());
        assert_eq!(c.encode(5).to_vec(), pad(want));

        let mut want = head([6, 0, 0, 0], 0x02, 12, [0; 4]);
        want.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0xf4, 0x01, 0, 0]);
        assert_eq!(Command::reboot(0, 0, 500).encode(6).to_vec(), pad(want));
    }

    #[test]
    fn decode_round_trip_and_rejects() {
        let c = Command::write(0x1000_0200, 512);
        let b = c.encode(77);
        assert_eq!(Command::decode(&b), Some((77, c)));
        let mut bad = b;
        bad[0] ^= 1;
        assert_eq!(Command::decode(&bad), None, "magic");
        let mut bad = b;
        bad[9] = 17;
        assert_eq!(Command::decode(&bad), None, "args longer than 16");
        assert_eq!(Command::decode(&b[..31]), None, "short");
    }

    /// Table 187: token, status code, command id, in progress.
    #[test]
    fn status_vector() {
        let b = [9, 0, 0, 0, 5, 0, 0, 0, 0x05, 0, 0, 0, 0, 0, 0, 0];
        let s = CmdStatus::parse(&b).unwrap();
        assert_eq!(s.token, 9);
        assert_eq!(s.status, Status::BadAlignment);
        assert_eq!(s.cmd, WRITE);
        assert!(!s.in_progress);
        assert_eq!(s.encode(), b);
        assert_eq!(CmdStatus::parse(&b[..15]), None);
        for c in 0..10 {
            assert_eq!(Status::from_code(c).code(), c);
        }
    }
}
