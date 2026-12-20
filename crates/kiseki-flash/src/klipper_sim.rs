// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated board running Klipper, from `docs/klipper-interface.md`
//! alone: the block framing and resynchronisation, a sequence kept across
//! connections, NAK and ACK, `identify` serving a zlib dictionary, and the
//! UART bootloader request. It records every command id it decodes; any id
//! but `identify` (1) shuts it down (`shut_down`), which a test treats as a
//! failure of the invariant that `ks-fw` sends Klipper nothing else.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::katapult::client::{Port, SendError};
use crate::katapult::proto::crc16;
use crate::klipper::{
    BOOTLOADER_REQUEST, IDENTIFY, IDENTIFY_RESPONSE, SYNC, block, get_vlq, put_vlq,
};
use kiseki_time::Clock;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// The board's state, shared by every port opened to it.
pub struct KlipperBoard {
    /// The sequence it expects next (kept across connections).
    pub expected: u8,
    /// The compressed dictionary.
    pub dict: Vec<u8>,
    /// Every command id decoded from a valid block.
    pub ids: Vec<i64>,
    /// A command other than `identify` arrived.
    pub shut_down: bool,
    /// The bootloader request arrived: it reset.
    pub rebooted: bool,
    /// The first reply with a payload (identify's response) has a byte
    /// flipped: a corrupt reply, dropped by the host.
    pub corrupt_first_reply: bool,
    /// Bytes not yet a whole block.
    rx: Vec<u8>,
    /// Inside a run of framing errors (one NAK per run).
    in_error: bool,
    /// Bytes on their way to the host.
    pub out: Vec<u8>,
    /// Replies with a payload sent so far (ACKs and NAKs not counted).
    pub replies: usize,
    /// It does not answer at all (another firmware, or another rate).
    pub mute: bool,
    /// The first reply with a payload and the ACK after it are lost.
    pub drop_first_reply: bool,
    /// The first bytes it is sent are lost (it hears nothing of them).
    pub deaf_once: bool,
}

/// A shared board.
pub type Shared = Rc<RefCell<KlipperBoard>>;

/// A dictionary as JSON, compressed as the board serves it.
pub fn dictionary(json: &str) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(json.as_bytes(), 9)
}

/// A UART build's dictionary for `mcu` at `baud` (`app` given or left out).
pub fn uart_dict(app: Option<&str>, mcu: &str, baud: u32) -> Vec<u8> {
    // Padded with commands so the dictionary takes several chunks.
    let commands: Vec<String> = (2..60).map(|i| format!("\"cmd_{i} arg=%u\":{i}")).collect();
    dictionary(&format!(
        "{{{}\"version\":\"v0.13.0-42-gabc\",\"config\":{{\"MCU\":\"{mcu}\",\"SERIAL_BAUD\":{baud},\"RECEIVE_WINDOW\":192}},\"commands\":{{{}}}}}",
        app.map(|a| format!("\"app\":\"{a}\",")).unwrap_or_default(),
        commands.join(",")
    ))
}

/// A USB build's dictionary for `mcu` (no `SERIAL_BAUD`).
pub fn usb_dict(mcu: &str) -> Vec<u8> {
    dictionary(&format!(
        "{{\"app\":\"Klipper\",\"version\":\"v0.13.0-42-gabc\",\"config\":{{\"MCU\":\"{mcu}\"}},\"commands\":{{\"identify offset=%u count=%c\":1}}}}"
    ))
}

impl KlipperBoard {
    /// A board serving `dict`, expecting sequence `expected`.
    pub fn new(dict: Vec<u8>, expected: u8) -> Shared {
        Rc::new(RefCell::new(KlipperBoard {
            expected: expected & 0x0F,
            dict,
            ids: Vec::new(),
            shut_down: false,
            rebooted: false,
            corrupt_first_reply: false,
            rx: Vec::new(),
            in_error: false,
            out: Vec::new(),
            replies: 0,
            mute: false,
            drop_first_reply: false,
            deaf_once: false,
        }))
    }

    fn send_block(&mut self, payload: &[u8]) {
        let mut b = block(self.expected, payload);
        if !payload.is_empty() {
            if self.corrupt_first_reply && self.replies == 0 {
                b[2] ^= 0x55;
            }
            self.replies += 1;
        }
        self.out.extend_from_slice(&b);
    }

