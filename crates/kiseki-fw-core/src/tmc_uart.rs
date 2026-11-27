// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Trinamic single-wire UART datagrams (TMC2209), no_std, no alloc.
//!
//! Source: TMC2209 datasheet Rev. 1.08 (2022-05-25), chapter 4 "UART Single
//! Wire Interface" (pages 18-21). Facts used here, with their place:
//!
//! * Write access datagram, 8 bytes: sync + reserved (`0x05`: sync nibble
//!   `1010` sent LSB first, reserved bits 0), slave address (0..=3),
//!   register address with bit 7 = 1 for write, 32-bit data high byte
//!   first, CRC (section 4.1.1, p. 18).
//! * Read access request, 4 bytes: sync, slave address, register address
//!   with bit 7 = 0, CRC (section 4.1.2, p. 19).
//! * Read reply, 8 bytes: sync (`0x05`), master address `0xFF`, register
//!   address (bit 7 = 0), 32-bit data high byte first, CRC (p. 19).
//! * CRC8 polynomial x^8 + x^2 + x + 1 ("CRC8-ATM"), initial value 0,
//!   applied LSB to MSB of each byte, over all bytes before the CRC
//!   including sync and address bytes; the datasheet's C example (section
//!   4.2, p. 20) is what [`crc8`] implements.
//! * Baud rate: at least 9000, at most fCLK / 16 (p. 18); bytes of one
//!   datagram must not pause longer than 63 bit times, and after an error
//!   the bus needs at least 12 bit times idle (p. 18).
//! * The reply starts after SENDDELAY (8 bit times by default, up to 15 * 8
//!   with `SLAVECONF`; set at least 2 = 3 * 8 bit times with several
//!   drivers on one bus) (pp. 19, 24).
//! * On a bus where TX joins RX (TX through 1 kOhm, figure 4.1, p. 20) the
//!   MCU receives everything it transmits (section 4.4, p. 21): the board
//!   code reads back and compares its own bytes ([`check_echo`]).
//!
//! The datasheet gives no example datagram with its CRC; the tests check
//! [`crc8`] against an independent bitwise implementation of the serial
//! formula on p. 20 and against hand-computed values.

use kiseki_proto::DriverError;

/// First byte of every datagram: sync nibble `1010` (LSB first) + reserved 0.
pub const SYNC: u8 = 0x05;
/// Address byte of a read reply (to the master).
pub const MASTER_ADDRESS: u8 = 0xFF;
/// Highest slave address on a TMC2209 bus (MS1/MS2 pins).
pub const MAX_ADDRESS: u8 = 3;
/// Write bit in the register byte.
pub const WRITE_BIT: u8 = 0x80;
/// Length of a write datagram and of a read reply.
pub const WRITE_LEN: usize = 8;
/// Length of a read request.
pub const READ_REQUEST_LEN: usize = 4;
/// Length of a read reply.
pub const REPLY_LEN: usize = 8;

/// Bit times per UART byte (start + 8 data + stop, 8N1).
pub const BITS_PER_BYTE: u32 = 10;
/// Longest SENDDELAY in bit times (`SLAVECONF.SENDDELAY` 14/15: 15 * 8, p. 24).
pub const MAX_SENDDELAY_BITS: u32 = 15 * 8;
/// Bus idle needed after an error before the next datagram (p. 18).
pub const RECOVERY_BITS: u32 = 12;

/// CRC8 of a datagram body (all bytes before the CRC), datasheet section 4.2.
pub fn crc8(bytes: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    for &byte in bytes {
        let mut b = byte;
        for _ in 0..8 {
            if ((crc >> 7) ^ (b & 1)) != 0 {
                crc = (crc << 1) ^ 0x07;
            } else {
                crc <<= 1;
            }
            b >>= 1;
        }
    }
    crc
}

/// One bus transaction.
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

/// Bytes to transmit for one transaction, as built by [`build`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Datagram {
    buf: [u8; WRITE_LEN],
    len: usize,
}

impl Datagram {
    /// The bytes to send.
    pub fn bytes(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }
}

