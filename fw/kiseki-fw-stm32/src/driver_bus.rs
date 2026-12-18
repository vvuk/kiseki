// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The TMC2209 single-wire UART bus (`uart-bus` with mode
//! `"single-wire-resistor"` in the board file).
//!
//! Electrical: the MCU's TX joins the drivers' shared PDN_UART line through
//! a resistor (SKR Mini E3 V3.0: 100R + 1K), RX taps the line (100R). This
//! is the datasheet's figure 4.1 (TMC2209 datasheet Rev. 1.08, p. 20). So
//! the USART runs in ordinary full-duplex mode: TX idles high through the
//! resistor, a replying driver overrides it, and RX receives **every byte we
//! transmit** as well as the reply ("all transmitted data also is received
//! by the RXD input", section 4.4, p. 21). Each transaction therefore reads
//! back its own bytes first and compares them ([`tmc_uart::check_echo`]):
//! a missing or wrong echo is a wiring fault or a collision (`BadEcho`).
//!
//! Timing (chapter 4, pp. 18-19): 8N1 at [`BAUD`] (datasheet range 9000 ..
//! fCLK/16 = 750 kBaud at 12 MHz); bytes of one datagram go out back to
//! back from the interrupt-driven TX buffer (a pause above 63 bit times
//! would reset the driver's receiver); before each datagram the line is
//! left idle for [`tmc_uart::RECOVERY_BITS`] bit times, the recovery time
//! the datasheet requires after an error, so a failed transaction never
//! spoils the next. The reply comes SENDDELAY after the request (8 to 120
//! bit times); [`tmc_uart::read_timeout_us`] covers the longest.
//!
//! The datagram exchange itself is shared with the RP2040
//! (`kiseki_fw_core::tmc_uart_bus::transact`, generic over `embedded-io-async`).
//!
//! Concurrency: the one driver task (`drivers.rs`) takes a job from fw-core
//! (`LinkCtx::take_driver_job`, a few microseconds under the link lock),
//! runs [`transact`] **without** the lock, then hands the result back
//! (`LinkCtx::finish_driver_job`, under the lock), which sends the reply.
//! The motion interrupt is never blocked by the bus. The UART's
//! own interrupt is masked while the device lock is held (critical
//! section); a motion tick costs well under one byte time (87 us at 115200),
//! so the RX register does not overrun; if it did, the transaction fails
//! with `Bus` and the host retries.

use kiseki_fw_core::{tmc_uart, tmc_uart_bus};
use kiseki_proto::DriverError;

/// Bus baud rate. PROPOSED: well inside the datasheet range, with margin
/// for the RC of the series resistors and the line; hardware test queue.
pub const BAUD: u32 = 115_200;

/// The bus as the driver task holds it: the buffered USART, or on the
/// STM32F103's single wire the USART with its pin switching
/// ([`F1HalfDuplex`]).
#[cfg(not(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx")))]
pub type Bus<'d> = embassy_stm32::usart::BufferedUart<'d>;
/// See above.
#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
pub type Bus<'d> = F1HalfDuplex<'d>;

/// One datagram, its echo and (for a read) the reply.
/// Not an `async fn`: the shared future is returned as it is, so the
/// driver task's state is the transaction's alone.
#[cfg(not(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx")))]
pub fn transact<'a>(
    uart: &'a mut Bus<'_>,
    address: u8,
    op: tmc_uart::Op,
) -> impl core::future::Future<Output = Result<u32, DriverError>> + 'a {
    tmc_uart_bus::transact::<_, BAUD>(uart, address, op)
}

/// One datagram and (for a read) the reply, without an echo (the F103's
/// receiver is off while it sends: [`F1HalfDuplex`]); then the line back
/// in its idle state ([`F1HalfDuplex::end`]) whatever the outcome. With
/// the `driver-bus-probe` feature, reads of the probe's registers are
/// answered here ([`F1HalfDuplex::probe`]).
#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
pub async fn transact(
    uart: &mut Bus<'_>,
    address: u8,
    op: tmc_uart::Op,
) -> Result<u32, DriverError> {
    #[cfg(feature = "driver-bus-probe")]
    if let tmc_uart::Op::Read { reg } = op
        && let Some(v) = uart.probe(reg).await
    {
        return Ok(v);
    }
    let r = tmc_uart_bus::transact_no_echo::<_, BAUD>(uart, address, op).await;
    uart.end(r.is_ok()).await;
    r
}

