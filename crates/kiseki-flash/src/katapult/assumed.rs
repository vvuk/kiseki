// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every part of Katapult's interface the client relies on that the
//! interface description (`docs/katapult-interface.md`) does not confirm.
//! Each item names the open question put to the user (the flash2 handoff,
//! questions 1 to 6) and is listed in `docs/katapult-interface.md`
//! "Assumptions not yet confirmed" with where the client relies on it, what
//! happens if it is wrong, and which hardware test shows it. An answer
//! changes this file (and the simulated bootloader's defaults), nothing
//! else.
//!
//! The reply layouts are written as positions in an ACK's results: the
//! bytes after the command echo (word 0 of every ACK, which is confirmed).

/// The open questions, for messages that name the assumption that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assumption {
    /// Q1: CONNECT's MCU string contains the chip family (`stm32g0b1`).
    McuString,
    /// Q2: CONNECT takes no payload; its results are [protocol version]
    /// [application start] [block size] [MCU string NUL version string].
    ConnectLayout,
    /// Q3: SEND_BLOCK's results start with the block's address.
    SendBlockReply,
    /// Q3: REQUEST_BLOCK's results are [address] [exactly one block].
    RequestBlockReply,
    /// Q3: EOF's results are empty or carry a page count (informational).
    EofReply,
    /// Q4: REQUEST_BLOCK reads the flash, not a buffer of what was sent.
    ReadBackIsFlash,
    /// Q5: SEND_BLOCK of a block already written in the session is
    /// accepted (a resend after a lost reply does that).
    Rewrite,
    /// Q6: Katapult rejects an address past its flash (the client never
    /// sends one past the board file's flash or the chip's Katapult limit).
    Range,
    /// Q7 (CAN): the bytes of one command frame may be sent as CAN frames
    /// [`CAN_FRAME_GAP`] apart; Katapult's receive buffering is not stated.
    CanPacing,
    /// Q8 (CAN): GET_CANBUS_ID's results are the 6 UUID bytes in the order
    /// of the query reply, then 2 zero bytes.
    CanbusIdReply,
    /// Q9 (CAN): a board that just reset into Katapult has no node id and
    /// answers the query within [`CAN_QUERY_WAIT`].
    CanUnassignedAfterReset,
    /// Q10 (CAN): set node id has no reply; the node listens on its new
    /// ids as soon as it has taken it.
    CanSetIdSilent,
    /// Q11 (backup): every address from the application start to the board
    /// file's flash end (`Mcu::window_end_kib`) is mapped flash, so
    /// REQUEST_BLOCK there answers. Katapult checks no REQUEST_BLOCK
    /// address and hangs on an unmapped one until a reset; the board file
    /// is the only bound ([`BACKUP_READS_TO_WINDOW_END`]).
    WindowMapped,
}

impl Assumption {
    /// The question number put to the user.
    pub fn question(self) -> u8 {
        match self {
            Assumption::McuString => 1,
            Assumption::ConnectLayout => 2,
            Assumption::SendBlockReply | Assumption::RequestBlockReply | Assumption::EofReply => 3,
            Assumption::ReadBackIsFlash => 4,
            Assumption::Rewrite => 5,
            Assumption::Range => 6,
            Assumption::CanPacing => 7,
            Assumption::CanbusIdReply => 8,
            Assumption::CanUnassignedAfterReset => 9,
            Assumption::CanSetIdSilent => 10,
            Assumption::WindowMapped => 11,
        }
    }

    /// The assumption in one line.
    pub fn text(self) -> &'static str {
        match self {
            Assumption::McuString => "CONNECT's MCU string names the chip family",
            Assumption::ConnectLayout => {
                "CONNECT's reply is [version][application start][block size][MCU NUL version]"
            }
            Assumption::SendBlockReply => {
                "SEND_BLOCK's reply carries the block's address after the command echo"
            }
            Assumption::RequestBlockReply => {
                "REQUEST_BLOCK's reply is [command echo][address][exactly one block]"
            }
            Assumption::EofReply => "EOF's reply is the command echo, optionally a page count",
            Assumption::ReadBackIsFlash => "REQUEST_BLOCK reads the flash, not a buffer",
            Assumption::Rewrite => "a block may be sent again in the same session",
            Assumption::Range => "an address past Katapult's flash is rejected",
            Assumption::CanPacing => {
                "Katapult on CAN takes a command's CAN frames sent a fixed gap apart"
            }
            Assumption::CanbusIdReply => {
                "GET_CANBUS_ID's reply is [command echo][UUID as in the query reply][0 0]"
            }
            Assumption::CanUnassignedAfterReset => {
                "a board that just reset into Katapult has no node id and answers the query"
            }
            Assumption::CanSetIdSilent => "set node id has no reply and takes effect at once",
            Assumption::WindowMapped => {
                "every address up to the board file's flash end is mapped flash Katapult can read"
            }
        }
    }
}