/// Build the datagram for `op` to slave `address`. `BadRegister` for a
/// register above 0x7F; an address above [`MAX_ADDRESS`] is also refused
/// (`BadRegister` would be misleading, so `NoBus`: no such driver).
pub fn build(address: u8, op: Op) -> Result<Datagram, DriverError> {
    if address > MAX_ADDRESS {
        return Err(DriverError::NoBus);
    }
    let buf;
    let len = match op {
        Op::Read { reg } => {
            if reg & WRITE_BIT != 0 {
                return Err(DriverError::BadRegister);
            }
            let crc = crc8(&[SYNC, address, reg]);
            buf = [SYNC, address, reg, crc, 0, 0, 0, 0];
            READ_REQUEST_LEN
        }
        Op::Write { reg, value } => {
            if reg & WRITE_BIT != 0 {
                return Err(DriverError::BadRegister);
            }
            let v = value.to_be_bytes();
            let body = [SYNC, address, reg | WRITE_BIT, v[0], v[1], v[2], v[3]];
            let crc = crc8(&body);
            buf = [
                body[0], body[1], body[2], body[3], body[4], body[5], body[6], crc,
            ];
            WRITE_LEN
        }
    };
    Ok(Datagram { buf, len })
}

/// Compare the bytes read back during transmission with those sent.
pub fn check_echo(sent: &[u8], echoed: &[u8]) -> Result<(), DriverError> {
    if sent == echoed {
        Ok(())
    } else {
        Err(DriverError::BadEcho)
    }
}

/// Validate a read reply for register `reg` and return its value. Checks,
/// in order: CRC, sync nibble (low 4 bits `0x5`; the reserved high nibble is
/// 0 per p. 19 but only the sync is required to be checked), master
/// address, register.
pub fn parse_reply(reg: u8, reply: &[u8; REPLY_LEN]) -> Result<u32, DriverError> {
    let [b0, b1, b2, d0, d1, d2, d3, crc] = *reply;
    if crc8(&[b0, b1, b2, d0, d1, d2, d3]) != crc {
        return Err(DriverError::BadCrc);
    }
    if b0 & 0x0F != SYNC || b1 != MASTER_ADDRESS || b2 != reg {
        return Err(DriverError::BadReply);
    }
    Ok(u32::from_be_bytes([d0, d1, d2, d3]))
}

/// Build a read reply (for simulators and tests).
pub fn build_reply(reg: u8, value: u32) -> [u8; REPLY_LEN] {
    let v = value.to_be_bytes();
    let body = [
        SYNC,
        MASTER_ADDRESS,
        reg & !WRITE_BIT,
        v[0],
        v[1],
        v[2],
        v[3],
    ];
    let crc = crc8(&body);
    [
        body[0], body[1], body[2], body[3], body[4], body[5], body[6], crc,
    ]
}

/// What a slave makes of a received request (for simulators and tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Read request for `reg` to `address`.
    Read {
        /// Slave address.
        address: u8,
        /// Register.
        reg: u8,
    },
    /// Write of `value` to `reg` at `address`.
    Write {
        /// Slave address.
        address: u8,
        /// Register.
        reg: u8,
        /// Value.
        value: u32,
    },
}

/// Parse a master datagram (4 or 8 bytes) as a slave would. `None` for a
/// wrong length, sync or CRC: a TMC2209 ignores such a datagram (p. 20).
pub fn parse_request(bytes: &[u8]) -> Option<Request> {
    let (body, crc) = bytes.split_last().map(|(c, b)| (b, *c))?;
    if crc8(body) != crc {
        return None;
    }
    match *bytes {
        [s, address, reg, _] if s & 0x0F == SYNC && reg & WRITE_BIT == 0 => {
            Some(Request::Read { address, reg })
        }
        [s, address, reg, d0, d1, d2, d3, _] if s & 0x0F == SYNC && reg & WRITE_BIT != 0 => {
            Some(Request::Write {
                address,
                reg: reg & !WRITE_BIT,
                value: u32::from_be_bytes([d0, d1, d2, d3]),
            })
        }
        _ => None,
    }
}