#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
pub use f1::F1HalfDuplex;

/// The single-wire bus on the STM32F103 (`uart-bus` mode `"single-wire"`
/// on a USART's TX pin; the Sovol SV06 ACE toolhead's extruder on USART3,
/// PB10).
///
/// **Why not half duplex throughout.** In half-duplex mode (CR3.HDSEL)
/// the F103's USART drives its TX pin only while a frame is on the wire:
/// "TX is always released when no data is transmitted. Thus, it acts as a
/// standard IO in idle or in reception" (RM0008 Rev 21, section 27.3.10,
/// p. 807), and in the alternate-function modes the pin's pull-up and
/// pull-down are disconnected (section 9.1.9, p. 164). So between giving
/// the pin to the USART and the first start bit, between bytes and after
/// the last stop bit the line is the board's, and on a board that pulls
/// it down it falls: the module and the USART's own receiver see a false
/// start bit, and the first byte is misframed on every datagram.
///
/// **So the bus sends in the USART's normal mode** (HDSEL 0), where the
/// transmitter drives its pin high whenever it is enabled and idle: a
/// datagram starts from a driven high and ends in one, and a gap between
/// bytes is a driven high too. The pin is alternate function push-pull
/// (MODE 11, CNF 10) while it sends. The receiver is off then (CR1.RE 0):
/// in normal mode it would listen on the USART's RX pin, which is another
/// signal on the board (on the SV06 ACE toolhead PB11, the extruder's
/// enable); the bus never touches that pin's configuration. **Half duplex
/// is used only to hear a read's reply**: with the pin an input, HDSEL 1
/// and the receiver on, the receiver reads the bus pin; afterwards HDSEL
/// and the receiver are off again. The pin is a general-purpose output
/// only while HDSEL is 0, and in half duplex only an input.
///
/// **No echo.** The receiver never hears our own bytes, so the
/// transaction is `tmc_uart_bus::transact_no_echo`: a write is checked by
/// the host's IFCNT read-back, and a missing or broken line shows as
/// `NoReply` on a read.
///
/// **The USART's driver.** Embassy's `BufferedUart` configures the USART
/// and keeps its receive ring and interrupt (RXNE into the ring); the
/// bytes go out by registers from thread mode
/// ([`kiseki_fw_support::polled_tx`]: TXE, the data register, TC). The
/// buffered driver's own transmit path, never used here, is the only one
/// that enables the TC interrupt, and its interrupt handler switches the
/// receiver on only on a TC interrupt (which in normal mode would start it
/// on the RX pin); with TCIE never set that never happens. Its interrupt
/// writes CR1 otherwise only to clear TXEIE; the bus's CR1 writes are in
/// critical sections.
///
/// Between datagrams the pin is in one of two states, by the board file:
///
/// * **pull-up** (the default): an input with pull-up (CNF 10, ODR 1);
/// * **driven** (`idle "driven"`, a board whose line the MCU pull-up
///   cannot hold high): a general-purpose push-pull output, high (MODE 11,
///   CNF 00, ODR 1), released only for a read's reply (below).
///
/// The transmitter is enabled once at construction, while the pin is not
/// the USART's (TE sends one idle frame, RM0008 section 27.3.2, p. 793,
/// which then reaches nobody), and stays on: the switch from the driven
/// high to the transmitter's idle high and back makes no edge. At reset
/// the pin is a floating input until the firmware takes it.
///
/// * `write`: pin to the USART, the bytes out and complete (TC, bounded
///   by [`tmc_uart::write_timeout_us`]), pin back to its idle state; for a
///   read request on a driven line, the release for the reply (below); on
///   a pull-up line, half duplex and the receiver on;
/// * `read`, `read_ready`: the receive ring's, unchanged.
///
/// **Driven: the read's release.** At TC the pin becomes the driven high
/// (the transmitter's high before it, so no edge), held for
/// [`kiseki_fw_support::sw_uart::HOLD_BITS`] (1 bit time) after TC was
/// seen, so the high covers the whole last stop bit. Then, in thread mode
/// without yielding: the pin a floating input (CNF 01), half duplex on, a
/// wait of at most one bit time for the line to fall onto the board's
/// pull-down, the receiver on. The receiver is off over the fall because a
/// falling edge after our high is a start bit to it, a byte that would
/// shift or misframe the reply; started on the low line, it waits for a
/// falling edge after three high samples (RM0008 section 27.3.3, "Start
/// bit detection", p. 794), which the module's own high before its start
/// bit gives. A receiver started later than
/// [`kiseki_fw_support::sw_uart::RELEASE_LIMIT_BITS`] (6 bit times) after
/// the earliest end of our stop bit fails the read (`Bus`, with a
/// warning): the module may have met the line still driven, or started
/// before the receiver. The module replies SENDDELAY after our stop bit,
/// at least 8 bit times (the reset value 0..1; TMC2209 datasheet Rev.
/// 1.09 p. 19, NODECONF p. 24; bring-up writes SENDDELAY 2, 24 bit
/// times). After the read the receiver and half duplex are off and the
/// line is driven high again: at once after a whole valid reply (the
/// module is in its stop bit or its 4 bit times of high before it lets
/// go, p. 20, so both drive high), else no earlier than
/// [`kiseki_fw_support::sw_uart::REDRIVE_BITS`] (208 bit times) after TC
/// was seen. The bounds and why they hold whatever the true end of the
/// stop bit: `kiseki_fw_support::driven_uart`. Every failure path ends
/// with the line driven high: a send that did not complete releases a
/// read request's line at once (it may have gone out and be answered) and
/// drives it again at that latest time, a write's at once.
///
/// **Release timing.** `write` does not yield between the first byte and
/// the switch at TC: thread mode polls TXE and TC (interrupts enabled),
/// then switches the pin at once. So only interrupts delay the switch,
/// never other thread-mode work (the 1 ms ADC read busy-waits about 21 us
/// per channel, the link's frame handling, USB packets): those cannot run
/// while the driver task spins. An interrupt between two bytes leaves a
/// gap of driven high, far below the 63 bit times from start bit to start bit
/// that reset the module's receiver. Figures on the STM32F103 at 72 MHz and 115200 baud:
///
/// * the module replies SENDDELAY after our last stop bit: 8 bit times =
///   69 us at the reset value 0..1, 24 = 208 us at the 2 the host writes
///   first in every bring-up;
/// * without preemption the switch comes a few us after the stop bit (one
///   poll, the CRH write; estimated, hwtest 443 measures it), on a driven
///   line the release one bit time later (the hold);
/// * the motion tick (SysTick, above the HAL level) can delay it by one
///   tick body, at most 87.5 us at 10 kHz before the overrun guard trips
///   (`tick_guard`); the HAL interrupts (USB, the time driver, the USART)
///   run one at a time at one level.
///
/// At SENDDELAY 2 a whole tick body plus HAL interrupts leaves over
/// 100 us of margin. At the reset SENDDELAY (a read after a module reset,
/// e.g. a motor-supply cycle, before the host rewrites SLAVECONF) a tick
/// body longer than about 65 us at the moment of TC fails the read with
/// the late check (`Bus`), never with wrong data (CRC), and the host
/// retries. This is the bound of the F4's socket lines
/// (`socket_bus_f4.rs`), which also spin in thread mode.
///
/// Cost: the driver task holds thread mode while a datagram goes out,
/// 0.35 ms for a read request and 0.69 ms for a write (plus preemption;
/// a driven read adds up to two bit times), at most
/// [`tmc_uart::write_timeout_us`] (2.39 ms) if TC never comes.
#[cfg(all(chip_family = "f1", driver_bus_wiring = "half_duplex_tx"))]
mod f1 {
    use super::{BAUD, tmc_uart};
    use crate::board;
    use embassy_stm32::pac;
    use embassy_stm32::usart::{BufferedUart, Error};
    use embassy_time::{Instant, Timer};
    use kiseki_fw_support::driven_uart::ReadTiming;
    #[cfg(feature = "driver-bus-probe")]
    use kiseki_fw_support::driver_bus_probe::{self as probe, Capture, ProbeState, level};
    use kiseki_fw_support::polled_tx::{self, TxPort};

