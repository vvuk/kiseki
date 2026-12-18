// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One TMC2209 single-wire UART transaction over any `embedded-io-async`
//! UART ([`transact`]); shared by the STM32 and RP2040 firmware (both HALs'
//! `BufferedUart` implement the traits). The bus wiring, timing and
//! concurrency are the firmware's (`kiseki-fw-stm32/src/driver_bus.rs`);
//! this is the datagram exchange.
//!
//! Electrical: the MCU's TX joins the drivers' shared PDN_UART line through
//! a resistor, RX taps the line (TMC2209 datasheet Rev. 1.08, figure 4.1,
//! p. 20). So the UART runs in ordinary full-duplex mode and RX receives
//! **every byte we transmit** as well as the reply ("all transmitted data
//! also is received by the RXD input", section 4.4, p. 21). Each
//! transaction therefore reads back its own bytes first and compares them
//! ([`tmc_uart::check_echo`]): a missing or wrong echo is a wiring fault or
//! a collision (`BadEcho`).
//!
//! Timing (chapter 4, pp. 18-19): before each datagram the line is left
//! idle for [`tmc_uart::RECOVERY_BITS`] bit times, the recovery time the
//! datasheet requires after an error, so a failed transaction never spoils
//! the next. The reply comes SENDDELAY after the request (8 to 120 bit
//! times); [`tmc_uart::read_timeout_us`] covers the longest.
//!
//! **Without an echo** ([`transact_no_echo`]): a bus whose receiver is
//! off while it sends (the STM32F103 single wire, which transmits in the
//! USART's normal mode and listens on the line only for a reply) hears
//! none of its own bytes. Its writes are checked only by the host's IFCNT
//! read-back, and a missing or broken line shows as `NoReply` on the next
//! read.
//!
//! The UART must buffer received bytes (the 32-byte ring of the STM32
//! `BufferedUart`): the transaction reads only after it has written. The
//! stale-byte flush before a datagram is four reads of 16 bytes, which
//! empties a 32-byte ring; with a larger ring, left-over bytes beyond that
//! fail the transaction as `BadEcho` (safe, not silent), so the RP2040
//! firmware uses a 32-byte buffer.

use crate::tmc_uart;
use embassy_time::{Duration, Instant, Timer, with_deadline};
use embedded_io_async::{Read, ReadReady, Write};
use kiseki_proto::DriverError;

/// One datagram, its echo and (for a read) the reply, on a bus of `BAUD`
/// (a const: the timeouts fold at compile time, as in the firmware's
/// own copy of this before it was shared).
pub async fn transact<U: Read + ReadReady + Write, const BAUD: u32>(
    uart: &mut U,
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    exchange::<U, BAUD, true>(uart, address, op).await
}

/// One datagram and (for a read) the reply, on a bus that does not hear
/// its own bytes: nothing is read for a write, and a read expects only
/// the reply (module docs, "Without an echo").
pub async fn transact_no_echo<U: Read + ReadReady + Write, const BAUD: u32>(
    uart: &mut U,
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    exchange::<U, BAUD, false>(uart, address, op).await
}