/// Microseconds for `bits` bit times at `baud` (rounded up, saturating).
pub const fn bits_to_us(bits: u32, baud: u32) -> u32 {
    if baud == 0 {
        return u32::MAX;
    }
    let us = (bits as u64)
        .saturating_mul(1_000_000)
        .div_ceil(baud as u64);
    if us > u32::MAX as u64 {
        u32::MAX
    } else {
        us as u32
    }
}

/// Timeout for a whole read (request + echo, longest SENDDELAY, reply) at
/// `baud`, with a factor 2 margin plus 1 ms for task latency.
pub const fn read_timeout_us(baud: u32) -> u32 {
    let bits = (READ_REQUEST_LEN as u32)
        .saturating_add(REPLY_LEN as u32)
        .saturating_mul(BITS_PER_BYTE)
        .saturating_add(MAX_SENDDELAY_BITS);
    bits_to_us(bits, baud)
        .saturating_mul(2)
        .saturating_add(1000)
}

/// Timeout for transmitting a write and reading back its echo at `baud`.
pub const fn write_timeout_us(baud: u32) -> u32 {
    bits_to_us((WRITE_LEN as u32).saturating_mul(BITS_PER_BYTE), baud)
        .saturating_mul(2)
        .saturating_add(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The serial formula of datasheet p. 20, bit by bit, as a second
    /// independent implementation:
    /// CRC = (CRC << 1) OR (CRC.7 XOR CRC.1 XOR CRC.0 XOR new bit) is the
    /// textbook LFSR for x^8+x^2+x+1; written here as "shift in, XOR poly
    /// when the bit leaving the register differs from the incoming bit".
    fn crc_serial(bytes: &[u8]) -> u8 {
        let mut reg: u16 = 0;
        for &b in bytes {
            for i in 0..8 {
                let bit = u16::from((b >> i) & 1);
                let top = (reg >> 7) & 1;
                reg = (reg << 1) & 0xFF;
                if top ^ bit == 1 {
                    reg ^= 0x07;
                }
            }
        }
        reg as u8
    }

    #[test]
    fn crc_matches_serial_formula_exhaustively_on_short_inputs() {
        for a in 0..=255u8 {
            assert_eq!(crc8(&[a]), crc_serial(&[a]));
            for b in [0u8, 1, 0x05, 0x80, 0xFF] {
                assert_eq!(crc8(&[a, b]), crc_serial(&[a, b]));
            }
        }
        // Every read request for every address and register.
        for addr in 0..=3u8 {
            for reg in 0..0x80u8 {
                let d = build(addr, Op::Read { reg }).unwrap();
                assert_eq!(d.bytes()[3], crc_serial(&[SYNC, addr, reg]));
            }
        }
    }

    #[test]
    fn crc_hand_values() {
        // Zero input leaves the register zero; a single 1 bit (LSB of the
        // first byte) shifted through 8 positions gives the polynomial.
        assert_eq!(crc8(&[]), 0);
        assert_eq!(crc8(&[0x00]), 0x00);
        // 0x01: first bit in is 1 -> reg = 0x07, then 7 zero bits:
        // 0x07 -> 0x0E -> 0x1C -> 0x38 -> 0x70 -> 0xE0 -> 0xC7 (0x1C0^0x07)
        // -> 0x89 (0x18E ^ 0x07).
        assert_eq!(crc8(&[0x01]), 0x89);
        // 0x80: seven zeros, then 1 -> 0x07.
        assert_eq!(crc8(&[0x80]), 0x07);
    }

    #[test]
    fn read_request_layout() {
        // IFCNT (0x02) from slave 0.
        let d = build(0, Op::Read { reg: 0x02 }).unwrap();
        let b = d.bytes();
        assert_eq!(b.len(), READ_REQUEST_LEN);
        assert_eq!(&b[..3], &[0x05, 0x00, 0x02]);
        assert_eq!(b[3], crc8(&[0x05, 0x00, 0x02]));
    }

    #[test]
    fn write_layout_high_byte_first_and_write_bit() {
        // Datasheet p. 18: "Address 0x10 is changed to 0x90 for a write".
        let d = build(
            2,
            Op::Write {
                reg: 0x10,
                value: 0x0001_1F10,
            },
        )
        .unwrap();
        let b = d.bytes();
        assert_eq!(b.len(), WRITE_LEN);
        assert_eq!(&b[..7], &[0x05, 0x02, 0x90, 0x00, 0x01, 0x1F, 0x10]);
        assert_eq!(b[7], crc8(&b[..7]));
        assert_eq!(b[7], crc_serial(&b[..7]));
    }

    #[test]
    fn bad_register_and_address() {
        assert_eq!(
            build(0, Op::Read { reg: 0x80 }),
            Err(DriverError::BadRegister)
        );
        assert_eq!(
            build(
                0,
                Op::Write {
                    reg: 0xFF,
                    value: 0
                }
            ),
            Err(DriverError::BadRegister)
        );
        assert_eq!(build(4, Op::Read { reg: 0 }), Err(DriverError::NoBus));
    }

    #[test]
    fn reply_roundtrip_and_validation() {
        let r = build_reply(0x06, 0x2100_0040);
        assert_eq!(parse_reply(0x06, &r), Ok(0x2100_0040));
        assert_eq!(&r[..3], &[0x05, 0xFF, 0x06]);
        // Every single-bit error is caught by the CRC (8 single-bit errors
        // per datasheet p. 20; one flipped bit always is).
        for byte in 0..REPLY_LEN {
            for bit in 0..8 {
                let mut x = r;
                x[byte] ^= 1 << bit;
                assert_eq!(parse_reply(0x06, &x), Err(DriverError::BadCrc));
            }
        }
        // Wrong register with a valid CRC.
        assert_eq!(parse_reply(0x07, &r), Err(DriverError::BadReply));
        // Wrong master address with a valid CRC.
        let mut x = r;
        x[1] = 0x00;
        x[7] = crc8(&x[..7]);
        assert_eq!(parse_reply(0x06, &x), Err(DriverError::BadReply));
        // Wrong sync with a valid CRC.
        let mut x = r;
        x[0] = 0x0A;
        x[7] = crc8(&x[..7]);
        assert_eq!(parse_reply(0x06, &x), Err(DriverError::BadReply));
        // Reserved high nibble set is accepted (only the sync is checked).
        let mut x = r;
        x[0] = 0xA5;
        x[7] = crc8(&x[..7]);
        assert_eq!(parse_reply(0x06, &x), Ok(0x2100_0040));
    }

    #[test]
    fn slave_parses_master_datagrams() {
        for addr in 0..=3 {
            for reg in [0u8, 0x10, 0x6C, 0x7F] {
                let d = build(addr, Op::Read { reg }).unwrap();
                assert_eq!(
                    parse_request(d.bytes()),
                    Some(Request::Read { address: addr, reg })
                );
                let d = build(
                    addr,
                    Op::Write {
                        reg,
                        value: 0xDEAD_BEEF,
                    },
                )
                .unwrap();
                assert_eq!(
                    parse_request(d.bytes()),
                    Some(Request::Write {
                        address: addr,
                        reg,
                        value: 0xDEAD_BEEF
                    })
                );
                let mut bad = [0u8; WRITE_LEN];
                bad.copy_from_slice(d.bytes());
                bad[4] ^= 0x10;
                assert_eq!(parse_request(&bad), None);
            }
        }
        assert_eq!(parse_request(&[]), None);
        assert_eq!(parse_request(&[0x05, 0, 0]), None);
    }

    #[test]
    fn echo_check() {
        assert_eq!(check_echo(&[1, 2, 3], &[1, 2, 3]), Ok(()));
        assert_eq!(check_echo(&[1, 2, 3], &[1, 2]), Err(DriverError::BadEcho));
        assert_eq!(
            check_echo(&[1, 2, 3], &[1, 2, 4]),
            Err(DriverError::BadEcho)
        );
    }

    #[test]
    fn timing() {
        // 115200 baud: a write is 80 bit times = 695 us.
        assert_eq!(bits_to_us(80, 115_200), 695);
        assert_eq!(bits_to_us(1, 0), u32::MAX);
        // Read: (4 + 8) * 10 + 120 = 240 bit times = 2084 us, x2 + 1 ms.
        assert_eq!(read_timeout_us(115_200), 2 * 2084 + 1000);
        assert_eq!(write_timeout_us(115_200), 2 * 695 + 1000);
    }
}