    /// The bus pin's port block (a board pin is on a port the chip has:
    /// checked when the image is compiled).
    const PORT: pac::gpio::Gpio = match crate::chip::gpio_block(board::DRIVER_UART_PIN.0) {
        Some(g) => g,
        None => panic!("driver bus pin on a port the F103 build does not map"),
    };

    /// The USART (on [`board::DRIVER_UART_PIN`]).
    pub struct F1HalfDuplex<'d> {
        /// Configuration and the receive ring only (module docs, "The
        /// USART's driver").
        uart: BufferedUart<'d>,
        port: pac::gpio::Gpio,
        n: usize,
        /// Driven high between datagrams (board `idle "driven"`).
        driven: bool,
        /// A driven line released for a read's reply: when it may be
        /// driven again at the latest wait ([`ReadTiming::redrive_at`]).
        released: Option<Instant>,
        /// The last transaction, for the bench probe.
        #[cfg(feature = "driver-bus-probe")]
        capture: Capture,
    }

    /// The clock in microseconds (embassy-time ticks at 1 MHz).
    fn now_us() -> u64 {
        Instant::now().as_micros()
    }

    /// The USART's receiver on or off (CR1.RE). In a critical section:
    /// the USART interrupt also writes CR1.
    fn receiver(on: bool) {
        cortex_m::interrupt::free(|_| board::DRIVER_UART_REGS.cr1().modify(|w| w.set_re(on)));
    }

    /// Half duplex on or off (CR3.HDSEL; RM0008 section 27.6.6, p. 824,
    /// sets no condition on writing it).
    fn half_duplex(on: bool) {
        board::DRIVER_UART_REGS.cr3().modify(|w| w.set_hdsel(on));
    }

    /// The transmitter's registers, polled ([`polled_tx`]).
    struct Tx;

    impl TxPort for Tx {
        fn txe(&mut self) -> bool {
            board::DRIVER_UART_REGS.sr().read().txe()
        }
        fn tc(&mut self) -> bool {
            board::DRIVER_UART_REGS.sr().read().tc()
        }
        fn put(&mut self, byte: u8) {
            board::DRIVER_UART_REGS
                .dr()
                .write(|w| w.set_dr(u16::from(byte)));
        }
        fn put_last(&mut self, byte: u8) {
            // The receiver is off, so writing back the read RXNE clears
            // nothing that arrived in between; TC is written 0.
            cortex_m::interrupt::free(|_| {
                self.put(byte);
                board::DRIVER_UART_REGS.sr().modify(|w| w.set_tc(false));
            });
        }
    }

    impl<'d> F1HalfDuplex<'d> {
        /// Take the USART built half duplex on the bus pin: receiver off,
        /// normal mode, pin to its idle state (input with pull-up, or
        /// driven high), transmitter on.
        pub fn new(uart: BufferedUart<'d>) -> Self {
            let s = Self {
                uart,
                port: PORT,
                n: usize::from(board::DRIVER_UART_PIN.1),
                driven: board::DRIVER_UART_DRIVEN,
                released: None,
                #[cfg(feature = "driver-bus-probe")]
                capture: Capture::default(),
            };
            // Receiver off, then normal mode, then the pin's idle state:
            // the pin is a general-purpose output only with HDSEL 0.
            receiver(false);
            half_duplex(false);
            s.idle();
            cortex_m::interrupt::free(|_| {
                board::DRIVER_UART_REGS.cr1().modify(|w| {
                    w.set_tcie(false);
                    w.set_te(true);
                })
            });
            s
        }

        /// The pin's state between datagrams.
        fn idle(&self) {
            if self.driven {
                self.hold_high();
            } else {
                self.pull_up();
            }
        }

        /// Input with pull-up (CNF 10 with ODR 1; RM0008 Table 20, p. 161).
        fn pull_up(&self) {
            if self.n < 16 {
                self.port.bsrr().write(|w| w.set_bs(self.n, true));
                self.port.cr(self.n / 8).modify(|w| {
                    w.set_mode(self.n % 8, pac::gpio::vals::Mode::INPUT);
                    w.set_cnf_in(self.n % 8, pac::gpio::vals::CnfIn::PULL);
                });
            }
        }

        /// Input with pull-down (CNF 10 with ODR 0): the probe only.
        #[cfg(feature = "driver-bus-probe")]
        fn pull_down(&self) {
            if self.n < 16 {
                self.port.bsrr().write(|w| w.set_br(self.n, true));
                self.port.cr(self.n / 8).modify(|w| {
                    w.set_mode(self.n % 8, pac::gpio::vals::Mode::INPUT);
                    w.set_cnf_in(self.n % 8, pac::gpio::vals::CnfIn::PULL);
                });
            }
        }

        /// General-purpose push-pull output, high (ODR 1 first, then MODE
        /// 11 and CNF 00).
        fn hold_high(&self) {
            if self.n < 16 {
                self.port.bsrr().write(|w| w.set_bs(self.n, true));
                crate::chip::pin_output(self.port, self.n);
            }
        }

        /// Floating input (MODE 00, CNF 01): the line is the module's or
        /// the board's.
        fn float(&self) {
            if self.n < 16 {
                self.port.cr(self.n / 8).modify(|w| {
                    w.set_mode(self.n % 8, pac::gpio::vals::Mode::INPUT);
                    w.set_cnf_in(self.n % 8, pac::gpio::vals::CnfIn::FLOATING);
                });
            }
        }

        /// The line's level.
        fn line_high(&self) -> bool {
            self.n < 16 && self.port.idr().read().idr(self.n) == pac::gpio::vals::Idr::HIGH
        }

        /// Alternate function push-pull, to the USART's TX (in normal mode
        /// it drives the pin high while idle).
        fn drive(&self) {
            crate::chip::pin_alternate(self.port, self.n, 0);
        }

        /// After a transaction: the receiver and half duplex off; a driven
        /// line released for a read driven high again, at once after a
        /// whole valid reply (`ok`; the module drives the line high itself
        /// until it lets go), else at [`ReadTiming::redrive_at`].
        pub async fn end(&mut self, ok: bool) {
            if let Some(at) = self.released.take() {
                if !ok {
                    Timer::at(at).await;
                }
                receiver(false);
                half_duplex(false);
                self.hold_high();
            } else {
                receiver(false);
                half_duplex(false);
            }
        }

        /// A driven line after a read request seen complete at `tc_seen`
        /// (its first byte written at `queued`), the pin already the
        /// driven high: hold, release, receiver started on the fallen line
        /// in half duplex (module docs, "Driven: the read's release").
        /// `Err`: the receiver started too late, the read fails.
        fn release_for_reply(&mut self, queued: Instant, tc_seen: Instant) -> Result<(), Error> {
            let t = ReadTiming::new(
                queued.as_micros(),
                tmc_uart::READ_REQUEST_LEN as u32,
                tc_seen.as_micros(),
                BAUD,
            );
            // Bounded by the clock: one bit time.
            while now_us() < t.release_at() {}
            self.float();
            half_duplex(true);
            let released = now_us();
            self.released = Some(Instant::from_micros(t.redrive_at()));
            // Bounded: one bit time.
            let settle = t.settle_by(released);
            while self.line_high() && now_us() < settle {}
            #[cfg(feature = "driver-bus-probe")]
            self.capture.level(level::RECEIVER_ON, self.line_high());
            receiver(true);
            let on = now_us();
            let late = t.late(on);
            #[cfg(feature = "driver-bus-probe")]
            self.capture
                .receiver(on.saturating_sub(t.stop_end_earliest), late);
            if late {
                defmt::warn!(
                    "driver bus: receiver started {=u64} us after the request's stop bit (limit {=u64}): read failed",
                    on.saturating_sub(t.stop_end_earliest),
                    t.receive_limit().saturating_sub(t.stop_end_earliest)
                );
                return Err(Error::Framing);
            }
            Ok(())
        }

        /// The bench probe's answer to a read of `reg`, if it is one of
        /// its registers (`kiseki_fw_support::driver_bus_probe`). The line
        /// probe takes the pin through each [`ProbeState`] (the line is
        /// low for some of them: the module sees noise, which the next
        /// transaction's recovery wait covers) and ends in the idle state.
        #[cfg(feature = "driver-bus-probe")]
        pub async fn probe(&mut self, reg: u8) -> Option<u32> {
            if reg != probe::LINE_PROBE {
                return self.capture.register(reg);
            }
            self.end(false).await;
            let mut levels = [false; ProbeState::ALL.len()];
            for (l, s) in levels.iter_mut().zip(ProbeState::ALL) {
                match s {
                    ProbeState::Floating => self.float(),
                    ProbeState::PullUp => self.pull_up(),
                    ProbeState::PullDown => self.pull_down(),
                    ProbeState::DrivenHigh => self.hold_high(),
                    ProbeState::AfNormal => self.drive(),
                    ProbeState::AfHalfDuplex => half_duplex(true),
                }
                Timer::after_micros(20).await;
                *l = self.line_high();
            }
            half_duplex(false);
            self.idle();
            Some(probe::line_probe_word(&levels))
        }
    }

    impl embedded_io_async::ErrorType for F1HalfDuplex<'_> {
        type Error = Error;
    }

    impl embedded_io_async::Read for F1HalfDuplex<'_> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
            let r = embedded_io_async::Read::read(&mut self.uart, buf).await;
            #[cfg(feature = "driver-bus-probe")]
            if let Ok(n) = r {
                self.capture.received(buf.get(..n).unwrap_or(&[]));
            }
            r
        }
    }

    impl embedded_io_async::ReadReady for F1HalfDuplex<'_> {
        fn read_ready(&mut self) -> Result<bool, Error> {
            embedded_io_async::ReadReady::read_ready(&mut self.uart)
        }
    }

    impl embedded_io_async::Write for F1HalfDuplex<'_> {
        /// The whole of `buf` (one datagram) out and complete, the pin
        /// back in its idle state whatever happened; a read request's line
        /// then set up for the reply.
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Error> {
            // A line still released (a transaction that did not reach
            // `end`): driven again first, at its time; the receiver and
            // half duplex off in any case.
            self.end(false).await;
            #[cfg(feature = "driver-bus-probe")]
            {
                self.capture.start(buf.len());
                self.capture.level(level::BEFORE_DRIVE, self.line_high());
            }
            // Normal mode, receiver off: the transmitter's idle high.
            self.drive();
            #[cfg(feature = "driver-bus-probe")]
            self.capture.level(level::AFTER_DRIVE, self.line_high());
            let queued = Instant::now();
            let deadline = queued
                + embassy_time::Duration::from_micros(u64::from(tmc_uart::write_timeout_us(BAUD)));
            // Thread mode spins (interrupts enabled) until TC: see the
            // module docs, "Release timing".
            let sent = polled_tx::send(&mut Tx, buf, || Instant::now() >= deadline);
            let tc_seen = Instant::now();
            #[cfg(feature = "driver-bus-probe")]
            self.capture.level(level::AT_TC, self.line_high());
            // The datagram is a read request: a reply follows.
            let read = buf.len() == tmc_uart::READ_REQUEST_LEN;
            if !self.driven {
                self.pull_up();
                if read && sent.is_ok() {
                    half_duplex(true);
                    receiver(true);
                }
            } else if !read {
                // A write gets no reply: the line stays driven.
                self.hold_high();
            } else if sent.is_ok() {
                self.hold_high();
                self.release_for_reply(queued, tc_seen)?;
            } else {
                // A read whose transmission failed may have gone out and
                // be answered: released at once, driven again
                // `REDRIVE_BITS` later (`end`).
                self.float();
                self.released = Some(Instant::from_micros(
                    ReadTiming::new(0, 0, tc_seen.as_micros(), BAUD).redrive_at(),
                ));
            }
            match sent {
                Ok(()) => Ok(buf.len()),
                // TXE or TC never came: reported as a framing fault (the
                // task answers `Bus`). A byte still in the USART goes out
                // while the pin is not the USART's and reaches nobody.
                Err(polled_tx::Timeout) => Err(Error::Framing),
            }
        }

        async fn flush(&mut self) -> Result<(), Error> {
            Ok(())
        }
    }
}