/// The exchange, with (`ECHO`) or without our own bytes read back first.
async fn exchange<U: Read + ReadReady + Write, const BAUD: u32, const ECHO: bool>(
    uart: &mut U,
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    let d = tmc_uart::build(address, op)?;
    let sent = d.bytes();
    // Idle line for the recovery time, then discard whatever arrived
    // (late replies, noise) so the echo starts at our first byte.
    Timer::after_micros(u64::from(tmc_uart::bits_to_us(
        tmc_uart::RECOVERY_BITS,
        BAUD,
    )))
    .await;
    // Bounded: the RX buffer is 32 bytes, so 4 reads of 16 empty it; a
    // line that keeps chattering fails the echo check below instead (no
    // echo: the reply's CRC or address check).
    let mut junk = [0u8; 16];
    for _ in 0..4 {
        if !uart.read_ready().unwrap_or(false) || uart.read(&mut junk).await.is_err() {
            break;
        }
    }
    let (reply_len, timeout_us) = match op {
        tmc_uart::Op::Read { .. } => (tmc_uart::REPLY_LEN, tmc_uart::read_timeout_us(BAUD)),
        tmc_uart::Op::Write { .. } => (0, tmc_uart::write_timeout_us(BAUD)),
    };
    let deadline = Instant::now() + Duration::from_micros(u64::from(timeout_us));
    uart.write_all(sent).await.map_err(|_| DriverError::Bus)?;
    let mut buf = [0u8; tmc_uart::WRITE_LEN + tmc_uart::REPLY_LEN];
    let echo_len = if ECHO { sent.len() } else { 0 };
    let want = echo_len.saturating_add(reply_len).min(buf.len());
    let mut got = 0usize;
    while got < want {
        let Some(dst) = buf.get_mut(got..want) else {
            break;
        };
        match with_deadline(deadline, uart.read(dst)).await {
            Ok(Ok(n)) => got = got.saturating_add(n),
            Ok(Err(_)) => return Err(DriverError::Bus),
            Err(_) => break,
        }
    }
    if ECHO {
        let echo = buf.get(..got.min(sent.len())).unwrap_or(&[]);
        tmc_uart::check_echo(sent, echo)?;
    }
    match op {
        tmc_uart::Op::Write { value, .. } => Ok(value),
        tmc_uart::Op::Read { reg } => {
            if got < want {
                return Err(DriverError::NoReply);
            }
            let reply: [u8; tmc_uart::REPLY_LEN] = buf
                .get(echo_len..want)
                .and_then(|r| r.try_into().ok())
                .ok_or(DriverError::NoReply)?;
            tmc_uart::parse_reply(reg, &reply)
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    use embassy_time::MockDriver;
    use embedded_io_async::{ErrorKind, ErrorType};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::vec::Vec;

    /// The mock clock is global: tests of it run one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    const BAUD: u32 = 115_200;

    /// A scripted bus: what it does with the datagram we write.
    #[derive(Clone, Copy, PartialEq)]
    enum Echo {
        /// Echo the bytes, then add `reply`.
        Normal,
        /// Echo with the first byte flipped.
        Wrong,
        /// Echo only the first `n` bytes.
        Short(usize),
        /// The write itself fails.
        WriteFails,
        /// Reading fails.
        ReadFails,
        /// The receiver is off while we send: only `reply` comes back.
        Silent,
    }

    struct Bus {
        echo: Echo,
        /// Appended after the echo of a write.
        reply: Vec<u8>,
        /// Bytes waiting in the RX buffer.
        rx: VecDeque<u8>,
        /// Every datagram written.
        written: Vec<Vec<u8>>,
        /// `now` when each write started (recovery time before it).
        write_at: Vec<Instant>,
        /// Chatter on the line before the first write (late reply, noise).
        junk: usize,
    }

    impl Bus {
        fn new(echo: Echo, reply: &[u8]) -> Self {
            Self {
                echo,
                reply: reply.into(),
                rx: VecDeque::new(),
                written: Vec::new(),
                write_at: Vec::new(),
                junk: 0,
            }
        }
    }

    #[derive(Debug)]
    struct BusErr;
    impl core::fmt::Display for BusErr {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("bus error")
        }
    }
    impl std::error::Error for BusErr {}
    impl embedded_io_async::Error for BusErr {
        fn kind(&self) -> ErrorKind {
            ErrorKind::Other
        }
    }
    impl ErrorType for Bus {
        type Error = BusErr;
    }
    impl ReadReady for Bus {
        fn read_ready(&mut self) -> Result<bool, BusErr> {
            Ok(!self.rx.is_empty())
        }
    }
    impl Read for Bus {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, BusErr> {
            if self.echo == Echo::ReadFails {
                return Err(BusErr);
            }
            // Nothing buffered: wait forever (the deadline ends it).
            core::future::poll_fn(|_| {
                if self.rx.is_empty() {
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            })
            .await;
            let mut n = 0;
            while n < buf.len()
                && let Some(b) = self.rx.pop_front()
            {
                buf[n] = b;
                n += 1;
            }
            Ok(n)
        }
    }
    impl Write for Bus {
        async fn flush(&mut self) -> Result<(), BusErr> {
            Ok(())
        }
        async fn write(&mut self, buf: &[u8]) -> Result<usize, BusErr> {
            if self.echo == Echo::WriteFails {
                return Err(BusErr);
            }
            self.write_at.push(Instant::now());
            self.written.push(buf.into());
            let mut echoed: Vec<u8> = buf.into();
            match self.echo {
                Echo::Wrong => echoed[0] ^= 0xFF,
                Echo::Short(n) => echoed.truncate(n),
                Echo::Silent => echoed.clear(),
                _ => {}
            }
            self.rx.extend(echoed);
            if matches!(self.echo, Echo::Normal | Echo::Silent) {
                self.rx.extend(self.reply.iter().copied());
            }
            Ok(buf.len())
        }
    }

    /// Poll `f`, advancing the mock clock 10 us per pending poll, until it
    /// is done (at most `limit_us` of mock time).
    fn run<T>(f: impl Future<Output = T>, limit_us: u64) -> T {
        let mut f = pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..limit_us / 10 {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            MockDriver::get().advance(Duration::from_micros(10));
        }
        panic!("transaction did not finish in {limit_us} us");
    }

    fn go(bus: &mut Bus, address: u8, op: tmc_uart::Op) -> Result<u32, DriverError> {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        MockDriver::get().reset();
        for _ in 0..bus.junk {
            bus.rx.push_back(0xA5);
        }
        run(transact::<_, BAUD>(bus, address, op), 1_000_000)
    }

    fn go_no_echo(bus: &mut Bus, address: u8, op: tmc_uart::Op) -> Result<u32, DriverError> {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        MockDriver::get().reset();
        for _ in 0..bus.junk {
            bus.rx.push_back(0xA5);
        }
        run(transact_no_echo::<_, BAUD>(bus, address, op), 1_000_000)
    }

    const READ: tmc_uart::Op = tmc_uart::Op::Read { reg: 0x06 };

    #[test]
    fn a_write_returns_its_value_after_the_echo() {
        let mut bus = Bus::new(Echo::Normal, &[]);
        let op = tmc_uart::Op::Write {
            reg: 0x10,
            value: 0x0001_0F04,
        };
        assert_eq!(go(&mut bus, 2, op), Ok(0x0001_0F04));
        let d = tmc_uart::build(2, op).unwrap();
        assert_eq!(bus.written, [Vec::from(d.bytes())]);
    }

    #[test]
    fn a_read_returns_the_register() {
        let reply = tmc_uart::build_reply(0x06, 0xDEAD_BEEF);
        let mut bus = Bus::new(Echo::Normal, &reply);
        assert_eq!(go(&mut bus, 1, READ), Ok(0xDEAD_BEEF));
        assert_eq!(bus.written.len(), 1);
        assert_eq!(bus.written[0].len(), tmc_uart::READ_REQUEST_LEN);
    }

    /// The RP2040 SKR Pico's bus as its driver task runs it (one UART,
    /// 115 200 Bd, jobs one after another): X 0, Y 2, Z 1, E 3, each
    /// datagram addressed to its driver, each read answered.
    #[test]
    fn four_drivers_on_one_bus_one_after_another() {
        let reply = tmc_uart::build_reply(0x06, 0x2100_0040);
        let mut bus = Bus::new(Echo::Normal, &reply);
        for address in [0u8, 2, 1, 3] {
            assert_eq!(go(&mut bus, address, READ), Ok(0x2100_0040), "{address}");
        }
        let sent: Vec<u8> = bus.written.iter().map(|d| d[1]).collect();
        assert_eq!(sent, [0, 2, 1, 3]);
        for (d, a) in bus.written.iter().zip([0u8, 2, 1, 3]) {
            assert_eq!(d, tmc_uart::build(a, READ).unwrap().bytes());
        }
    }

    #[test]
    fn the_line_idles_for_the_recovery_time_before_the_datagram() {
        let mut bus = Bus::new(Echo::Normal, &[]);
        let op = tmc_uart::Op::Write { reg: 0, value: 1 };
        go(&mut bus, 0, op).unwrap();
        let idle = u64::from(tmc_uart::bits_to_us(tmc_uart::RECOVERY_BITS, BAUD));
        assert!(bus.write_at[0].as_micros() >= idle);
    }

    #[test]
    fn noise_and_a_late_reply_before_the_datagram_are_discarded() {
        let reply = tmc_uart::build_reply(0x06, 7);
        let mut bus = Bus::new(Echo::Normal, &reply);
        bus.junk = 20;
        assert_eq!(go(&mut bus, 0, READ), Ok(7));
    }

    #[test]
    fn a_line_that_chatters_beyond_the_buffer_fails_the_echo() {
        // 4 reads of 16 clear 64 bytes; more is left in front of the echo.
        let reply = tmc_uart::build_reply(0x06, 7);
        let mut bus = Bus::new(Echo::Normal, &reply);
        bus.junk = 70;
        assert_eq!(go(&mut bus, 0, READ), Err(DriverError::BadEcho));
    }

    #[test]
    fn a_wrong_or_short_echo_is_a_bad_echo() {
        let op = tmc_uart::Op::Write { reg: 0, value: 1 };
        for echo in [Echo::Wrong, Echo::Short(3), Echo::Short(0)] {
            let mut bus = Bus::new(echo, &[]);
            assert_eq!(go(&mut bus, 0, op), Err(DriverError::BadEcho));
        }
    }

    #[test]
    fn a_read_without_a_reply_is_no_reply_after_the_timeout() {
        let mut bus = Bus::new(Echo::Normal, &[]);
        assert_eq!(go(&mut bus, 0, READ), Err(DriverError::NoReply));
        // The timeout covers the longest SENDDELAY and ended the wait.
        assert!(Instant::now().as_micros() >= u64::from(tmc_uart::read_timeout_us(BAUD)));
    }

    #[test]
    fn a_partial_reply_is_no_reply() {
        let reply = tmc_uart::build_reply(0x06, 7);
        let mut bus = Bus::new(Echo::Normal, &reply[..5]);
        assert_eq!(go(&mut bus, 0, READ), Err(DriverError::NoReply));
    }

    #[test]
    fn reply_faults_are_reported_by_the_codec() {
        let mut bad = tmc_uart::build_reply(0x06, 7);
        bad[7] ^= 1;
        let mut bus = Bus::new(Echo::Normal, &bad);
        assert_eq!(go(&mut bus, 0, READ), Err(DriverError::BadCrc));
        let other = tmc_uart::build_reply(0x07, 7);
        let mut bus = Bus::new(Echo::Normal, &other);
        assert_eq!(go(&mut bus, 0, READ), Err(DriverError::BadReply));
    }

    #[test]
    fn bus_errors_and_bad_requests() {
        let op = tmc_uart::Op::Write { reg: 0, value: 1 };
        let mut bus = Bus::new(Echo::WriteFails, &[]);
        assert_eq!(go(&mut bus, 0, op), Err(DriverError::Bus));
        let mut bus = Bus::new(Echo::ReadFails, &[]);
        assert_eq!(go(&mut bus, 0, op), Err(DriverError::Bus));
        // Refused before anything is sent.
        let mut bus = Bus::new(Echo::Normal, &[]);
        assert_eq!(go(&mut bus, 4, op), Err(DriverError::NoBus));
        let bad = tmc_uart::Op::Read { reg: 0x80 };
        assert_eq!(go(&mut bus, 0, bad), Err(DriverError::BadRegister));
        assert!(bus.written.is_empty());
    }

    #[test]
    fn no_echo_a_write_returns_its_value_without_reading() {
        let mut bus = Bus::new(Echo::Silent, &[]);
        let op = tmc_uart::Op::Write {
            reg: 0x10,
            value: 0x0001_0F04,
        };
        assert_eq!(go_no_echo(&mut bus, 3, op), Ok(0x0001_0F04));
        let d = tmc_uart::build(3, op).unwrap();
        assert_eq!(bus.written, [Vec::from(d.bytes())]);
        // Done at once after the write: no wait for an echo.
        let idle = u64::from(tmc_uart::bits_to_us(tmc_uart::RECOVERY_BITS, BAUD));
        assert!(Instant::now().as_micros() < idle + 100);
    }

    #[test]
    fn no_echo_a_read_returns_the_register() {
        let reply = tmc_uart::build_reply(0x06, 0xDEAD_BEEF);
        let mut bus = Bus::new(Echo::Silent, &reply);
        assert_eq!(go_no_echo(&mut bus, 3, READ), Ok(0xDEAD_BEEF));
        assert_eq!(
            bus.written,
            [Vec::from(tmc_uart::build(3, READ).unwrap().bytes())]
        );
    }

    #[test]
    fn no_echo_a_silent_line_is_no_reply_after_the_timeout() {
        let mut bus = Bus::new(Echo::Silent, &[]);
        assert_eq!(go_no_echo(&mut bus, 3, READ), Err(DriverError::NoReply));
        assert!(Instant::now().as_micros() >= u64::from(tmc_uart::read_timeout_us(BAUD)));
        let reply = tmc_uart::build_reply(0x06, 7);
        let mut bus = Bus::new(Echo::Silent, &reply[..5]);
        assert_eq!(go_no_echo(&mut bus, 3, READ), Err(DriverError::NoReply));
    }

    /// Bytes that are not the reply (our own request heard after all,
    /// chatter beyond the flush) fail the read, never return a value.
    #[test]
    fn no_echo_foreign_bytes_in_front_of_the_reply_fail_the_read() {
        let reply = tmc_uart::build_reply(0x06, 7);
        let mut bus = Bus::new(Echo::Normal, &reply);
        let r = go_no_echo(&mut bus, 3, READ);
        assert!(
            matches!(r, Err(DriverError::BadCrc | DriverError::BadReply)),
            "{r:?}"
        );
        let mut bus = Bus::new(Echo::Silent, &reply);
        bus.junk = 70;
        let r = go_no_echo(&mut bus, 3, READ);
        assert!(
            matches!(r, Err(DriverError::BadCrc | DriverError::BadReply)),
            "{r:?}"
        );
        // Chatter the flush empties is harmless.
        let mut bus = Bus::new(Echo::Silent, &reply);
        bus.junk = 20;
        assert_eq!(go_no_echo(&mut bus, 3, READ), Ok(7));
    }

    #[test]
    fn no_echo_bus_errors_and_bad_requests() {
        let op = tmc_uart::Op::Write { reg: 0, value: 1 };
        let mut bus = Bus::new(Echo::WriteFails, &[]);
        assert_eq!(go_no_echo(&mut bus, 0, op), Err(DriverError::Bus));
        let mut bus = Bus::new(Echo::ReadFails, &[]);
        assert_eq!(go_no_echo(&mut bus, 0, READ), Err(DriverError::Bus));
        let mut bus = Bus::new(Echo::Silent, &[]);
        assert_eq!(go_no_echo(&mut bus, 4, op), Err(DriverError::NoBus));
        assert!(bus.written.is_empty());
    }
}
