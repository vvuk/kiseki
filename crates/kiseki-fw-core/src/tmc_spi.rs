// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Trinamic SPI datagrams (TMC5160), no_std, no alloc: one driver register
//! job as two 40-bit datagrams. Shared by the firmware (which shifts the
//! bytes over a hardware or bit-banged SPI master) and the simulator
//! (which feeds them to its simulated chip).
//!
//! Source: TMC5160/TMC5160A datasheet Rev. 1.17 (2022-05-25), chapter 4
//! "SPI Interface" (pp. 23-25):
//!
//! * A datagram is 40 bits, MSB first: an address byte (bit 7 = 1 for a
//!   write, "0x80 has to be added to the address for a write access") and
//!   32 data bits, high byte first; chip select low for the whole datagram
//!   (4.1, p. 23).
//! * The chip always shifts 40 bits back: the 8-bit SPI_STATUS, then the
//!   data of the *previous* datagram: what the register addressed by a
//!   previous read holds, or, after a write, "the data read back mirrors
//!   the previously received write data" (4.1.1, p. 23; example table
//!   p. 24).
//! * SPI_STATUS bits: reset_flag (0, GSTAT.reset), driver_error (1,
//!   GSTAT.drv_err), sg2 (2), standstill (3); bits 4..7 are the motion
//!   controller's (4.1.2, p. 24).
//! * The chip latches the command when chip select rises (4.2, p. 24).
//!
//! A job is therefore two datagrams ([`plan`]): a read sends the read
//! request twice and takes the data from the second reply; a write sends
//! the write, then a read request of the same register whose reply must
//! mirror the written value, which checks that the chip received exactly
//! what was sent ([`finish`]). The SPI master's timing (mode 3, clock,
//! chip-select high time between datagrams) is the board code's.

use kiseki_proto::DriverError;

/// Bytes in one datagram.
pub const DATAGRAM_LEN: usize = 5;

/// Write flag in the address byte (p. 23).
pub const WRITE: u8 = 0x80;

/// One datagram (to the chip or back from it).
pub type Datagram = [u8; DATAGRAM_LEN];

/// SPI_STATUS bit 0: the chip was reset (GSTAT.reset, p. 24).
pub const STATUS_RESET: u8 = 1 << 0;
/// SPI_STATUS bit 1: driver error (GSTAT.drv_err, p. 24).
pub const STATUS_DRIVER_ERROR: u8 = 1 << 1;

/// A register job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Read register `reg`.
    Read {
        /// Register (0..=0x7F).
        reg: u8,
    },
    /// Write `value` to register `reg`.
    Write {
        /// Register (0..=0x7F).
        reg: u8,
        /// Value.
        value: u32,
    },
}

/// A datagram from the address byte and data.
pub fn datagram(addr: u8, data: u32) -> Datagram {
    let d = data.to_be_bytes();
    [addr, d[0], d[1], d[2], d[3]]
}

/// Status byte and data of a datagram the chip sent back.
pub fn parse(reply: &Datagram) -> (u8, u32) {
    let [s, a, b, c, d] = *reply;
    (s, u32::from_be_bytes([a, b, c, d]))
}

/// The two datagrams of a job, in order. `BadRegister` above 0x7F.
pub fn plan(op: Op) -> Result<[Datagram; 2], DriverError> {
    match op {
        Op::Read { reg } if reg <= 0x7F => Ok([datagram(reg, 0), datagram(reg, 0)]),
        Op::Write { reg, value } if reg <= 0x7F => {
            Ok([datagram(reg | WRITE, value), datagram(reg, 0)])
        }
        _ => Err(DriverError::BadRegister),
    }
}

/// What a job returns: the status byte of the second reply and the value
/// (read: the register; write: the value written, as mirrored).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    /// SPI_STATUS of the second reply.
    pub status: u8,
    /// Value read or written.
    pub value: u32,
}