    fn framing_error(&mut self) {
        if !self.in_error {
            self.in_error = true;
            self.send_block(&[]);
        }
        let n = self
            .rx
            .iter()
            .position(|&b| b == SYNC)
            .map_or(self.rx.len(), |i| i + 1);
        self.rx.drain(..n);
    }

    fn run(&mut self, payload: &[u8]) {
        let mut pos = 0;
        while pos < payload.len() {
            let Some(id) = get_vlq(payload, &mut pos) else {
                self.shut_down = true;
                return;
            };
            self.ids.push(id);
            if id != i64::from(IDENTIFY) {
                self.shut_down = true;
                return;
            }
            let (Some(off), Some(count)) = (get_vlq(payload, &mut pos), get_vlq(payload, &mut pos))
            else {
                self.shut_down = true;
                return;
            };
            let off = usize::try_from(off).unwrap_or(usize::MAX);
            let n = usize::try_from(count).unwrap_or(0);
            let data: Vec<u8> = self.dict.iter().skip(off).take(n).copied().collect();
            let mut r = vec![IDENTIFY_RESPONSE];
            put_vlq(&mut r, off as i64);
            r.push(data.len() as u8);
            r.extend_from_slice(&data);
            self.send_block(&r);
        }
    }

    /// Bytes from the host, read as Klipper's receive path does.
    pub fn receive(&mut self, bytes: &[u8]) {
        if self.mute || self.rebooted {
            return;
        }
        if self.deaf_once && bytes != [SYNC] {
            self.deaf_once = false;
            return;
        }
        self.rx.extend_from_slice(bytes);
        loop {
            let Some(&len) = self.rx.first() else {
                return;
            };
            if len == SYNC {
                self.rx.remove(0);
                continue;
            }
            let len = usize::from(len);
            if !(5..=64).contains(&len) {
                self.framing_error();
                continue;
            }
            if self.rx.len() < len {
                return;
            }
            let b = self.rx[..len].to_vec();
            if b[1] & 0xF0 != 0x10 || b[len - 1] != SYNC {
                self.framing_error();
                continue;
            }
            if crc16(&b[..len - 3]) != u16::from_be_bytes([b[len - 3], b[len - 2]]) {
                if b == BOOTLOADER_REQUEST {
                    self.rebooted = true;
                    self.rx.clear();
                    return;
                }
                self.framing_error();
                continue;
            }
            self.rx.drain(..len);
            self.in_error = false;
            if b[1] & 0x0F != self.expected {
                self.send_block(&[]);
                continue;
            }
            self.expected = (self.expected + 1) & 0x0F;
            let before = self.out.len();
            let first = self.replies == 0;
            self.run(&b[2..len - 3]);
            if !self.shut_down {
                self.send_block(&[]);
            }
            if self.drop_first_reply && first && self.replies > 0 {
                self.drop_first_reply = false;
                self.out.truncate(before);
            }
        }
    }
}

/// A port to a [`KlipperBoard`] in virtual time.
pub struct KlipperPort {
    /// The board.
    pub board: Shared,
    /// The clock.
    pub clock: Clock,
    /// Everything the host sent on this port.
    pub sent: Rc<RefCell<Vec<u8>>>,
}

