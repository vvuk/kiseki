// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sending a few bytes through a USART by polling its status register
//! from thread mode, without its interrupt (the STM32F103 single-wire
//! driver bus, `kiseki-fw-stm32` `driver_bus.rs`): each byte goes into the
//! data register once TXE says it is empty, and the send ends when TC says
//! the last stop bit is out.
//!
//! TC is set when a frame ends with the data register empty, so a TC left
//! over from an earlier send, or one set in a gap between two bytes that
//! an interrupt made, is still set when the last byte is written. RM0008
//! Rev 21 (section 27.6.1, p. 818) clears TC by "a read from USART_SR
//! followed by a write to USART_DR", or by writing 0 to it. The last byte
//! is therefore written, then TC cleared, with nothing in between
//! ([`TxPort::put_last`]): with the byte waiting in the data register, TC
//! cannot be set again before that byte's own stop bit, so the TC the send
//! waits for is the last byte's.

/// The transmitter as the send sees it.
pub trait TxPort {
    /// The data register is empty (SR.TXE): the next byte may be written.
    fn txe(&mut self) -> bool;
    /// The transmission is complete (SR.TC).
    fn tc(&mut self) -> bool;
    /// Write a byte that is not the last to the data register.
    fn put(&mut self, byte: u8);
    /// Write the last byte to the data register, then clear TC, with
    /// nothing in between (interrupts masked).
    fn put_last(&mut self, byte: u8);
}

/// The send did not finish: TXE or TC did not come before `expired`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeout;

/// Send `bytes` and wait for the end of the last stop bit. `expired` is
/// the bound (a deadline on a running clock), asked after every poll that
/// found the transmitter busy. No bytes: done at once.
pub fn send(
    port: &mut impl TxPort,
    bytes: &[u8],
    mut expired: impl FnMut() -> bool,
) -> Result<(), Timeout> {
    let Some((&last, first)) = bytes.split_last() else {
        return Ok(());
    };
    for &b in first {
        while !port.txe() {
            if expired() {
                return Err(Timeout);
            }
        }
        port.put(b);
    }
    while !port.txe() {
        if expired() {
            return Err(Timeout);
        }
    }
    port.put_last(last);
    while !port.tc() {
        if expired() {
            return Err(Timeout);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A USART transmitter: a data register and a shift register, one
    /// frame taking `frame` polls. Each status read is one poll of time.
    struct Usart {
        dr: Option<u8>,
        /// The byte being shifted out and the polls left.
        shift: Option<(u8, u32)>,
        tc: bool,
        frame: u32,
        /// Bytes whose stop bit has ended.
        out: Vec<u8>,
        /// `put_last` forgets to clear TC (to show why it must).
        keep_tc: bool,
        /// The transmitter stops moving after this many polls.
        frozen_from: u32,
        polls: u32,
        /// `out.len()` whenever TC was read set.
        tc_seen_after: Vec<usize>,
    }

    impl Usart {
        fn new(frame: u32) -> Self {
            Self {
                dr: None,
                shift: None,
                // The reset value, and what an earlier send leaves.
                tc: true,
                frame,
                out: Vec::new(),
                keep_tc: false,
                frozen_from: u32::MAX,
                polls: 0,
                tc_seen_after: Vec::new(),
            }
        }

        fn tick(&mut self) {
            self.polls += 1;
            if self.polls > self.frozen_from {
                return;
            }
            if let Some((b, left)) = self.shift {
                if left > 1 {
                    self.shift = Some((b, left - 1));
                    return;
                }
                self.out.push(b);
                self.shift = None;
                if self.dr.is_none() {
                    self.tc = true;
                }
            }
            if self.shift.is_none()
                && let Some(b) = self.dr.take()
            {
                self.shift = Some((b, self.frame));
            }
        }
    }

    impl TxPort for Usart {
        fn txe(&mut self) -> bool {
            self.tick();
            self.dr.is_none()
        }
        fn tc(&mut self) -> bool {
            self.tick();
            if self.tc {
                self.tc_seen_after.push(self.out.len());
            }
            self.tc
        }
        fn put(&mut self, byte: u8) {
            assert!(self.dr.is_none(), "data register overwritten");
            self.dr = Some(byte);
        }
        fn put_last(&mut self, byte: u8) {
            self.put(byte);
            if !self.keep_tc {
                self.tc = false;
            }
        }
    }

    #[test]
    fn every_byte_goes_out_in_order_and_the_send_ends_after_the_last() {
        let bytes = [0x05, 0x03, 0x82, 0x00, 0x00, 0x00, 0x01, 0xAB];
        let mut u = Usart::new(10);
        assert_eq!(send(&mut u, &bytes, || false), Ok(()));
        assert_eq!(u.out, bytes);
        assert_eq!(u.tc_seen_after, [bytes.len()]);
    }

    /// The TC left set before the send (and set again in gaps between
    /// bytes) does not end the wait before the last stop bit.
    #[test]
    fn a_stale_tc_does_not_end_the_send_early() {
        for frame in [1, 2, 10] {
            let mut u = Usart::new(frame);
            send(&mut u, &[0x05, 0x03, 0x02, 0x77], || false).unwrap();
            assert_eq!(u.out.len(), 4, "frame {frame}");
            assert_eq!(u.tc_seen_after, [4], "frame {frame}");
        }
        // Without the clear the wait ends at once, one or more bytes
        // still on the wire.
        let mut u = Usart::new(10);
        u.keep_tc = true;
        send(&mut u, &[0x05, 0x03, 0x02, 0x77], || false).unwrap();
        assert!(u.out.len() < 4);
    }

    #[test]
    fn a_stuck_transmitter_times_out() {
        // TXE never comes (a byte stuck in the data register).
        let mut u = Usart::new(10);
        u.frozen_from = 0;
        u.dr = Some(0);
        let mut n = 0;
        let r = send(&mut u, &[1, 2], || {
            n += 1;
            n > 50
        });
        assert_eq!(r, Err(Timeout));
        assert!(u.out.is_empty());
        // TC never comes after the last byte.
        let mut u = Usart::new(10);
        u.frozen_from = 3;
        let mut n = 0;
        let r = send(&mut u, &[1, 2], || {
            n += 1;
            n > 50
        });
        assert_eq!(r, Err(Timeout));
        assert!(u.tc_seen_after.is_empty());
    }

    #[test]
    fn nothing_to_send_is_done_at_once() {
        let mut u = Usart::new(10);
        assert_eq!(send(&mut u, &[], || panic!("not asked")), Ok(()));
        assert_eq!(u.polls, 0);
    }
}