/// Check the reply to the job's second datagram.
///
/// * Read: every one of the 40 bits high is `NoReply` (MISO not driven,
///   pulled or floating high: no chip, or its logic unpowered; a TMC5160
///   reports bits 4..7 of the status only from its motion controller, so a
///   real all-ones reply in STEP/DIR mode is not expected). Anything else
///   is the register's value; a value a missing chip could still produce
///   (MISO held low reads 0) is caught by the host's checks (VERSION in
///   IOIN at setup).
/// * Write: the data must mirror the value written; if it does not, an
///   all-zero or all-ones reply is `NoReply`, anything else `BadEcho` (bits
///   lost or flipped on the way: wiring, a wrong chip select, clock too
///   fast). A written 0 cannot be told from a MISO held low (nor all ones
///   from one held high): the host writes full-scale GLOBALSCALER as 256
///   for that reason, and its setup reads VERSION before any write.
pub fn finish(op: Op, second_reply: &Datagram) -> Result<Reply, DriverError> {
    let (status, data) = parse(second_reply);
    let silent = |v: u8| second_reply.iter().all(|&b| b == v);
    match op {
        Op::Read { .. } => {
            if silent(0xFF) {
                Err(DriverError::NoReply)
            } else {
                Ok(Reply {
                    status,
                    value: data,
                })
            }
        }
        Op::Write { value, .. } => {
            if data == value {
                Ok(Reply { status, value })
            } else if silent(0) || silent(0xFF) {
                Err(DriverError::NoReply)
            } else {
                Err(DriverError::BadEcho)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datasheet_examples() {
        // p. 24: "write VMAX:= 0x00ABCDEF -> 0xA700ABCDEF"; read XACTUAL
        // 0x2100000000.
        assert_eq!(
            plan(Op::Write {
                reg: 0x27,
                value: 0x00AB_CDEF
            })
            .unwrap()[0],
            [0xA7, 0x00, 0xAB, 0xCD, 0xEF]
        );
        assert_eq!(
            plan(Op::Read { reg: 0x21 }).unwrap(),
            [[0x21, 0, 0, 0, 0], [0x21, 0, 0, 0, 0]]
        );
        // p. 116: "0xEC000100C3; // CHOPCONF".
        assert_eq!(datagram(0x6C | WRITE, 0x0001_00C3), [0xEC, 0, 1, 0, 0xC3]);
        // The write's check datagram reads the same register (no write bit).
        assert_eq!(
            plan(Op::Write {
                reg: 0x10,
                value: 1
            })
            .unwrap()[1],
            [0x10, 0, 0, 0, 0]
        );
        assert_eq!(plan(Op::Read { reg: 0x80 }), Err(DriverError::BadRegister));
    }

    #[test]
    fn finish_checks() {
        let r = Op::Read { reg: 4 };
        assert_eq!(
            finish(r, &[0x08, 0x30, 0, 0, 0x5A]),
            Ok(Reply {
                status: 0x08,
                value: 0x3000_005A
            })
        );
        assert_eq!(finish(r, &[0; 5]).map(|r| r.value), Ok(0));
        assert_eq!(finish(r, &[0xFF; 5]), Err(DriverError::NoReply));
        let w = Op::Write {
            reg: 0x10,
            value: 0x0006_1F0A,
        };
        assert_eq!(
            finish(w, &[0x09, 0, 0x06, 0x1F, 0x0A]),
            Ok(Reply {
                status: 0x09,
                value: 0x0006_1F0A
            })
        );
        assert_eq!(finish(w, &[0; 5]), Err(DriverError::NoReply));
        assert_eq!(finish(w, &[0xFF; 5]), Err(DriverError::NoReply));
        assert_eq!(
            finish(w, &[0x08, 0, 0x03, 0x0F, 0x85]),
            Err(DriverError::BadEcho)
        );
        // Writing all ones is mirrored as all ones: accepted.
        let ones = Op::Write {
            reg: 0x70,
            value: u32::MAX,
        };
        assert!(finish(ones, &[0xFF; 5]).is_ok());
    }
}