impl Port for KlipperPort {
    fn send(&mut self, bytes: &[u8], _wait: Duration) -> Result<(), SendError> {
        self.sent.borrow_mut().extend_from_slice(bytes);
        self.board.borrow_mut().receive(bytes);
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        let mut b = self.board.borrow_mut();
        if b.out.is_empty() {
            drop(b);
            self.clock.sleep(wait);
            return Ok(0);
        }
        let n = b.out.len().min(buf.len());
        buf[..n].copy_from_slice(&b.out[..n]);
        b.out.drain(..n);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::klipper::{Dictionary, IdentifyError, identify};
    use kiseki_time::World;

    fn port(b: &Shared) -> (KlipperPort, Clock) {
        let clock = World::new(1);
        (
            KlipperPort {
                board: b.clone(),
                clock: clock.clone(),
                sent: Rc::default(),
            },
            clock,
        )
    }

    #[test]
    fn identify_reads_the_dictionary_from_any_start_sequence() {
        for start in [0u8, 1, 7, 15] {
            let b = KlipperBoard::new(uart_dict(Some("Klipper"), "stm32f407xx", 250_000), start);
            let (mut p, clock) = port(&b);
            let d = identify(&mut p, &clock, Duration::from_secs(10)).unwrap();
            assert_eq!(
                d,
                Dictionary {
                    app: Some("Klipper".into()),
                    version: Some("v0.13.0-42-gabc".into()),
                    mcu: Some("stm32f407xx".into()),
                    serial_baud: Some(250_000),
                },
                "start {start}"
            );
            let b = b.borrow();
            assert!(!b.shut_down);
            assert!(b.ids.iter().all(|&i| i == 1), "{:?}", b.ids);
            assert!(b.ids.len() > 2, "several chunks");
        }
    }

    #[test]
    fn a_second_connection_keeps_the_sequence() {
        let b = KlipperBoard::new(usb_dict("stm32g0b1xx"), 0);
        let (mut p, clock) = port(&b);
        identify(&mut p, &clock, Duration::from_secs(10)).unwrap();
        let (mut p, clock) = port(&b);
        let d = identify(&mut p, &clock, Duration::from_secs(10)).unwrap();
        assert_eq!(d.mcu.as_deref(), Some("stm32g0b1xx"));
        assert_eq!(d.serial_baud, None);
        assert!(!b.borrow().shut_down);
    }

    #[test]
    fn a_corrupt_reply_is_asked_again() {
        // From sequence 0, and from others, where the first chunk is NAKed
        // and resent before its reply comes back corrupt.
        for start in [0u8, 1, 3] {
            let b = KlipperBoard::new(usb_dict("stm32g0b1xx"), start);
            b.borrow_mut().corrupt_first_reply = true;
            let (mut p, clock) = port(&b);
            let r = identify(&mut p, &clock, Duration::from_secs(10));
            // the corrupt reply is dropped; the ACK after it moves the
            // sequence on, and the chunk is asked once more
            assert!(r.is_ok(), "start {start}: {r:?}");
            let b = b.borrow();
            assert!(b.replies > 1, "start {start}: a reply was corrupted");
            assert!(!b.shut_down);
            assert!(b.ids.iter().all(|&i| i == 1));
        }
    }

    /// A reply and its ACK both lost: the chunk is resent with the old
    /// sequence, NAKed, and resent with the NAK's.
    #[test]
    fn a_lost_reply_and_ack_are_asked_again() {
        for start in [0u8, 3] {
            let b = KlipperBoard::new(usb_dict("stm32g0b1xx"), start);
            b.borrow_mut().drop_first_reply = true;
            let (mut p, clock) = port(&b);
            let r = identify(&mut p, &clock, Duration::from_secs(10));
            assert!(r.is_ok(), "start {start}: {r:?}");
            assert!(!b.borrow().shut_down);
        }
    }

    /// A Klipper board that misses the first wait (its first reply lost
    /// whole) is asked once more before it counts as not Klipper.
    #[test]
    fn a_board_silent_once_is_asked_again() {
        let b = KlipperBoard::new(usb_dict("stm32g0b1xx"), 0);
        b.borrow_mut().deaf_once = true;
        let (mut p, clock) = port(&b);
        let r = identify(&mut p, &clock, Duration::from_secs(10));
        assert!(r.is_ok(), "{r:?}");
    }

    #[test]
    fn a_silent_port_is_no_answer() {
        let b = KlipperBoard::new(usb_dict("rp2040"), 0);
        b.borrow_mut().mute = true;
        let (mut p, clock) = port(&b);
        assert_eq!(
            identify(&mut p, &clock, Duration::from_secs(10)),
            Err(IdentifyError::NoAnswer)
        );
    }

    #[test]
    fn the_bootloader_request_reboots_it() {
        let b = KlipperBoard::new(usb_dict("rp2040"), 9);
        let (mut p, _) = port(&b);
        p.send(&[SYNC], Duration::ZERO).unwrap();
        p.send(&BOOTLOADER_REQUEST, Duration::ZERO).unwrap();
        let b = b.borrow();
        assert!(b.rebooted);
        assert!(b.ids.is_empty());
        assert!(!b.shut_down);
    }

    #[test]
    fn another_id_shuts_it_down() {
        let b = KlipperBoard::new(usb_dict("rp2040"), 0);
        let (mut p, _) = port(&b);
        p.send(&block(0, &[5]), Duration::ZERO).unwrap();
        assert!(b.borrow().shut_down);
    }
}