impl std::fmt::Display for Assumption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the assumption \"{}\" (open question {} in docs/katapult-interface.md \
             \"Assumptions not yet confirmed\")",
            self.text(),
            self.question()
        )
    }
}

/// Q2: CONNECT's payload.
pub const CONNECT_PAYLOAD: &[u8] = &[];
/// Q2: CONNECT results, word index of the protocol version (low 3 bytes).
pub const CONNECT_PROTOCOL_WORD: usize = 0;
/// Q2: CONNECT results, word index of the application start.
pub const CONNECT_APP_START_WORD: usize = 1;
/// Q2: CONNECT results, word index of the block size.
pub const CONNECT_BLOCK_SIZE_WORD: usize = 2;
/// Q2: CONNECT results, byte offset of the MCU string (NUL, then the
/// version string).
pub const CONNECT_STRINGS_AT: usize = 12;

/// Q1: how many leading characters of the board file's chip name form the
/// family the MCU string must contain (`STM32G0B1RE` -> `stm32g0b1`).
pub const MCU_FAMILY_CHARS: usize = 9;

/// Q3: SEND_BLOCK and REQUEST_BLOCK results, word index of the address.
pub const BLOCK_ADDR_WORD: usize = 0;
/// Q3: REQUEST_BLOCK results, byte offset of the block's data; the data is
/// exactly one block (the results are this plus the block size).
pub const REQUEST_DATA_AT: usize = 4;
/// Q3: EOF results, word index of the page count, when there is one. The
/// count is informational only: a reply without it is accepted.
pub const EOF_PAGES_WORD: usize = 0;

/// Q4: the read-back is sent after EOF (when Katapult has flushed its
/// buffer). If REQUEST_BLOCK returned a buffer rather than the flash, the
/// read-back would prove nothing; what proves the write is the come-back
/// check (the new image boots and reports the build hash just built).
pub const READ_BACK_AFTER_EOF: bool = true;

/// Reading (not one of the six questions; delta review finding 2):
/// REQUEST_BLOCK has no side effect (it erases nothing, starts no write
/// state of the session, leaves no page buffer) and is accepted before the
/// first SEND_BLOCK. The read-back check before writing relies on it. If
/// the command is refused there, the check fails and nothing is written
/// (safe); if a read altered the session's state, hardware test 231's first
/// lines (the read-back check line, then the first block) show it.
pub const REQUEST_BLOCK_BEFORE_SEND: bool = true;

/// Q11 (backup): a backup reads every block from the application start up
/// to the board file's flash end (`Mcu::window_end_kib`) and never past
/// it. REQUEST_BLOCK checks no address (`docs/katapult-interface.md`
/// "REQUEST_BLOCK addresses"): an address the chip does not map faults and
/// Katapult loops in its fault handler, answering nothing until a reset.
/// A board file that states more flash than the chip has therefore ends
/// the read as a missing reply at the first unmapped block; nothing has
/// been written, and a power cycle starts the old application. The backup
/// hardware tests show it holds for the boards they run on.
pub const BACKUP_READS_TO_WINDOW_END: bool = true;

/// Bytes of filler sent before a resend after a timeout (finding 4 of the
/// flash2 review): no `0x01` in it, at least one longest frame long. A
/// frame whose corrupted length made the bootloader wait for more bytes
/// completes inside the filler and fails, whether the bootloader then
/// rescans the swallowed bytes or discards them, so the resend's own start
/// byte is found. Noise outside a frame is dropped by the receiver.
pub const FILLER: [u8; super::proto::MAX_FRAME] = [0; super::proto::MAX_FRAME];

/// Q7 (CAN): pause between two CAN frames of one command frame. Katapult's
/// receive buffering on CAN is not in the recorded facts; one classic
/// 8-byte frame takes about 135 us at 1 Mbit/s, so this leaves the node at
/// least one frame time of idle bus between two of ours. A 64-byte block
/// (a 76-byte frame, 10 CAN frames) then costs about 2 ms to send.
pub const CAN_FRAME_GAP: std::time::Duration = std::time::Duration::from_micros(200);

/// Q9 (CAN): how long the replies to one query are collected (each node
/// answers with one frame; the user's description gives no deadline).
pub const CAN_QUERY_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// Q8 (CAN): GET_CANBUS_ID results, byte offset of the UUID (6 bytes, in
/// the order of the query reply); 2 zero bytes follow.
pub const CANBUS_ID_AT: usize = 0;
